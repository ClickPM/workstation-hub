// Named pipe server: restricted DACL, first-instance enforcement, per-client
// threads, bounded per-subscriber queues with drop-and-resync overflow.
use crate::proto::{self, Val};
use crate::state::{self, State};
use crate::winpipe::{self, OvPipe};
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, Weak};

const QUEUE_CAP: usize = 256;

pub struct Subscriber {
    q: Mutex<VecDeque<Vec<u8>>>,
    cv: Condvar,
}

impl Subscriber {
    fn push(&self, frame: Vec<u8>) {
        let mut q = self.q.lock().unwrap();
        q.push_back(frame);
        self.cv.notify_one();
    }
}

pub struct Shared {
    state: Mutex<State>,
    subs: Mutex<Vec<Weak<Subscriber>>>,
    tick_ms: Mutex<u64>,
    tick_cv: Condvar,
}

fn precise_us() -> u64 {
    // GetSystemTimePreciseAsFileTime, 100ns units since 1601 -> microseconds
    // SAFETY: parameterless OS query, no preconditions.
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) / 10
}

/// Apply one mutation and broadcast the delta; handles queue overflow with
/// drop-backlog + resync_required + fresh snapshot.
fn step(shared: &Arc<Shared>) {
    let mut st = shared.state.lock().unwrap();
    let (id, online, rtt) = st.mutate();
    let seq = st.seq;
    let delta = proto::encode(&state::delta_val(seq, precise_us(), id, online, rtt));
    let mut subs = shared.subs.lock().unwrap();
    subs.retain(|w| w.strong_count() > 0);
    for w in subs.iter() {
        let Some(sub) = w.upgrade() else { continue };
        let mut q = sub.q.lock().unwrap();
        if q.len() >= QUEUE_CAP {
            q.clear();
            let resync = proto::encode(&state::resync_val(seq));
            let snap = proto::encode(&st.snapshot_val());
            q.push_back(resync);
            q.push_back(snap);
        }
        q.push_back(delta.clone());
        sub.cv.notify_one();
    }
}

pub fn burst(shared: &Arc<Shared>, n: u64) {
    for _ in 0..n {
        step(shared);
    }
}

fn ticker(shared: Arc<Shared>) {
    loop {
        let ms = {
            let mut guard = shared.tick_ms.lock().unwrap();
            while *guard == 0 {
                guard = shared.tick_cv.wait(guard).unwrap();
            }
            *guard
        };
        std::thread::sleep(std::time::Duration::from_millis(ms));
        step(&shared);
    }
}

fn writer_thread(sub: Arc<Subscriber>, pipe: Arc<OvPipe>) {
    loop {
        let frame = {
            let mut q = sub.q.lock().unwrap();
            loop {
                if let Some(f) = q.pop_front() {
                    break f;
                }
                q = sub.cv.wait(q).unwrap();
            }
        };
        if let Err(e) = proto::write_frame_ov(&pipe, &frame) {
            crate::crash::log_line("server", &format!("write error: {e}"));
            return;
        }
    }
}

