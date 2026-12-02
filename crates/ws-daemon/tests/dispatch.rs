//! 端到端分发测试：真实 ws-core server/client + fake DDC/power + 真实 DaemonService。

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use ws_core::HostId;
use ws_core::client::{ConnectOptions, Stream1Message, connect_control};
use ws_core::identity::Identity;
use ws_core::server::{ServerHandle, serve};
use ws_core::tls::TrustStore;
use ws_daemon::display::{DdcBackend, DdcError, DisplayInfo, VcpValue};
use ws_daemon::rpc::display::DisplayService;
use ws_daemon::service::{DaemonService, HandleSlot, PowerControl, TrustManager};
use ws_daemon::sunshine::pairing::PairingCoordinator;
use ws_daemon::sunshine::{HostError, Sunshine, SunshineHost, SunshinePaths};
use ws_proto::wire::event::EventBody;
use ws_proto::wire::hello::Resume;
use ws_proto::wire::ids::EdidHash;
use ws_proto::wire::rpc::*;

const HASH: &str = "xmi27a1-9a5e19b758511d6b";

struct FakeDdc {
    reads: StdMutex<u32>,
    writes: StdMutex<u32>,
    current: StdMutex<u16>,
    entries: StdMutex<Vec<DisplayInfo>>,
    fail: StdMutex<bool>,
}

impl FakeDdc {
    fn new() -> Self {
        Self {
            reads: StdMutex::new(0),
            writes: StdMutex::new(0),
            current: StdMutex::new(10),
            entries: StdMutex::new(vec![DisplayInfo {
                platform_id: "p1".into(),
                edid_hash: Some(HASH.into()),
                uuid: Some("u1".into()),
                name: None,
                connector: Some("HDMI".into()),
                hpd: Some(true),
                is_main: Some(true),
                is_virtual: false,
                ours: false,
                ddc_capable: true,
                ddc_note: None,
            }]),
            fail: StdMutex::new(false),
        }
    }

    fn set_fail(&self, fail: bool) {
        *self.fail.lock().unwrap() = fail;
    }
}

impl DdcBackend for FakeDdc {
    fn list(&self) -> Result<Vec<DisplayInfo>, DdcError> {
        if *self.fail.lock().unwrap() {
            return Err(DdcError::InvalidReply);
        }
        Ok(self.entries.lock().unwrap().clone())
    }
    fn read_vcp(&self, _hash: &str, _code: u8) -> Result<VcpValue, DdcError> {
        *self.reads.lock().unwrap() += 1;
        Ok(VcpValue {
            value: *self.current.lock().unwrap(),
            max: 100,
        })
    }
    fn write_vcp(&self, _hash: &str, _code: u8, value: u16) -> Result<(), DdcError> {
        *self.writes.lock().unwrap() += 1;
        *self.current.lock().unwrap() = value;
        Ok(())
    }
}

#[derive(Default)]
struct FakePower {
    sleeps: StdMutex<u32>,
    wakes: StdMutex<u32>,
}

impl PowerControl for FakePower {
    fn display_sleep(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            *self.sleeps.lock().unwrap() += 1;
            Ok(())
        })
    }
    fn display_wake(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            *self.wakes.lock().unwrap() += 1;
            Ok(())
        })
    }
}

struct DummyHost;
impl SunshineHost for DummyHost {
    fn verify_install(
        &self,
    ) -> Result<ws_daemon::sunshine::install::InstallInfo, ws_daemon::sunshine::install::InstallError>
    {
        Err(ws_daemon::sunshine::install::InstallError::InvalidInstall(
            "none in tests".into(),
        ))
    }
    fn set_credentials(
        &self,
        _credentials: &ws_daemon::sunshine::creds::AdminCredentials,
    ) -> Result<(), HostError> {
        Err(HostError::Process("no creds in tests".into()))
    }
    fn restart(&self) -> Result<(), HostError> {
        Err(HostError::Process("no restart in tests".into()))
    }
}

