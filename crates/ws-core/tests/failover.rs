mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::*;
use ws_core::channel::{
    ChannelConfig, ChannelParams, EndpointSpec, ManualEnvironment, SwitchReason, spawn_channel,
};
use ws_core::identity::Identity;
use ws_core::server::{ServerConfig, serve};
use ws_core::tls::TrustStore;
use ws_proto::wire::Capability;
use ws_proto::wire::rpc::{Delivery, RpcCall, SetVcpParams};

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

struct Fixture {
    server: ws_core::server::ServerHandle,
    handler: Arc<TestHandler>,
    proxies: Vec<UdpProxy>,
    env: Arc<ManualEnvironment>,
    client_id: Identity,
    server_id: Identity,
}

async fn fixture(delay: Duration) -> Fixture {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let cfg = ServerConfig {
        listen: vec![loopback(), loopback(), loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let handler = Arc::new(TestHandler {
        delay,
        ..Default::default()
    });
    let server = serve(cfg, handler.clone()).await.unwrap();
    let mut proxies = Vec::new();
    for addr in server.local_addrs() {
        proxies.push(UdpProxy::new(addr).await);
    }
    Fixture {
        server,
        handler,
        proxies,
        env: Arc::new(ManualEnvironment::new()),
        client_id,
        server_id,
    }
}

fn channel(
    f: &Fixture,
) -> (
    ws_core::channel::ChannelHandle,
    tokio::sync::mpsc::Receiver<ws_core::channel::ChannelEvent>,
) {
    let endpoints = f
        .proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: (i == 0).then(|| "dep".to_owned()),
            bind: None,
        })
        .collect();
    spawn_channel(ChannelConfig {
        identity: f.client_id.clone(),
        peer: f.server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env: f.env.clone(),
    })
}

async fn wait_active_standby(
    handle: &ws_core::channel::ChannelHandle,
    active: usize,
    standby: usize,
) {
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        {
            let s = rx.borrow();
            if s.active == Some(active) && s.standby == Some(standby) {
                return;
            }
        }
        if Instant::now() > deadline {
            panic!(
                "status did not reach active={active} standby={standby}: {:?}",
                rx.borrow()
            );
        }
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
}

async fn wait_switch(
    handle: &ws_core::channel::ChannelHandle,
    to: usize,
) -> (SwitchReason, Duration, Instant) {
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = {
            let s = rx.borrow();
            s.last_switch
                .clone()
                .filter(|sw| sw.to == to && s.active == Some(to))
                .map(|sw| (sw.reason, sw.at))
        };
        if let Some((reason, at)) = now {
            return (reason, Duration::ZERO, at);
        }
        if Instant::now() > deadline {
            panic!("no switch to {to}: {:?}", rx.borrow());
        }
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
}

