mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use support::*;
use ws_core::client::{ConnectOptions, Stream1Message, connect_control};
use ws_core::identity::Identity;
use ws_core::server::{ServerConfig, serve};
use ws_core::tls::TrustStore;
use ws_proto::clipboard::TEXT_MIME;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::Capability;
use ws_proto::wire::event::{EventBody, HealthChanged, HealthStatus};
use ws_proto::wire::hello::{Resume, ResumeResult};
use ws_proto::wire::ids::RequestId;
use ws_proto::wire::rpc::{
    ClipOffer, ClipboardKind, ClipboardOrigin, Delivery, ExecActionParams, HostInfoParams,
    PowerAction, Request, Response, RpcCall,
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

// ---- review-1 server fixes (#9 #10 #12 #13 #14 #20 #23) ----

#[tokio::test]
async fn connection_cap_counts_full_quic_lifetime() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_connections = 2;
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let mut joins = Vec::new();
    for _ in 0..16 {
        let opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
        joins.push(tokio::spawn(async move {
            ws_core::client::connect_quic(&opts, ws_core::ALPN_CONTROL).await
        }));
    }
    let mut ok = 0usize;
    let mut conns = Vec::new();
    for j in joins {
        if let Ok(Ok(q)) = j.await {
            ok += 1;
            conns.push(q);
        }
    }
    assert!((1..=2).contains(&ok), "accepted {ok}, expected 1..=2");
    drop(conns);
    server.shutdown().await;
}

struct DataConnHandler {
    inner: TestHandler,
    data: std::sync::Mutex<Vec<quinn::Connection>>,
}
impl ws_core::server::ServiceHandler for DataConnHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
    async fn on_data_connection(
        &self,
        _host_id: ws_core::HostId,
        _remote_addr: SocketAddr,
        conn: quinn::Connection,
    ) {
        self.data.lock().expect("data").push(conn);
    }
}

#[tokio::test]
async fn connection_cap_includes_data_connections() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_connections = 1;
    let handler = Arc::new(DataConnHandler {
        inner: TestHandler::default(),
        data: std::sync::Mutex::new(Vec::new()),
    });
    let server = serve(config, handler.clone()).await.unwrap();
    let addr = server.local_addrs()[0];
    let opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    let data = ws_core::client::connect_data(opts)
        .await
        .expect("data connect");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!handler.data.lock().expect("data").is_empty());
    let opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    let result = connect_control(opts).await;
    assert!(
        result.is_err(),
        "control connect must fail while data conn open"
    );
    drop(data);
    server.shutdown().await;
}

#[tokio::test]
async fn idle_connection_does_not_starve_session_inflight() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_inflight_per_session = 1;
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let c1 = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c1.server_hello().session_id;
    let _c2 = connect(
        addr,
        cid.clone(),
        sid.host_id(),
        Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    for i in 0..3 {
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            c1.call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce),
        )
        .await;
        assert!(result.is_ok(), "call {i} timed out");
        assert!(result.expect("timeout").is_ok(), "call {i} failed");
    }
    server.shutdown().await;
}

#[tokio::test]
async fn response_send_queue_bounds_pending_writes() {
    use std::sync::atomic::Ordering as AOrd;
    use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, encode_frame, parse_frame_header};
    use ws_proto::version::{API_MIN_REVISION, API_REVISION};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_inflight_per_session = 4;
    config.limits.response_queue_per_connection = 2;
    let (server, handler) = start_with(config).await;
    let addr = server.local_addrs()[0];

    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        sid.host_id(),
        ws_core::tls::ring_provider(),
    ));
    let tls = ws_core::tls::client_tls_config(&cid, verifier, ws_core::ALPN_CONTROL).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut cc = quinn::ClientConfig::new(Arc::new(crypto));
    let mut tc = quinn::TransportConfig::default();
    tc.stream_receive_window(quinn::VarInt::from_u32(2048));
    tc.receive_window(quinn::VarInt::from_u32(2048));
    cc.transport_config(Arc::new(tc));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = ClientHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: vec![],
        resume: None,
    };
    send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
        .await
        .unwrap();
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.unwrap();
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).unwrap();
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.unwrap();

    // 服务端默认接收窗口足够大，200 帧同步写完不会阻塞；send 必须存活到
    // 读完响应之后，否则 drop 会终结/复位流，服务端随之关闭连接。
    for _ in 0..200 {
        let req = Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::HostInfo(HostInfoParams {}),
        };
        let frame = encode_frame(&ControlMessage::Request(req)).unwrap();
        send.write_all(&frame).await.unwrap();
    }

    tokio::time::sleep(Duration::from_secs(1)).await;
    let mid = handler.executions.load(AOrd::Relaxed);
    assert!(mid < 100, "executions {mid} not bounded by send queue");

    let read_all = async {
        let mut responses = 0usize;
        while responses < 200 {
            let mut head = [0u8; 4];
            if recv.read_exact(&mut head).await.is_err() {
                break;
            }
            let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).unwrap();
            let mut body = vec![0u8; len];
            if recv.read_exact(&mut body).await.is_err() {
                break;
            }
            if let Ok(ControlMessage::Response(_)) =
                ws_proto::frame::decode_payload::<ControlMessage>(&body)
            {
                responses += 1;
            }
        }
        responses
    };
    let responses = tokio::time::timeout(Duration::from_secs(15), read_all)
        .await
        .expect("all responses within 15s");
    assert_eq!(responses, 200);
    drop(send);
    server.shutdown().await;
}