struct Fixture {
    #[allow(dead_code)]
    server: Arc<ServerHandle>,
    #[allow(dead_code)]
    handle_slot: Arc<HandleSlot>,
    trust_manager: Arc<TrustManager>,
    ddc: Arc<FakeDdc>,
    power: Arc<FakePower>,
    addr: SocketAddr,
    server_identity: Identity,
    service: Arc<DaemonService<DummyHost>>,
    cooldown: Duration,
    _tmp: tempfile::TempDir,
}

async fn fixture(cooldown: Duration, allow_sleep: bool) -> Fixture {
    fixture_inner(cooldown, allow_sleep, false).await
}

async fn fixture_with_ddc_failure(cooldown: Duration, allow_sleep: bool) -> Fixture {
    fixture_inner(cooldown, allow_sleep, true).await
}

async fn fixture_inner(cooldown: Duration, allow_sleep: bool, ddc_fail: bool) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let server_identity = Identity::generate().unwrap();
    let own_host = server_identity.host_id();
    let trust_file = tmp.path().join("trust.toml");
    let store = ws_daemon::trust::TrustStore::load(&trust_file).unwrap();
    let tls = TrustStore::new(vec![]);
    let handle_slot = HandleSlot::new();
    let trust_manager = Arc::new(TrustManager::new(store, tls, handle_slot.clone()));
    let ddc = Arc::new(FakeDdc::new());
    if ddc_fail {
        ddc.set_fail(true);
    }
    let power = Arc::new(FakePower::default());
    let displays = Arc::new(DisplayService::new(ddc.clone(), own_host.to_string()));
    let sunshine = Arc::new(Sunshine::new(
        SunshinePaths::with_dirs(tmp.path().join("sc"), tmp.path().join("ss")),
        Arc::new(DummyHost),
    ));
    let cfg_text = format!(
        "[network]\nlisten = [\"127.0.0.1:7443\"]\n[sunshine]\nmanage = false\nrelease_channel = \"prerelease\"\nadmin_url = \"https://127.0.0.1:47990\"\nexpected_team_id = \"F8XQ7XCN2R\"\nenforce = {{ origin_web_ui_allowed = \"pc\", lan_encryption_mode = 2, wan_encryption_mode = 2 }}\n[power]\nallow_remote_display_sleep = {allow_sleep}\n"
    );
    let cfg = ws_daemon::config::parse_daemon_config(&cfg_text).unwrap();
    let service = Arc::new(DaemonService::new(
        displays,
        power.clone(),
        sunshine,
        #[cfg(target_os = "macos")]
        None,
        cfg.clone(),
        own_host,
        handle_slot.clone(),
        trust_manager.clone(),
        PairingCoordinator::new(Duration::from_millis(100)),
    ));
    service.prime_display_cache().await;
    let server = serve(
        ws_core::server::ServerConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            identity: server_identity.clone(),
            trust: trust_manager.tls(),
            capabilities: vec![],
            session: ws_core::server::SessionParams {
                max_lease_ttl: Duration::from_secs(60),
                ..Default::default()
            },
            limits: Default::default(),
        },
        service.clone(),
    )
    .await
    .unwrap();
    let server = Arc::new(server);
    handle_slot.set(server.clone());
    let addr = server.local_addrs()[0];
    Fixture {
        server,
        handle_slot,
        trust_manager,
        ddc,
        power,
        addr,
        server_identity,
        service,
        cooldown,
        _tmp: tmp,
    }
}

struct Client {
    identity: Identity,
    host_id: HostId,
    _tmp: tempfile::TempDir,
}

async fn new_client() -> Client {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("id.pem");
    let identity = Identity::load_or_create(&path).unwrap();
    let host_id = identity.host_id();
    Client {
        identity,
        host_id,
        _tmp: tmp,
    }
}

async fn connect(fx: &Fixture, client: &Client) -> ws_core::client::ControlClient {
    connect_control(ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    ))
    .await
    .expect("connect")
}

async fn trust(fx: &Fixture, client: &Client) {
    fx.trust_manager
        .add_client(&client.host_id.to_string(), "test")
        .await
        .unwrap();
}

fn set_vcp_call(fx: &Fixture, hash: &str, value: u16) -> RpcCall {
    RpcCall::DisplaySetVcp(SetVcpParams {
        edid_hash: EdidHash::new(hash),
        code: 0x60,
        value,
        expected_owner: fx.server_identity.host_id().to_string(),
        switch_cooldown_s: Some(fx.cooldown.as_secs() as u32),
    })
}

