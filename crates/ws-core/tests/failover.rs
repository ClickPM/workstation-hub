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
    let t0 = Instant::now();
    assert!(f.server.close_listener(f.server.local_addrs()[0]));
    let (reason, _, at) = wait_switch(&handle, 1).await;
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