#[tokio::test]
async fn failover_silent_drop_within_3s() {
    let f = fixture(Duration::ZERO).await;
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let t0 = Instant::now();
    f.proxies[0].drop_packets();
    let (reason, _, at) = wait_switch(&handle, 1).await;
    let elapsed = at - t0;
    println!(
        "failover scenario=silent_drop elapsed_ms={}",
        elapsed.as_millis()
    );
    assert_eq!(reason, SwitchReason::Liveness);
    assert!(elapsed <= Duration::from_secs(3), "elapsed {elapsed:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn failover_endpoint_closed_within_3s() {
    let f = fixture(Duration::ZERO).await;
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    // 在途 at_least_once 必须跨切换成功（旧连接的 Closed 被忽略）。
    let inflight = {
        let h = handle.clone();
        tokio::spawn(async move {
            h.call(
                RpcCall::DisplaySetVcp(SetVcpParams {
                    edid_hash: "x".into(),
                    code: 0x10,
                    value: 50,
                    expected_owner: "owner".into(),
                    switch_cooldown_s: None,
                }),
                Delivery::AtLeastOnce,
            )
            .await
        })
    };
    let t0 = Instant::now();
    assert!(f.server.close_listener(f.server.local_addrs()[0]));
    let (reason, _, at) = wait_switch(&handle, 1).await;
    let out = inflight.await.expect("inflight task");
    assert!(out.is_ok(), "inflight at_least_once failed: {out:?}");
    let elapsed = at - t0;
    println!(
        "failover scenario=endpoint_closed elapsed_ms={}",
        elapsed.as_millis()
    );
    assert_eq!(reason, SwitchReason::ConnectionLost);
    assert!(elapsed <= Duration::from_secs(3), "elapsed {elapsed:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn staggered_connect_uses_first_success() {
    let f = fixture(Duration::ZERO).await;
    f.proxies[0].drop_packets();
    let (handle, _events) = channel(&f);
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if rx.borrow().active == Some(1) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "active did not become ep1: {:?}",
            rx.borrow()
        );
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn failover_via_host_down_within_3s() {
    let f = fixture(Duration::ZERO).await;
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let t0 = Instant::now();
    f.env.set_host_up("dep", false);
    let (reason, _, at) = wait_switch(&handle, 1).await;
    let elapsed = at - t0;
    println!(
        "failover scenario=via_host_down elapsed_ms={}",
        elapsed.as_millis()
    );
    assert_eq!(reason, SwitchReason::BlockedByDependency);
    assert!(elapsed <= Duration::from_secs(3), "elapsed {elapsed:?}");
    assert!(handle.status().borrow().endpoints[0].blocked_by_dependency);
    handle.shutdown().await;
    f.server.shutdown().await;
}

// PR 自动审查 #1：主备经同一 via_host 同时失效时，第三端点必须接任并承载 RPC。
#[tokio::test]
async fn failover_via_host_down_both_to_third_endpoint_within_3s() {
    let f = fixture(Duration::ZERO).await;
    let endpoints = f
        .proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: (i < 2).then(|| "dep".to_owned()),
            bind: None,
        })
        .collect();
    let (handle, _events) = channel_params(&f, ChannelParams::default(), endpoints);
    wait_active_standby(&handle, 0, 1).await;
    // C 建连成功后因不够优先被 on_connected 关闭、回到 Idle：
    // 第三条连接已被接受，且在线连接回落到主备两条。
    wait_until(|| {
        let s = f.server.stats();
        s.connections_accepted == 3 && s.live_connections == 2
    })
    .await;
    let t0 = Instant::now();
    f.env.set_host_up("dep", false);
    let (_, _, at) = wait_switch(&handle, 2).await;
    let elapsed = at - t0;
    println!(
        "failover scenario=via_host_down_both elapsed_ms={}",
        elapsed.as_millis()
    );
    assert!(elapsed <= Duration::from_secs(3), "elapsed {elapsed:?}");
    {
        let s = handle.status();
        let s = s.borrow();
        assert!(s.endpoints[0].blocked_by_dependency);
        assert!(s.endpoints[1].blocked_by_dependency);
    }
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        handle.call(set_vcp_call(), Delivery::AtLeastOnce),
    )
    .await;
    assert!(matches!(out, Ok(Ok(_))), "rpc via third endpoint: {out:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn failover_egress_down_within_300ms() {
    let f = fixture(Duration::ZERO).await;
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let t0 = Instant::now();
    f.env.set_egress(
        f.proxies[0].addr,
        ws_core::channel::Egress::NotReachableFromHere,
    );
    let (reason, _, at) = wait_switch(&handle, 1).await;
    let elapsed = at - t0;
    println!(
        "failover scenario=egress_down elapsed_ms={}",
        elapsed.as_millis()
    );
    assert_eq!(reason, SwitchReason::EgressDown);
    assert!(elapsed <= Duration::from_millis(300), "elapsed {elapsed:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn not_reachable_endpoint_is_skipped() {
    let f = fixture(Duration::ZERO).await;
    f.env.set_egress(
        f.proxies[2].addr,
        ws_core::channel::Egress::NotReachableFromHere,
    );
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.proxies[2].packet_count(), 0);
    assert!(handle.status().borrow().endpoints[2].not_reachable_from_here);
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn failover_inflight_at_least_once_executes_once() {
    let f = fixture(Duration::from_millis(500)).await;
    let (handle, _events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let call = RpcCall::DisplaySetVcp(SetVcpParams {
        edid_hash: "x".into(),
        code: 0x10,
        value: 1,
        expected_owner: "owner".into(),
        switch_cooldown_s: None,
    });
    let pending = tokio::spawn({
        let handle = handle.clone();
        async move { handle.call(call, Delivery::AtLeastOnce).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.proxies[0].drop_packets();
    let (reason, _, _) = wait_switch(&handle, 1).await;
    assert_eq!(reason, SwitchReason::Liveness);
    let result = tokio::time::timeout(Duration::from_secs(4), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        result,
        ws_proto::wire::rpc::RpcResult::DisplaySetVcp(_)
    ));
    assert_eq!(
        f.handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn slow_rpc_does_not_trigger_failover() {
    let f = fixture(Duration::from_secs(5)).await;
    let (handle, _e) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let before = handle.status().borrow().switches;
    let out = handle
        .call(
            RpcCall::DisplaySetVcp(SetVcpParams {
                edid_hash: "x".into(),
                code: 0x10,
                value: 50,
                expected_owner: "owner".into(),
                switch_cooldown_s: None,
            }),
            Delivery::AtLeastOnce,
        )
        .await;
    assert!(out.is_ok(), "slow rpc failed: {out:?}");
    assert_eq!(
        handle.status().borrow().switches,
        before,
        "slow rpc triggered failover"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn concurrent_calls_on_one_connection() {
    let f = fixture(Duration::from_millis(1500)).await;
    let (handle, _e) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    // 先发慢的 set_vcp，后发快的 host_info；快的应先返回。
    let slow = {
        let h = handle.clone();
        tokio::spawn(async move {
            h.call(
                RpcCall::DisplaySetVcp(SetVcpParams {
                    edid_hash: "x".into(),
                    code: 0x10,
                    value: 50,
                    expected_owner: "owner".into(),
                    switch_cooldown_s: None,
                }),
                Delivery::AtLeastOnce,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t_fast = Instant::now();
    let fast = handle
        .call(
            RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
            Delivery::AtLeastOnce,
        )
        .await;
    let fast_elapsed = t_fast.elapsed();
    assert!(fast.is_ok(), "fast call failed: {fast:?}");
    assert!(
        fast_elapsed < Duration::from_millis(1200),
        "fast call blocked behind slow: {fast_elapsed:?}"
    );
    assert!(slow.await.expect("slow task").is_ok());
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn channel_uses_single_session() {
    // 300ms 代理延迟让错峰握手真正重叠，验证 Hello 串行化只建一个会话。
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let cfg = ServerConfig {
        listen: vec![loopback(), loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let handler = Arc::new(TestHandler::default());
    let server = serve(cfg, handler).await.unwrap();
    let mut proxies = Vec::new();
    for addr in server.local_addrs() {
        proxies.push(UdpProxy::new_with_delay(addr, Duration::from_millis(300)).await);
    }
    let endpoints = proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: None,
            bind: None,
        })
        .collect();
    let (handle, _e) = spawn_channel(ChannelConfig {
        identity: client_id,
        peer: server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env: Arc::new(ManualEnvironment::new()),
    });
    wait_active_standby(&handle, 0, 1).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let stats = server.stats();
    assert_eq!(
        stats.sessions, 1,
        "expected single session, got {}",
        stats.sessions
    );
    assert!(handle.status().borrow().session_id.is_some());
    handle.shutdown().await;
    server.shutdown().await;
}

#[tokio::test]
async fn at_most_once_lost_response_yields_unknown_outcome_without_retry() {
    let handler = Arc::new(TestHandler {
        delay: Duration::from_millis(1500),
        ..Default::default()
    });
    let f = fixture_with(handler.clone()).await;
    let (handle, _e) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    let before = f
        .handler
        .executions
        .load(std::sync::atomic::Ordering::Relaxed);
    let h2 = handle.clone();
    let call = tokio::spawn(async move { h2.call(set_vcp(), Delivery::AtMostOnce).await });
    // 等请求到达 handler，再只丢回包方向：请求已执行，仅响应丢失。
    wait_until(|| {
        f.handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed)
            == before + 1
    })
    .await;
    f.proxies[0].drop_inbound();
    let out = tokio::time::timeout(Duration::from_secs(8), call)
        .await
        .expect("call within 8s")
        .expect("call task");
    assert!(
        matches!(out, Err(ws_core::client::CallError::UnknownOutcome)),
        "expected UnknownOutcome, got {out:?}"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = f
        .handler
        .executions
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        after,
        before + 1,
        "at_most_once must not be retried: {before} -> {after}"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn events_in_order_across_failover() {
    use ws_proto::wire::event::{EventBody, HealthChanged};
    let f = fixture(Duration::ZERO).await;
    let (handle, mut events) = channel(&f);
    wait_active_standby(&handle, 0, 1).await;
    // 前奏事件，随后静默 active 触发切换，切换后继续 publish。
    for _ in 0..5 {
        f.server.publish(EventBody::HealthChanged(HealthChanged {
            status: ws_proto::wire::event::HealthStatus::Healthy,
            message: None,
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f.proxies[0].drop_packets();
    for _ in 0..150 {
        f.server.publish(EventBody::HealthChanged(HealthChanged {
            status: ws_proto::wire::event::HealthStatus::Healthy,
            message: None,
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        if handle.status().borrow().active == Some(1)
            && handle
                .status()
                .borrow()
                .last_switch
                .as_ref()
                .is_some_and(|sw| sw.reason != SwitchReason::Initial)
        {
            // 切换完成后继续发一段。
            for _ in 0..20 {
                f.server.publish(EventBody::HealthChanged(HealthChanged {
                    status: ws_proto::wire::event::HealthStatus::Healthy,
                    message: None,
                }));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            break;
        }
    }
    let mut last = 0u64;
    let mut count = 0u32;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(400), events.recv()).await {
        if let ws_core::channel::ChannelEvent::Event(e) = ev {
            if last != 0 {
                assert_eq!(
                    e.seq,
                    last + 1,
                    "gap or duplicate at seq {} after {}",
                    e.seq,
                    last
                );
            }
            last = e.seq;
            count += 1;
        }
    }
    assert!(count > 10, "too few events received: {count}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn promotion_requires_k3_and_8s_and_no_flap() {
    let f = fixture(Duration::ZERO).await;
    // ep0 先静默，Active = ep1。
    f.proxies[0].drop_packets();
    let (handle, _e) = channel(&f);
    wait_active_standby(&handle, 1, 2).await;
    let initial = handle.status().borrow().clone();
    let base_switches = initial.switches;
    let last_switch_at = initial
        .last_switch
        .clone()
        .map(|s| s.at)
        .unwrap_or_else(Instant::now);
    // ep0 抖动 1.5s 通 / 2s 断，约 12s：通窗口小于 K 次连续成功所需的 2s 连续可达，
    // 断窗口避开 QUIC 重传恰好落在边界。期间不得切换，streak 不得达到 3。
    let flap_max = {
        let rx = handle.status();
        tokio::spawn(async move {
            let mut max = 0u32;
            let deadline = Instant::now() + Duration::from_secs(13);
            while Instant::now() < deadline {
                max = max.max(rx.borrow().probe_streak);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            max
        })
    };
    let flap_start = Instant::now();
    while flap_start.elapsed() < Duration::from_secs(12) {
        f.proxies[0].restore();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        f.proxies[0].drop_packets();
        tokio::time::sleep(Duration::from_millis(2000)).await;
        let s = handle.status().borrow().clone();
        assert_eq!(
            s.switches, base_switches,
            "flap caused switch: {:?}",
            s.last_switch
        );
        assert_eq!(s.active, Some(1), "flap changed active");
    }
    // 末尾保持下行 2.5s：确保在途探测超时、连续计数清零，再进入稳定期。
    f.proxies[0].drop_packets();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let s = handle.status().borrow().clone();
    assert_eq!(
        s.switches, base_switches,
        "flap caused switch at end: {:?}",
        s.last_switch
    );
    let flap_max_streak = flap_max.await.unwrap_or(0);
    assert!(
        flap_max_streak < 3,
        "streak reached {flap_max_streak} during flap"
    );
    // ep0 稳定，等待升档。
    f.proxies[0].restore();
    let (reason, _, at) = wait_switch(&handle, 0).await;
    assert_eq!(reason, SwitchReason::Promote);
    let record = handle
        .status()
        .borrow()
        .last_switch
        .clone()
        .expect("switch record");
    assert!(
        record.probe_streak >= 3,
        "promotion without k3 probes: streak {}",
        record.probe_streak
    );
    let since_last = at - last_switch_at;
    println!(
        "promotion elapsed_since_last_switch_ms={} streak={}",
        since_last.as_millis(),
        record.probe_streak
    );
    assert!(
        since_last >= Duration::from_secs(8),
        "cooldown violated: {since_last:?}"
    );
    // 升档后 5s 内不再切换。
    let after = handle.status().borrow().switches;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        handle.status().borrow().switches,
        after,
        "switch after promotion"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

fn channel_custom(
    f: &Fixture,
    all_via_host: bool,
    rpc_timeout: Duration,
) -> (
    ws_core::channel::ChannelHandle,
    tokio::sync::mpsc::Receiver<ws_core::channel::ChannelEvent>,
) {
    let endpoints = f
        .proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: (all_via_host || i == 0).then(|| "dep".to_owned()),
            bind: None,
        })
        .collect();
    spawn_channel(ChannelConfig {
        identity: f.client_id.clone(),
        peer: f.server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams {
            rpc_timeout,
            ..ChannelParams::default()
        },
        env: f.env.clone(),
    })
}

fn set_vcp_call() -> RpcCall {
    RpcCall::DisplaySetVcp(SetVcpParams {
        edid_hash: "x".into(),
        code: 0x10,
        value: 50,
        expected_owner: "owner".into(),
        switch_cooldown_s: None,
    })
}

async fn wait_disconnected(handle: &ws_core::channel::ChannelHandle) {
    use ws_core::channel::ChannelState;
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if rx.borrow().state == ChannelState::Disconnected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "state did not reach Disconnected: {:?}",
            rx.borrow()
        );
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
}

#[tokio::test]
async fn call_without_route_returns_no_route() {
    use ws_core::channel::Egress;
    use ws_core::client::CallError;
    use ws_proto::error_code::ErrorCode;
    // 全部端点 NotReachableFromHere。
    let f = fixture(Duration::ZERO).await;
    for p in &f.proxies {
        f.env.set_egress(p.addr, Egress::NotReachableFromHere);
    }
    let (handle, _events) = channel_custom(&f, false, Duration::from_millis(1500));
    wait_disconnected(&handle).await;
    let err = handle
        .call(set_vcp_call(), Delivery::AtLeastOnce)
        .await
        .expect_err("call must fail");
    assert!(
        matches!(err, CallError::NoRoute(ErrorCode::NotReachableFromHere)),
        "expected NoRoute(NotReachableFromHere), got {err:?}"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
    // 全部端点被依赖主机阻断。
    let f2 = fixture(Duration::ZERO).await;
    f2.env.set_host_up("dep", false);
    let (handle2, _events2) = channel_custom(&f2, true, Duration::from_millis(1500));
    wait_disconnected(&handle2).await;
    let err2 = handle2
        .call(set_vcp_call(), Delivery::AtLeastOnce)
        .await
        .expect_err("call must fail");
    assert!(
        matches!(err2, CallError::NoRoute(ErrorCode::BlockedByDependency)),
        "expected NoRoute(BlockedByDependency), got {err2:?}"
    );
    handle2.shutdown().await;
    f2.server.shutdown().await;
}

async fn wait_new_session(
    handle: &ws_core::channel::ChannelHandle,
    old: ws_proto::wire::ids::SessionId,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let rx = handle.status();
    loop {
        {
            let s = rx.borrow();
            if s.active.is_some() && s.session_id.is_some() && s.session_id != Some(old) {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "no reconnection with new session: {:?}",
            handle.status().borrow()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn expect_snapshot_then_event(
    events: &mut tokio::sync::mpsc::Receiver<ws_core::channel::ChannelEvent>,
    server: &ws_core::server::ServerHandle,
) {
    use ws_core::channel::ChannelEvent;
    use ws_proto::wire::event::{EventBody, HealthChanged, HealthStatus};
    let mut got_snapshot = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
        if matches!(ev, ChannelEvent::Snapshot(_)) {
            got_snapshot = true;
            break;
        }
    }
    assert!(got_snapshot, "no snapshot after re-adoption");
    server.publish(EventBody::HealthChanged(HealthChanged {
        status: HealthStatus::Healthy,
        message: None,
    }));
    let mut got_event = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await {
        if matches!(ev, ChannelEvent::Event(_)) {
            got_event = true;
            break;
        }
    }
    assert!(got_event, "no event after re-adoption");
}

#[tokio::test]
async fn reconnects_after_server_restart() {
    // 同端口重绑即证据：shutdown 确实释放了监听 socket（真实 daemon 重启仍绑 7443）。
    // 残余风险：释放出的端口在 ephemeral 范围内，本测试二进制里并发的 port-0 bind
    // 可能在 ≤5ms 的探测-重绑窗口内抢占它，此时测试失败，但不是产品缺陷。
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let listen = vec![loopback(), loopback(), loopback()];
    let cfg0 = ServerConfig {
        listen: listen.clone(),
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let server = serve(cfg0, Arc::new(TestHandler::default())).await.unwrap();
    let mut proxies = Vec::new();
    for addr in server.local_addrs() {
        proxies.push(UdpProxy::new(addr).await);
    }
    let env = Arc::new(ManualEnvironment::new());
    let endpoints = proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: None,
            bind: None,
        })
        .collect();
    let (handle, mut events) = spawn_channel(ChannelConfig {
        identity: client_id.clone(),
        peer: server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env,
    });
    wait_active_standby(&handle, 0, 1).await;
    let old_session = handle.status().borrow().session_id.expect("session");
    let addrs = server.local_addrs();
    // 重绑窗口期阻断 client 流量：否则 client 重连的 Initial 会在半绑定的新 endpoint
    // 里留下握手状态，干扰后续绑定尝试。
    for pr in &proxies {
        pr.drop_packets();
    }
    server.shutdown().await;
    let cfg = ServerConfig {
        listen: addrs,
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    // 等旧 endpoint 的 socket 全部释放后再一次性 serve，避免半绑定尝试
    // 自身的僵尸 endpoint 与后续重试相互干扰。
    let bind_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if cfg
            .listen
            .iter()
            .all(|a| std::net::UdpSocket::bind(a).is_ok())
        {
            break;
        }
        assert!(
            Instant::now() < bind_deadline,
            "old server ports still bound after 20s"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let server2 = serve(cfg.clone(), Arc::new(TestHandler::default()))
        .await
        .expect("rebind serve");
    for pr in &proxies {
        pr.restore();
    }
    wait_new_session(&handle, old_session).await;
    expect_snapshot_then_event(&mut events, &server2).await;
    handle.shutdown().await;
    server2.shutdown().await;
}

#[tokio::test]
async fn reconnects_after_session_expired() {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let cfg = ServerConfig {
        listen: vec![loopback(), loopback(), loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: ws_core::server::SessionParams {
            retention: Duration::from_millis(500),
            ..Default::default()
        },
        limits: Default::default(),
    };
    let server = serve(cfg, Arc::new(TestHandler::default())).await.unwrap();
    let mut proxies = Vec::new();
    for addr in server.local_addrs() {
        proxies.push(UdpProxy::new(addr).await);
    }
    let env = Arc::new(ManualEnvironment::new());
    let endpoints = proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: None,
            bind: None,
        })
        .collect();
    let (handle, mut events) = spawn_channel(ChannelConfig {
        identity: client_id.clone(),
        peer: server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env,
    });
    wait_active_standby(&handle, 0, 1).await;
    let old_session = handle.status().borrow().session_id.expect("session");
    // 只丢 server->client：client 的 close 帧到达 server，会话脱附后按短 retention 过期。
    for p in &proxies {
        p.drop_inbound();
    }
    tokio::time::sleep(Duration::from_secs(6)).await;
    for p in &proxies {
        p.restore_inbound();
    }
    wait_new_session(&handle, old_session).await;
    expect_snapshot_then_event(&mut events, &server).await;
    handle.shutdown().await;
    server.shutdown().await;
}

// ---- review-1 #2-#8 channel/client tests ----

fn set_vcp() -> RpcCall {
    RpcCall::DisplaySetVcp(SetVcpParams {
        edid_hash: "x".into(),
        code: 0x10,
        value: 50,
        expected_owner: "owner".into(),
        switch_cooldown_s: None,
    })
}

async fn fixture_with(handler: Arc<TestHandler>) -> Fixture {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let cfg = ServerConfig {
        listen: vec![loopback(), loopback(), loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let server = serve(cfg, handler.clone()).await.unwrap();
    let mut proxies = Vec::new();
    for addr in server.local_addrs() {
        proxies.push(UdpProxy::new(addr).await);
    }
    Fixture {
        server,
        handler,
        proxies,
        env: Arc::new(ManualEnvironment::new()),
        client_id,
        server_id,
    }
}

fn channel_params(
    f: &Fixture,
    params: ChannelParams,
    endpoints: Vec<EndpointSpec>,
) -> (
    ws_core::channel::ChannelHandle,
    tokio::sync::mpsc::Receiver<ws_core::channel::ChannelEvent>,
) {
    spawn_channel(ChannelConfig {
        identity: f.client_id.clone(),
        peer: f.server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params,
        env: f.env.clone(),
    })
}

fn default_endpoints(f: &Fixture) -> Vec<EndpointSpec> {
    f.proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: (i == 0).then(|| "dep".to_owned()),
            bind: None,
        })
        .collect()
}

async fn wait_active(handle: &ws_core::channel::ChannelHandle, active: usize) {
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if rx.borrow().active == Some(active) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no active {active}: {:?}",
            rx.borrow()
        );
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
}

#[tokio::test]
async fn standby_inflight_resent_after_promoted_conn_closes() {
    for delivery in [Delivery::AtLeastOnce, Delivery::AtMostOnce] {
        let handler = Arc::new(TestHandler {
            delay: Duration::from_secs(4),
            ..Default::default()
        });
        let f = fixture_with(handler.clone()).await;
        let params = ChannelParams {
            probe_interval: Duration::from_millis(200),
            promote_cooldown: Duration::from_secs(1),
            ..Default::default()
        };
        let eps = default_endpoints(&f);
        // ep0 先不可达：ep1 成为 Active。
        f.env
            .set_egress(eps[0].addr, ws_core::channel::Egress::NotReachableFromHere);
        let (handle, _events) = channel_params(&f, params, eps);
        wait_active(&handle, 1).await;
        // 在 ep1 上发起调用（已进入 handler，延迟 4s）。
        let h2 = handle.clone();
        let call = tokio::spawn(async move { h2.call(set_vcp(), delivery).await });
        wait_until(|| {
            handler
                .executions
                .load(std::sync::atomic::Ordering::Relaxed)
                == 1
        })
        .await;
        // ep0 恢复可达，等待升档到 ep0。
        f.env.set_egress(
            f.proxies[0].addr,
            ws_core::channel::Egress::Interface {
                name: "manual".into(),
                kind: ws_proto::config::hosts::LinkKind::Wired,
            },
        );
        let (reason, _, _) = wait_switch(&handle, 0).await;
        assert_eq!(reason, SwitchReason::Promote);
        // 关闭旧连接（ep1，现为 Standby）的服务端监听。
        assert!(f.server.close_listener(f.server.local_addrs()[1]));
        let out = tokio::time::timeout(Duration::from_secs(8), call)
            .await
            .expect("call within 8s")
            .expect("call task");
        match delivery {
            Delivery::AtLeastOnce => {
                assert!(
                    out.is_ok(),
                    "at_least_once must be resent and succeed: {out:?}"
                );
                assert_eq!(
                    handler
                        .executions
                        .load(std::sync::atomic::Ordering::Relaxed),
                    1,
                    "server dedup: exactly one execution"
                );
            }
            _ => {
                assert!(
                    matches!(out, Err(ws_core::client::CallError::UnknownOutcome)),
                    "at_most_once must end UnknownOutcome: {out:?}"
                );
            }
        }
        handle.shutdown().await;
        f.server.shutdown().await;
    }
}

// #3a: 基线快照之前，Standby 的事件不得抢先交付。
#[tokio::test]
async fn standby_events_not_delivered_before_baseline_snapshot() {
    let handler = Arc::new(TestHandler {
        first_snapshot_delay: Duration::from_millis(1500),
        ..Default::default()
    });
    let f = fixture_with(handler).await;
    let (handle, mut events) = channel(&f);
    // 等会话建立（Hello 完成但快照未生成）。
    wait_until(|| f.server.stats().sessions == 1).await;
    use ws_proto::wire::event::{EventBody, HealthChanged, HealthStatus};
    f.server.publish(EventBody::HealthChanged(HealthChanged {
        status: HealthStatus::Healthy,
        message: None,
    }));
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("first event within 5s")
        .expect("channel open");
    assert!(
        matches!(first, ws_core::channel::ChannelEvent::Snapshot(_)),
        "first delivery must be the snapshot, got {first:?}"
    );
    let second = tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("second event within 3s")
        .expect("channel open");
    match second {
        ws_core::channel::ChannelEvent::Event(e) => assert_eq!(e.seq, 1),
        other => panic!("expected Event seq 1, got {other:?}"),
    }
    // Standby 最终挂接。
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if rx.borrow().standby.is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "no standby attached");
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #3b: 基线前首连接断开：不得用 (S,0) 恢复，必须重新拿快照。
#[tokio::test]
async fn first_conn_lost_before_baseline_gets_fresh_snapshot() {
    let handler = Arc::new(TestHandler {
        first_snapshot_delay: Duration::from_secs(2),
        ..Default::default()
    });
    let f = fixture_with(handler).await;
    let (handle, mut events) = channel(&f);
    wait_until(|| f.server.stats().sessions == 1).await;
    f.server.disconnect_peer(&f.client_id.host_id());
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("snapshot within 5s")
        .expect("channel open");
    assert!(
        matches!(first, ws_core::channel::ChannelEvent::Snapshot(_)),
        "must get fresh snapshot, got {first:?}"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #4: Stream 1 异常结束按连接失效处理，触发重连与重同步。
#[tokio::test]
async fn stream1_failure_reconnects_and_resyncs() {
    let handler = Arc::new(TestHandler {
        first_snapshot_invalid: true,
        ..Default::default()
    });
    let f = fixture_with(handler).await;
    let (handle, mut events) = channel(&f);
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("valid snapshot within 5s")
        .expect("channel open");
    assert!(
        matches!(first, ws_core::channel::ChannelEvent::Snapshot(_)),
        "must eventually get valid snapshot, got {first:?}"
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #5: 接任 Active 的 Standby 不得按旧 last_rx 立即判死。
// 场景针对「Active 存续期间后建的 Standby」：on_timer 以 standby_keep_alive（5s）
// 建连，其 last_rx 在接任时可能已陈旧超过 liveness_timeout（3s）。
#[tokio::test]
async fn promoted_standby_not_killed_by_stale_last_rx() {
    let f = fixture(Duration::ZERO).await;
    let eps = vec![
        EndpointSpec {
            id: "ep0".into(),
            priority: 0,
            addr: f.proxies[0].addr,
            via_host: None,
            bind: None,
        },
        EndpointSpec {
            id: "ep1".into(),
            priority: 1,
            addr: f.proxies[1].addr,
            via_host: None,
            bind: None,
        },
    ];
    // ep1 先不可达：只有 ep0 建连；ep1 之后作为 Standby 以 5s keep-alive 后建。
    f.env
        .set_egress(eps[1].addr, ws_core::channel::Egress::NotReachableFromHere);
    let (handle, _events) = channel_params(&f, ChannelParams::default(), eps);
    wait_active(&handle, 0).await;
    f.env.set_egress(
        f.proxies[1].addr,
        ws_core::channel::Egress::Interface {
            name: "manual".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        },
    );
    wait_active_standby(&handle, 0, 1).await;
    // Standby keep-alive 5s：睡 3.5s 后其 last_rx 约 3.5s 前，超过 3s 存活窗口。
    tokio::time::sleep(Duration::from_millis(3500)).await;
    f.env.set_egress(
        f.proxies[0].addr,
        ws_core::channel::Egress::NotReachableFromHere,
    );
    let (reason, _, _) = wait_switch(&handle, 1).await;
    assert_eq!(reason, SwitchReason::EgressDown);
    let switches = handle.status().borrow().switches;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let s = handle.status().borrow().clone();
    assert_eq!(
        s.switches, switches,
        "no further switch: {:?}",
        s.last_switch
    );
    assert_eq!(s.active, Some(1));
    assert_eq!(
        s.last_switch.map(|sw| sw.reason),
        Some(SwitchReason::EgressDown)
    );
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #6: 仅网卡名变化（仍可达）：关闭旧连接后按 Idle 立即重连。
#[tokio::test]
async fn egress_interface_change_reconnects_single_endpoint() {
    let f = fixture(Duration::ZERO).await;
    let eps = vec![EndpointSpec {
        id: "ep0".into(),
        priority: 0,
        addr: f.proxies[0].addr,
        via_host: None,
        bind: None,
    }];
    let (handle, _events) = channel_params(&f, ChannelParams::default(), eps);
    wait_active(&handle, 0).await;
    let before = handle.status().borrow().switches;
    f.env.set_egress(
        f.proxies[0].addr,
        ws_core::channel::Egress::Interface {
            name: "other".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        },
    );
    // 必须发生一次新的切换（断开重连以 Initial 计入）才算真的重连。
    let mut rx = handle.status();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        {
            let st = rx.borrow();
            if st.switches > before && st.active == Some(0) {
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "no reconnect switch happened: {:?}",
            rx.borrow()
        );
        tokio::time::timeout(Duration::from_millis(100), rx.changed())
            .await
            .ok();
    }
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        handle.call(
            RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
            Delivery::AtLeastOnce,
        ),
    )
    .await
    .expect("call within 5s");
    assert!(out.is_ok(), "call must succeed after reconnect: {out:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #7: 无消费者的 deadline 不得让 actor 忙转。
struct CountLayer {
    count: Arc<std::sync::atomic::AtomicUsize>,
    target: &'static str,
}
impl<S> tracing_subscriber::layer::Layer<S> for CountLayer
where
    S: tracing::Subscriber,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() == self.target {
            self.count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[tokio::test]
async fn idle_timer_does_not_spin() {
    use tracing_subscriber::layer::SubscriberExt;
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let layer = CountLayer {
        count: count.clone(),
        target: "ws_core::channel::timer",
    };
    let subscriber = tracing_subscriber::registry().with(layer);
    // 场景 a：死端点（socket 绑定但不读）+ 一个活端点。
    let f = fixture(Duration::ZERO).await;
    let dead_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dead_addr = dead_sock.local_addr().unwrap();
    let params = ChannelParams {
        connect_timeout: Duration::from_millis(500),
        ..Default::default()
    };
    let eps = vec![
        EndpointSpec {
            id: "ep0".into(),
            priority: 0,
            addr: dead_addr,
            via_host: None,
            bind: None,
        },
        EndpointSpec {
            id: "ep1".into(),
            priority: 1,
            addr: f.proxies[0].addr,
            via_host: None,
            bind: None,
        },
    ];
    let handle;
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        let (h, _e) = channel_params(&f, params.clone(), eps);
        handle = h;
        wait_active(&handle, 1).await;
        // 等 ep0 出现连接超时错误，再标记不可达留下 stale next_attempt。
        wait_until(|| handle.status().borrow().endpoints[0].last_error.is_some()).await;
        f.env
            .set_egress(dead_addr, ws_core::channel::Egress::NotReachableFromHere);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        count.store(0, std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let a = count.load(std::sync::atomic::Ordering::Relaxed);
        println!("timer wakeups scenario a: {a}");
        assert!(a <= 30, "timer spun: {a} wakeups in 3s");
        handle.shutdown().await;
        drop(dead_sock);
    }

    // 场景 b：更好的 Standby 探测超时后无 deadline。
    let count2 = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let layer2 = CountLayer {
        count: count2.clone(),
        target: "ws_core::channel::timer",
    };
    let subscriber2 = tracing_subscriber::registry().with(layer2);
    {
        let _guard = tracing::subscriber::set_default(subscriber2);
        let f2 = fixture(Duration::ZERO).await;
        let eps2 = default_endpoints(&f2);
        f2.env
            .set_egress(eps2[0].addr, ws_core::channel::Egress::NotReachableFromHere);
        let (h2, _e2) = channel_params(&f2, params, eps2);
        wait_active(&h2, 1).await;
        f2.env.set_egress(
            f2.proxies[0].addr,
            ws_core::channel::Egress::Interface {
                name: "manual".into(),
                kind: ws_proto::config::hosts::LinkKind::Wired,
            },
        );
        wait_active_standby(&h2, 1, 0).await;
        f2.proxies[0].drop_packets();
        tokio::time::sleep(Duration::from_millis(500)).await;
        count2.store(0, std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let b = count2.load(std::sync::atomic::Ordering::Relaxed);
        println!("timer wakeups scenario b: {b}");
        assert!(b <= 30, "timer spun: {b} wakeups in 3s");
        h2.shutdown().await;
        f2.server.shutdown().await;
    }
    f.server.shutdown().await;
}

// #8a: 超时的调用不得之后再发送；permit 随实际在途工作走。
#[tokio::test]
async fn timed_out_calls_are_not_sent_later() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let handler = Arc::new(TestHandler {
        gate: Some(gate.clone()),
        ..Default::default()
    });
    let f = fixture_with(handler.clone()).await;
    let params = ChannelParams {
        rpc_timeout: Duration::from_millis(500),
        ..Default::default()
    };
    let eps = default_endpoints(&f);
    let (handle, _e) = channel_params(&f, params, eps);
    wait_active(&handle, 0).await;
    // 32 个并发 AtLeastOnce：占满 channel 在途上限，全部超时。
    let mut first = Vec::new();
    for _ in 0..32 {
        let h = handle.clone();
        first.push(tokio::spawn(async move {
            h.call(set_vcp(), Delivery::AtLeastOnce).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    // 8 个后续：拿不到 channel permit，排队等待后超时。
    let mut second = Vec::new();
    for _ in 0..8 {
        let h = handle.clone();
        second.push(tokio::spawn(async move {
            h.call(set_vcp(), Delivery::AtLeastOnce).await
        }));
    }
    for t in first {
        let _ = t.await;
    }
    for t in second {
        let _ = t.await;
    }
    gate.add_permits(64);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let executions = handler
        .executions
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(executions, 32, "stale tasks must not send: {executions}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #1: 挂接前被放弃的握手不得楔死会话（baseline 永不到达）。
#[tokio::test]
async fn abandoned_hello_does_not_wedge_session() {
    use support::FakeServer;
    use ws_core::channel::Egress;
    use ws_proto::wire::ids::SessionId;

    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut fake = FakeServer::start(&server_id, client_id.host_id(), None).await;
    let env = Arc::new(ManualEnvironment::new());
    let endpoints = vec![EndpointSpec {
        id: "ep0".into(),
        priority: 0,
        addr: fake.addr,
        via_host: None,
        bind: None,
    }];
    let (handle, mut events) = spawn_channel(ChannelConfig {
        identity: client_id.clone(),
        peer: server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env: env.clone(),
    });
    // 第一次尝试：Hello 到了但不回复；出口断开使 actor 跳过该槽位。
    let mut c1 = fake
        .next(Duration::from_secs(5))
        .await
        .expect("first hello");
    env.set_egress(fake.addr, Egress::NotReachableFromHere);
    wait_until(|| handle.status().borrow().endpoints[0].not_reachable_from_here).await;
    // Hello 此刻才成功：actor 应丢弃这条 stale 连接并解除会话楔死。
    c1.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    tokio::time::timeout(Duration::from_secs(2), c1.conn.closed())
        .await
        .expect("stale client must be closed within 2s");
    env.set_egress(
        fake.addr,
        Egress::Interface {
            name: "manual".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        },
    );
    // 第二次尝试必须是全新 Hello（无 resume），回复后信道必须激活并交付快照。
    let mut c2 = fake
        .next(Duration::from_secs(5))
        .await
        .expect("second hello must arrive");
    assert!(
        c2.hello.resume.is_none(),
        "second hello must not carry resume"
    );
    c2.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    wait_active(&handle, 0).await;
    let snap = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match events.recv().await {
                Some(ws_core::channel::ChannelEvent::Snapshot(s)) => break s,
                Some(_) => continue,
                None => panic!("event channel closed"),
            }
        }
    })
    .await;
    assert!(snap.is_ok(), "snapshot must be delivered within 3s");
    handle.shutdown().await;
}

// #3: 无 Active 期间被取消的调用不得在恢复后补发执行。
#[tokio::test]
async fn cancelled_channel_calls_are_not_executed_later() {
    use ws_core::channel::Egress;

    let f = fixture(Duration::ZERO).await;
    // 先把全部出口标记不可达，再建信道。
    for p in &f.proxies {
        f.env.set_egress(p.addr, Egress::NotReachableFromHere);
    }
    let (handle, _events) = channel(&f);
    for _ in 0..40 {
        let _ = tokio::time::timeout(
            Duration::from_millis(20),
            handle.call(
                RpcCall::DisplaySetVcp(SetVcpParams {
                    edid_hash: "x".into(),
                    code: 0x10,
                    value: 50,
                    expected_owner: "owner".into(),
                    switch_cooldown_s: None,
                }),
                Delivery::AtLeastOnce,
            ),
        )
        .await;
    }
    // 恢复 ep0 出口，等激活。
    f.env.set_egress(
        f.proxies[0].addr,
        Egress::Interface {
            name: "manual".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        },
    );
    wait_active(&handle, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        f.handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "cancelled calls must never execute"
    );
    // 剪除的条目必须归还许可：新调用能成功。
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        handle.call(
            RpcCall::DisplaySetVcp(SetVcpParams {
                edid_hash: "x".into(),
                code: 0x10,
                value: 50,
                expected_owner: "owner".into(),
                switch_cooldown_s: None,
            }),
            Delivery::AtLeastOnce,
        ),
    )
    .await;
    assert!(matches!(out, Ok(Ok(_))), "fresh call must succeed: {out:?}");
    handle.shutdown().await;
    f.server.shutdown().await;
}

// #13: 环境 watch 关闭后 actor 不得忙转。
struct ClosedWatchEnv;

impl ws_core::channel::NetEnvironment for ClosedWatchEnv {
    fn egress(&self, _remote: SocketAddr) -> ws_core::channel::Egress {
        ws_core::channel::Egress::Interface {
            name: "manual".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        }
    }
    fn host_up(&self, _host: &str) -> bool {
        true
    }
    fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        let (tx, rx) = tokio::sync::watch::channel(0u64);
        drop(tx);
        rx
    }
}

#[tokio::test]
async fn closed_env_watch_does_not_spin() {
    use tracing_subscriber::layer::SubscriberExt;
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let layer = CountLayer {
        count: count.clone(),
        target: "ws_core::channel::loop",
    };
    let subscriber = tracing_subscriber::registry().with(layer);
    let f = fixture(Duration::ZERO).await;
    let endpoints = vec![EndpointSpec {
        id: "ep0".into(),
        priority: 0,
        addr: f.proxies[0].addr,
        via_host: None,
        bind: None,
    }];
    let handle;
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        let (h, _e) = spawn_channel(ChannelConfig {
            identity: f.client_id.clone(),
            peer: f.server_id.host_id(),
            endpoints,
            capabilities: vec![],
            params: ChannelParams::default(),
            env: Arc::new(ClosedWatchEnv),
        });
        handle = h;
        wait_active(&handle, 0).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        count.store(0, std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let n = count.load(std::sync::atomic::Ordering::Relaxed);
        println!("actor wakeups with closed env watch: {n}");
        assert!(n <= 50, "actor must not spin on closed env watch: {n}");
        handle.shutdown().await;
    }
    f.server.shutdown().await;
}

// #3: 被放弃的迟到 Hello 不得让其他端点撞进 "session baseline pending" 退避。
#[tokio::test]
async fn stale_hello_does_not_back_off_other_endpoint() {
    use support::FakeServer;
    use ws_core::channel::Egress;
    use ws_proto::wire::ids::SessionId;

    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let mut fake_a = FakeServer::start(&server_id, client_id.host_id(), None).await;
    let mut fake_b = FakeServer::start(&server_id, client_id.host_id(), None).await;
    let env = Arc::new(ManualEnvironment::new());
    // B 先不可达。
    env.set_egress(fake_b.addr, Egress::NotReachableFromHere);
    let endpoints = vec![
        EndpointSpec {
            id: "ep0".into(),
            priority: 0,
            addr: fake_a.addr,
            via_host: None,
            bind: None,
        },
        EndpointSpec {
            id: "ep1".into(),
            priority: 1,
            addr: fake_b.addr,
            via_host: None,
            bind: None,
        },
    ];
    let (handle, mut events) = spawn_channel(ChannelConfig {
        identity: client_id.clone(),
        peer: server_id.host_id(),
        endpoints,
        capabilities: vec![],
        params: ChannelParams::default(),
        env: env.clone(),
    });
    // A 的 Hello 到达但不回复。
    let mut c1 = fake_a
        .next(Duration::from_secs(5))
        .await
        .expect("first hello on A");
    // A 出口断开：actor 跳过该槽位。
    env.set_egress(fake_a.addr, Egress::NotReachableFromHere);
    wait_until(|| handle.status().borrow().endpoints[0].not_reachable_from_here).await;
    // B 恢复：QUIC 建连完成后停在 Hello 锁上。
    env.set_egress(
        fake_b.addr,
        Egress::Interface {
            name: "manual".into(),
            kind: ws_proto::config::hosts::LinkKind::Wired,
        },
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    // 此刻 A 的迟到 Hello 才成功。
    c1.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    // B 必须在 700ms 内发出全新 Hello（无 resume、无退避）。
    let c2 = fake_b.next(Duration::from_millis(700)).await;
    let mut c2 = c2.expect("B hello must arrive within 700ms without backoff");
    assert!(c2.hello.resume.is_none(), "B hello must not carry resume");
    c2.reply_hello(SessionId::from(rand::random::<[u8; 16]>()))
        .await;
    wait_active(&handle, 1).await;
    let snap = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match events.recv().await {
                Some(ws_core::channel::ChannelEvent::Snapshot(s)) => break s,
                Some(_) => continue,
                None => panic!("event channel closed"),
            }
        }
    })
    .await;
    assert!(snap.is_ok(), "snapshot must be delivered within 3s");
    handle.shutdown().await;
}

// ---- R3 Batch 3A: update_endpoints / force_endpoint / shutdown LeaseDisarm / 20x 模拟雷电插拔 ----

#[tokio::test]
async fn update_endpoints_keeps_unaffected_active_and_closes_removed() {
    let f = fixture(Duration::ZERO).await;
    let ep0 = EndpointSpec {
        id: "ep0".into(),
        priority: 0,
        addr: f.proxies[0].addr,
        via_host: None,
        bind: None,
    };
    let ep1 = EndpointSpec {
        id: "ep1".into(),
        priority: 1,
        addr: f.proxies[1].addr,
        via_host: None,
        bind: None,
    };
    let ep2 = EndpointSpec {
        id: "ep2".into(),
        priority: 2,
        addr: f.proxies[2].addr,
        via_host: None,
        bind: None,
    };
    let (handle, _events) =
        channel_params(&f, ChannelParams::default(), vec![ep0.clone(), ep1.clone()]);
    wait_active_standby(&handle, 0, 1).await;
    wait_until(|| f.server.stats().live_connections == 2).await;

    let session_before = handle.status().borrow().session_id;
    let switches_before = handle.status().borrow().switches;

    // 保留 ep0、移除 ep1、新增 ep2：ep0 必须保持 Active 不中断，ep1 被干净关闭，ep2 补建 Standby。
    handle
        .update_endpoints(vec![ep0.clone(), ep2.clone()])
        .await
        .expect("update_endpoints");
    wait_active_standby(&handle, 0, 1).await;
    wait_until(|| f.server.stats().live_connections == 2).await;
    {
        let st = handle.status();
        let st = st.borrow();
        assert_eq!(st.active_endpoint_id(), Some("ep0"));
        assert_eq!(st.standby_endpoint_id(), Some("ep2"));
        assert_eq!(st.session_id, session_before);
        assert_eq!(
            st.switches, switches_before,
            "unaffected Active ep0 must not switch"
        );
    }
    assert!(
        handle
            .call(
                RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
                Delivery::AtLeastOnce
            )
            .await
            .is_ok()
    );

    // 移除当前 Active ep0，仅留 ep2：必须立即切换到 ep2 且原连接关闭（live_connections == 1）。
    handle
        .update_endpoints(vec![ep2.clone()])
        .await
        .expect("remove active ep0");
    wait_until(|| {
        let st = handle.status();
        let st = st.borrow();
        st.active_endpoint_id() == Some("ep2") && st.standby.is_none()
    })
    .await;
    assert_eq!(
        handle
            .status()
            .borrow()
            .last_switch
            .as_ref()
            .map(|s| s.reason),
        Some(SwitchReason::ConfigChanged)
    );
    wait_until(|| f.server.stats().live_connections == 1).await;
    assert!(
        handle
            .call(
                RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
                Delivery::AtLeastOnce
            )
            .await
            .is_ok()
    );

    handle.shutdown().await;
    wait_until(|| f.server.stats().live_connections == 0).await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn force_endpoint_switches_blocks_autopromote_clears_and_rejects_unknown() {
    use ws_core::channel::ForceEndpointError;

    let f = fixture(Duration::ZERO).await;
    let params = ChannelParams {
        probe_interval: Duration::from_millis(100),
        promote_k: 2,
        promote_cooldown: Duration::from_millis(200),
        connect_stagger: Duration::from_millis(50),
        ..ChannelParams::default()
    };
    let endpoints = f
        .proxies
        .iter()
        .enumerate()
        .map(|(i, p)| EndpointSpec {
            id: format!("ep{i}"),
            priority: i as u32,
            addr: p.addr,
            via_host: None,
            bind: None,
        })
        .collect();
    let (handle, _events) = channel_params(&f, params, endpoints);
    wait_active_standby(&handle, 0, 1).await;

    // 1. 不存在的端点 id 返回明确错误且无任何副作用。
    let switches_before = handle.status().borrow().switches;
    let err = handle
        .force_endpoint(Some("missing-ep".into()))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ForceEndpointError::UnknownEndpoint("missing-ep".into())
    );
    {
        let st = handle.status();
        let st = st.borrow();
        assert_eq!(st.active_endpoint_id(), Some("ep0"));
        assert_eq!(st.forced_endpoint, None);
        assert_eq!(st.switches, switches_before);
    }

    // 2. 强制切换到已连接的 Standby ep1：立即生效并禁止更高优先级 ep0 自动升档。
    handle
        .force_endpoint(Some("ep1".into()))
        .await
        .expect("force ep1");
    {
        let st = handle.status();
        let st = st.borrow();
        assert_eq!(st.active_endpoint_id(), Some("ep1"));
        assert_eq!(st.standby_endpoint_id(), Some("ep0"));
        assert_eq!(st.forced_endpoint.as_deref(), Some("ep1"));
        assert_eq!(
            st.last_switch.as_ref().map(|s| s.reason),
            Some(SwitchReason::Forced)
        );
    }
    tokio::time::sleep(Duration::from_millis(650)).await;
    assert_eq!(
        handle.status().borrow().active_endpoint_id(),
        Some("ep1"),
        "higher-priority ep0 must not auto-promote while ep1 is forced"
    );

    // 3. 强制切换到尚未连接的 ep2：立即发起建连并切换为 Active。
    handle
        .force_endpoint(Some("ep2".into()))
        .await
        .expect("force ep2");
    wait_until(|| handle.status().borrow().active_endpoint_id() == Some("ep2")).await;
    assert_eq!(
        handle.status().borrow().forced_endpoint.as_deref(),
        Some("ep2")
    );
    assert!(
        handle
            .call(
                RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
                Delivery::AtLeastOnce
            )
            .await
            .is_ok()
    );

    // 4. 解除强制（None）：恢复自动优先级选路，高优先级 ep0 自动升档回 Active。
    handle.force_endpoint(None).await.expect("clear force");
    assert_eq!(handle.status().borrow().forced_endpoint, None);
    let (reason, _, _) = wait_switch(&handle, 0).await;
    assert_eq!(reason, SwitchReason::Promote);
    assert_eq!(handle.status().borrow().active_endpoint_id(), Some("ep0"));

    handle.shutdown().await;
    wait_until(|| f.server.stats().live_connections == 0).await;
    f.server.shutdown().await;
}

#[tokio::test]
async fn shutdown_sends_lease_disarm_and_does_not_hang_on_blackhole() {
    // 场景 1：正常在线 Active，shutdown 必须发出 ttl_ms == 0（LeaseDisarm）并立即触发服务端租约到期。
    let f = fixture(Duration::ZERO).await;
    let params = ChannelParams {
        lease_ttl: Duration::from_secs(15),
        lease_renew: Duration::from_secs(3),
        ..ChannelParams::default()
    };
    let endpoints = vec![EndpointSpec {
        id: "ep0".into(),
        priority: 0,
        addr: f.proxies[0].addr,
        via_host: None,
        bind: None,
    }];
    let (handle, _events) = channel_params(&f, params.clone(), endpoints.clone());
    wait_active(&handle, 0).await;
    wait_until(|| f.handler.leases.load(std::sync::atomic::Ordering::Relaxed) >= 1).await;
    assert_eq!(
        f.handler
            .lease_expired
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );

    let t0 = Instant::now();
    handle.shutdown().await;
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "healthy shutdown took too long: {:?}",
        t0.elapsed()
    );
    wait_until(|| {
        f.handler
            .lease_ttls
            .lock()
            .expect("lease_ttls")
            .contains(&Duration::ZERO)
            && f.handler
                .lease_expired
                .load(std::sync::atomic::Ordering::Relaxed)
                >= 1
    })
    .await;
    wait_until(|| f.server.stats().live_connections == 0).await;

    // 场景 2：Active 黑洞丢包时，shutdown 的 LeaseDisarm 必须受短超时约束、绝不挂起。
    let (handle2, _events2) = channel_params(&f, params, endpoints);
    wait_active(&handle2, 0).await;
    f.proxies[0].drop_packets();
    let t1 = Instant::now();
    tokio::time::timeout(Duration::from_secs(2), handle2.shutdown())
        .await
        .expect("shutdown hung on blackholed Active");
    assert!(
        t1.elapsed() < Duration::from_millis(1200),
        "blackhole shutdown should complete quickly via short disarm timeout, took {:?}",
        t1.elapsed()
    );
    f.server.shutdown().await;
}

#[tokio::test]
async fn simulated_20x_tb_replug_consistent_and_zero_leak() {
    use ws_core::channel::Egress;
    use ws_proto::config::hosts::LinkKind;

    let f = fixture(Duration::ZERO).await;
    let params = ChannelParams {
        probe_interval: Duration::from_millis(60),
        promote_k: 2,
        promote_cooldown: Duration::from_millis(80),
        connect_stagger: Duration::from_millis(30),
        keep_alive: Duration::from_millis(300),
        standby_keep_alive: Duration::from_millis(500),
        liveness_timeout: Duration::from_millis(1200),
        ..ChannelParams::default()
    };
    let tb_ep = EndpointSpec {
        id: "tb".into(),
        priority: 1,
        addr: f.proxies[0].addr,
        via_host: None,
        bind: None,
    };
    let lan_ep = EndpointSpec {
        id: "lan".into(),
        priority: 2,
        addr: f.proxies[1].addr,
        via_host: None,
        bind: None,
    };
    f.env.set_egress(
        tb_ep.addr,
        Egress::Interface {
            name: "usb4-tb".into(),
            kind: LinkKind::Usb4Tb,
        },
    );
    f.env.set_egress(
        lan_ep.addr,
        Egress::Interface {
            name: "lan".into(),
            kind: LinkKind::Wired,
        },
    );

    let (handle, _events) = channel_params(&f, params, vec![tb_ep.clone(), lan_ep.clone()]);
    wait_until(|| {
        let st = handle.status();
        let st = st.borrow();
        st.active_endpoint_id() == Some("tb") && st.standby_endpoint_id() == Some("lan")
    })
    .await;
    let initial_session = handle.status().borrow().session_id;
    assert!(initial_session.is_some());

    // 连续 20 次模拟雷电拔插（交替覆盖 NetEnvironment 出口下线与 update_endpoints 动态增删）。
    for cycle in 0..20usize {
        if cycle % 2 == 0 {
            f.env.set_egress(tb_ep.addr, Egress::NotReachableFromHere);
        } else {
            handle
                .update_endpoints(vec![lan_ep.clone()])
                .await
                .expect("remove tb");
        }
        wait_until(|| handle.status().borrow().active_endpoint_id() == Some("lan")).await;
        assert!(
            handle
                .call(
                    RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
                    Delivery::AtLeastOnce
                )
                .await
                .is_ok(),
            "cycle {cycle}: RPC over lan failed"
        );

        if cycle % 2 == 0 {
            f.env.set_egress(
                tb_ep.addr,
                Egress::Interface {
                    name: "usb4-tb".into(),
                    kind: LinkKind::Usb4Tb,
                },
            );
        } else {
            handle
                .update_endpoints(vec![tb_ep.clone(), lan_ep.clone()])
                .await
                .expect("re-add tb");
        }
        wait_until(|| {
            let st = handle.status();
            let st = st.borrow();
            st.active_endpoint_id() == Some("tb") && st.standby_endpoint_id() == Some("lan")
        })
        .await;
    }

    assert_eq!(
        handle.status().borrow().session_id,
        initial_session,
        "20x replug must keep single session"
    );
    wait_until(|| f.server.stats().live_connections == 2).await;
    let stats = f.server.stats();
    println!(
        "20x TB replug stats: sessions={}, live_connections={}, accepted={}",
        stats.sessions, stats.live_connections, stats.connections_accepted
    );
    assert_eq!(stats.sessions, 1, "no duplicate sessions allowed");
    assert_eq!(
        stats.live_connections, 2,
        "exactly active + standby must remain alive (zero connection leak)"
    );

    handle.shutdown().await;
    wait_until(|| f.server.stats().live_connections == 0).await;
    f.server.shutdown().await;
}

async fn clipboard_fixture(capable: bool) -> Fixture {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let cfg = ServerConfig {
        listen: vec![loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([client_id.host_id()]),
        capabilities: if capable {
            vec![Capability::Clipboard]
        } else {
            vec![]
        },
        session: Default::default(),
        limits: Default::default(),
    };
    let handler = Arc::new(TestHandler::default());
    let server = serve(cfg, handler.clone()).await.unwrap();
    let proxies = vec![UdpProxy::new(server.local_addrs()[0]).await];
    Fixture {
        server,
        handler,
        proxies,
        env: Arc::new(ManualEnvironment::new()),
        client_id,
        server_id,
    }
}

#[tokio::test]
async fn clipboard_route_requires_server_capability_and_uses_data_bounds() {
    let f = clipboard_fixture(true).await;
    let (handle, _events) = channel(&f);
    wait_active(&handle, 0).await;
    let route = handle.clipboard_route().await.expect("clipboard route");
    assert_eq!(route.options.addr, f.proxies[0].addr);
    assert_eq!(route.options.stream_receive_window, Some(512 * 1024));
    assert_eq!(route.options.receive_window, Some(1024 * 1024));
    assert_eq!(route.options.max_concurrent_bidi_streams, Some(0));
    assert_eq!(route.options.max_concurrent_uni_streams, Some(0));
    assert_eq!(Some(route.session_id), handle.status().borrow().session_id);
    handle.shutdown().await;
    f.server.shutdown().await;

    let f = clipboard_fixture(false).await;
    let (handle, _events) = channel(&f);
    wait_active(&handle, 0).await;
    assert!(handle.clipboard_route().await.is_none());
    handle.shutdown().await;
    f.server.shutdown().await;
}