// (1) CAS mismatch ⇒ cas_mismatch，零总线读写。
#[tokio::test]
async fn cas_mismatch_no_bus_io() {
    let fx = fixture(Duration::from_secs(4), false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let call = RpcCall::DisplaySetVcp(SetVcpParams {
        edid_hash: EdidHash::new(HASH),
        code: 0x60,
        value: 17,
        expected_owner: "other-host".into(),
        switch_cooldown_s: None,
    });
    let err = conn.call(call, Delivery::AtLeastOnce).await.unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!("expected remote error");
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::CasMismatch);
    assert_eq!(*fx.ddc.reads.lock().unwrap(), 0);
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 0);
}

// (2) 不同值写入 ⇒ 1 write；立刻第二次不同值 ⇒ cooldown_active。
#[tokio::test]
async fn write_then_cooldown() {
    let fx = fixture(Duration::from_secs(1), false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    conn.call(set_vcp_call(&fx, HASH, 17), Delivery::AtLeastOnce)
        .await
        .unwrap();
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 1);
    let err = conn
        .call(set_vcp_call(&fx, HASH, 18), Delivery::AtLeastOnce)
        .await
        .unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!("expected remote error");
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::CooldownActive);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    conn.call(set_vcp_call(&fx, HASH, 18), Delivery::AtLeastOnce)
        .await
        .unwrap();
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 2);
}

// (3) 同值 ⇒ ok、零写、不启动冷却（立刻不同值可写）。
#[tokio::test]
async fn same_value_no_write_no_cooldown() {
    let fx = fixture(Duration::from_secs(60), false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    conn.call(set_vcp_call(&fx, HASH, 10), Delivery::AtLeastOnce)
        .await
        .unwrap();
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 0);
    conn.call(set_vcp_call(&fx, HASH, 20), Delivery::AtLeastOnce)
        .await
        .unwrap();
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 1);
}

// (4) 同一 request_id 顺序两次 + 并发两次 ⇒ 恰好 1 次 fake 写、响应一致。
#[tokio::test]
async fn request_id_dedup() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = Arc::new(connect(&fx, &client).await);
    let call = set_vcp_call(&fx, HASH, 42);
    let request_id = ws_proto::wire::ids::RequestId::from(rand::random::<[u8; 16]>());
    let req = || Request {
        request_id,
        delivery: Delivery::AtLeastOnce,
        call: call.clone(),
    };
    let r1 = conn.send_request(req()).await.unwrap();
    let r2 = conn.send_request(req()).await.unwrap();
    assert_eq!(r1, r2);
    // 并发路径：ws-core client 的 pending 表按 request_id 分发（每连接一个槽），
    // 同一连接并发同 id 会互相覆盖；因此并发经同一会话的第二条控制连接发送。
    let session_id = conn.server_hello().session_id;
    let mut opts = ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    );
    opts.resume = Some(Resume {
        session_id,
        last_event_seq: 0,
    });
    let conn2 = connect_control(opts).await.unwrap();
    assert_eq!(conn2.server_hello().session_id, session_id);
    let c1 = conn.clone();
    let (a, b) = tokio::join!(
        async move { c1.send_request(req()).await.unwrap() },
        async move { conn2.send_request(req()).await.unwrap() },
    );
    assert_eq!(a, r1);
    assert_eq!(b, r1);
    assert_eq!(*fx.ddc.writes.lock().unwrap(), 1);
}

// (5) 不受信任的身份 ⇒ connect 失败。
#[tokio::test]
async fn untrusted_rejected() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    let result = connect_control(ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    ))
    .await;
    assert!(result.is_err());
}

// (6) trust remove ⇒ 现有连接立刻断开、重连失败；add ⇒ 新身份可连。
#[tokio::test]
async fn trust_remove_drops_connection() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    conn.call(
        RpcCall::SessionPing(SessionPingParams {}),
        Delivery::AtLeastOnce,
    )
    .await
    .unwrap();
    fx.trust_manager
        .remove(&client.host_id.to_string())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), conn.closed())
        .await
        .expect("connection should close promptly");
    let result = connect_control(ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    ))
    .await;
    assert!(result.is_err());
    // 重新添加 ⇒ 又能连。
    trust(&fx, &client).await;
    connect(&fx, &client).await;
}

