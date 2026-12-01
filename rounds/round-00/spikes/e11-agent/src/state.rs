// Shared fake host state: 16 hosts, deterministic pseudo-random deltas, FNV-1a hash.
use crate::proto::Val;

#[derive(Clone)]
pub struct Host {
    pub id: u64,
    pub name: String,
    pub online: bool,
    pub rtt_ms: u64,
}

pub struct State {
    pub hosts: Vec<Host>,
    pub seq: u64,
    rng: u64,
}

impl State {
    pub fn new() -> Self {
        State {
            hosts: (0..16)
                .map(|id| Host {
                    id,
                    name: format!("host-{id}"),
                    online: true,
                    rtt_ms: 1,
                })
                .collect(),
            seq: 0,
            rng: 0x9E3779B97F4A7C15,
        }
    }

    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    /// Mutate one host deterministically; returns (id, online, rtt_ms).
    pub fn mutate(&mut self) -> (u64, bool, u64) {
        let id = self.next() % 16;
        let online = (self.next() & 3) != 0;
        let rtt = 1 + self.next() % 200;
        let h = &mut self.hosts[id as usize];
        h.online = online;
        h.rtt_ms = rtt;
        self.seq += 1;
        (id, online, rtt)
    }

    pub fn hash_string(&self) -> String {
        let mut s = String::new();
        for h in &self.hosts {
            s.push_str(&format!("{}|{}|{}\n", h.id, if h.online { 1 } else { 0 }, h.rtt_ms));
        }
        s
    }

    pub fn hash_hex(&self) -> String {
        format!("{:016x}", fnv1a(self.hash_string().as_bytes()))
    }

    pub fn snapshot_val(&self) -> Val {
        let hosts = self
            .hosts
            .iter()
            .map(|h| {
                Val::Map(vec![
                    ("id".into(), Val::U(h.id)),
                    ("name".into(), Val::S(h.name.clone())),
                    ("online".into(), Val::B(h.online)),
                    ("rtt_ms".into(), Val::U(h.rtt_ms)),
                ])
            })
            .collect();
        Val::Map(vec![
            ("t".into(), Val::s("snapshot")),
            ("seq".into(), Val::U(self.seq)),
            ("hosts".into(), Val::Arr(hosts)),
            ("hash".into(), Val::S(self.hash_hex())),
        ])
    }
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn delta_val(seq: u64, t_us: u64, id: u64, online: bool, rtt_ms: u64) -> Val {
    Val::Map(vec![
        ("t".into(), Val::s("delta")),
        ("seq".into(), Val::U(seq)),
        ("t_us".into(), Val::U(t_us)),
        (
            "ops".into(),
            Val::Arr(vec![Val::Map(vec![
                ("op".into(), Val::s("set")),
                ("id".into(), Val::U(id)),
                ("online".into(), Val::B(online)),
                ("rtt_ms".into(), Val::U(rtt_ms)),
            ])]),
        ),
    ])
}

pub fn resync_val(seq: u64) -> Val {
    Val::Map(vec![
        ("t".into(), Val::s("resync_required")),
        ("seq".into(), Val::U(seq)),
    ])
}

pub fn state_hash_val(seq: u64, hash: String) -> Val {
    Val::Map(vec![
        ("t".into(), Val::s("state_hash")),
        ("seq".into(), Val::U(seq)),
        ("hash".into(), Val::S(hash)),
    ])
}