#[tokio::test]
async fn serve_partial_bind_failure_releases_ports() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    // P1：临时绑定后释放，得到空闲端口。与 reconnects_after_server_restart
    // 注释相同：释放出的端口在 ephemeral 范围内，存在被并发 port-0 绑定抢占的
    // 小概率残余竞态，属测试固有而非产品缺陷。
    let probe = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let p1 = probe.local_addr().unwrap();
    drop(probe);
    let blocker = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let p2 = blocker.local_addr().unwrap();
    let mut config = cfg(sid, cid);
    config.listen = vec![p1, p2];
    let result = serve(config, Arc::new(TestHandler::default())).await;
    assert!(
        result.is_err(),
        "serve must fail when one address is occupied"
    );
    let mut bound = false;
    for _ in 0..200 {
        if std::net::UdpSocket::bind(p1).is_ok() {
            bound = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bound, "P1 must be released after partial bind failure");
    drop(blocker);
}

#[tokio::test]
async fn untrusted_midhandshake_connection_is_closed() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let trust = TrustStore::new([cid.host_id()]);
    let mut config = cfg(sid.clone(), cid.clone());
    config.trust = trust.clone();
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    // TLS 完成、尚未发 Hello。
    let q = ws_core::client::connect_quic(&opts, ws_core::ALPN_CONTROL)
        .await
        .unwrap();
    // 等服务端 handshake 真正完成（否则信任撤销早于服务端证书校验，测试测偏）。
    wait_until(|| server.stats().connections_accepted >= 1).await;
    trust.remove(&cid.host_id());
    server.disconnect_peer(&cid.host_id());
    let result = q.hello(&opts, None).await;
    assert!(result.is_err(), "hello must fail after trust revoked");
    server.shutdown().await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaseState {
    None,
    Leased,
    Expired,
}

struct LeaseSerialHandler {
    inner: TestHandler,
    entered: std::sync::atomic::AtomicBool,
    state: std::sync::Mutex<LeaseState>,
}
impl ws_core::server::ServiceHandler for LeaseSerialHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
    fn on_lease(&self, _peer: &ws_core::server::PeerInfo, _ttl: Duration) {
        *self.state.lock().expect("state") = LeaseState::Leased;
    }
    fn on_lease_expired(&self, _peer: &ws_core::server::PeerInfo) {
        self.entered
            .store(true, std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(300));
        *self.state.lock().expect("state") = LeaseState::Expired;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lease_renewal_and_expiry_are_serialized() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(LeaseSerialHandler {
        inner: TestHandler::default(),
        entered: std::sync::atomic::AtomicBool::new(false),
        state: std::sync::Mutex::new(LeaseState::None),
    });
    let server = serve(cfg(sid.clone(), cid.clone()), handler.clone())
        .await
        .unwrap();
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    c.send_lease(Duration::from_millis(100)).await.unwrap();
    // yield 空转到 entered 置位（上限 2s），随后立即续租：
    // 续租落在到期回调的 300ms 阻塞窗口内，串行化时它在回调结束后生效并覆盖状态。
    let spin_start = std::time::Instant::now();
    while !handler.entered.load(std::sync::atomic::Ordering::Relaxed)
        && spin_start.elapsed() < Duration::from_secs(2)
    {
        tokio::task::yield_now().await;
    }
    assert!(
        handler.entered.load(std::sync::atomic::Ordering::Relaxed),
        "expiry callback must be entered within 2s"
    );
    c.send_lease(Duration::from_secs(10)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let leased = matches!(*handler.state.lock().expect("state"), LeaseState::Leased);
    assert!(
        leased,
        "final state must be Leased (renewal wins over stale expiry)"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn malformed_params_rpc_returns_invalid_params() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    // 手工构造缺 expected_owner 的 display.set_vcp 参数。
    let mut buf = vec![0xa3]; // map(3)
    buf.push(0x69); // text(9) "edid_hash"
    buf.extend_from_slice(b"edid_hash");
    buf.push(0x61); // text(1) "x"
    buf.extend_from_slice(b"x");
    buf.push(0x64); // text(4) "code"
    buf.extend_from_slice(b"code");
    buf.push(0x10); // 16
    buf.push(0x65); // text(5) "value"
    buf.extend_from_slice(b"value");
    buf.push(0x18); // uint8 50
    buf.push(50);
    let params = ws_proto::RawCbor::from_bytes(buf).unwrap();
    let req = Request {
        request_id: RequestId::from(rand::random::<[u8; 16]>()),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::Unknown {
            method: "display.set_vcp".into(),
            params: Some(params),
        },
    };
    let outcome = tokio::time::timeout(Duration::from_secs(3), c.send_request(req))
        .await
        .expect("malformed call must not hang");
    let response = outcome.expect("response, not transport error");
    let err = response.outcome.expect_err("must be a protocol error");
    assert_eq!(err.code, ErrorCode::InvalidParams);
    let ok = c
        .call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce)
        .await;
    assert!(ok.is_ok(), "stream 0 must stay usable after invalid_params");
    server.shutdown().await;
}

// #8b: 发送后被取消的 send_request，permit 保留到响应到达。
#[tokio::test]
async fn cancelled_send_request_keeps_permit_until_response() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut cfg = cfg(server_id.clone(), client_id.clone());
    cfg.limits.max_inflight_per_session = 64;
    let handler = Arc::new(TestHandler {
        gate: Some(gate.clone()),
        ..Default::default()
    });
    let server = serve(cfg, handler.clone()).await.unwrap();
    let client = connect(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
        None,
    )
    .await;
    // 32 个请求：发送后被 timeout 取消。
    for _ in 0..32 {
        let _ = tokio::time::timeout(
            Duration::from_millis(200),
            client.send_request(Request {
                request_id: RequestId::from(rand::random::<[u8; 16]>()),
                delivery: Delivery::AtLeastOnce,
                call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
                    edid_hash: "x".into(),
                    code: 0x10,
                    value: 50,
                    expected_owner: "owner".into(),
                    switch_cooldown_s: None,
                }),
            }),
        )
        .await;
    }
    // 第 33 个：permit 全被占着，拿不到。
    let r33 = tokio::time::timeout(
        Duration::from_millis(500),
        client.send_request(Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
                edid_hash: "x".into(),
                code: 0x10,
                value: 50,
                expected_owner: "owner".into(),
                switch_cooldown_s: None,
            }),
        }),
    )
    .await;
    assert!(r33.is_err(), "33rd must time out waiting for a permit");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let executions = handler
        .executions
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        executions, 32,
        "stale permit release sent the 33rd: {executions}"
    );
    gate.add_permits(64);
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        client.send_request(Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::HostInfo(HostInfoParams {}),
        }),
    )
    .await;
    assert!(
        matches!(out, Ok(Ok(_))),
        "fresh request must succeed after gate release: {out:?}"
    );
    client.close();
    server.shutdown().await;
}

