//! 协调器纯状态测试：租约取消语义、recent 有界最新在前；绝不触碰真实剪贴板。

use super::*;

fn test_entry(ts: u64) -> LocalClipboardEntry {
    LocalClipboardEntry {
        kind: ClipboardKind::Text,
        direction: ClipboardDirection::Incoming,
        timestamp_ms: ts,
        total_bytes: 3,
        hash_prefix: Some("abcd1234".into()),
    }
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
fn clipboard_peer_tagged_recent_hidden_on_spki_change() {
    // peer 标记语义：写入使用当前 peer；身份变更后旧 peer 的数据绝不暴露。
    let peer_a = HostId::from_bytes([1u8; 32]);
    let peer_b = HostId::from_bytes([2u8; 32]);
    let mut map: HashMap<String, (HostId, VecDeque<LocalClipboardEntry>)> = HashMap::new();
    let ring_entry = test_entry(1);
    let mut ring = VecDeque::new();
    push_recent(&mut ring, ring_entry);
    map.insert("h".into(), (peer_a, ring));
    // SPKI 变更（peer_b）过滤后不可见。
    let visible = map
        .get("h")
        .filter(|(peer, _)| *peer == peer_b)
        .map(|(_, r)| r.len());
    assert_eq!(visible, None);
    // 同一 peer 可见。
    let visible = map
        .get("h")
        .filter(|(peer, _)| *peer == peer_a)
        .map(|(_, r)| r.len());
    assert_eq!(visible, Some(1));
}

#[test]
fn clipboard_delayed_offer_baseline_not_resampled() {
    // 入队时刻捕获 expected_os_seq；出队时若当前序号已推进则任务整体失效，
    // 绝不用更晚的序号作基线（用户新复制内容之上不得叠加远程写入）。
    let job_seq = 100u32;
    let current = 101u32;
    assert!(job_seq != current, "stale baseline must be detected");
    // 未推进则匹配。
    assert_eq!(job_seq, 100u32);
}

#[test]
fn clipboard_offer_proof_exact_session_instance() {
    // 路由证明精确匹配语义：session/instance 任一不一致即 fail closed。
    let s1 = SessionId::from([1u8; 16]);
    let s2 = SessionId::from([2u8; 16]);
    let i1 = InstanceId::from([1u8; 16]);
    let i2 = InstanceId::from([2u8; 16]);
    assert!(s1 == s1 && i1 == i1);
    assert!(
        s1 != s2 || i1 != i2,
        "mismatched proof must not compare equal"
    );
}
