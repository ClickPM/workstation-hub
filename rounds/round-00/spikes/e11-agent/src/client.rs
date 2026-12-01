// ctl client: connects, verifies server image path, speaks the debug/sub protocol.
// Uses overlapped I/O so recv() can time out when the server goes idle.
use crate::proto::{self, Val};
use crate::state::fnv1a;
use crate::winpipe::{self, OvPipe, Rd};
use anyhow::{Result, anyhow};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;

pub struct Cli {
    pipe: Arc<OvPipe>,
    _file: std::fs::File, // keeps the pipe handle owned/open
    stall_ms: u64,
}

pub enum RecvOut {
    Msg(Val),
    Eof,
    Timeout,
}

fn pipe_path() -> Result<String> {
    Ok(winpipe::pipe_name(&winpipe::current_user_sid_string()?))
}

impl Cli {
    pub fn connect(agent_path: &str, stall_ms: u64) -> Result<Cli> {
        let path = pipe_path()?;
        let mut last_err = None;
        let mut fopt = None;
        for _ in 0..40 {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(FILE_FLAG_OVERLAPPED.0)
                .open(&path)
            {
                Ok(f) => {
                    fopt = Some(f);
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        let f = match fopt {
            Some(f) => f,
            None => {
                return Err(anyhow!(
                    "open pipe: {}",
                    last_err.map(|e| e.to_string()).unwrap_or_default()
                ))
            }
        };
        let h = HANDLE(f.as_raw_handle() as _);
        winpipe::verify_server_image(h, agent_path)?;
        let pipe = Arc::new(OvPipe::new(h)?);
        let mut c = Cli {
            pipe,
            _file: f,
            stall_ms,
        };
        c.send(&hello_val())?;
        Ok(c)
    }

    pub fn send(&mut self, v: &Val) -> Result<()> {
        proto::write_frame_ov(&self.pipe, &proto::encode(v))
    }

    fn read_exact_timeout(&mut self, buf: &mut [u8], budget_ms: u64) -> Result<RecvOut> {
        let start = std::time::Instant::now();
        let mut got = 0usize;
        while got < buf.len() {
            let elapsed = start.elapsed().as_millis() as u64;
            if elapsed >= budget_ms {
                return Ok(RecvOut::Timeout);
            }
            let remain = (budget_ms - elapsed) as u32;
            match self.pipe.read_timeout(&mut buf[got..], remain)? {
                Rd::Data(0) => return Err(anyhow!("zero-length read")),
                Rd::Data(n) => got += n,
                Rd::Eof => return Ok(RecvOut::Eof),
                Rd::Timeout => return Ok(RecvOut::Timeout),
            }
        }
        Ok(RecvOut::Msg(Val::U(0))) // caller uses buffer; sentinel
    }

    /// Receive one message with an overall timeout.
    pub fn recv(&mut self, timeout_ms: u32) -> Result<RecvOut> {
        let budget = timeout_ms as u64;
        let start = std::time::Instant::now();
        let mut hdr = [0u8; 4];
        match self.read_exact_timeout(&mut hdr, budget)? {
            RecvOut::Timeout => return Ok(RecvOut::Timeout),
            RecvOut::Eof => return Ok(RecvOut::Eof),
            _ => {}
        }
        let len = u32::from_be_bytes(hdr) as usize;
        if len > 1024 * 1024 {
            return Err(anyhow!("frame too large: {len}"));
        }
        let mut buf = vec![0u8; len];
        let elapsed = start.elapsed().as_millis() as u64;
        let remain = budget.saturating_sub(elapsed).max(1);
        match self.read_exact_timeout(&mut buf, remain)? {
            RecvOut::Timeout => return Ok(RecvOut::Timeout),
            RecvOut::Eof => return Ok(RecvOut::Eof),
            _ => {}
        }
        let v = proto::decode(&buf)?;
        if self.stall_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(self.stall_ms));
        }
        Ok(RecvOut::Msg(v))
    }
}

pub fn hello_val() -> Val {
    Val::Map(vec![
        ("t".into(), Val::s("hello")),
        ("api_revision".into(), Val::U(1)),
        ("client_kind".into(), Val::s("cli")),
        ("pid".into(), Val::U(std::process::id() as u64)),
    ])
}

pub fn subscribe_val() -> Val {
    Val::Map(vec![
        ("t".into(), Val::s("subscribe")),
        ("topics".into(), Val::Arr(vec![Val::s("hosts")])),
    ])
}

pub fn simple(cmd: &str, key: Option<(&str, u64)>) -> Val {
    let mut fields = vec![("t".into(), Val::S(cmd.to_string()))];
    if let Some((k, v)) = key {
        fields.push((k.into(), Val::U(v)));
    }
    Val::Map(fields)
}

// local replica of the host table for convergence checks
pub struct Replica {
    hosts: std::collections::BTreeMap<u64, (bool, u64)>,
    pub resyncs: u64,
    pub deltas: u64,
    pub seq: u64,
}

impl Replica {
    pub fn new() -> Self {
        Replica {
            hosts: std::collections::BTreeMap::new(),
            resyncs: 0,
            deltas: 0,
            seq: 0,
        }
    }

