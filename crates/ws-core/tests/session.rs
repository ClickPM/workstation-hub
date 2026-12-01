mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use support::*;
use ws_core::client::{ConnectOptions, Stream1Message, connect_control};
use ws_core::identity::Identity;
use ws_core::server::{ServerConfig, serve};
use ws_core::tls::TrustStore;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::event::{EventBody, HealthChanged, HealthStatus};
use ws_proto::wire::hello::{Resume, ResumeResult};
use ws_proto::wire::ids::RequestId;
use ws_proto::wire::rpc::{
    Delivery, ExecActionParams, HostInfoParams, PowerAction, Request, RpcCall,
};

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}
fn event() -> EventBody {
    EventBody::HealthChanged(HealthChanged {
        status: HealthStatus::Healthy,
        message: None,
    })
}

async fn start_with(mut cfg: ServerConfig) -> (ws_core::server::ServerHandle, Arc<TestHandler>) {
    if cfg.listen.is_empty() {
        cfg.listen = vec![loopback()];
    }
    let handler = Arc::new(TestHandler::default());
    let server = serve(cfg, handler.clone()).await.unwrap();
    (server, handler)
}

fn cfg(server: Identity, client: Identity) -> ServerConfig {
    ServerConfig {
        listen: vec![loopback()],
        identity: server,
        trust: TrustStore::new([client.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    }
}

async fn connect(
    addr: SocketAddr,
    client: Identity,
    peer: ws_core::HostId,
    resume: Option<Resume>,
) -> ws_core::client::ControlClient {
    let mut opts = ConnectOptions::new(addr, client, peer);
    opts.resume = resume;
    connect_control(opts).await.unwrap()
}

async fn next_event(client: &mut ws_core::client::ControlClient) -> ws_proto::wire::event::Event {
    loop {
        if let Some(Stream1Message::Event(e)) = client.next_stream1().await {
            return e;
        }
    }
}

#[tokio::test]
async fn resume_replays_missing_events_in_ring() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];
    let mut c = connect(addr, cid.clone(), sid.host_id(), None).await;
    assert!(matches!(
        c.next_stream1().await,
        Some(Stream1Message::Snapshot(_))
    ));
    server.publish(event());
    let e1 = next_event(&mut c).await;
    assert_eq!(e1.seq, 1);
    let session = c.server_hello().session_id;
    c.close();
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.publish(event());
    server.publish(event());
    let mut c2 = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: e1.seq,
        }),
    )
    .await;
    assert_eq!(c2.server_hello().session_id, session);
    assert_eq!(c2.server_hello().resume_result, ResumeResult::Replayed);
    assert_eq!(next_event(&mut c2).await.seq, 2);
    assert_eq!(next_event(&mut c2).await.seq, 3);
    server.shutdown().await;
}

#[tokio::test]
async fn resume_beyond_ring_returns_snapshot_required() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.session.replay_len = 1;
    config.session.replay_age = Duration::from_secs(60);
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c.server_hello().session_id;
    c.close();
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.publish(event());
    server.publish(event());
    let c2 = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    )
    .await;
    assert_eq!(
        c2.server_hello().resume_result,
        ResumeResult::SnapshotRequired
    );
    match c2.next_stream1().await {
        Some(Stream1Message::Snapshot(s)) => {
            assert_eq!(s.seq, 2);
            assert_eq!(s.state.as_bytes(), &[0xf6]);
        }
        other => panic!("expected snapshot, got {other:?}"),
    }
    server.shutdown().await;
}

#[tokio::test]
async fn resume_after_ring_age_returns_snapshot_required() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.session.replay_age = Duration::from_millis(50);
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c.server_hello().session_id;
    c.close();
    server.publish(event());
    tokio::time::sleep(Duration::from_millis(120)).await;
    let c2 = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    )
    .await;
    assert_eq!(
        c2.server_hello().resume_result,
        ResumeResult::SnapshotRequired
    );
    server.shutdown().await;
}

#[tokio::test]
async fn resume_foreign_or_unknown_session_gets_new_session() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];
    let bogus = ws_proto::wire::ids::SessionId::from([7u8; 16]);
    let c = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: bogus,
            last_event_seq: 0,
        }),
    )
    .await;
    assert_ne!(c.server_hello().session_id, bogus);
    assert_eq!(
        c.server_hello().resume_result,
        ResumeResult::SnapshotRequired
    );
    server.shutdown().await;
}

#[tokio::test]
async fn session_expires_after_retention() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.session.retention = Duration::from_millis(100);
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c.server_hello().session_id;
    c.close();
    tokio::time::sleep(Duration::from_millis(250)).await;
    let c2 = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    )
    .await;
    assert_ne!(c2.server_hello().session_id, session);
    server.shutdown().await;
}

