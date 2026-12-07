//! 协调器状态与调度测试（含真实 HostRegistry、QUIC 夹具与 mock 剪贴板序号）；绝不触碰真实系统剪贴板。

use super::*;

fn test_entry(ts: u64) -> LocalClipboardEntry {
    LocalClipboardEntry {
        kind: ClipboardKind::Text.into(),
        direction: ClipboardDirection::Incoming,
        timestamp_ms: ts,
        total_bytes: 3,
        hash_prefix: Some("abcd1234".into()),
    }
}

#[test]
fn snapshot_file_metadata_has_global_budget_across_hosts() {
    use ws_proto::local::LocalClipboardFileEntry;

    let mut items = Vec::new();
    for host_index in 0..20usize {
        let entries = (0..64)
            .map(|entry_index| {
                let suffix = format!("-{host_index}-{entry_index}");
                let name = format!("{}{suffix}", "x".repeat(240 - suffix.len()));
                assert_eq!(name.len(), 240);
                LocalClipboardFileEntry { name, size: 1 }
            })
            .collect::<Vec<_>>();
        let state = if host_index == 0 {
            LocalClipboardFileState::Pulling
        } else {
            LocalClipboardFileState::Pending
        };
        items.push(LocalClipboardState {
            host_id: format!("host-{host_index}"),
            enabled: true,
            text: true,
            image: true,
            supported: true,
            recent: Vec::new(),
            auto_fetch_files: Some(false),
            pending_files: Some(vec![LocalClipboardFileOffer {
                offer_id: OfferId::from([host_index as u8; 16]),
                direction: ClipboardDirection::Incoming,
                timestamp_ms: host_index as u64 + 1,
                total_bytes: 64,
                file_count: 64,
                display_name: "64 files".into(),
                entries,
                state,
                bytes_done: Some(0),
            }]),
        });
    }
    trim_snapshot_file_budget(&mut items);
    let retained = items
        .iter()
        .flat_map(|item| item.pending_files.iter().flatten())
        .count();
    assert!(retained < 20, "global budget must trim older hosts");
    assert!(
        items[0]
            .pending_files
            .as_ref()
            .is_some_and(|files| files.len() == 1)
    );
    let file_bytes = items
        .iter()
        .flat_map(|item| item.pending_files.iter().flatten())
        .map(encoded_file_offer_bytes)
        .sum::<usize>();
    assert!(file_bytes <= MAX_SNAPSHOT_FILE_METADATA_BYTES);
    let encoded = ws_proto::local::encode_raw(&SnapshotClipboard { items }).unwrap();
    assert!(encoded.as_bytes().len() < 1024 * 1024);
}

#[test]
fn clipboard_cancel_current_does_not_poison_next_job() {
    // 取消语义的核心：每次任务使用全新 ClipboardLease；
    // 取消当前任务只失效当前租约，下一次任务的租约完全不受影响。
    let first = ClipboardLease::new();
    assert!(first.live());
    first.invalidate(); // 等效于 cancel 命中当前任务
    assert!(!first.live());
    assert!(first.lock_live().is_none());
    // 下一任务的新租约不受污染。
    let second = ClipboardLease::new();
    assert!(second.live());
    assert!(second.lock_live().is_some());
    assert!(!first.same(&second));

    // ActiveGuard drop（完成 / 超时 / abort 任一出口）必须失效克隆出去的任务租约：
    // 平台层闭包持有的克隆在守卫销毁后立即 lock_live 失败，提交被判死刑。
    let active: StdMutex<Option<(String, ClipboardLease)>> = StdMutex::new(None);
    let lease = ClipboardLease::new();
    let cloned = lease.clone();
    {
        let _guard = ActiveGuard {
            active: &active,
            lease,
        };
        assert!(cloned.live());
    }
    assert!(!cloned.live());
    assert!(cloned.lock_live().is_none());
}

#[test]
fn clipboard_lease_lock_live_orders_against_invalidate() {
    let lease = ClipboardLease::new();
    // 持有 lock_live 守卫期间，同线程 invalidate 会阻塞在锁上——
    // 因此此处先验证守卫存在性语义，释方后失效生效。
    {
        let guard = lease.lock_live();
        assert!(guard.is_some());
    }
    lease.invalidate();
    assert!(lease.lock_live().is_none());
}

#[tokio::test]
async fn clipboard_lease_invalidated_future_completes() {
    let lease = ClipboardLease::new();
    let waiter = {
        let lease = lease.clone();
        tokio::spawn(async move {
            lease.invalidated().await;
        })
    };
    tokio::task::yield_now().await;
    lease.invalidate();
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("invalidated() must complete")
        .expect("join");
    // 已失效租约再次等待立即返回。
    tokio::time::timeout(Duration::from_secs(2), lease.invalidated())
        .await
        .expect("already dead");
}

#[tokio::test]
async fn clipboard_lease_prepared_receiver_polls_without_mutex() {
    use std::future::Future;
    use std::task::{Context, Waker};

    let lease = ClipboardLease::new();
    // 先建立订阅，再模拟平台线程持有 lock_live 守卫。等待 future 的首次轮询
    // 只能接触已有 watch receiver，绝不能同步争抢同一把 StdMutex。
    let receiver = lease.invalidated_receiver();
    let guard = lease.lock_live().expect("live lease");
    let mut waiter = Box::pin(ClipboardLease::wait_invalidated(receiver));
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    assert!(waiter.as_mut().poll(&mut context).is_pending());

    drop(guard);
    lease.invalidate();
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("prepared receiver must observe invalidation");
}

#[test]
fn clipboard_recent_ring_newest_first_bounded_no_bodies() {
    let mut ring: VecDeque<LocalClipboardEntry> = VecDeque::new();
    for i in 0..12u64 {
        push_recent(&mut ring, test_entry(i));
    }
    assert_eq!(ring.len(), MAX_RECENT);
    // 最新在前：front 是最后一次写入，尾部最旧被淘汰。
    assert_eq!(ring.front().expect("front").timestamp_ms, 11);
    assert_eq!(ring.back().expect("back").timestamp_ms, 4);
    for entry in &ring {
        // 只有 8 位 hex prefix，绝无正文 / ticket / 完整 hash。
        assert_eq!(entry.hash_prefix.as_ref().expect("prefix").len(), 8);
    }
}

#[test]
fn file_auto_fetch_requires_each_file_and_total_within_host_limit() {
    use ws_proto::config::hosts::{HostClipboardConfig, HostConfig, Os};
    use ws_proto::wire::ids::OfferId;
    let mut host = HostConfig {
        id: "mac".into(),
        label: "Mac".into(),
        os: Os::Macos,
        enabled: true,
        pinned_spki_sha256: [1u8; 32].into(),
        ssh_bootstrap_target: "mac".into(),
        endpoints: Vec::new(),
        clipboard: HostClipboardConfig {
            enabled: true,
            auto_fetch_files: true,
            auto_fetch_max_bytes: 8_388_608,
            ..Default::default()
        },
        stream: Default::default(),
    };
    let mut offer = ClipOffer {
        offer_id: OfferId::from([7u8; 16]),
        origin: ClipboardOrigin::Macos,
        seq: 1,
        kind: ClipboardKind::File,
        mimes: vec![FILES_MIME.into()],
        total_bytes: 8_388_608,
        entries: vec![ws_proto::wire::rpc::ClipEntry {
            name: "boundary.bin".into(),
            size: 8_388_608,
            mtime: 0,
        }],
        image: None,
    };
    assert!(should_auto_fetch(&host, &offer));
    offer.total_bytes += 1;
    offer.entries[0].size += 1;
    assert!(!should_auto_fetch(&host, &offer));
    host.clipboard.auto_fetch_files = false;
    assert!(!should_auto_fetch(&host, &offer));
}

async fn setup_file_test_coord(
    tag: &str,
) -> (
    std::path::PathBuf,
    Arc<HostRegistry>,
    Arc<ClipboardCoordinator>,
    HostId,
    SessionId,
    InstanceId,
) {
    let (root, reg, coord, peer, session, instance, _seq) =
        setup_file_test_coord_with_seq(tag).await;
    (root, reg, coord, peer, session, instance)
}