// #11: 被淘汰会话的滞留续租不得把端点留在 Leased。
struct LeaseMapHandler {
    inner: TestHandler,
    entered: std::sync::atomic::AtomicBool,
    release: std::sync::atomic::AtomicBool,
    states: std::sync::Mutex<std::collections::HashMap<ws_proto::wire::ids::SessionId, LeaseState>>,
}
impl ws_core::server::ServiceHandler for LeaseMapHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
    fn on_lease(&self, peer: &ws_core::server::PeerInfo, _ttl: Duration) {
        self.states
            .lock()
            .expect("states")
            .insert(peer.session_id, LeaseState::Leased);
    }
    fn on_lease_expired(&self, peer: &ws_core::server::PeerInfo) {
        if !self
            .entered
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            // 首次回调：短暂阻塞，让续租在串行锁上排队。
            let start = std::time::Instant::now();
            while !self.release.load(std::sync::atomic::Ordering::Relaxed)
                && start.elapsed() < Duration::from_secs(5)
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.states
            .lock()
            .expect("states")
            .insert(peer.session_id, LeaseState::Expired);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_lease_after_session_eviction_is_not_left_online() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(LeaseMapHandler {
        inner: TestHandler::default(),
        entered: std::sync::atomic::AtomicBool::new(false),
        release: std::sync::atomic::AtomicBool::new(false),
        states: std::sync::Mutex::new(std::collections::HashMap::new()),
    });
    let mut cfg = cfg(sid.clone(), cid.clone());
    cfg.limits.max_sessions_per_peer = 1;
    let server = serve(cfg, handler.clone()).await.unwrap();
    let addr = server.local_addrs()[0];
    let c1 = connect(addr, cid.clone(), sid.host_id(), None).await;
    let s1 = c1.server_hello().session_id;
    c1.send_lease(Duration::from_millis(150)).await.unwrap();
    // 等到期回调进入并阻塞。
    let spin = std::time::Instant::now();
    while !handler.entered.load(std::sync::atomic::Ordering::Relaxed)
        && spin.elapsed() < Duration::from_secs(2)
    {
        tokio::task::yield_now().await;
    }
    assert!(handler.entered.load(std::sync::atomic::Ordering::Relaxed));
    // 续租在服务端 lease_reader 的串行锁上排队。
    c1.send_lease(Duration::from_secs(10)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    c1.close();
    wait_until(|| server.stats().live_connections == 0).await;
    // c2 全新握手：cap 1 淘汰已分离的 S1。
    let c2 = connect(addr, cid.clone(), sid.host_id(), None).await;
    assert_ne!(c2.server_hello().session_id, s1);
    assert_eq!(server.stats().sessions, 1);
    handler
        .release
        .store(true, std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let state = handler
        .states
        .lock()
        .expect("states")
        .get(&s1)
        .copied()
        .unwrap_or(LeaseState::None);
    assert!(
        matches!(state, LeaseState::Expired),
        "evicted session must end Expired, got {state:?}"
    );
    c2.close();
    server.shutdown().await;
}

// #6: 停滞旧连接不得耗尽会话执行许可。
#[tokio::test]
async fn stalled_old_connection_does_not_starve_session_inflight() {
    use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, encode_frame, parse_frame_header};
    use ws_proto::version::{API_MIN_REVISION, API_REVISION};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_inflight_per_session = 4;
    config.limits.response_queue_per_connection = 2;
    let (server, _handler) = start_with(config).await;
    let addr = server.local_addrs()[0];

    let c_new = connect(addr, cid.clone(), sid.host_id(), None).await;
    let session = c_new.server_hello().session_id;

    // c_old：raw quinn，小接收窗口，resume 同会话，写 100 请求永不读响应。
    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        sid.host_id(),
        ws_core::tls::ring_provider(),
    ));
    let tls = ws_core::tls::client_tls_config(&cid, verifier, ws_core::ALPN_CONTROL).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut cc = quinn::ClientConfig::new(Arc::new(crypto));
    let mut tc = quinn::TransportConfig::default();
    tc.stream_receive_window(quinn::VarInt::from_u32(2048));
    tc.receive_window(quinn::VarInt::from_u32(2048));
    cc.transport_config(Arc::new(tc));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = ClientHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: vec![],
        resume: Some(Resume {
            session_id: session,
            last_event_seq: 0,
        }),
    };
    send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
        .await
        .unwrap();
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.unwrap();
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).unwrap();
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.unwrap();

    for _ in 0..100 {
        let req = Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::HostInfo(HostInfoParams {}),
        };
        let frame = encode_frame(&ControlMessage::Request(req)).unwrap();
        send.write_all(&frame).await.unwrap();
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // 新连接调用必须在 3s 内完成：停滞连接的写出排队不得占用会话执行许可。
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        c_new.call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce),
    )
    .await;
    assert!(
        matches!(out, Ok(Ok(_))),
        "c_new call must complete despite stalled c_old: {out:?}"
    );
    drop(send);
    drop(recv);
    c_new.close();
    server.shutdown().await;
}