// (7) 原始 trust.add_client 文本经 QUIC ⇒ unknown_method。
#[tokio::test]
async fn raw_trust_method_unknown() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let err = conn
        .call(
            RpcCall::Unknown {
                method: "trust.add_client".into(),
                params: None,
            },
            Delivery::AtLeastOnce,
        )
        .await
        .unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!("expected remote error");
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::UnknownMethod);
}

// (8) display_sleep 关闭 ⇒ not_supported 且 power 未动；wake ⇒ ok 1 次；custom_hook ⇒ unknown_hook。
#[tokio::test]
async fn exec_action_rules() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let err = conn
        .call(
            RpcCall::PolicyExecAction(ExecActionParams {
                action: PowerAction::DisplaySleep,
                hook_name: None,
            }),
            Delivery::AtLeastOnce,
        )
        .await
        .unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!()
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::NotSupported);
    assert!(w.message.contains("allow_remote_display_sleep"));
    assert_eq!(*fx.power.sleeps.lock().unwrap(), 0);
    conn.call(
        RpcCall::PolicyExecAction(ExecActionParams {
            action: PowerAction::DisplayWake,
            hook_name: None,
        }),
        Delivery::AtLeastOnce,
    )
    .await
    .unwrap();
    assert_eq!(*fx.power.wakes.lock().unwrap(), 1);
    let err = conn
        .call(
            RpcCall::PolicyExecAction(ExecActionParams {
                action: PowerAction::CustomHook,
                hook_name: Some("x".into()),
            }),
            Delivery::AtMostOnce,
        )
        .await
        .unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!()
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::UnknownHook);
}

// (9) lease ttl 300ms 后停 ⇒ health degraded；续租 ⇒ healthy。
#[tokio::test]
async fn lease_health_events() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let mut rx = conn.take_stream1().await.expect("stream1");
    // 等快照先过去。
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, Stream1Message::Snapshot(_)));
    conn.send_lease(Duration::from_millis(300)).await.unwrap();
    let mut saw_degraded = false;
    let mut saw_healthy = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline && !(saw_degraded && saw_healthy) {
        let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        let Ok(Some(Stream1Message::Event(event))) = msg else {
            continue;
        };
        if let EventBody::HealthChanged(h) = &event.body {
            match h.status {
                ws_proto::wire::event::HealthStatus::Degraded => {
                    saw_degraded = true;
                    // 续租 ⇒ healthy。
                    conn.send_lease(Duration::from_millis(2000)).await.unwrap();
                }
                ws_proto::wire::event::HealthStatus::Healthy => saw_healthy = true,
                _ => {}
            }
        }
    }
    assert!(saw_degraded, "expected degraded health event");
    assert!(saw_healthy, "expected healthy health event");
}