#[tokio::test]
async fn duplicate_request_id_executes_once() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid, sid.host_id(), None).await;
    let req = Request {
        request_id: RequestId::from([9u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(HostInfoParams {}),
    };
    let r1 = c.send_request(req.clone()).await.unwrap();
    let r2 = c.send_request(req).await.unwrap();
    assert_eq!(r1.outcome, r2.outcome);
    assert_eq!(server.stats().handler_executions, 1);
    assert!(server.stats().dedup_hits >= 1);
    server.shutdown().await;
}

#[tokio::test]
async fn duplicate_request_id_executes_once_concurrently() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let config = cfg(sid.clone(), cid.clone());
    let handler = Arc::new(TestHandler {
        delay: Duration::from_millis(200),
        ..Default::default()
    });
    let server = serve(config, handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let c1 = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c1.server_hello().session_id;
    let c2 = connect(
        addr,
        cid,
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    )
    .await;
    let req = Request {
        request_id: RequestId::from([8u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(HostInfoParams {}),
    };
    let (r1, r2) = tokio::join!(c1.send_request(req.clone()), c2.send_request(req));
    assert!(r1.unwrap().outcome.is_ok());
    assert!(r2.unwrap().outcome.is_ok());
    assert_eq!(server.stats().handler_executions, 1);
    server.shutdown().await;
}

#[tokio::test]
async fn request_id_reuse_with_different_method_is_invalid_params() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let c = connect(server.local_addrs()[0], cid, sid.host_id(), None).await;
    let id = RequestId::from([3u8; 16]);
    let req1 = Request {
        request_id: id,
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(HostInfoParams {}),
    };
    assert!(c.send_request(req1).await.unwrap().outcome.is_ok());
    let req2 = Request {
        request_id: id,
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::DisplayList(ws_proto::wire::rpc::DisplayListParams {}),
    };
    let err = c.send_request(req2).await.unwrap().outcome.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidParams);
    server.shutdown().await;
}

#[tokio::test]
async fn custom_hook_requires_at_most_once_on_server() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let c = connect(server.local_addrs()[0], cid, sid.host_id(), None).await;
    let req = Request {
        request_id: RequestId::from([4u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::PolicyExecAction(ExecActionParams {
            action: PowerAction::CustomHook,
            hook_name: Some("x".into()),
        }),
    };
    let err = c.send_request(req).await.unwrap().outcome.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidParams);
    server.shutdown().await;
}

#[tokio::test]
async fn unknown_method_returns_unknown_method() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let c = connect(server.local_addrs()[0], cid, sid.host_id(), None).await;
    let req = Request {
        request_id: RequestId::from([5u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::Unknown {
            method: "no.such".into(),
            params: None,
        },
    };
    let err = c.send_request(req).await.unwrap().outcome.unwrap_err();
    assert_eq!(err.code, ErrorCode::UnknownMethod);
    server.shutdown().await;
}

#[tokio::test]
async fn lease_expiry_reports_callback() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.session.max_lease_ttl = Duration::from_millis(100);
    let (server, handler) = start_with(config).await;
    let c = connect(server.local_addrs()[0], cid, sid.host_id(), None).await;
    c.send_lease(Duration::from_millis(100)).await.unwrap();
    wait_until(|| {
        handler
            .lease_expired
            .load(std::sync::atomic::Ordering::Relaxed)
            == 1
    })
    .await;
    server.shutdown().await;
}

#[tokio::test]
async fn lease_renewal_keeps_session_alive() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.session.max_lease_ttl = Duration::from_millis(120);
    let (server, handler) = start_with(config).await;
    let c = connect(server.local_addrs()[0], cid, sid.host_id(), None).await;
    for _ in 0..3 {
        c.send_lease(Duration::from_millis(120)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
    assert_eq!(
        handler
            .lease_expired
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(handler.leases.load(std::sync::atomic::Ordering::Relaxed) >= 3);
    server.shutdown().await;
}

#[tokio::test]
async fn connection_limit_uses_live_count() {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut c = cfg(server_id.clone(), client_id.clone());
    c.limits.max_connections = 4;
    let (server, _h) = start_with(c).await;
    let addr = server.local_addrs()[0];
    // 连接/断开 8 轮（超过 max_connections 累计计数），第 9 次仍能连上 = 用的是在线计数。
    for _ in 0..8 {
        let client = connect(addr, client_id.clone(), server_id.host_id(), None).await;
        drop(client);
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let client = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    assert!(client.peer() == server_id.host_id());
    server.shutdown().await;
}

#[tokio::test]
async fn sessions_per_peer_bounded() {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut c = cfg(server_id.clone(), client_id.clone());
    c.limits.max_sessions_per_peer = 2;
    c.session.retention = Duration::from_secs(600);
    let (server, _h) = start_with(c).await;
    let addr = server.local_addrs()[0];
    // 依次建立 3 个独立会话：前两个同时在线时第三个应被拒绝或淘汰最旧脱附会话。
    let c1 = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    let s1 = c1.server_hello().session_id;
    let c2 = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    assert_ne!(c2.server_hello().session_id, s1);
    // 两条都在线，会话数已达上限；第三条必须被拒绝。
    let r = connect_control(ConnectOptions::new(
        addr,
        client_id.clone(),
        server_id.host_id(),
    ))
    .await;
    assert!(r.is_err(), "third concurrent session must be rejected");
    server.shutdown().await;
}

#[tokio::test]
async fn instance_id_stable_across_connections() {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let (server, _h) = start_with(cfg(server_id.clone(), client_id.clone())).await;
    let addr = server.local_addrs()[0];
    let c1 = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    let i1 = c1.server_hello().instance_id;
    let c2 = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    assert_eq!(
        c2.server_hello().instance_id,
        i1,
        "instance_id must be stable per serve()"
    );
    server.shutdown().await;
}

struct PanicHandler {
    inner: TestHandler,
}
impl ws_core::server::ServiceHandler for PanicHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        if matches!(call, RpcCall::DisplaySetVcp(_)) {
            panic!("intentional test panic");
        }
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
}

#[tokio::test]
async fn handler_panic_does_not_hang_duplicates() {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let c = cfg(server_id.clone(), client_id.clone());
    let handler = Arc::new(PanicHandler {
        inner: TestHandler::default(),
    });
    let server = serve(c, handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let client = connect(addr, client_id.clone(), server_id.host_id(), None).await;
    let req = Request {
        request_id: RequestId::from(rand::random::<[u8; 16]>()),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
            edid_hash: "x".into(),
            code: 0x10,
            value: 1,
            expected_owner: "o".into(),
            switch_cooldown_s: None,
        }),
    };
    let resp = tokio::time::timeout(Duration::from_secs(3), client.send_request(req.clone()))
        .await
        .expect("first call hung")
        .expect("first call transport");
    let err = resp.outcome.expect_err("panic must yield error");
    assert_eq!(err.code, ErrorCode::Internal, "unexpected code: {err:?}");
    let before = server.stats().handler_executions;
    let resp2 = tokio::time::timeout(Duration::from_secs(3), client.send_request(req))
        .await
        .expect("duplicate hung")
        .expect("duplicate transport");
    let err2 = resp2.outcome.expect_err("duplicate must replay error");
    assert_eq!(err2.code, ErrorCode::Internal);
    assert_eq!(
        server.stats().handler_executions,
        before,
        "handler executed twice"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn server_handle_usable_from_non_runtime_thread() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let trust = TrustStore::new([cid.host_id()]);
    let mut config = cfg(sid.clone(), cid.clone());
    config.trust = trust.clone();
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let mut client = connect(addr, cid.clone(), sid.host_id(), None).await;
    // 等连接挂接完成。
    wait_until(|| server.stats().live_connections == 1).await;
    // 从无 tokio 上下文的裸线程调用 ServerHandle 与 TrustStore（R2：AppKit 跑在主线程）。
    // 句柄装入 Arc：Send + Sync、全部方法 &self 才能在裸线程使用。
    let server = Arc::new(server);
    let server2 = server.clone();
    let trust2 = trust.clone();
    let client_host = cid.host_id();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(tokio::runtime::Handle::try_current().is_err());
                server2.publish(EventBody::HealthChanged(HealthChanged {
                    status: HealthStatus::Healthy,
                    message: None,
                }));
                assert!(!server2.peer_addrs(&client_host).is_empty());
                let stats = server2.stats();
                assert!(stats.live_connections >= 1);
                trust2.remove(&client_host);
                trust2.insert(client_host);
            })
            .join()
            .expect("scoped thread");
    });
    // 客户端在 Stream 1 收到该事件。
    let ev = tokio::time::timeout(Duration::from_secs(3), next_event(&mut client))
        .await
        .expect("event within 3s");
    assert!(matches!(ev.body, EventBody::HealthChanged(_)));
    // 裸线程 disconnect_peer：客户端连接 2s 内关闭。
    let server3 = server.clone();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(tokio::runtime::Handle::try_current().is_err());
                server3.disconnect_peer(&client_host);
            })
            .join()
            .expect("scoped thread");
    });
    tokio::time::timeout(Duration::from_secs(2), client.closed())
        .await
        .expect("client connection closed within 2s");
}