// #7a: 超大响应降级为 internal 错误而非卡死。
struct BigErrorHandler {
    inner: TestHandler,
}
impl ws_core::server::ServiceHandler for BigErrorHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        if matches!(call, RpcCall::HostInfo(_)) {
            return Err(ws_proto::wire::rpc::WireError {
                code: ErrorCode::NotSupported,
                message: "x".repeat((1 << 20) + 16),
            });
        }
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
}

#[tokio::test]
async fn oversized_response_becomes_internal_error() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(BigErrorHandler {
        inner: TestHandler::default(),
    });
    let server = serve(cfg(sid.clone(), cid.clone()), handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        c.call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce),
    )
    .await
    .expect("oversized response must not hang");
    match out {
        Err(ws_core::client::CallError::Remote(e)) => {
            assert_eq!(e.code, ErrorCode::Internal, "must be degraded to internal");
        }
        other => panic!("expected Remote(Internal), got {other:?}"),
    }
    // 连接仍然可用。
    let second = tokio::time::timeout(
        Duration::from_secs(3),
        c.call(
            RpcCall::SessionPing(ws_proto::wire::rpc::SessionPingParams {}),
            Delivery::AtLeastOnce,
        ),
    )
    .await;
    assert!(matches!(second, Ok(Ok(_))), "connection must stay usable");
    c.close();
    server.shutdown().await;
}

// #7b: 响应写出失败即关闭连接。
#[tokio::test]
async fn response_write_failure_closes_connection() {
    use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, encode_frame, parse_frame_header};
    use ws_proto::version::{API_MIN_REVISION, API_REVISION};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _handler) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];

    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        sid.host_id(),
        ws_core::tls::ring_provider(),
    ));
    let tls = ws_core::tls::client_tls_config(&cid, verifier, ws_core::ALPN_CONTROL).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let cc = quinn::ClientConfig::new(Arc::new(crypto));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = ClientHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: vec![],
        resume: None,
    };
    send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
        .await
        .unwrap();
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.unwrap();
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).unwrap();
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.unwrap();

    // 停止接收后立即发一个请求：服务端响应必然写失败。
    recv.stop(0u32.into()).unwrap();
    let req = Request {
        request_id: RequestId::from(rand::random::<[u8; 16]>()),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(HostInfoParams {}),
    };
    send.write_all(&encode_frame(&ControlMessage::Request(req)).unwrap())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), conn.closed())
        .await
        .expect("server must close the connection within 2s");
    server.shutdown().await;
}

// #8: TLS 完成但 Hello 未到的连接，撤销信任 + disconnect_peer 后必须被关闭。
#[tokio::test]
async fn revoked_trust_closes_pending_hello_connection() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let trust = TrustStore::new([cid.host_id()]);
    let mut config = cfg(sid.clone(), cid.clone());
    config.trust = trust.clone();
    let (server, _) = start_with(config).await;
    let addr = server.local_addrs()[0];
    let opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    let q = ws_core::client::connect_quic(&opts, ws_core::ALPN_CONTROL)
        .await
        .unwrap();
    wait_until(|| server.stats().connections_accepted >= 1).await;
    trust.remove(&cid.host_id());
    server.disconnect_peer(&cid.host_id());
    // 不发 Hello：连接也必须被关闭（远短于 5s hello_timeout）。
    tokio::time::timeout(Duration::from_secs(1), q.connection().closed())
        .await
        .expect("pending-hello connection must be closed within 1s");
    server.shutdown().await;
}

// #9: 版本拒绝后服务端必须主动关连接。
#[tokio::test]
async fn hello_reject_server_closes_connection() {
    use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, encode_frame, parse_frame_header};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _handler) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];

    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        sid.host_id(),
        ws_core::tls::ring_provider(),
    ));
    let tls = ws_core::tls::client_tls_config(&cid, verifier, ws_core::ALPN_CONTROL).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut cc = quinn::ClientConfig::new(Arc::new(crypto));
    let mut tc = quinn::TransportConfig::default();
    tc.keep_alive_interval(Some(Duration::from_millis(200)));
    cc.transport_config(Arc::new(tc));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = ClientHello {
        api_revision: 99,
        api_min_revision: 99,
        capabilities: vec![],
        resume: None,
    };
    send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
        .await
        .unwrap();
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.unwrap();
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).unwrap();
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.unwrap();
    let msg = ws_proto::frame::decode_payload::<ControlMessage>(&body).unwrap();
    assert!(
        matches!(msg, ControlMessage::HelloReject(_)),
        "must read the reject frame first: {msg:?}"
    );
    // 客户端不主动关：服务端必须在拒绝帧送达后关闭连接。
    tokio::time::timeout(Duration::from_secs(3), conn.closed())
        .await
        .expect("server must close after reject within 3s");
    wait_until(|| server.stats().live_connections == 0).await;
    server.shutdown().await;
}