// (10) resume：重放缺失事件；last_event_seq 超前 ⇒ SnapshotRequired + 快照。
#[tokio::test]
async fn resume_replay_and_snapshot() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let session_id = conn.server_hello().session_id;
    let mut rx = conn.take_stream1().await.unwrap();
    // 等快照，然后收一个事件（租约过期）。
    let _ = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
    conn.send_lease(Duration::from_millis(200)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await; // 过期触发 degraded
    let mut last_seq = 0u64;
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
        match msg {
            Stream1Message::Event(e) => last_seq = e.seq,
            Stream1Message::Snapshot(s) => last_seq = s.seq,
        }
    }
    assert!(last_seq > 0);
    drop(rx);
    conn.close();
    tokio::time::sleep(Duration::from_millis(200)).await;
    // 断线期间再产生事件：改显示器列表并触发 refresh。
    fx.ddc.entries.lock().unwrap()[0].hpd = Some(false);
    let _ = fx.service.refresh_displays().await;
    // resume ⇒ Replayed + 缺失事件按序到达。
    let mut opts = ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    );
    opts.resume = Some(Resume {
        session_id,
        last_event_seq: last_seq,
    });
    let conn2 = connect_control(opts).await.unwrap();
    assert_eq!(
        conn2.server_hello().resume_result,
        ws_proto::wire::hello::ResumeResult::Replayed
    );
    let mut rx2 = conn2.take_stream1().await.unwrap();
    // 重放必须恰好是 last_seq+1..=current 按序到达。
    let mut expected = last_seq + 1;
    let mut replayed = Vec::new();
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(500), rx2.recv()).await {
        match msg {
            Stream1Message::Event(e) => {
                replayed.push(e.seq);
                if replayed.len() >= 2 {
                    break;
                }
            }
            Stream1Message::Snapshot(_) => panic!("replay must not contain a snapshot"),
        }
    }
    assert!(!replayed.is_empty(), "expected at least one replayed event");
    for seq in &replayed {
        assert_eq!(
            *seq, expected,
            "replayed events must be exactly last_seq+1.. in order"
        );
        expected += 1;
    }
    conn2.close();
    tokio::time::sleep(Duration::from_millis(200)).await;
    // last_event_seq 超前 ⇒ SnapshotRequired。
    let mut opts = ConnectOptions::new(
        fx.addr,
        client.identity.clone(),
        fx.server_identity.host_id(),
    );
    opts.resume = Some(Resume {
        session_id,
        last_event_seq: last_seq + 10_000,
    });
    let conn3 = connect_control(opts).await.unwrap();
    assert_eq!(
        conn3.server_hello().resume_result,
        ws_proto::wire::hello::ResumeResult::SnapshotRequired
    );
    let mut rx3 = conn3.take_stream1().await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), rx3.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, Stream1Message::Snapshot(_)));
}

// (11) fake DDC 列表变化后 display.list ⇒ display_changed + owner_changed。
#[tokio::test]
async fn display_changed_events() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let mut rx = conn.take_stream1().await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await; // snapshot
    fx.ddc.entries.lock().unwrap()[0].hpd = Some(false);
    conn.call(
        RpcCall::DisplayList(DisplayListParams {}),
        Delivery::AtLeastOnce,
    )
    .await
    .unwrap();
    let mut saw_display = false;
    let mut saw_owner = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !(saw_display && saw_owner) {
        let msg = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await;
        let Ok(Some(Stream1Message::Event(e))) = msg else {
            continue;
        };
        match &e.body {
            EventBody::DisplayChanged(d) => {
                assert!(!d.displays.is_empty());
                saw_display = true;
            }
            EventBody::OwnerChanged(o) => {
                assert_eq!(o.edid_hash.as_str(), HASH);
                saw_owner = true;
            }
            _ => {}
        }
    }
    assert!(
        saw_display && saw_owner,
        "display={saw_display} owner={saw_owner}"
    );
}

// (12) 快照解码为 H 描述的形状。
#[tokio::test]
async fn snapshot_shape() {
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    // master_state 在快照生成时读取：先在第一条连接上报，再用新会话连接取快照。
    let conn0 = connect(&fx, &client).await;
    conn0
        .call(
            RpcCall::PolicyReportMasterState(ReportMasterStateParams {
                state: MasterState::Idle,
            }),
            Delivery::AtLeastOnce,
        )
        .await
        .unwrap();
    conn0.close();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let conn = connect(&fx, &client).await;
    let mut rx = conn.take_stream1().await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let Stream1Message::Snapshot(snap) = first else {
        panic!("expected snapshot first");
    };
    let bytes = snap.state.as_bytes();
    let mut d = minicbor::Decoder::new(bytes);
    let len = d.map().unwrap().expect("definite map");
    let mut keys = std::collections::HashMap::new();
    for _ in 0..len {
        let key = d.str().unwrap().to_owned();
        keys.insert(key.clone(), format!("{:?}", d.datatype().unwrap()));
        // 解析关键字段值。
        match key.as_str() {
            "displays" => {
                let n = d.array().unwrap().expect("array");
                assert_eq!(n, 1, "cached display present");
                for _ in 0..n {
                    d.skip().unwrap();
                }
            }
            "lease" => {
                let v = d.str().unwrap().to_owned();
                keys.insert("lease_value".into(), v);
            }
            "master_state" => {
                let v = d.str().unwrap().to_owned();
                keys.insert("master_value".into(), v);
            }
            _ => {
                d.skip().unwrap();
            }
        }
    }
    assert!(keys.contains_key("displays"));
    assert!(keys.contains_key("health"));
    assert_eq!(keys.get("lease_value").map(String::as_str), Some("none"));
    assert_eq!(keys.get("master_value").map(String::as_str), Some("idle"));
}