    pub fn apply(&mut self, v: &Val) -> Option<String> {
        let t = v.get("t")?.as_str()?;
        match t {
            "snapshot" => {
                self.hosts.clear();
                if let Some(Val::Arr(hosts)) = v.get("hosts") {
                    for h in hosts {
                        let id = h.get("id")?.as_u64()?;
                        let online = h.get("online")?.as_bool()?;
                        let rtt = h.get("rtt_ms")?.as_u64()?;
                        self.hosts.insert(id, (online, rtt));
                    }
                }
                self.seq = v.get("seq")?.as_u64()?;
                Some(format!("snapshot seq={} hash={}", self.seq, self.hash_hex()))
            }
            "delta" => {
                if let Some(Val::Arr(ops)) = v.get("ops") {
                    for op in ops {
                        let id = op.get("id")?.as_u64()?;
                        let online = op.get("online")?.as_bool()?;
                        let rtt = op.get("rtt_ms")?.as_u64()?;
                        self.hosts.insert(id, (online, rtt));
                    }
                }
                self.seq = v.get("seq")?.as_u64()?;
                self.deltas += 1;
                None
            }
            "resync_required" => {
                self.resyncs += 1;
                self.hosts.clear();
                Some(format!("resync_required seq={}", v.get("seq")?.as_u64()?))
            }
            _ => None,
        }
    }

    pub fn hash_hex(&self) -> String {
        let mut s = String::new();
        for (id, (online, rtt)) in &self.hosts {
            s.push_str(&format!("{}|{}|{}\n", id, if *online { 1 } else { 0 }, rtt));
        }
        format!("{:016x}", fnv1a(s.as_bytes()))
    }
}

fn out(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

/// subscribe and follow the stream for `secs` seconds, printing events.
pub fn cmd_sub(agent_path: &str, stall_ms: u64, secs: u64) -> Result<()> {
    let mut c = Cli::connect(agent_path, stall_ms)?;
    out("connected+verified");
    c.send(&subscribe_val())?;
    let mut replica = Replica::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        let remain = deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis() as u32;
        if remain == 0 {
            break;
        }
        match c.recv(remain.max(50)) {
            Ok(RecvOut::Msg(v)) => {
                if let Some(line) = replica.apply(&v) {
                    out(&line);
                }
                if v.get("t").and_then(|x| x.as_str()) == Some("snapshot") {
                    // server-reported hash for cross-check
                    if let Some(h) = v.get("hash").and_then(|x| x.as_str()) {
                        out(&format!("server-hash-in-snapshot={h} local={}", replica.hash_hex()));
                    }
                }
            }
            Ok(RecvOut::Eof) => {
                out("eof");
                break;
            }
            Ok(RecvOut::Timeout) => {
                break;
            }
            Err(e) => {
                out(&format!("recv-error={e}"));
                break;
            }
        }
    }
    out(&format!(
        "FINAL hash={} seq={} deltas={} resyncs={}",
        replica.hash_hex(),
        replica.seq,
        replica.deltas,
        replica.resyncs
    ));
    Ok(())
}

/// send a one-shot debug command; for state_hash, subscribe first then read the reply.
pub fn cmd_debug(agent_path: &str, cmd: &str, arg: Option<u64>, stall_ms: u64) -> Result<()> {
    let mut c = Cli::connect(agent_path, 0)?;
    out("connected+verified");
    if cmd == "debug.state_hash" {
        c.send(&subscribe_val())?;
    }
    let key = match cmd {
        "debug.tick" => Some(("interval_ms", arg.unwrap_or(0))),
        "debug.burst" => Some(("n", arg.unwrap_or(0))),
        _ => None,
    };
    c.send(&simple(cmd, key))?;
    out(&format!("sent {cmd}"));
    if cmd == "debug.state_hash" {
        // skip frames until state_hash arrives
        for _ in 0..10000 {
            match c.recv(5000)? {
                RecvOut::Msg(v) => {
                    if v.get("t").and_then(|x| x.as_str()) == Some("state_hash") {
                        out(&format!(
                            "state_hash seq={} hash={}",
                            v.get("seq").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("hash").and_then(|x| x.as_str()).unwrap_or("")
                        ));
                        return Ok(());
                    }
                }
                _ => break,
            }
        }
        out("no state_hash reply");
    }
    let _ = stall_ms;
    Ok(())
}