// #10: 关闭中的监听器上的连接仍计入总上限，直到排空后释放 socket。
#[tokio::test]
async fn closing_listener_connections_still_count_toward_cap() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let mut config = cfg(sid.clone(), cid.clone());
    config.listen = vec![loopback(), loopback()];
    config.limits.max_connections = 2;
    let (server, _handler) = start_with(config).await;
    let addrs = server.local_addrs();
    let (l1, l2) = (addrs[0], addrs[1]);
    // L1 前挂 250ms 延迟代理：服务端排空持续数秒。
    // 代理只支持单客户端：每条连接一个代理。
    let proxy1 = UdpProxy::new_with_delay(l1, Duration::from_millis(250)).await;
    let proxy2 = UdpProxy::new_with_delay(l1, Duration::from_millis(250)).await;
    let mut popts = ConnectOptions::new(proxy1.addr, cid.clone(), sid.host_id());
    popts.connect_timeout = Duration::from_secs(8);
    let c1 = ws_core::client::connect_control(popts).await.unwrap();
    let mut popts2 = ConnectOptions::new(proxy2.addr, cid.clone(), sid.host_id());
    popts2.connect_timeout = Duration::from_secs(8);
    let c2 = ws_core::client::connect_control(popts2).await.unwrap();
    assert!(server.close_listener(l1));
    // 立即直连 L2：两条旧连接仍在排空，必须被拒绝。
    let mut opts = ConnectOptions::new(l2, cid.clone(), sid.host_id());
    opts.connect_timeout = Duration::from_millis(1500);
    let third = ws_core::client::connect_control(opts).await;
    assert!(
        third.is_err(),
        "third connection must be refused while draining"
    );
    // 排空完成后 L1 socket 释放。
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut bound = false;
    while std::time::Instant::now() < deadline {
        if std::net::UdpSocket::bind(l1).is_ok() {
            bound = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(bound, "drained listener socket must be released within 15s");
    // 客户端断开后新连接可以成功。
    c1.close();
    c2.close();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ok = connect(l2, cid.clone(), sid.host_id(), None).await;
    ok.close();
    server.shutdown().await;
}

// #15: 零容量配置必须拒绝。
#[tokio::test]
async fn serve_rejects_zero_capacity_limits() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    for f in 0..3 {
        let mut config = cfg(sid.clone(), cid.clone());
        match f {
            0 => config.limits.event_queue_per_connection = 0,
            1 => config.limits.response_queue_per_connection = 0,
            _ => config.limits.max_inflight_per_session = 0,
        }
        let out = serve(config, Arc::new(TestHandler::default())).await;
        assert!(
            matches!(out, Err(ws_core::server::ServeError::Config(_))),
            "field {f} zero must be rejected: {}",
            out.is_ok()
        );
    }
}

// S2: 事件流快照不可编码导致 event_writer 退出时，服务端必须关闭连接。
#[tokio::test]
async fn event_stream_failure_closes_connection() {
    use ws_proto::frame::encode_frame;
    use ws_proto::version::{API_MIN_REVISION, API_REVISION};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let config = cfg(sid.clone(), cid.clone());
    let handler = Arc::new(TestHandler {
        first_snapshot_invalid: true,
        ..Default::default()
    });
    let server = serve(config, handler).await.unwrap();
    let addr = server.local_addrs()[0];

    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        sid.host_id(),
        ws_core::tls::ring_provider(),
    ));
    let tls = ws_core::tls::client_tls_config(&cid, verifier, ws_core::ALPN_CONTROL).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut cc = quinn::ClientConfig::new(Arc::new(crypto));
    cc.transport_config(Arc::new(quinn::TransportConfig::default()));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = ClientHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: vec![],
        resume: None,
    };
    send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
        .await
        .unwrap();
    // 读 ServerHello 确认握手完成，之后静默等待：快照写失败必须让服务端关连接。
    let mut head = [0u8; 4];
    let _ = recv.read_exact(&mut head).await;
    tokio::time::timeout(Duration::from_secs(2), conn.closed())
        .await
        .expect("server must close the connection within 2s");
    server.shutdown().await;
}

fn host_info_req() -> ws_proto::wire::rpc::Request {
    ws_proto::wire::rpc::Request {
        request_id: RequestId::from(rand::random::<[u8; 16]>()),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
    }
}