// (13) trust remove 清除被撤销 host 的租约：degraded 恢复 healthy，迟到的回调不再计入。
#[tokio::test]
async fn trust_remove_clears_lease_and_restores_health() {
    use ws_core::server::ServiceHandler;
    let fx = fixture(Duration::ZERO, false).await;
    let a = new_client().await;
    let b = new_client().await;
    trust(&fx, &a).await;
    trust(&fx, &b).await;
    let conn_a = connect(&fx, &a).await;
    let conn_b = connect(&fx, &b).await;
    let mut rx = conn_a.take_stream1().await.expect("stream1");
    // 排掉 A 的快照；B 的快照不需要管。
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, Stream1Message::Snapshot(_)));

    // A 长租，B 短租后停 ⇒ degraded。
    conn_a.send_lease(Duration::from_secs(10)).await.unwrap();
    conn_b.send_lease(Duration::from_millis(300)).await.unwrap();
    let mut saw_degraded = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline && !saw_degraded {
        if let Ok(Some(Stream1Message::Event(event))) =
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
            && let EventBody::HealthChanged(h) = &event.body
            && h.status == ws_proto::wire::event::HealthStatus::Degraded
        {
            saw_degraded = true;
        }
    }
    assert!(saw_degraded, "expected degraded after B's lease expires");

    // trust remove B ⇒ 2 s 内 healthy "presence lease removed"。
    fx.trust_manager
        .remove(&b.host_id.to_string())
        .await
        .unwrap();
    let mut recovered: Option<String> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && recovered.is_none() {
        if let Ok(Some(Stream1Message::Event(event))) =
            tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            && let EventBody::HealthChanged(h) = &event.body
            && h.status == ws_proto::wire::event::HealthStatus::Healthy
        {
            recovered = h.message.clone();
        }
    }
    assert_eq!(
        recovered.as_deref(),
        Some("presence lease removed"),
        "trust remove must restore health"
    );

    // 迟到的 B 回调被忽略：500 ms 内无 health_changed。
    let peer_b = ws_core::server::PeerInfo {
        host_id: b.host_id,
        remote_addr: "192.0.2.1:9999".parse().unwrap(),
        session_id: ws_proto::wire::ids::SessionId::from([9u8; 16]),
        connection_id: 999,
        clipboard_capable: false,
    };
    ServiceHandler::on_lease(&*fx.service, &peer_b, Duration::from_millis(300));
    ServiceHandler::on_lease_expired(&*fx.service, &peer_b);
    let mut unexpected = false;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Stream1Message::Event(event))) =
            tokio::time::timeout(Duration::from_millis(150), rx.recv()).await
            && let EventBody::HealthChanged(_) = &event.body
        {
            unexpected = true;
        }
    }
    assert!(
        !unexpected,
        "late callbacks for revoked host must be ignored"
    );

    // A 自身的翻转仍然工作：短租停 ⇒ degraded；续租 ⇒ healthy。
    conn_a.send_lease(Duration::from_millis(300)).await.unwrap();
    let mut saw_degraded2 = false;
    let mut saw_healthy2 = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline && !(saw_degraded2 && saw_healthy2) {
        if let Ok(Some(Stream1Message::Event(event))) =
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
            && let EventBody::HealthChanged(h) = &event.body
        {
            match h.status {
                ws_proto::wire::event::HealthStatus::Degraded => {
                    saw_degraded2 = true;
                    conn_a.send_lease(Duration::from_secs(2)).await.unwrap();
                }
                ws_proto::wire::event::HealthStatus::Healthy => saw_healthy2 = true,
                _ => {}
            }
        }
    }
    assert!(saw_degraded2, "A expiry must degrade");
    assert!(saw_healthy2, "A renewal must recover");
}