fn handle_client(pipe: Arc<OvPipe>, shared: Arc<Shared>) {
    let mut kind = String::new();
    loop {
        let frame = match proto::read_frame_ov(&pipe) {
            Ok(Some(f)) => f,
            _ => return,
        };
        let msg = match proto::decode(&frame) {
            Ok(m) => m,
            Err(e) => {
                crate::crash::log_line("server", &format!("decode-error: {e}"));
                continue;
            }
        };
        let t = msg.get("t").and_then(|v| v.as_str()).unwrap_or("");
        match t {
            "hello" => {
                kind = msg
                    .get("client_kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                crate::crash::log_line("server", &format!("hello kind={kind}"));
            }
            "subscribe" => {
                let sub = Arc::new(Subscriber {
                    q: Mutex::new(VecDeque::new()),
                    cv: Condvar::new(),
                });
                {
                    let st = shared.state.lock().unwrap();
                    sub.push(proto::encode(&st.snapshot_val()));
                }
                shared.subs.lock().unwrap().push(Arc::downgrade(&sub));
                let wsub = sub.clone();
                let wpipe = pipe.clone();
                std::thread::spawn(move || writer_thread(wsub, wpipe));
                // keep sub alive in this handler; when handler exits, weak ref dies
                loop {
                    let frame = match proto::read_frame_ov(&pipe) {
                        Ok(Some(f)) => f,
                        _ => break,
                    };
                    if let Ok(m) = proto::decode(&frame) {
                        handle_debug(&m, &kind, &shared, Some(&sub));
                    }
                }
                drop(sub);
                return;
            }
            _ => handle_debug(&msg, &kind, &shared, None),
        }
    }
}

fn handle_debug(msg: &Val, kind: &str, shared: &Arc<Shared>, sub: Option<&Arc<Subscriber>>) {
    let t = msg.get("t").and_then(|v| v.as_str()).unwrap_or("");
    if !t.starts_with("debug.") {
        return;
    }
    if kind != "cli" {
        crate::crash::log_line("server", &format!("rejected {t} from kind={kind}"));
        return;
    }
    match t {
        "debug.tick" => {
            let ms = msg.get("interval_ms").and_then(|v| v.as_u64()).unwrap_or(0);
            *shared.tick_ms.lock().unwrap() = ms;
            shared.tick_cv.notify_all();
            crate::crash::log_line("server", &format!("tick interval now {ms}"));
        }
        "debug.burst" => {
            let n = msg.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
            burst(shared, n);
        }
        "debug.panic" => {
            panic!("debug.panic requested by cli client");
        }
        "debug.state_hash" => {
            if let Some(s) = sub {
                let st = shared.state.lock().unwrap();
                s.push(proto::encode(&state::state_hash_val(
                    st.seq,
                    st.hash_hex(),
                )));
            }
        }
        _ => {}
    }
}

pub fn run() -> Result<()> {
    crate::crash::install("server");
    let sid = winpipe::current_user_sid_string()?;
    let name = winpipe::pipe_name(&sid);
    let sddl = format!("D:P(A;;GA;;;{sid})");
    let (sa, sd) = winpipe::make_restricted_sa(&sddl)?;
    println!("pipe={name}");
    println!("sddl-requested={sddl}");
    if let Ok(actual) = winpipe::sddl_of_sd(sd) {
        println!("sddl={actual}");
    }
    use std::io::Write as _;
    let _ = std::io::stdout().flush();

    let first = winpipe::create_pipe_instance(&name, &sa, true);
    let first = match first {
        Ok(h) => h,
        Err(e) => {
            println!("create-first-instance-error={e}");
            println!(
                "create-first-instance-code={:?}",
                windows::core::Error::from_thread().code()
            );
            let _ = std::io::stdout().flush();
            std::process::exit(3);
        }
    };
    println!("first-instance-created");
    let _ = std::io::stdout().flush();

    let shared = Arc::new(Shared {
        state: Mutex::new(State::new()),
        subs: Mutex::new(Vec::new()),
        tick_ms: Mutex::new(0),
        tick_cv: Condvar::new(),
    });
    std::thread::spawn({
        let s = shared.clone();
        move || ticker(s)
    });

    // serve the first instance, then keep creating further instances
    let shared2 = shared.clone();
    let firstu = first.0 as usize;
    let sdu = sd.0 as usize;
    std::thread::spawn(move || serve_instances(firstu, &name, sdu, shared2));

    loop {
        std::thread::park();
    }
}

fn serve_instances(first: usize, name: &str, sd: usize, shared: Arc<Shared>) {
    let name = name.to_string();
    let mut pending = Some(windows::Win32::Foundation::HANDLE(
        first as *mut core::ffi::c_void,
    ));
    loop {
        let h = match pending.take() {
            Some(h) => h,
            None => {
                // rebuild a security attributes struct pointing at the same SD
                let sa = windows::Win32::Security::SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>()
                        as u32,
                    lpSecurityDescriptor: sd as *mut core::ffi::c_void,
                    bInheritHandle: false.into(),
                };
                match winpipe::create_pipe_instance(&name, &sa, false) {
                    Ok(h) => h,
                    Err(e) => {
                        crate::crash::log_line("server", &format!("instance create failed: {e}"));
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        continue;
                    }
                }
            }
        };
        if winpipe::accept_pipe(h).is_err() {
            continue;
        }
        crate::crash::log_line("server", "client connected");
        let pipe = match OvPipe::new(h) {
            Ok(p) => Arc::new(p),
            Err(_) => continue,
        };
        let s = shared.clone();
        std::thread::spawn(move || handle_client(pipe, s));
    }
}