// #4: 写队列中排队的请求，调用方超时取消后不得再被写出。
#[tokio::test]
async fn queued_request_cancelled_before_write_is_not_sent() {
    use support::FakeServer;
    use ws_proto::wire::ids::SessionId;

    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut fake = FakeServer::start(&server_id, client_id.host_id(), Some(1024)).await;
    let opts = ConnectOptions::new(fake.addr, client_id.clone(), server_id.host_id());
    let connect = tokio::spawn(async move { ws_core::client::connect_control(opts).await });
    let mut fc = fake.next(Duration::from_secs(5)).await.expect("hello");
    fc.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    let client = Arc::new(connect.await.unwrap().unwrap());

    // 30 个已知 id 的请求并发 send_request；写侧约 11 帧后被流控卡住。
    let mut reqs: Vec<_> = (0..30).map(|_| host_info_req()).collect();
    let mut handles = Vec::new();
    for req in &reqs {
        let c = client.clone();
        let r = req.clone();
        handles.push(tokio::spawn(async move { c.send_request(r).await }));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let aborted_ids: Vec<_> = reqs.split_off(25).iter().map(|r| r.request_id).collect();
    let kept_ids: Vec<_> = reqs.iter().map(|r| r.request_id).collect();
    for h in handles.drain(25..) {
        h.abort();
    }
    let got = fc.read_request_ids(Duration::from_secs(2)).await;
    for id in &aborted_ids {
        assert!(
            !got.contains(id),
            "aborted request must not be written: {id:?}"
        );
    }
    for id in &kept_ids {
        assert!(got.contains(id), "queued request must be written: {id:?}");
    }
    for h in handles {
        h.abort();
    }
}

// #5: 同 request_id 重复在途必须立即拒绝。
#[tokio::test]
async fn duplicate_inflight_request_id_is_rejected() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let handler = Arc::new(TestHandler {
        gate: Some(gate.clone()),
        ..Default::default()
    });
    let mut config = cfg(server_id.clone(), client_id.clone());
    config.listen = vec![loopback()];
    let server = serve(config, handler.clone()).await.unwrap();
    let client = Arc::new(
        connect(
            server.local_addrs()[0],
            client_id,
            server_id.host_id(),
            None,
        )
        .await,
    );
    let req = ws_proto::wire::rpc::Request {
        request_id: RequestId::from(rand::random::<[u8; 16]>()),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
            edid_hash: "x".into(),
            code: 0x10,
            value: 50,
            expected_owner: "owner".into(),
            switch_cooldown_s: None,
        }),
    };
    let c2 = client.clone();
    let r2 = req.clone();
    let first = tokio::spawn(async move { c2.send_request(r2).await });
    wait_until(|| {
        handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed)
            >= 1
    })
    .await;
    let dup = tokio::time::timeout(Duration::from_secs(1), client.send_request(req)).await;
    match dup {
        Ok(Err(ws_core::client::CallError::DuplicateRequestId)) => {}
        other => panic!("duplicate must be rejected immediately, got {other:?}"),
    }
    gate.add_permits(1);
    tokio::time::timeout(Duration::from_secs(3), first)
        .await
        .expect("first request must finish within 3s")
        .unwrap()
        .expect("first request must get a response");
    server.shutdown().await;
}

// S1: 租约写半帧后被取消必须关闭连接（否则下次租约帧错位）。
#[tokio::test]
async fn cancelled_lease_write_closes_connection() {
    use support::FakeServer;
    use ws_proto::wire::ids::SessionId;

    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    // 每流初始窗口 16 字节：租约帧（约 35 字节）写不全；
    // Stream 0 的 Hello 因 fake 持续读取仍有窗口更新。
    let mut fake = FakeServer::start(&server_id, client_id.host_id(), Some(16)).await;
    let opts = ConnectOptions::new(fake.addr, client_id.clone(), server_id.host_id());
    let connect = tokio::spawn(async move { ws_core::client::connect_control(opts).await });
    let mut fc = fake.next(Duration::from_secs(5)).await.expect("hello");
    fc.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    let client = connect.await.unwrap().unwrap();
    // fake 从不 accept uni 流：写租约会在部分字节后卡住。
    let blocked = tokio::time::timeout(
        Duration::from_millis(300),
        client.send_lease(Duration::from_secs(10)),
    )
    .await;
    assert!(
        blocked.is_err(),
        "lease write must block mid-frame: {blocked:?}"
    );
    // 取消后的写守卫必须关闭连接。
    tokio::time::timeout(Duration::from_secs(1), client.closed())
        .await
        .expect("connection must close within 1s after cancelled lease write");
}

// #6: 结构畸形帧必须关闭连接，而非回 invalid_params。
#[tokio::test]
async fn malformed_frame_structure_closes_connection() {
    use ws_proto::frame::encode_frame;
    use ws_proto::version::{API_MIN_REVISION, API_REVISION};
    use ws_proto::wire::hello::ClientHello;
    use ws_proto::wire::message::ControlMessage;

    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let (server, _h) = start_with(cfg(server_id.clone(), client_id.clone())).await;
    let addr = server.local_addrs()[0];

    let mut deep = vec![0x81u8; 40];
    deep.push(0x00);
    let cases: Vec<Vec<u8>> = vec![deep, vec![0x9f, 0xff], vec![0xa1]];
    for bad_params in &cases {
        let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
            server_id.host_id(),
            ws_core::tls::ring_provider(),
        ));
        let tls =
            ws_core::tls::client_tls_config(&client_id, verifier, ws_core::ALPN_CONTROL).unwrap();
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
        let cc = quinn::ClientConfig::new(Arc::new(crypto));
        let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        ep.set_default_client_config(cc);
        let conn = ep.connect(addr, "workstation-hub").unwrap().await.unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let hello = ClientHello {
            api_revision: API_REVISION,
            api_min_revision: API_MIN_REVISION,
            capabilities: vec![],
            resume: None,
        };
        send.write_all(&encode_frame(&ControlMessage::ClientHello(hello)).unwrap())
            .await
            .unwrap();
        // 读 ServerHello。
        let mut head = [0u8; 4];
        tokio::time::timeout(Duration::from_secs(2), recv.read_exact(&mut head))
            .await
            .unwrap()
            .unwrap();
        let len = ws_proto::frame::parse_frame_header(head, ws_proto::frame::MAX_CONTROL_FRAME_LEN)
            .unwrap();
        let mut body = vec![0u8; len];
        recv.read_exact(&mut body).await.unwrap();
        // 手工构造畸形请求信封帧：map(5) + 坏 params（短串直写 CBOR 头）。
        fn text(out: &mut Vec<u8>, s: &str) {
            out.push(0x60 + s.len() as u8);
            out.extend_from_slice(s.as_bytes());
        }
        let mut payload = vec![0xa5];
        text(&mut payload, "type");
        text(&mut payload, "request");
        text(&mut payload, "request_id");
        payload.push(0x50);
        payload.extend_from_slice(&[9u8; 16]);
        text(&mut payload, "delivery");
        text(&mut payload, "at_least_once");
        text(&mut payload, "method");
        text(&mut payload, "host.info");
        text(&mut payload, "params");
        payload.extend_from_slice(bad_params);
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&payload);
        send.write_all(&frame).await.unwrap();
        // 不得回 invalid_params：读下一帧必须失败，连接必须关闭。
        let read_next = async {
            let mut h = [0u8; 4];
            recv.read_exact(&mut h).await
        };
        let outcome = tokio::time::timeout(Duration::from_secs(3), read_next).await;
        match outcome {
            Ok(Err(_)) | Err(_) => {}
            Ok(Ok(_)) => panic!("server must not respond to malformed frame structure"),
        }
        tokio::time::timeout(Duration::from_secs(3), conn.closed())
            .await
            .expect("connection must close within 3s");
    }
    server.shutdown().await;
}