async fn setup_file_test_coord_with_seq(
    tag: &str,
) -> (
    std::path::PathBuf,
    Arc<HostRegistry>,
    Arc<ClipboardCoordinator>,
    HostId,
    SessionId,
    InstanceId,
    Arc<std::sync::atomic::AtomicU32>,
) {
    use crate::check::CheckOptions;
    use crate::paths::AgentPaths;
    use crate::registry::RegistryConfig;
    use std::net::{Ipv4Addr, SocketAddr};
    use ws_core::channel::{ChannelParams, ManualEnvironment};
    use ws_core::identity::Identity;
    use ws_proto::config::hosts::{
        EndpointConfig, HostClipboardConfig, HostConfig, HostsFile, LinkKind, Os, SpkiSha256,
    };

    let root = std::env::temp_dir().join(format!(
        "wsh-clip-file-{tag}-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let paths = AgentPaths::from_root(&root);
    paths.ensure_dirs().unwrap();
    let peer = HostId::from_bytes([1u8; 32]);
    let host = HostConfig {
        id: "mac".into(),
        label: "Mac".into(),
        os: Os::Macos,
        enabled: true,
        pinned_spki_sha256: SpkiSha256::from_bytes(*peer.as_bytes()),
        ssh_bootstrap_target: "mac".into(),
        endpoints: vec![EndpointConfig {
            id: "lan".into(),
            priority: 1,
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 19999)),
            kind_hint: LinkKind::Wired,
            via_host: None,
            bind_local_ip: None,
        }],
        clipboard: HostClipboardConfig {
            enabled: true,
            auto_fetch_files: false,
            auto_fetch_max_bytes: 8_388_608,
            ..Default::default()
        },
        stream: Default::default(),
    };
    std::fs::write(
        paths.hosts_toml(),
        HostsFile { hosts: vec![host] }.to_toml_string().unwrap(),
    )
    .unwrap();
    let reg = Arc::new(
        HostRegistry::load_and_start(RegistryConfig {
            paths,
            identity: Identity::generate().unwrap(),
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap(),
    );
    let seq = Arc::new(std::sync::atomic::AtomicU32::new(100));
    let port = crate::win32::clipboard::ClipboardPort::new_mock(seq.clone());
    let coord = ClipboardCoordinator::new(reg.clone(), Some(port));
    (
        root,
        reg,
        coord,
        peer,
        SessionId::from([2u8; 16]),
        InstanceId::from([3u8; 16]),
        seq,
    )
}

fn file_offer(id: u8, seq: u64, name: &str, size: u64) -> ClipOffer {
    ClipOffer {
        offer_id: ws_proto::wire::ids::OfferId::from([id; 16]),
        origin: ClipboardOrigin::Macos,
        seq,
        kind: ClipboardKind::File,
        mimes: vec![FILES_MIME.into()],
        total_bytes: size,
        entries: vec![ws_proto::wire::rpc::ClipEntry {
            name: name.into(),
            size,
            mtime: 0,
        }],
        image: None,
    }
}

#[tokio::test]
async fn file_pending_snapshot_and_session_lock_clear_cache() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-pending-lock").await;
    let offer = ClipOffer {
        offer_id: ws_proto::wire::ids::OfferId::from([9u8; 16]),
        origin: ClipboardOrigin::Macos,
        seq: 1,
        kind: ClipboardKind::File,
        mimes: vec![FILES_MIME.into()],
        total_bytes: 3,
        entries: vec![ws_proto::wire::rpc::ClipEntry {
            name: "safe.txt".into(),
            size: 3,
            mtime: 0,
        }],
        image: None,
    };
    coord.offer("mac".into(), peer, session, instance, offer);
    let (row, _) = coord.snapshot_row("mac").await;
    let pending = row.unwrap().pending_files.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].display_name, "safe.txt");
    assert!(
        !pending[0]
            .display_name
            .contains(root.to_string_lossy().as_ref())
    );

    let cache = reg.paths().clipboard_cache_dir();
    let dir =
        clipboard_cache::offer_dir(&cache, &peer, ws_proto::wire::ids::OfferId::from([9u8; 16]));
    std::fs::create_dir_all(clipboard_cache::files_dir(&dir)).unwrap();
    std::fs::write(
        clipboard_cache::files_dir(&dir).join("safe.txt.part"),
        b"abc",
    )
    .unwrap();
    coord.on_session_locked();
    assert!(std::fs::read_dir(&cache).unwrap().next().is_none());
    assert!(
        coord
            .snapshot_row("mac")
            .await
            .0
            .unwrap()
            .pending_files
            .unwrap()
            .is_empty()
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn lock_waits_for_cache_writer_and_rejects_new_offers_until_unlock() {
    let (root, reg, coord, peer, session, instance) = setup_file_test_coord("file-lock-gate").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let cache = reg.paths().clipboard_cache_dir();
    let dir =
        clipboard_cache::offer_dir(&cache, &peer, ws_proto::wire::ids::OfferId::from([1u8; 16]));
    std::fs::create_dir_all(clipboard_cache::files_dir(&dir)).unwrap();
    std::fs::write(clipboard_cache::files_dir(&dir).join("a.txt.part"), b"a").unwrap();

    let write_guard = coord.cache_lock.lock().await;
    coord.on_session_locked();
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(2, 2, "b.txt", 1),
    );
    assert!(dir.exists(), "clear must wait for the active cache writer");
    drop(write_guard);
    tokio::time::timeout(Duration::from_secs(2), async {
        while dir.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        coord
            .snapshot_row("mac")
            .await
            .0
            .unwrap()
            .pending_files
            .unwrap()
            .is_empty()
    );
    coord.on_session_unlocked();
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(3, 1, "c.txt", 1),
    );
    assert_eq!(
        coord
            .snapshot_row("mac")
            .await
            .0
            .unwrap()
            .pending_files
            .unwrap()
            .len(),
        1
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn offer_captures_os_sequence_before_waiting_for_inner() {
    let (root, reg, coord, peer, session, instance, seq) =
        setup_file_test_coord_with_seq("offer-entry-sequence").await;
    let (captured_tx, captured_rx) = std::sync::mpsc::channel();
    let (release_offer_tx, release_offer_rx) = std::sync::mpsc::channel();
    let release_offer_rx = StdMutex::new(release_offer_rx);
    *coord.offer_before_inner_hook.lock().unwrap() = Some(Arc::new(move || {
        captured_tx.send(()).unwrap();
        release_offer_rx.lock().unwrap().recv().unwrap();
    }));

    let (inner_held_tx, inner_held_rx) = std::sync::mpsc::channel();
    let (release_inner_tx, release_inner_rx) = std::sync::mpsc::channel();
    let release_inner_rx = StdMutex::new(release_inner_rx);
    let blocker_coord = coord.clone();
    let inner_blocker = tokio::task::spawn_blocking(move || {
        let _inner = blocker_coord.inner.lock().unwrap();
        inner_held_tx.send(()).unwrap();
        release_inner_rx.lock().unwrap().recv().unwrap();
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || inner_held_rx.recv()),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();

    let offer_coord = coord.clone();
    let offer_task = tokio::task::spawn_blocking(move || {
        offer_coord.offer(
            "mac".into(),
            peer,
            session,
            instance,
            file_offer(93, 1, "entry-sequence.txt", 1),
        );
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || captured_rx.recv()),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(
        matches!(
            coord.inner.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ),
        "Inner must remain occupied while offer waits to acquire it"
    );

    // offer 已在到达时刻采样 100；等待期间用户的新复制推进到 101。
    seq.store(101, std::sync::atomic::Ordering::Relaxed);
    release_offer_tx.send(()).unwrap();
    assert!(
        matches!(
            coord.inner.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ),
        "offer must still wait for the occupied Inner lock"
    );
    release_inner_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), offer_task)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), inner_blocker)
        .await
        .unwrap()
        .unwrap();
    *coord.offer_before_inner_hook.lock().unwrap() = None;

    let mut rx = coord.jobs_rx.lock().unwrap().take().unwrap();
    let Job::Inbound(queued) = rx.try_recv().expect("offer must be queued") else {
        panic!("expected inbound clipboard job");
    };
    assert_eq!(queued.expected_os_seq, 100);
    assert_eq!(coord.port.as_ref().unwrap().sequence(), 101);

    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn offer_rejects_lock_and_unlock_between_sequence_sample_and_inner() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("offer-cross-lock-epoch").await;
    let weak = Arc::downgrade(&coord);
    *coord.offer_before_inner_hook.lock().unwrap() = Some(Arc::new(move || {
        let coord = weak.upgrade().expect("coordinator");
        coord.on_session_locked();
        coord.on_session_unlocked();
    }));

    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(94, 1, "cross-lock-epoch.txt", 1),
    );
    *coord.offer_before_inner_hook.lock().unwrap() = None;

    {
        let inner = coord.inner.lock().unwrap();
        assert!(!inner.session_locked);
        assert_eq!(inner.lock_epoch, 1);
        assert!(!inner.high_water.contains_key("mac"));
        assert!(!inner.files.contains_key("mac"));
        assert_eq!(
            coord.lock_state.load(Ordering::Acquire) >> 1,
            inner.lock_epoch
        );
    }
    let mut rx = coord.jobs_rx.lock().unwrap().take().unwrap();
    assert!(
        rx.try_recv().is_err(),
        "an offer crossing a lock epoch must never enqueue"
    );

    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn offer_and_session_lock_are_strictly_ordered_and_locked_entry_is_rejected() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("offer-lock-ordering").await;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = StdMutex::new(release_rx);
    *coord.offer_after_inner_hook.lock().unwrap() = Some(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx.lock().unwrap().recv().unwrap();
    }));

    let offer_coord = coord.clone();
    let offer_task = tokio::task::spawn_blocking(move || {
        offer_coord.offer(
            "mac".into(),
            peer,
            session,
            instance,
            file_offer(91, 1, "ordered-offer.txt", 1),
        );
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || entered_rx.recv()),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(
        matches!(
            coord.inner.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ),
        "offer must hold Inner while paused inside its critical section"
    );

    let lock_coord = coord.clone();
    let lock_task = tokio::task::spawn_blocking(move || lock_coord.on_session_locked());
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), offer_task)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), lock_task)
        .await
        .unwrap()
        .unwrap();
    *coord.offer_after_inner_hook.lock().unwrap() = None;

    {
        let inner = coord.inner.lock().unwrap();
        assert!(inner.session_locked);
        assert_eq!(inner.lock_epoch, 1);
        assert!(!inner.high_water.contains_key("mac"));
        assert!(!inner.files.contains_key("mac"));
    }
    let mut rx = coord.jobs_rx.lock().unwrap().take().unwrap();
    assert!(
        rx.try_recv().is_ok(),
        "the offer that acquired Inner first may enqueue before the lock clears it"
    );
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(92, 2, "locked-offer.txt", 1),
    );
    assert!(
        rx.try_recv().is_err(),
        "an offer entering while locked must be rejected at entry"
    );

    coord.on_session_unlocked();
    let snapshot = coord.snapshot(Some("mac")).await;
    assert!(snapshot.items[0].recent.is_empty());
    assert_eq!(snapshot.items[0].pending_files, Some(Vec::new()));
    {
        let inner = coord.inner.lock().unwrap();
        assert!(!inner.high_water.contains_key("mac"));
        assert!(!inner.files.contains_key("mac"));
    }

    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn locked_snapshot_is_empty_while_cache_cleanup_waits_for_maintenance() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("locked-snapshot-maintenance").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(71, 1, "a.txt", 1),
    );
    let lease = reg
        .clipboard_hosts()
        .await
        .into_iter()
        .find(|(host, _, _)| host.id == "mac")
        .unwrap()
        .2;
    coord.record_entry("mac", &peer, &lease, test_entry(1));
    assert_eq!(
        coord
            .inner
            .lock()
            .unwrap()
            .recent
            .get("mac")
            .unwrap()
            .1
            .len(),
        1
    );
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap().len(),
        1
    );

    let gate = Arc::new(CacheMaintenanceGate {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    *coord.cache_maintenance_gate.lock().unwrap() = Some(gate.clone());
    let maintenance_coord = coord.clone();
    let maintenance = tokio::spawn(async move {
        maintenance_coord.maintain_cache().await;
    });
    tokio::time::timeout(Duration::from_secs(2), gate.entered.notified())
        .await
        .expect("cache maintenance must enter while holding the cache lock");

    coord.on_session_locked();
    {
        let inner = coord.inner.lock().unwrap();
        assert!(inner.session_locked);
        assert!(inner.recent.is_empty());
        assert!(inner.files.is_empty());
        assert!(inner.high_water.is_empty());
        assert!(inner.outbound_files.is_empty());
    }
    let snapshot = tokio::time::timeout(Duration::from_secs(1), coord.snapshot(Some("mac")))
        .await
        .expect("locked snapshot must not wait for cache cleanup");
    assert!(snapshot.items[0].recent.is_empty());
    assert!(snapshot.items[0].pending_files.as_ref().unwrap().is_empty());
    let (row, _) = tokio::time::timeout(Duration::from_secs(1), coord.snapshot_row("mac"))
        .await
        .expect("locked row snapshot must not wait for cache cleanup");
    let row = row.unwrap();
    assert!(row.recent.is_empty());
    assert!(row.pending_files.as_ref().unwrap().is_empty());

    gate.release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), maintenance)
        .await
        .expect("cache maintenance must finish after release")
        .expect("cache maintenance join");
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn full_snapshot_clears_metadata_when_lock_and_unlock_cross_host_routes() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("snapshot-cross-host-lock").await;
    let mut host_b = reg.get_host_config("mac").await.unwrap();
    host_b.id = "mac-b".into();
    host_b.label = "Mac B".into();
    host_b.pinned_spki_sha256 = [2u8; 32].into();
    host_b.ssh_bootstrap_target = "mac-b".into();
    host_b.clipboard.text = false;
    host_b.clipboard.image = true;
    host_b.clipboard.auto_fetch_files = true;
    reg.upsert_trusted_host(host_b).await.unwrap();

    let lease_a = reg
        .clipboard_hosts()
        .await
        .into_iter()
        .find(|(host, _, _)| host.id == "mac")
        .unwrap()
        .2;
    coord.record_entry("mac", &peer, &lease_a, test_entry(1));
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(81, 1, "before-lock.txt", 1),
    );
    assert_eq!(
        coord
            .inner
            .lock()
            .unwrap()
            .recent
            .get("mac")
            .unwrap()
            .1
            .len(),
        1
    );
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap().len(),
        1
    );

    // 主机按配置顺序遍历；读完 A 的路由查询后、读取 B 前完成锁屏 + 解锁，
    // 最终快照仍必须全部来自锁屏后的空 Inner 状态。
    let weak = Arc::downgrade(&coord);
    *coord.snapshot_host_hook.lock().unwrap() = Some(Arc::new(move |hosts_read| {
        if hosts_read == 1 {
            let coord = weak.upgrade().expect("coordinator");
            coord.on_session_locked();
            coord.on_session_unlocked();
        }
    }));
    let snapshot = coord.snapshot(None).await;
    *coord.snapshot_host_hook.lock().unwrap() = None;

    assert_eq!(snapshot.items.len(), 2);
    let a = &snapshot.items[0];
    assert_eq!(a.host_id, "mac");
    assert!(a.enabled);
    assert!(a.text);
    assert!(a.image);
    assert!(!a.supported);
    assert_eq!(a.auto_fetch_files, Some(false));
    assert!(a.recent.is_empty());
    assert_eq!(a.pending_files, Some(Vec::new()));

    let b = &snapshot.items[1];
    assert_eq!(b.host_id, "mac-b");
    assert!(b.enabled);
    assert!(!b.text);
    assert!(b.image);
    assert!(!b.supported);
    assert_eq!(b.auto_fetch_files, Some(true));
    assert!(b.recent.is_empty());
    assert_eq!(b.pending_files, Some(Vec::new()));

    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn snapshot_clears_all_metadata_when_lock_crosses_post_sample_stages() {
    for stage in ["lease", "after-trim"] {
        for unlock in [false, true] {
            let tag = format!(
                "snapshot-{stage}-lock-{}",
                if unlock { "unlock" } else { "locked" }
            );
            let (root, reg, coord, peer, session, instance) = setup_file_test_coord(&tag).await;
            let peer_b = HostId::from_bytes([2u8; 32]);
            let mut host_b = reg.get_host_config("mac").await.unwrap();
            host_b.id = "mac-b".into();
            host_b.label = "Mac B".into();
            host_b.pinned_spki_sha256 = [2u8; 32].into();
            host_b.ssh_bootstrap_target = "mac-b".into();
            host_b.clipboard.text = false;
            host_b.clipboard.image = true;
            host_b.clipboard.auto_fetch_files = true;
            reg.upsert_trusted_host(host_b).await.unwrap();

            let hosts = reg.clipboard_hosts().await;
            let lease_a = hosts
                .iter()
                .find(|(host, _, _)| host.id == "mac")
                .unwrap()
                .2
                .clone();
            let lease_b = hosts
                .iter()
                .find(|(host, _, _)| host.id == "mac-b")
                .unwrap()
                .2
                .clone();
            coord.record_entry("mac", &peer, &lease_a, test_entry(1));
            coord.record_entry("mac-b", &peer_b, &lease_b, test_entry(2));
            coord.offer(
                "mac".into(),
                peer,
                session,
                instance,
                file_offer(83, 1, "lease-lock-a.txt", 1),
            );
            coord.offer(
                "mac-b".into(),
                peer_b,
                session,
                instance,
                file_offer(84, 1, "lease-lock-b.txt", 1),
            );
            assert_eq!(coord.inner.lock().unwrap().recent.len(), 2);
            assert_eq!(coord.inner.lock().unwrap().files.len(), 2);

            // 所有主机元数据已在 Inner 中统一采样；在租约核验或文件预算裁剪后锁屏，
            // 并可选立即解锁，最终复核必须作废整批已采样元数据。
            let weak = Arc::downgrade(&coord);
            let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let hook_fired = fired.clone();
            let hook = Arc::new(move || {
                if !hook_fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let coord = weak.upgrade().expect("coordinator");
                    coord.on_session_locked();
                    if unlock {
                        coord.on_session_unlocked();
                    }
                }
            });
            match stage {
                "lease" => *coord.snapshot_lease_hook.lock().unwrap() = Some(hook),
                "after-trim" => *coord.snapshot_after_trim_hook.lock().unwrap() = Some(hook),
                _ => unreachable!(),
            }
            let snapshot = coord.snapshot(None).await;
            *coord.snapshot_lease_hook.lock().unwrap() = None;
            *coord.snapshot_after_trim_hook.lock().unwrap() = None;

            assert_eq!(snapshot.items.len(), 2);
            let a = &snapshot.items[0];
            assert_eq!(a.host_id, "mac");
            assert!(a.enabled);
            assert!(a.text);
            assert!(a.image);
            assert!(!a.supported);
            assert_eq!(a.auto_fetch_files, Some(false));
            let b = &snapshot.items[1];
            assert_eq!(b.host_id, "mac-b");
            assert!(b.enabled);
            assert!(!b.text);
            assert!(b.image);
            assert!(!b.supported);
            assert_eq!(b.auto_fetch_files, Some(true));
            for item in &snapshot.items {
                assert!(item.recent.is_empty());
                assert_eq!(item.pending_files, Some(Vec::new()));
            }
            {
                let inner = coord.inner.lock().unwrap();
                assert_eq!(inner.lock_epoch, 1);
                assert_eq!(inner.session_locked, !unlock);
            }

            reg.shutdown().await;
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[tokio::test]
async fn pending_file_metadata_is_bounded_and_oversized_names_never_enqueue() {
    let (root, reg, coord, peer, session, instance) = setup_file_test_coord("file-meta-cap").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, &"x".repeat(256), 1),
    );
    assert!(!coord.inner.lock().unwrap().files.contains_key("mac"));
    let name = "n".repeat(240);
    for index in 0..8u8 {
        let entries = (0..64u8)
            .map(|entry_index| ws_proto::wire::rpc::ClipEntry {
                name: format!("{index}-{entry_index}-{name}"),
                size: 1,
                mtime: 0,
            })
            .collect::<Vec<_>>();
        coord.offer(
            "mac".into(),
            peer,
            session,
            instance,
            ClipOffer {
                offer_id: ws_proto::wire::ids::OfferId::from([index + 2; 16]),
                origin: ClipboardOrigin::Macos,
                seq: u64::from(index) + 1,
                kind: ClipboardKind::File,
                mimes: vec![FILES_MIME.into()],
                total_bytes: entries.len() as u64,
                entries,
                image: None,
            },
        );
    }
    {
        let inner = coord.inner.lock().unwrap();
        let records = inner.files.get("mac").unwrap();
        assert!(records.len() <= 64);
        assert!(
            records
                .iter()
                .map(|record| pending_file_metadata_bytes(&record.offer))
                .sum::<usize>()
                <= MAX_PENDING_FILE_METADATA_BYTES
        );
    }
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn duplicate_and_out_of_order_file_offers_never_enter_pending_or_pull() {
    let (root, reg, coord, peer, session, instance) = setup_file_test_coord("file-replay").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 2, "a.txt", 1),
    );
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(2, 2, "b.txt", 1),
    );
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(3, 1, "c.txt", 1),
    );
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap().len(),
        1
    );
    for id in [2u8, 3u8] {
        let error = coord
            .pull_file("mac", ws_proto::wire::ids::OfferId::from([id; 16]))
            .await
            .unwrap_err();
        assert_eq!(error.code, ws_proto::error_code::ErrorCode::TicketExpired);
    }
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn pull_with_stale_session_expires_offer_and_returns_ticket_expired() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-stale-session").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let error = coord
        .pull_file("mac", ws_proto::wire::ids::OfferId::from([1u8; 16]))
        .await
        .unwrap_err();
    assert_eq!(error.code, ws_proto::error_code::ErrorCode::TicketExpired);
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Expired
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn locally_expired_file_offer_returns_ticket_expired_on_every_pull() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-local-expiry").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    coord.inner.lock().unwrap().files.get_mut("mac").unwrap()[0].expires =
        Instant::now() - Duration::from_millis(1);
    for _ in 0..2 {
        let error = coord
            .pull_file("mac", ws_proto::wire::ids::OfferId::from([1u8; 16]))
            .await
            .unwrap_err();
        assert_eq!(error.code, ws_proto::error_code::ErrorCode::TicketExpired);
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Expired
        );
    }
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn early_failure_still_pushes_delta() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-terminal-failures").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let offer_id = ws_proto::wire::ids::OfferId::from([1u8; 16]);
    coord.set_file_state("mac", offer_id, LocalClipboardFileState::Pulling, 0);
    let (tx, mut rx) = mpsc::channel(4);
    coord.ensure_file_failure("mac", offer_id, &tx).await;
    assert_eq!(rx.recv().await.as_deref(), Some("mac"));
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Failed
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn queued_file_pull_cannot_revive_expired_or_terminal_offer() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-queued-expiry").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let offer_id = ws_proto::wire::ids::OfferId::from([1u8; 16]);
    coord.inner.lock().unwrap().files.get_mut("mac").unwrap()[0].expires =
        Instant::now() - Duration::from_millis(1);
    assert!(!coord.try_set_file_pull_state("mac", offer_id, FilePullMode::Manual, 0));
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Expired
    );
    assert!(!coord.try_set_file_pull_state("mac", offer_id, FilePullMode::Automatic, 0));
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Expired
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn manual_pull_retries_unexpired_failure_but_auto_does_not() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-manual-retry").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let offer_id = ws_proto::wire::ids::OfferId::from([1u8; 16]);
    coord.set_file_state("mac", offer_id, LocalClipboardFileState::Failed, 0);
    assert!(!coord.try_set_file_pull_state("mac", offer_id, FilePullMode::Automatic, 0));
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Failed
    );
    assert!(coord.try_set_file_pull_state("mac", offer_id, FilePullMode::Manual, 0));
    assert_eq!(
        coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
        LocalClipboardFileState::Pulling
    );
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn disconnect_notifies_only_when_file_state_changes() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-disconnect-notify").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let offer_id = ws_proto::wire::ids::OfferId::from([1u8; 16]);
    coord.set_file_state("mac", offer_id, LocalClipboardFileState::Completed, 1);
    assert!(!coord.on_control_disconnected("mac"));

    coord.set_file_state("mac", offer_id, LocalClipboardFileState::Pulling, 0);
    let (tx, mut rx) = mpsc::channel(1);
    *coord.state_notify.lock().unwrap() = Some(tx.clone());
    tx.try_send("occupied".into()).unwrap();
    let task_coord = coord.clone();
    let task = tokio::spawn(async move {
        if task_coord.on_control_disconnected("mac") {
            task_coord.notify_state_async("mac").await;
        }
    });
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    assert_eq!(rx.recv().await.as_deref(), Some("occupied"));
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rx.recv().await.as_deref(), Some("mac"));
    assert!(!coord.on_control_disconnected("mac"));
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn terminal_failure_notification_waits_for_channel_capacity() {
    let (root, reg, coord, peer, session, instance) =
        setup_file_test_coord("file-terminal-notify").await;
    coord.offer(
        "mac".into(),
        peer,
        session,
        instance,
        file_offer(1, 1, "a.txt", 1),
    );
    let offer_id = ws_proto::wire::ids::OfferId::from([1u8; 16]);
    coord.set_file_state("mac", offer_id, LocalClipboardFileState::Pulling, 0);
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send("occupied".into()).unwrap();
    let task_coord = coord.clone();
    let task_tx = tx.clone();
    let task = tokio::spawn(async move {
        task_coord
            .ensure_file_failure("mac", offer_id, &task_tx)
            .await;
    });
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    assert_eq!(rx.recv().await.as_deref(), Some("occupied"));
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rx.recv().await.as_deref(), Some("mac"));
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn clipboard_pull_rejects_linux_hosts_as_not_supported() {
    let (root, reg, coord, _peer, _session, _instance) = setup_file_test_coord("linux-pull").await;
    let mut host = reg.get_host_config("mac").await.unwrap();
    host.os = ws_proto::config::hosts::Os::Linux;
    host.clipboard = Default::default();
    reg.upsert_trusted_host(host).await.unwrap();
    let error = coord
        .pull_file("mac", ws_proto::wire::ids::OfferId::from([1u8; 16]))
        .await
        .unwrap_err();
    assert_eq!(error.code, ws_proto::error_code::ErrorCode::NotSupported);
    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn clipboard_peer_tagged_recent_hidden_on_spki_change() {
    use crate::check::CheckOptions;
    use crate::paths::AgentPaths;
    use crate::registry::RegistryConfig;
    use std::net::{Ipv4Addr, SocketAddr};
    use tokio::sync::watch;
    use ws_core::channel::{ChannelParams, ManualEnvironment};
    use ws_core::identity::Identity;
    use ws_proto::config::hosts::{
        EndpointConfig, HostClipboardConfig, HostConfig, HostsFile, LinkKind, Os, SpkiSha256,
    };

    let root = std::env::temp_dir().join(format!(
        "wsh-clip-spki-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let paths = AgentPaths::from_root(&root);
    paths.ensure_dirs().unwrap();
    let peer_a = HostId::from_bytes([1u8; 32]);
    let peer_b = HostId::from_bytes([2u8; 32]);
    let make_host = |spki: HostId| HostConfig {
        id: "mac".into(),
        label: "Mac".into(),
        os: Os::Macos,
        enabled: true,
        pinned_spki_sha256: SpkiSha256::from_bytes(*spki.as_bytes()),
        ssh_bootstrap_target: "mac".into(),
        endpoints: vec![EndpointConfig {
            id: "lan".into(),
            priority: 1,
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 19999)),
            kind_hint: LinkKind::Wired,
            via_host: None,
            bind_local_ip: None,
        }],
        clipboard: HostClipboardConfig {
            enabled: true,
            text: true,
            image: true,
            auto_fetch_files: false,
            auto_fetch_max_bytes: 8_388_608,
        },
        stream: Default::default(),
    };
    std::fs::write(
        paths.hosts_toml(),
        HostsFile {
            hosts: vec![make_host(peer_a)],
        }
        .to_toml_string()
        .unwrap(),
    )
    .unwrap();
    let reg = Arc::new(
        HostRegistry::load_and_start(RegistryConfig {
            paths,
            identity: Identity::generate().unwrap(),
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap(),
    );
    let (_tx, rx) = watch::channel(1u32);
    let port = ClipboardPort::new(0, rx, Default::default());
    let coord = ClipboardCoordinator::new(reg.clone(), Some(port));
    let lease_a = reg
        .clipboard_hosts()
        .await
        .into_iter()
        .find(|(h, _, _)| h.id == "mac")
        .unwrap()
        .2;

    coord.record_entry("mac", &peer_a, &lease_a, test_entry(1));
    let snap_a = coord.snapshot(Some("mac")).await;
    assert_eq!(snap_a.items.len(), 1);
    assert_eq!(snap_a.items[0].recent.len(), 1);

    // 更换 pinned SPKI 为 peer_b：旧租约失效，且 snapshot / snapshot_row 均隐藏旧 peer 记录。
    reg.upsert_trusted_host(make_host(peer_b)).await.unwrap();
    assert!(!lease_a.live());
    let snap_b = coord.snapshot(Some("mac")).await;
    assert_eq!(snap_b.items.len(), 1);
    assert!(snap_b.items[0].recent.is_empty());
    let (row_b, _) = coord.snapshot_row("mac").await;
    assert!(row_b.expect("row").recent.is_empty());
    // 用当前 pinned 身份（peer_b）配已失效租约（lease_a）再写，仍被 lease.lock_live() 拦截。
    coord.record_entry("mac", &peer_b, &lease_a, test_entry(2));
    assert!(coord.snapshot(Some("mac")).await.items[0].recent.is_empty());

    reg.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(test)]
mod coord_dispatch_tests {
    use super::*;
    use crate::check::CheckOptions;
    use crate::paths::AgentPaths;
    use crate::registry::RegistryConfig;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use ws_core::channel::{ChannelParams, ManualEnvironment};
    use ws_core::identity::Identity;
    use ws_core::server::{PeerInfo, ServerConfig, ServiceHandler, serve};
    use ws_core::tls::TrustStore;
    use ws_proto::RawCbor;
    use ws_proto::clipboard::TEXT_MIME;
    use ws_proto::config::hosts::{
        EndpointConfig, HostClipboardConfig, HostConfig, HostsFile, LinkKind, Os, SpkiSha256,
    };
    use ws_proto::error_code::ErrorCode;
    use ws_proto::wire::hello::Capability;
    use ws_proto::wire::ids::OfferId;
    use ws_proto::wire::rpc::{ClipImageInfo, RpcCall, RpcResult, WireError};

    struct PullGate {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    struct PullCounterHandler {
        pulls: AtomicUsize,
        offers: AtomicUsize,
        offer_ids: StdMutex<Vec<OfferId>>,
        expire_pulls: AtomicBool,
        pull_gate: StdMutex<Option<Arc<PullGate>>>,
        file_data: StdMutex<Option<Vec<u8>>>,
        data_connections: AtomicUsize,
        read_applied: AtomicBool,
        applied_gate: StdMutex<Option<Arc<PullGate>>>,
    }

    impl ServiceHandler for PullCounterHandler {
        async fn handle(&self, _peer: &PeerInfo, call: RpcCall) -> Result<RpcResult, WireError> {
            if matches!(call, RpcCall::ClipboardPull(_)) {
                self.pulls.fetch_add(1, Ordering::SeqCst);
                let gate = self.pull_gate.lock().unwrap().clone();
                if let Some(gate) = gate {
                    gate.entered.notify_one();
                    gate.release.notified().await;
                }
                if self.expire_pulls.load(Ordering::Acquire) {
                    return Err(WireError {
                        code: ErrorCode::TicketExpired,
                        message: "expired".into(),
                    });
                }
                if self.file_data.lock().unwrap().is_some() {
                    return Ok(RpcResult::ClipboardPull(
                        ws_proto::wire::rpc::ClipboardPullResult {
                            ticket: ws_proto::clipboard::ClipboardTicket::from_bytes([0x5a; 32]),
                            expires_in_s: ws_proto::clipboard::TICKET_TTL_S,
                        },
                    ));
                }
            }
            if let RpcCall::ClipboardOffer(offer) = &call {
                self.offers.fetch_add(1, Ordering::SeqCst);
                self.offer_ids.lock().unwrap().push(offer.offer_id);
            }
            Err(WireError {
                code: ErrorCode::NotSupported,
                message: "unused".into(),
            })
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).unwrap()
        }

        async fn on_data_connection(
            &self,
            _host_id: HostId,
            _remote_addr: SocketAddr,
            conn: ws_core::clipboard::DataConnection,
        ) {
            self.data_connections.fetch_add(1, Ordering::SeqCst);
            let Some(data) = self.file_data.lock().unwrap().clone() else {
                conn.close(0u32.into(), b"unsupported");
                return;
            };
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                return;
            };
            if ws_core::clipboard::read_header(&mut recv).await.is_err() {
                return;
            }
            let source: Arc<dyn ws_core::clipboard_files::FileByteSource> =
                Arc::new(ws_core::clipboard_files::MemoryFile::new(data));
            let sources = vec![source];
            let _ = ws_core::clipboard_files::send_file_stream(&mut send, &sources, 0).await;
            if self.read_applied.load(Ordering::Acquire) {
                let _ = ws_core::clipboard::wait_applied(&mut recv).await;
            } else {
                let gate = self.applied_gate.lock().unwrap().clone();
                if let Some(gate) = gate {
                    gate.entered.notify_one();
                    gate.release.notified().await;
                }
                conn.close(0u32.into(), b"test skip applied ack");
            }
        }
    }

    async fn setup_live_clipboard_coord(
        tag: &str,
    ) -> (
        std::path::PathBuf,
        Arc<HostRegistry>,
        Arc<ClipboardCoordinator>,
        ClipboardPort,
        Arc<AtomicU32>,
        HostId,
        ClipboardRoute,
        Arc<PullCounterHandler>,
        ws_core::server::ServerHandle,
    ) {
        let root = std::env::temp_dir().join(format!(
            "wsh-clip-{tag}-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let client_id = Identity::generate().unwrap();
        let srv_id = Identity::generate().unwrap();
        let handler = Arc::new(PullCounterHandler {
            pulls: AtomicUsize::new(0),
            offers: AtomicUsize::new(0),
            offer_ids: StdMutex::new(Vec::new()),
            expire_pulls: AtomicBool::new(false),
            pull_gate: StdMutex::new(None),
            file_data: StdMutex::new(None),
            data_connections: AtomicUsize::new(0),
            read_applied: AtomicBool::new(true),
            applied_gate: StdMutex::new(None),
        });
        let srv = serve(
            ServerConfig {
                listen: vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
                identity: srv_id.clone(),
                trust: TrustStore::new([client_id.host_id()]),
                capabilities: vec![Capability::Clipboard],
                session: Default::default(),
                limits: Default::default(),
            },
            handler.clone(),
        )
        .await
        .unwrap();
        let peer_id = srv_id.host_id();
        std::fs::write(
            paths.hosts_toml(),
            HostsFile {
                hosts: vec![HostConfig {
                    id: "mac".into(),
                    label: "Mac".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: SpkiSha256::from_bytes(*peer_id.as_bytes()),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 1,
                        addr: srv.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: HostClipboardConfig {
                        enabled: true,
                        text: true,
                        image: true,
                        auto_fetch_files: false,
                        auto_fetch_max_bytes: 8_388_608,
                    },
                    stream: Default::default(),
                }],
            }
            .to_toml_string()
            .unwrap(),
        )
        .unwrap();
        let reg = Arc::new(
            HostRegistry::load_and_start(RegistryConfig {
                paths,
                identity: client_id,
                env: Arc::new(ManualEnvironment::new()),
                channel_params: ChannelParams::default(),
                capabilities: vec![Capability::Clipboard],
                check_options: CheckOptions::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let route = loop {
            if let Some(handle) = reg.active_channel_handle("mac").await
                && let Some(route) = handle.clipboard_route().await
            {
                break route;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for active clipboard route"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let seq = Arc::new(AtomicU32::new(100));
        let port = ClipboardPort::new_mock(seq.clone());
        let coord = ClipboardCoordinator::new(reg.clone(), Some(port.clone()));
        (root, reg, coord, port, seq, peer_id, route, handler, srv)
    }

    fn text_offer(seq: u64) -> ClipOffer {
        ClipOffer {
            offer_id: OfferId::from([seq as u8; 16]),
            origin: ClipboardOrigin::Macos,
            seq,
            kind: ClipboardKind::Text,
            mimes: vec![TEXT_MIME.into()],
            total_bytes: 5,
            entries: vec![],
            image: None,
        }
    }

    #[tokio::test]
    async fn registry_notification_and_duplicate_pull_do_not_wait_for_cache_lock() {
        let (root, reg, coord, _port, _seq, peer_id, route, _handler, srv) =
            setup_live_clipboard_coord("cache-lock-notifications").await;
        let file = file_offer(61, 1, "a.txt", 1);
        let offer_id = file.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            file,
        );
        coord.set_file_state("mac", offer_id, LocalClipboardFileState::Pulling, 0);

        // 在途传输持有缓存门禁时，registry 通知桥与同连接重复拉取都必须立即返回。
        let cache_guard = coord.cache_lock.clone().lock_owned().await;
        let offer_coord = coord.clone();
        let accepted = tokio::time::timeout(
            Duration::from_secs(1),
            offer_coord.offer_authenticated(
                "mac".into(),
                peer_id,
                route.session_id,
                route.instance_id,
                text_offer(2),
            ),
        )
        .await
        .expect("offer notification must not wait for cache maintenance");
        assert!(accepted);
        let duplicate =
            tokio::time::timeout(Duration::from_secs(1), coord.pull_file("mac", offer_id))
                .await
                .expect("duplicate pull must not wait for cache maintenance")
                .unwrap();
        assert_eq!(duplicate.status, LocalClipboardPullStatus::Pulling);
        drop(cache_guard);

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn delayed_lock_cleanup_preserves_offer_received_after_unlock() {
        let (root, reg, coord, _port, _seq, peer_id, route, _handler, srv) =
            setup_live_clipboard_coord("lock-cleanup-post-unlock-offer").await;
        let old_offer = file_offer(72, 1, "old.txt", 1);
        let old_id = old_offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            old_offer,
        );
        let lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        coord.record_entry("mac", &peer_id, &lease, test_entry(1));
        let cache = reg.paths().clipboard_cache_dir();
        let old_dir = clipboard_cache::offer_dir(&cache, &peer_id, old_id);
        std::fs::create_dir_all(clipboard_cache::files_dir(&old_dir)).unwrap();
        std::fs::write(
            clipboard_cache::files_dir(&old_dir).join("old.txt.part"),
            b"x",
        )
        .unwrap();

        let gate = Arc::new(CacheMaintenanceGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        *coord.cache_maintenance_gate.lock().unwrap() = Some(gate.clone());
        let maintenance_coord = coord.clone();
        let maintenance = tokio::spawn(async move {
            maintenance_coord.maintain_cache().await;
        });
        tokio::time::timeout(Duration::from_secs(2), gate.entered.notified())
            .await
            .expect("cache maintenance must hold the cache lock");

        // 锁屏只清对外元数据；仍在提交的文件必须由 RAII guard 继续保护。
        let active_guard = ActiveFileGuard::new(&coord.inner, (peer_id, old_id));
        coord.on_session_locked();
        {
            let inner = coord.inner.lock().unwrap();
            assert!(inner.session_locked);
            assert!(inner.files.is_empty());
            assert!(inner.recent.is_empty());
            assert!(inner.high_water.is_empty());
            assert!(inner.outbound_files.is_empty());
            assert!(inner.active_file_commits.contains(&(peer_id, old_id)));
        }

        coord.on_session_unlocked();
        let new_offer = file_offer(73, 2, "new.txt", 1);
        let new_id = new_offer.offer_id;
        let accepted = tokio::time::timeout(
            Duration::from_secs(1),
            coord.offer_authenticated(
                "mac".into(),
                peer_id,
                route.session_id,
                route.instance_id,
                new_offer,
            ),
        )
        .await
        .expect("authenticated offer must not wait for cache maintenance");
        assert!(accepted);
        assert!(
            coord
                .inner
                .lock()
                .unwrap()
                .files
                .get("mac")
                .unwrap()
                .iter()
                .any(|record| record.offer.offer_id == new_id)
        );

        gate.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), maintenance)
            .await
            .expect("cache maintenance must finish after release")
            .expect("cache maintenance join");
        tokio::time::timeout(Duration::from_secs(2), async {
            while old_dir.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("deferred lock cleanup must clear the old disk cache");
        // 重新取得门禁证明延后的清理任务已完整退出，而不是仅在清盘后仍要继续改内存。
        let cleanup_barrier = tokio::time::timeout(
            Duration::from_secs(2),
            coord.cache_lock.clone().lock_owned(),
        )
        .await
        .expect("deferred lock cleanup must release the cache lock");
        drop(cleanup_barrier);

        let snapshot = coord.snapshot(Some("mac")).await;
        let pending = snapshot.items[0].pending_files.as_ref().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].offer_id, new_id);
        assert_eq!(pending[0].state, LocalClipboardFileState::Pending);
        assert!(snapshot.items[0].recent.is_empty());

        drop(active_guard);
        assert!(coord.inner.lock().unwrap().active_file_commits.is_empty());
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn clipboard_delayed_offer_baseline_not_resampled() {
        let (root, reg, coord, port, seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("baseline").await;
        assert_eq!(port.sequence(), 100);

        // 1. offer() 必须在入队瞬间捕获当前序号（100）写入 Job。
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            text_offer(1),
        );
        let mut rx = coord.jobs_rx.lock().expect("jobs rx").take().unwrap();
        let Job::Inbound(queued) = rx.try_recv().expect("offer must be queued") else {
            panic!("expected inbound clipboard job");
        };
        assert_eq!(queued.expected_os_seq, 100);

        // 2. 本机序号推进到 101 后把同一 queued Job 交给 process_inbound：
        //    绝不重新采样，必须在发 ClipboardPull 前退出。
        seq.store(101, Ordering::Relaxed);
        let (notify_tx, mut notify_rx) = mpsc::channel(4);
        coord.process_inbound(*queued, &notify_tx).await;
        assert_eq!(handler.pulls.load(Ordering::SeqCst), 0);
        assert!(notify_rx.try_recv().is_err());

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_offer_proof_exact_session_instance() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("proof").await;
        let current_seq = port.sequence();
        assert_eq!(current_seq, 100);
        let (notify_tx, mut notify_rx) = mpsc::channel(4);

        let wrong_session = SessionId::from({
            let mut b = *route.session_id.as_bytes();
            b[0] ^= 0xff;
            b
        });
        coord
            .process_inbound(
                OfferJob {
                    host_id: "mac".into(),
                    peer: peer_id,
                    session: wrong_session,
                    instance: route.instance_id,
                    offer: text_offer(10),
                    expected_os_seq: current_seq,
                },
                &notify_tx,
            )
            .await;

        let wrong_instance = InstanceId::from({
            let mut b = *route.instance_id.as_bytes();
            b[0] ^= 0xff;
            b
        });
        coord
            .process_inbound(
                OfferJob {
                    host_id: "mac".into(),
                    peer: peer_id,
                    session: route.session_id,
                    instance: wrong_instance,
                    offer: text_offer(11),
                    expected_os_seq: current_seq,
                },
                &notify_tx,
            )
            .await;

        assert_eq!(handler.pulls.load(Ordering::SeqCst), 0);
        assert!(notify_rx.try_recv().is_err());

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_oversized_dib_offer_rejected_before_pull() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("dibcap").await;
        let big_image = ClipOffer {
            offer_id: OfferId::from([0x55; 16]),
            origin: ClipboardOrigin::Macos,
            seq: 20,
            kind: ClipboardKind::Image,
            mimes: vec![ws_proto::clipboard::PNG_MIME.into()],
            total_bytes: 1_000_000,
            entries: vec![],
            image: Some(ClipImageInfo { w: 5120, h: 2880 }),
        };
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            big_image.clone(),
        );
        let mut rx = coord.jobs_rx.lock().expect("jobs rx").take().unwrap();
        assert!(
            rx.try_recv().is_err(),
            "oversized DIB offer must be dropped before enqueue"
        );

        let (notify_tx, mut notify_rx) = mpsc::channel(4);
        coord
            .process_inbound(
                OfferJob {
                    host_id: "mac".into(),
                    peer: peer_id,
                    session: route.session_id,
                    instance: route.instance_id,
                    offer: big_image,
                    expected_os_seq: port.sequence(),
                },
                &notify_tx,
            )
            .await;
        assert_eq!(handler.pulls.load(Ordering::SeqCst), 0);
        assert!(notify_rx.try_recv().is_err());

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn outbound_file_retry_reuses_offer_id_until_source_sequence_changes() {
        let (root, reg, coord, port, seq, _peer_id, route, handler, srv) =
            setup_live_clipboard_coord("out-file-retry").await;
        let source = root.join("source.bin");
        std::fs::write(&source, b"abcdef").unwrap();
        let (identity, size, modified) = clipboard_files::regular_file_identity(&source).unwrap();
        let mtime = modified.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        let captured = CapturedFiles {
            paths: vec![source],
            entries: vec![ws_proto::wire::rpc::ClipEntry {
                name: "source.bin".into(),
                size,
                mtime,
            }],
            total_bytes: size,
            identities: vec![identity],
            sequence: 100,
        };
        let handle = reg.active_channel_handle("mac").await.unwrap();
        let registry_lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        let (notify_tx, _notify_rx) = mpsc::channel(4);
        for _ in 0..2 {
            let job_lease = ClipboardLease::new();
            assert!(
                !coord
                    .transfer_outbound_files(
                        "mac",
                        &handle,
                        &route,
                        &captured,
                        1,
                        &registry_lease,
                        &job_lease,
                        &notify_tx,
                    )
                    .await
            );
        }
        let ids = handler.offer_ids.lock().unwrap().clone();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1], "unchanged source must reuse offer_id");

        seq.store(101, Ordering::Relaxed);
        let mut changed = captured.clone();
        changed.sequence = 101;
        let job_lease = ClipboardLease::new();
        let _ = coord
            .transfer_outbound_files(
                "mac",
                &handle,
                &route,
                &changed,
                2,
                &registry_lease,
                &job_lease,
                &notify_tx,
            )
            .await;
        let ids = handler.offer_ids.lock().unwrap().clone();
        assert_eq!(ids.len(), 3);
        assert_ne!(ids[2], ids[1], "changed source must use a fresh offer_id");
        assert_eq!(port.sequence(), 101);

        std::fs::write(root.join("source.bin"), b"abcdefgh").unwrap();
        let (new_identity, new_size, new_modified) =
            clipboard_files::regular_file_identity(&root.join("source.bin")).unwrap();
        let mut metadata_changed = changed.clone();
        metadata_changed.total_bytes = new_size;
        metadata_changed.identities = vec![new_identity];
        metadata_changed.entries[0].size = new_size;
        metadata_changed.entries[0].mtime =
            new_modified.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        let job_lease = ClipboardLease::new();
        let _ = coord
            .transfer_outbound_files(
                "mac",
                &handle,
                &route,
                &metadata_changed,
                3,
                &registry_lease,
                &job_lease,
                &notify_tx,
            )
            .await;
        let ids = handler.offer_ids.lock().unwrap().clone();
        assert_eq!(ids.len(), 4);
        assert_ne!(
            ids[3], ids[2],
            "changed file metadata must use a fresh offer_id"
        );
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn clipboard_outbound_refuses_sequence_advanced_before_offer() {
        let (root, reg, coord, port, seq, _peer_id, route, handler, srv) =
            setup_live_clipboard_coord("outseq").await;
        let payload = ClipPayload::new(ClipboardKind::Text, b"hello".to_vec(), MAX_IMAGE_PIXELS)
            .expect("payload");
        let handle = reg
            .active_channel_handle("mac")
            .await
            .expect("active channel");
        let registry_lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(h, _, _)| h.id == "mac")
            .expect("host")
            .2;
        let job_lease = ClipboardLease::new();
        // 正对照：相同参数、当前序号仍为 100 时必须到达 ClipboardOffer
        //（测试 stub 随后拒绝，因此不会继续正文传输）。
        assert!(
            !coord
                .transfer_outbound(
                    "mac",
                    &handle,
                    &route,
                    &port,
                    100,
                    &payload,
                    1,
                    &registry_lease,
                    &job_lease,
                )
                .await
        );
        assert_eq!(handler.offers.load(Ordering::SeqCst), 1);
        // 捕获完成后的有效序号是 100；发送前系统序号已推进到 101，
        // 必须在首个 ClipboardOffer RPC 之前拒绝。
        seq.store(101, Ordering::Relaxed);
        assert!(
            !coord
                .transfer_outbound(
                    "mac",
                    &handle,
                    &route,
                    &port,
                    100,
                    &payload,
                    1,
                    &registry_lease,
                    &job_lease,
                )
                .await
        );
        assert_eq!(handler.offers.load(Ordering::SeqCst), 1);

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_valid_offer_reaches_server_pull_once() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("pullok").await;
        let (notify_tx, _notify_rx) = mpsc::channel(4);
        coord
            .process_inbound(
                OfferJob {
                    host_id: "mac".into(),
                    peer: peer_id,
                    session: route.session_id,
                    instance: route.instance_id,
                    offer: text_offer(1),
                    expected_os_seq: port.sequence(),
                },
                &notify_tx,
            )
            .await;
        assert_eq!(
            handler.pulls.load(Ordering::SeqCst),
            1,
            "valid offer with matching baseline & proof must dispatch ClipboardPull once"
        );

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn manual_retry_of_failed_file_offer_completes() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("manual-file-retry").await;
        *handler.file_data.lock().unwrap() = Some(b"abc".to_vec());
        let offer = file_offer(1, 1, "a.txt", 3);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        coord.set_file_state("mac", offer_id, LocalClipboardFileState::Failed, 0);
        let (notify_tx, mut notify_rx) = mpsc::channel(8);
        tokio::time::timeout(
            Duration::from_secs(5),
            coord.process_file_pull("mac", offer_id, port.sequence(), &notify_tx),
        )
        .await
        .unwrap();
        let record = coord.inner.lock().unwrap().files.get("mac").unwrap()[0].clone();
        assert_eq!(record.state, LocalClipboardFileState::Completed);
        assert_eq!(record.bytes_done, 3);
        assert_eq!(handler.pulls.load(Ordering::SeqCst), 1);
        assert_eq!(handler.data_connections.load(Ordering::SeqCst), 1);
        assert!(notify_rx.try_recv().is_ok());
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn queued_manual_file_offer_expires_before_notification() {
        let (root, reg, coord, _port, _seq, peer_id, route, _handler, srv) =
            setup_live_clipboard_coord("queued-manual-expiry").await;
        let offer = file_offer(31, 1, "a.txt", 1);
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer.clone(),
        );
        {
            let mut inner = coord.inner.lock().unwrap();
            let record = &mut inner.files.get_mut("mac").unwrap()[0];
            record.state = LocalClipboardFileState::Failed;
            record.expires = Instant::now() - Duration::from_millis(1);
        }
        let host = reg.get_host_config("mac").await.unwrap();
        let handle = reg.active_channel_handle("mac").await.unwrap();
        let registry_lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        let (notify_tx, mut notify_rx) = mpsc::channel(4);
        coord
            .process_file_offer(
                OfferJob {
                    host_id: "mac".into(),
                    peer: peer_id,
                    session: route.session_id,
                    instance: route.instance_id,
                    offer,
                    expected_os_seq: 100,
                },
                &host,
                &handle,
                &route,
                &registry_lease,
                &notify_tx,
            )
            .await;
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Expired
        );
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn file_pull_refresh_expiry_is_terminal_expired_not_failure() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("refresh-expiry").await;
        let offer = file_offer(32, 1, "a.txt", 1);
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        let record = {
            let mut inner = coord.inner.lock().unwrap();
            let record = &mut inner.files.get_mut("mac").unwrap()[0];
            record.state = LocalClipboardFileState::Pulling;
            record.expires = Instant::now() - Duration::from_millis(1);
            record.clone()
        };
        let handle = reg.active_channel_handle("mac").await.unwrap();
        let registry_lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        let job_lease = ClipboardLease::new();
        let (notify_tx, mut notify_rx) = mpsc::channel(4);
        let completed = coord
            .transfer_file_inner(
                "mac",
                &peer_id,
                record,
                &handle,
                &route,
                &registry_lease,
                &job_lease,
                port.sequence(),
                &notify_tx,
            )
            .await;
        assert!(!completed);
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Expired
        );
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        assert_eq!(handler.pulls.load(Ordering::SeqCst), 0);
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn file_apply_commit_survives_timeout_during_slow_finish() {
        let (root, reg, _coord, _port, seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("apply-timeout").await;
        *handler.file_data.lock().unwrap() = Some(b"abcd".to_vec());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gate = Arc::new(crate::win32::clipboard::TestApplyGate {
            started: StdMutex::new(Some(started_tx)),
            release: StdMutex::new(Some(release_rx)),
        });
        let port = ClipboardPort::new_mock_with_apply_gate(seq, gate);
        let mut coord = ClipboardCoordinator::new(reg.clone(), Some(port));
        Arc::get_mut(&mut coord).unwrap().file_transfer_timeout = Duration::from_secs(1);
        let registry_lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        let offer = file_offer(33, 1, "a.bin", 4);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        let (notify_tx, mut notify_rx) = mpsc::channel(8);
        let task_coord = coord.clone();
        let task = tokio::spawn(async move {
            task_coord
                .process_file_pull("mac", offer_id, 100, &notify_tx)
                .await;
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(move || started_rx.recv()),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        // 提交事实已置位，但平台收尾仍被阻塞；让原传输截止时间明确过去。
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(!task.is_finished());
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Completed
        );
        // on_applied 已返回但平台收尾仍阻塞：先证明慢收尾没有继续持有 registry 租约锁。
        let lease_probe = registry_lease.clone();
        let lease_available = match tokio::time::timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || lease_probe.live()),
        )
        .await
        {
            Ok(Ok(available)) => available,
            outcome => {
                release_tx.send(()).unwrap();
                panic!("lease probe failed: {outcome:?}");
            }
        };
        if !lease_available {
            release_tx.send(()).unwrap();
            panic!("lease guards must be dropped before slow platform finish");
        }
        // 租约已释放且平台慢收尾仍被阻塞：快照必须原子同时包含 Completed 与 recent。
        let snapshot = coord.snapshot(Some("mac")).await;
        release_tx.send(()).unwrap();
        let item = &snapshot.items[0];
        assert_eq!(item.recent.len(), 1);
        assert_eq!(
            item.recent[0].kind,
            ws_proto::local::LocalClipboardEntryKind::File
        );
        assert_eq!(
            item.pending_files.as_ref().unwrap()[0].state,
            LocalClipboardFileState::Completed
        );
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        let record = coord.inner.lock().unwrap().files.get("mac").unwrap()[0].clone();
        assert_eq!(record.state, LocalClipboardFileState::Completed);
        assert_eq!(record.bytes_done, 4);
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn file_prepare_timeout_returns_failed_without_waiting_or_committing() {
        let (root, reg, _coord, _port, seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("prepare-timeout").await;
        *handler.file_data.lock().unwrap() = Some(b"abcd".to_vec());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gate = Arc::new(crate::win32::clipboard::TestPrepareGate {
            started: StdMutex::new(Some(started_tx)),
            release: StdMutex::new(Some(release_rx)),
        });
        let port = ClipboardPort::new_mock_with_prepare_gate(seq, gate);
        let mut coord = ClipboardCoordinator::new(reg.clone(), Some(port.clone()));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        *coord.platform_task_done_hook.lock().unwrap() = Some(Arc::new(move |_| {
            let _ = done_tx.send(());
        }));
        Arc::get_mut(&mut coord).unwrap().file_transfer_timeout = Duration::from_millis(500);
        let offer = file_offer(35, 1, "a.bin", 4);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        let (notify_tx, _notify_rx) = mpsc::channel(8);
        let task_coord = coord.clone();
        let task = tokio::spawn(async move {
            task_coord
                .process_file_pull("mac", offer_id, 100, &notify_tx)
                .await;
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(move || started_rx.recv()),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();

        // 准备阶段仍被阻塞：外层必须在截止时立即落 Failed，而不能等待阻塞任务。
        let finished = tokio::time::timeout(Duration::from_secs(2), task).await;
        finished
            .expect("preparing apply must not pin the clipboard worker past deadline")
            .unwrap();
        assert_eq!(port.test_apply_count.load(Ordering::SeqCst), 0);
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Failed
        );

        // 旧准备任务仍被 gate 阻塞：此时缓存门禁必须已经可用，锁屏清理才能立即完成。
        let cache_guard = tokio::time::timeout(
            Duration::from_secs(2),
            coord.cache_lock.clone().lock_owned(),
        )
        .await
        .expect("cancelled prepare task must release its cache guard");
        drop(cache_guard);
        let cache = reg.paths().clipboard_cache_dir();
        coord.on_session_locked();
        assert!(
            std::fs::read_dir(&cache).unwrap().next().is_none(),
            "lock screen must clear cache while the detached prepare task is still blocked"
        );

        // 只有清理成功后才放行旧任务；原子相位已 Aborted，绝不会补做 OS 提交。
        release_tx.send(()).unwrap();
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(move || done_rx.recv()),
        )
        .await
        .expect("detached prepare task must observe release")
        .expect("detached prepare task join")
        .expect("detached prepare task must exit");
        assert_eq!(port.test_apply_count.load(Ordering::SeqCst), 0);
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn completed_commit_guard_protects_offer_from_lru_until_finish() {
        use std::future::Future;
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        let (root, reg, coord, peer, session, instance) =
            setup_file_test_coord("completed-commit-guard").await;
        let mut coord = coord;
        let active_offer = file_offer(41, 1, "active.txt", 1);
        let idle_offer = file_offer(42, 2, "idle.txt", 1);
        let active_id = active_offer.offer_id;
        let idle_id = idle_offer.offer_id;
        coord.offer("mac".into(), peer, session, instance, active_offer);
        coord.offer("mac".into(), peer, session, instance, idle_offer);
        {
            let mut inner = coord.inner.lock().unwrap();
            let record = inner
                .files
                .get_mut("mac")
                .unwrap()
                .iter_mut()
                .find(|record| record.offer.offer_id == active_id)
                .unwrap();
            record.state = LocalClipboardFileState::Completed;
        }
        let cache = reg.paths().clipboard_cache_dir();
        let active_dir = clipboard_cache::offer_dir(&cache, &peer, active_id);
        let idle_dir = clipboard_cache::offer_dir(&cache, &peer, idle_id);
        for dir in [&active_dir, &idle_dir] {
            std::fs::create_dir_all(clipboard_cache::files_dir(dir)).unwrap();
            std::fs::write(clipboard_cache::files_dir(dir).join("file.txt"), b"x").unwrap();
        }
        Arc::get_mut(&mut coord).unwrap().cache_max_bytes = 0;
        // 清理 future 先在门禁外发起；随后 offer 才进入 ActiveFileGuard。maintain_cache
        // 必须等待门禁后在门禁内重新采样活跃集合，不能使用发起时的旧快照。
        let cache_guard = coord.cache_lock.clone().lock_owned().await;
        let mut cleanup = pin!(coord.maintain_cache());
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        assert!(
            matches!(cleanup.as_mut().poll(&mut context), Poll::Pending),
            "cleanup future must be polled into the cache-lock wait before the active guard exists"
        );
        let guard = ActiveFileGuard::new(&coord.inner, (peer, active_id));
        assert!(coord.active_file_ids().contains(&(peer, active_id)));
        drop(cache_guard);
        tokio::time::timeout(Duration::from_secs(2), cleanup)
            .await
            .expect("cache cleanup must wait for the writer gate");
        assert!(
            active_dir.exists(),
            "completed offer remains protected during finish"
        );
        assert!(
            !idle_dir.exists(),
            "unprotected offer is evicted over budget"
        );

        drop(guard);
        coord.maintain_cache().await;
        assert!(
            !active_dir.exists(),
            "finished offer returns to normal LRU governance"
        );
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn session_lock_clears_cache_without_waiting_for_quic_confirmation() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("lock-confirm").await;
        *handler.file_data.lock().unwrap() = Some(b"abc".to_vec());
        let confirm_gate = Arc::new(FileConfirmGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            connection: StdMutex::new(None),
            applied_ok: StdMutex::new(None),
            confirm_ok: StdMutex::new(None),
        });
        *coord.file_confirm_gate.lock().unwrap() = Some(confirm_gate.clone());
        let offer = file_offer(43, 1, "a.txt", 3);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        let (notify_tx, mut notify_rx) = mpsc::channel(8);
        let task_coord = coord.clone();
        let task = tokio::spawn(async move {
            task_coord
                .process_file_pull("mac", offer_id, port.sequence(), &notify_tx)
                .await;
        });
        tokio::time::timeout(Duration::from_secs(5), confirm_gate.entered.notified())
            .await
            .unwrap();
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Completed
        );
        let cache = reg.paths().clipboard_cache_dir();
        let offer_dir = clipboard_cache::offer_dir(&cache, &peer_id, offer_id);
        assert!(offer_dir.exists());

        let locked_at = Instant::now();
        coord.on_session_locked();
        assert!(locked_at.elapsed() < Duration::from_secs(1));
        assert!(
            !offer_dir.exists(),
            "lock must clear cache before QUIC confirmation"
        );
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("lease invalidation must abort blocked confirmation")
            .unwrap();
        assert!(confirm_gate.applied_ok.lock().unwrap().is_none());
        assert!(confirm_gate.confirm_ok.lock().unwrap().is_none());
        while let Ok(message) = notify_rx.try_recv() {
            assert_eq!(message, "mac");
        }
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn file_local_completion_survives_quic_confirmation_failure() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("confirm-failure").await;
        *handler.file_data.lock().unwrap() = Some(b"abc".to_vec());
        handler.read_applied.store(false, Ordering::Release);
        let applied_gate = Arc::new(PullGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        *handler.applied_gate.lock().unwrap() = Some(applied_gate.clone());
        let confirm_gate = Arc::new(FileConfirmGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            connection: StdMutex::new(None),
            applied_ok: StdMutex::new(None),
            confirm_ok: StdMutex::new(None),
        });
        *coord.file_confirm_gate.lock().unwrap() = Some(confirm_gate.clone());
        let recent_at_notify = Arc::new(StdMutex::new(None));
        let hook_inner = coord.inner.clone();
        let hook_observed = recent_at_notify.clone();
        *coord.completion_notify_hook.lock().unwrap() = Some(Arc::new(move |_| {
            let inner = hook_inner.lock().unwrap();
            let recent_len = inner
                .recent
                .get("mac")
                .map_or(0, |(_, entries)| entries.len());
            *hook_observed.lock().unwrap() = Some(recent_len);
        }));
        let offer = file_offer(34, 1, "a.txt", 3);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        let (notify_tx, mut notify_rx) = mpsc::channel(8);
        let task_coord = coord.clone();
        let task = tokio::spawn(async move {
            task_coord
                .process_file_pull("mac", offer_id, port.sequence(), &notify_tx)
                .await;
        });
        tokio::time::timeout(Duration::from_secs(5), applied_gate.entered.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), confirm_gate.entered.notified())
            .await
            .unwrap();
        let record = coord.inner.lock().unwrap().files.get("mac").unwrap()[0].clone();
        assert_eq!(record.state, LocalClipboardFileState::Completed);
        assert_eq!(record.bytes_done, 3);
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        assert_eq!(notify_rx.try_recv().ok().as_deref(), Some("mac"));
        let snapshot = coord.snapshot(Some("mac")).await;
        assert_eq!(snapshot.items[0].recent.len(), 1);
        assert_eq!(
            *recent_at_notify.lock().unwrap(),
            Some(1),
            "completion notification must observe recent metadata already recorded"
        );
        assert_eq!(
            snapshot.items[0].recent[0].kind,
            ws_proto::local::LocalClipboardEntryKind::File
        );

        // 确认尚未完成时先断开数据连接，并等客户端实际观察关闭后再放行确认；
        // 两条确认写入都必须真实返回 Err，失败不得回写本地终态。
        let conn = confirm_gate
            .connection
            .lock()
            .unwrap()
            .clone()
            .expect("client data connection");
        applied_gate.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), conn.closed())
            .await
            .expect("client must observe the data connection close");
        confirm_gate.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Completed
        );
        assert_eq!(
            *confirm_gate.applied_ok.lock().unwrap(),
            Some(false),
            "send_applied must observe the closed connection"
        );
        assert_eq!(
            *confirm_gate.confirm_ok.lock().unwrap(),
            Some(false),
            "confirm_sent must observe the closed connection"
        );
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn ticket_expired_terminal_notification_survives_lease_cancel_and_full_channel() {
        let (root, reg, coord, port, _seq, peer_id, route, handler, srv) =
            setup_live_clipboard_coord("ticket-expired-notify").await;
        let offer = file_offer(1, 1, "a.txt", 1);
        let offer_id = offer.offer_id;
        coord.offer(
            "mac".into(),
            peer_id,
            route.session_id,
            route.instance_id,
            offer,
        );
        handler.expire_pulls.store(true, Ordering::Release);
        let gate = Arc::new(PullGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        *handler.pull_gate.lock().unwrap() = Some(gate.clone());
        let (tx, mut rx) = mpsc::channel(2);
        let task_coord = coord.clone();
        let task_tx = tx.clone();
        let task = tokio::spawn(async move {
            task_coord
                .process_file_pull("mac", offer_id, port.sequence(), &task_tx)
                .await;
        });
        tokio::time::timeout(Duration::from_secs(2), gate.entered.notified())
            .await
            .unwrap();
        assert_eq!(rx.recv().await.as_deref(), Some("mac"));
        assert_eq!(rx.recv().await.as_deref(), Some("mac"));
        tx.try_send("occupied-1".into()).unwrap();
        tx.try_send("occupied-2".into()).unwrap();
        gate.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let state = coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state;
                if matches!(
                    state,
                    LocalClipboardFileState::Expired | LocalClipboardFileState::Failed
                ) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Expired
        );

        let lease = reg
            .clipboard_hosts()
            .await
            .into_iter()
            .find(|(host, _, _)| host.id == "mac")
            .unwrap()
            .2;
        lease.invalidate();
        tokio::task::yield_now().await;
        assert!(
            !task.is_finished(),
            "terminal notification must not be cancelled"
        );
        assert_eq!(rx.recv().await.as_deref(), Some("occupied-1"));
        assert_eq!(rx.recv().await.as_deref(), Some("occupied-2"));
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rx.recv().await.as_deref(), Some("mac"));
        assert_eq!(
            coord.inner.lock().unwrap().files.get("mac").unwrap()[0].state,
            LocalClipboardFileState::Expired
        );
        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
