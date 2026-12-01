use std::time::{Duration, Instant};
use ws_core::channel::ChannelParams;
use ws_core::identity::{Identity, host_id_from_cert};
use ws_core::logic::{Backoff, DedupCache, DedupState, EventRing, PromotionGate};
use ws_core::server::SessionParams;

#[test]
fn session_params_defaults_match_spec() {
    let p = SessionParams::default();
    assert_eq!(p.retention, Duration::from_secs(600));
    assert_eq!(p.replay_len, 1024);
    assert_eq!(p.replay_age, Duration::from_secs(120));
    assert_eq!(p.dedup_len, 4096);
    assert_eq!(p.dedup_ttl, Duration::from_secs(600));
    assert_eq!(p.hello_timeout, Duration::from_secs(5));
    assert_eq!(p.max_lease_ttl, Duration::from_secs(60));
}

#[test]
fn channel_params_defaults_match_spec() {
    let p = ChannelParams::default();
    assert_eq!(p.probe_interval, Duration::from_millis(1000));
    assert_eq!(p.promote_k, 3);
    assert_eq!(p.promote_cooldown, Duration::from_secs(8));
    assert_eq!(p.keep_alive, Duration::from_millis(1000));
    assert_eq!(p.liveness_timeout, Duration::from_millis(3000));
    assert_eq!(p.standby_keep_alive, Duration::from_millis(5000));
    assert_eq!(p.lease_ttl, Duration::from_secs(15));
    assert_eq!(p.lease_renew, Duration::from_secs(3));
    assert_eq!(p.connect_stagger, Duration::from_millis(250));
    assert_eq!(p.connect_timeout, Duration::from_millis(3000));
    assert_eq!(p.backoff_initial, Duration::from_millis(1000));
    assert_eq!(p.backoff_max, Duration::from_millis(30000));
    assert_eq!(p.max_idle_timeout, Duration::from_millis(15000));
    assert_eq!(p.rpc_timeout, Duration::from_millis(10000));
}

#[test]
fn backoff_doubles_to_30s_cap() {
    let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
    assert_eq!(b.next_delay(), Duration::from_secs(1));
    assert_eq!(b.next_delay(), Duration::from_secs(2));
    assert_eq!(b.next_delay(), Duration::from_secs(4));
    assert_eq!(b.next_delay(), Duration::from_secs(8));
    assert_eq!(b.next_delay(), Duration::from_secs(16));
    assert_eq!(b.next_delay(), Duration::from_secs(30));
    assert_eq!(b.next_delay(), Duration::from_secs(30));
    b.reset();
    assert_eq!(b.next_delay(), Duration::from_secs(1));
}

#[test]
fn promotion_gate_requires_k3_and_cooldown() {
    let start = Instant::now();
    let mut g = PromotionGate::new(3, Duration::from_secs(8));
    assert!(!g.probe(true, start + Duration::from_secs(9), start));
    assert!(!g.probe(true, start + Duration::from_secs(9), start));
    assert!(g.probe(true, start + Duration::from_secs(9), start));
    let mut g = PromotionGate::new(3, Duration::from_secs(8));
    assert!(!g.probe(true, start + Duration::from_secs(2), start));
    assert!(!g.probe(false, start + Duration::from_secs(9), start));
    assert!(!g.probe(true, start + Duration::from_secs(9), start));
}

#[test]
fn event_ring_len_and_age_bounds() {
    let t = Instant::now();
    let mut r = EventRing::new(2, Duration::from_secs(10));
    r.push(1, t, 1);
    r.push(2, t, 2);
    r.push(3, t, 3);
    assert_eq!(r.len(), 2);
    assert_eq!(r.replay_after(1, 3, t).unwrap(), vec![&2, &3]);
    assert_eq!(r.replay_after(2, 3, t).unwrap(), vec![&3]);
    let mut r = EventRing::new(10, Duration::from_secs(1));
    r.push(1, t, 1);
    r.push(2, t + Duration::from_secs(2), 2);
    assert_eq!(r.len(), 1);
}

#[test]
fn dedup_cache_evicts_oldest_done_and_ttl() {
    let t = Instant::now();
    let mut c = DedupCache::new(2, Duration::from_secs(10));
    c.insert(1, t, DedupState::Done("a"));
    c.insert(2, t + Duration::from_secs(1), DedupState::Pending);
    c.insert(3, t + Duration::from_secs(2), DedupState::Done("c"));
    assert!(c.get(&1, t + Duration::from_secs(2)).is_none());
    assert!(c.get(&2, t + Duration::from_secs(2)).is_some());
    assert!(c.get(&3, t + Duration::from_secs(2)).is_some());
    assert!(c.get(&3, t + Duration::from_secs(20)).is_none());
}

fn temp_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("wsh-{name}-{}", rand::random::<u64>()))
}

#[test]
fn identity_file_created_0600() {
    let path = temp_path("identity0600");
    Identity::load_or_create(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn identity_reload_same_host_id() {
    let path = temp_path("identityreload");
    let a = Identity::load_or_create(&path).unwrap();
    let b = Identity::load_or_create(&path).unwrap();
    assert_eq!(a.host_id(), b.host_id());
    let _ = std::fs::remove_file(path);
}

#[test]
fn identity_rejects_group_readable_key() {
    let path = temp_path("identitygroup");
    Identity::load_or_create(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut p = std::fs::metadata(&path).unwrap().permissions();
        p.set_mode(0o640);
        std::fs::set_permissions(&path, p).unwrap();
        assert!(Identity::load_or_create(&path).is_err());
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn identity_rejects_symlink() {
    let real = temp_path("identityreal");
    let link = temp_path("identitylink");
    Identity::load_or_create(&real).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(Identity::load_or_create(&link).is_err());
    }
    let _ = std::fs::remove_file(real);
    let _ = std::fs::remove_file(link);
}

#[test]
fn host_id_is_sha256_of_spki() {
    use sha2::Digest;
    let id = Identity::generate().unwrap();
    let (_, cert) = x509_parser::parse_x509_certificate(id.certificate_der().as_ref()).unwrap();
    let expect = sha2::Sha256::digest(cert.tbs_certificate.subject_pki.raw);
    assert_eq!(
        host_id_from_cert(id.certificate_der()).unwrap().as_bytes(),
        expect.as_slice()
    );
}

#[test]
fn identity_concurrent_create_same_host_id() {
    for round in 0..20 {
        let path = temp_path("identityrace");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let mut joins = Vec::new();
        for _ in 0..8 {
            let path = path.clone();
            let barrier = barrier.clone();
            joins.push(std::thread::spawn(move || {
                barrier.wait();
                Identity::load_or_create(&path).map(|id| id.host_id())
            }));
        }
        let mut ids = Vec::new();
        for j in joins {
            match j.join().expect("thread") {
                Ok(id) => ids.push(id),
                Err(err) => panic!("round {round}: load_or_create failed: {err}"),
            }
        }
        let reload = Identity::load_or_create(&path).expect("reload").host_id();
        assert!(
            ids.iter().all(|id| *id == reload),
            "round {round}: differing host ids"
        );
        let _ = std::fs::remove_file(path);
    }
}