// #5: 成功结果变体与方法不匹配必须转 internal，而不是发出畸形响应。
struct MismatchHandler {
    inner: TestHandler,
}
impl ws_core::server::ServiceHandler for MismatchHandler {
    async fn handle(
        &self,
        peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
        if matches!(call, RpcCall::HostInfo(_)) {
            return Ok(ws_proto::wire::rpc::RpcResult::SessionPing(
                ws_proto::wire::rpc::SessionPingResult {},
            ));
        }
        self.inner.handle(peer, call).await
    }
    async fn state_snapshot(&self, peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
        self.inner.state_snapshot(peer).await
    }
}

#[tokio::test]
async fn mismatched_result_variant_becomes_internal_error() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(MismatchHandler {
        inner: TestHandler::default(),
    });
    let server = serve(cfg(sid.clone(), cid.clone()), handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let c = connect(addr, cid.clone(), sid.host_id(), None).await;
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        c.call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce),
    )
    .await
    .expect("call within 3s");
    match out {
        Err(ws_core::client::CallError::Remote(e)) => {
            assert_eq!(
                e.code,
                ErrorCode::Internal,
                "mismatch must become internal: {e:?}"
            );
        }
        other => panic!("expected remote internal error, got {other:?}"),
    }
    // 同一连接仍可用。
    let second = tokio::time::timeout(
        Duration::from_secs(3),
        c.call(
            RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
                edid_hash: "x".into(),
                code: 0x10,
                value: 50,
                expected_owner: "owner".into(),
                switch_cooldown_s: None,
            }),
            Delivery::AtLeastOnce,
        ),
    )
    .await
    .expect("second call within 3s");
    assert!(second.is_ok(), "connection must stay usable: {second:?}");
    server.shutdown().await;
}

// #1: 等发送位 / 执行许可的读循环必须同时观察连接关闭，及时脱附。
async fn closed_conn_detaches_case(response_queue: usize, max_inflight: usize) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(TestHandler {
        gate: Some(gate.clone()),
        ..Default::default()
    });
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_connections_per_session = 1;
    config.limits.response_queue_per_connection = response_queue;
    config.limits.max_inflight_per_session = max_inflight;
    let server = serve(config, handler.clone()).await.unwrap();
    let addr = server.local_addrs()[0];
    let c1 = Arc::new(connect(addr, cid.clone(), sid.host_id(), None).await);
    let session_id = c1.server_hello().session_id;
    let set_vcp = || {
        RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
            edid_hash: "x".into(),
            code: 0x10,
            value: 50,
            expected_owner: "owner".into(),
            switch_cooldown_s: None,
        })
    };
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let c = c1.clone();
        tasks.push(tokio::spawn(async move {
            c.call(set_vcp(), Delivery::AtLeastOnce).await
        }));
    }
    wait_until(|| {
        handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed)
            == 1
    })
    .await;
    wait_until(|| server.stats().requests_received == 2).await;
    // 第二个请求此刻停在读循环的许可 / 发送位等待上。
    c1.close();
    // 带 resume 重连：旧连接必须已脱附，否则 "too many session connections"。
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut ok = false;
    while std::time::Instant::now() < deadline {
        let mut opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
        opts.resume = Some(Resume {
            session_id,
            last_event_seq: 0,
        });
        opts.connect_timeout = Duration::from_millis(500);
        if let Ok(c2) = connect_control(opts).await {
            assert_eq!(c2.server_hello().session_id, session_id);
            ok = true;
            c2.close();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ok, "resume reconnect must succeed within 3s");
    gate.add_permits(16);
    for t in tasks {
        t.abort();
    }
    server.shutdown().await;
}

#[tokio::test]
async fn closed_conn_waiting_for_send_slot_detaches() {
    closed_conn_detaches_case(1, 64).await;
}

#[tokio::test]
async fn closed_conn_waiting_for_inflight_permit_detaches() {
    closed_conn_detaches_case(64, 1).await;
}