// (C2 #4) capture: None 时 ensure_capture_target ⇒ not_supported（macOS）。
#[cfg(target_os = "macos")]
#[tokio::test]
async fn ensure_capture_target_without_controller_is_not_supported() {
    let fx = fixture(Duration::from_secs(4), false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let err = conn
        .call(
            RpcCall::DisplayEnsureCaptureTarget(EnsureCaptureTargetParams {
                target: CaptureTarget::Virtual,
            }),
            Delivery::AtLeastOnce,
        )
        .await
        .unwrap_err();
    let ws_core::client::CallError::Remote(w) = err else {
        panic!("expected remote error");
    };
    assert_eq!(w.code, ws_proto::error_code::ErrorCode::NotSupported);
}

fn snapshot_keys(state: &ws_proto::RawCbor) -> Vec<String> {
    let mut d = minicbor::Decoder::new(state.as_bytes());
    let len = d.map().unwrap().unwrap();
    let mut keys = Vec::new();
    for _ in 0..len {
        keys.push(d.str().unwrap().to_owned());
        let _ = d.skip();
    }
    keys
}

// (15) 基线枚举失败 ⇒ 快照省略 displays；恢复后 display.list Ok 且 display_changed 到达。
#[tokio::test]
async fn displays_omitted_until_first_successful_enumeration() {
    let fx = fixture_with_ddc_failure(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    let mut rx = conn.take_stream1().await.expect("stream1");
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let Stream1Message::Snapshot(snap) = first else {
        panic!("first message must be snapshot");
    };
    let keys = snapshot_keys(&snap.state);
    assert!(
        !keys.iter().any(|k| k == "displays"),
        "failed baseline must omit displays, got keys {keys:?}"
    );

    // DDC 恢复 ⇒ display.list 成功，display_changed 到达。
    fx.ddc.set_fail(false);
    let out = conn
        .call(
            RpcCall::DisplayList(DisplayListParams {}),
            Delivery::AtLeastOnce,
        )
        .await
        .unwrap();
    assert!(matches!(out, RpcResult::DisplayList(_)));
    let mut saw_display_changed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline && !saw_display_changed {
        if let Ok(Some(Stream1Message::Event(event))) =
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
            && matches!(event.body, EventBody::DisplayChanged(_))
        {
            saw_display_changed = true;
        }
    }
    assert!(saw_display_changed, "display_changed must follow recovery");
}

// (review-2 #2) trust remove 后迟到的 report_master_state 不得写回主控状态。
#[tokio::test]
async fn revoked_peer_late_report_master_state_does_not_repopulate() {
    use ws_core::server::ServiceHandler;
    let fx = fixture(Duration::ZERO, false).await;
    let client = new_client().await;
    trust(&fx, &client).await;
    let conn = connect(&fx, &client).await;
    conn.call(
        RpcCall::PolicyReportMasterState(ReportMasterStateParams {
            state: MasterState::Sleeping,
        }),
        Delivery::AtLeastOnce,
    )
    .await
    .unwrap();
    fx.trust_manager
        .remove(&client.host_id.to_string())
        .await
        .unwrap();

    // 模拟撤销后迟到的已派发 RPC。
    let peer = ws_core::server::PeerInfo {
        host_id: client.host_id,
        remote_addr: "192.0.2.1:9999".parse().unwrap(),
        session_id: ws_proto::wire::ids::SessionId::from([7u8; 16]),
        connection_id: 777,
        clipboard_capable: false,
    };
    let _ = ServiceHandler::handle(
        &*fx.service,
        &peer,
        RpcCall::PolicyReportMasterState(ReportMasterStateParams {
            state: MasterState::Sleeping,
        }),
    )
    .await;

    // 重新信任并连接：未再次上报前，首份快照不得出现旧的 master_state。
    trust(&fx, &client).await;
    let conn2 = connect(&fx, &client).await;
    let mut rx = conn2.take_stream1().await.expect("stream1");
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let Stream1Message::Snapshot(snap) = first else {
        panic!("expected snapshot");
    };
    let keys = snapshot_keys(&snap.state);
    assert!(
        !keys.iter().any(|k| k == "master_state"),
        "revoked peer's late report_master_state must not survive re-trust, got keys {keys:?}"
    );
}