// #8 / review-4 #2: 许可占满时同 id 调用立即返回；连接已关闭时优先返回 Closed。
async fn duplicate_id_full_permits_case(
    close_first: bool,
) -> Result<Result<Response, ws_core::client::CallError>, tokio::time::error::Elapsed> {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let handler = Arc::new(TestHandler {
        gate: Some(gate.clone()),
        ..Default::default()
    });
    let mut config = cfg(sid.clone(), cid.clone());
    config.limits.max_inflight_per_session = 64;
    let server = serve(config, handler.clone()).await.unwrap();
    let addr = server.local_addrs()[0];
    let client = Arc::new(connect(addr, cid.clone(), sid.host_id(), None).await);
    // 客户端在途上限 32：占满后 send_request 会先卡在许可上。
    let first_id = RequestId::from(rand::random::<[u8; 16]>());
    let mut tasks = Vec::new();
    for i in 0..32 {
        let c = client.clone();
        let id = if i == 0 {
            first_id
        } else {
            RequestId::from(rand::random::<[u8; 16]>())
        };
        tasks.push(tokio::spawn(async move {
            c.send_request(Request {
                request_id: id,
                delivery: Delivery::AtLeastOnce,
                call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
                    edid_hash: "x".into(),
                    code: 0x10,
                    value: 50,
                    expected_owner: "owner".into(),
                    switch_cooldown_s: None,
                }),
            })
            .await
        }));
    }
    wait_until(|| {
        handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed)
            == 32
    })
    .await;
    if close_first {
        client.close();
    }
    // 32 个许可占满：重复 id 必须立即拒绝而不是等许可；
    // 已关闭的连接优先报 Closed（current_thread：读任务无暇清表）。
    let dup = tokio::time::timeout(
        Duration::from_millis(500),
        client.send_request(Request {
            request_id: first_id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::DisplaySetVcp(ws_proto::wire::rpc::SetVcpParams {
                edid_hash: "x".into(),
                code: 0x10,
                value: 50,
                expected_owner: "owner".into(),
                switch_cooldown_s: None,
            }),
        }),
    )
    .await;
    gate.add_permits(64);
    for t in tasks {
        let _ = t.await;
    }
    server.shutdown().await;
    dup
}

// #8: 许可占满时重复 request_id 必须立即拒绝。
#[tokio::test]
async fn duplicate_id_rejected_before_waiting_for_permit() {
    match duplicate_id_full_permits_case(false).await {
        Ok(Err(ws_core::client::CallError::DuplicateRequestId)) => {}
        other => panic!("duplicate id must be rejected before permit wait: {other:?}"),
    }
}

// review-4 #2: 已关闭的连接优先报 Closed，而不是 DuplicateRequestId。
#[tokio::test]
async fn closed_client_duplicate_id_returns_closed() {
    match duplicate_id_full_permits_case(true).await {
        Ok(Err(ws_core::client::CallError::Closed)) => {}
        other => panic!("closed connection must return Closed, not DuplicateRequestId: {other:?}"),
    }
}

#[tokio::test]
async fn shutdown_through_arc_releases_listener() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];
    let server = Arc::new(server);
    // 第二个 clone 保活：shutdown 只需 &self，不要求独占所有权。
    let _keepalive = Arc::clone(&server);
    server.shutdown().await;
    // 同一 listen 地址须在 1 秒内可重新绑定。
    let restart = tokio::time::timeout(Duration::from_secs(1), async move {
        let handler = Arc::new(TestHandler::default());
        let mut c = cfg(sid, cid);
        c.listen = vec![addr];
        serve(c, handler).await
    })
    .await
    .expect("serve must finish within 1s")
    .expect("serve on same address");
    assert_eq!(restart.local_addrs()[0], addr);
}

fn clip_offer() -> ClipOffer {
    ClipOffer {
        offer_id: ws_proto::wire::ids::OfferId::from([8; 16]),
        origin: ClipboardOrigin::Macos,
        seq: 1,
        kind: ClipboardKind::Text,
        mimes: vec![TEXT_MIME.into()],
        total_bytes: 4,
        entries: vec![],
        image: None,
    }
}

#[tokio::test]
async fn clipboard_publish_and_session_gate_require_declared_capability() {
    let sid = Identity::generate().unwrap();
    let cid = Identity::generate().unwrap();
    let (server, _) = start_with(cfg(sid.clone(), cid.clone())).await;
    let addr = server.local_addrs()[0];

    let mut opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    opts.capabilities = vec![Capability::Clipboard];
    let mut capable = connect_control(opts).await.unwrap();
    assert!(matches!(
        capable.next_stream1().await,
        Some(Stream1Message::Snapshot(_))
    ));
    let session = capable.server_hello().session_id;
    assert!(server.clipboard_session_connected(&cid.host_id(), session));
    assert!(server.clipboard_peer_connected(&cid.host_id()));

    server.publish_clipboard_to(&cid.host_id(), clip_offer());
    let got = tokio::time::timeout(Duration::from_secs(1), next_event(&mut capable))
        .await
        .expect("capable connection must receive clip offer");
    assert!(matches!(got.body, EventBody::ClipOffer(_)));
    capable.close();
    wait_until(|| !server.clipboard_session_connected(&cid.host_id(), session)).await;
    assert!(!server.clipboard_peer_connected(&cid.host_id()));

    let mut flip_opts = ConnectOptions::new(addr, cid.clone(), sid.host_id());
    flip_opts.resume = Some(Resume {
        session_id: session,
        last_event_seq: 1,
    });
    assert!(
        connect_control(flip_opts).await.is_err(),
        "clipboard capability flip on resumed session must be rejected"
    );

    let no_cap = connect(addr, cid.clone(), sid.host_id(), None).await;
    assert!(matches!(
        no_cap.next_stream1().await,
        Some(Stream1Message::Snapshot(_))
    ));
    let no_cap_session = no_cap.server_hello().session_id;
    assert!(!server.clipboard_session_connected(&cid.host_id(), no_cap_session));
    server.publish_clipboard_to(&cid.host_id(), clip_offer());
    let unexpected = tokio::time::timeout(Duration::from_millis(150), no_cap.next_stream1()).await;
    assert!(
        unexpected.is_err(),
        "non-capable connection must not receive offer"
    );
    server.shutdown().await;
}
