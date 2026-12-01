#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use ws_core::identity::Identity;
use ws_core::server::{ServerConfig, ServerLimits, ServiceHandler, SessionParams};
use ws_core::tls::TrustStore;
use ws_proto::RawCbor;
use ws_proto::wire::rpc::{HostInfoResult, RpcCall, RpcResult, WireError};

pub struct TestHandler {
    pub connected: AtomicUsize,
    pub executions: AtomicUsize,
    pub lease_expired: AtomicUsize,
    pub leases: AtomicUsize,
    pub delay: Duration,
    pub first_snapshot_delay: Duration,
    pub first_snapshot_invalid: bool,
    pub snapshot_calls: AtomicUsize,
    pub gate: Option<Arc<tokio::sync::Semaphore>>,
}

impl Default for TestHandler {
    fn default() -> Self {
        Self {
            connected: AtomicUsize::new(0),
            executions: AtomicUsize::new(0),
            lease_expired: AtomicUsize::new(0),
            leases: AtomicUsize::new(0),
            delay: Duration::ZERO,
            first_snapshot_delay: Duration::ZERO,
            first_snapshot_invalid: false,
            snapshot_calls: AtomicUsize::new(0),
            gate: None,
        }
    }
}

impl ServiceHandler for TestHandler {
    async fn handle(
        &self,
        _peer: &ws_core::server::PeerInfo,
        call: RpcCall,
    ) -> Result<RpcResult, WireError> {
        self.executions.fetch_add(1, Ordering::Relaxed);
        Ok(match call {
            RpcCall::HostInfo(_) => RpcResult::HostInfo(HostInfoResult {
                os: "test".into(),
                os_version: "test".into(),
                arch: "test".into(),
                hostname: "test".into(),
                sunshine: None,
            }),
            RpcCall::DisplaySetVcp(_) => {
                if let Some(gate) = &self.gate
                    && let Ok(permit) = gate.clone().acquire_owned().await
                {
                    permit.forget();
                }
                if self.delay != Duration::ZERO {
                    tokio::time::sleep(self.delay).await;
                }
                RpcResult::DisplaySetVcp(ws_proto::wire::rpc::SetVcpResult {})
            }
            _ => {
                return Err(WireError {
                    code: ws_proto::error_code::ErrorCode::NotSupported,
                    message: "not supported".into(),
                });
            }
        })
    }
    async fn state_snapshot(&self, _peer: &ws_core::server::PeerInfo) -> RawCbor {
        if self.snapshot_calls.fetch_add(1, Ordering::Relaxed) == 0 {
            if self.first_snapshot_delay != Duration::ZERO {
                tokio::time::sleep(self.first_snapshot_delay).await;
            }
            if self.first_snapshot_invalid {
                return RawCbor::from_bytes(vec![0xbf, 0xff]).expect("indefinite map");
            }
        }
        RawCbor::from_bytes(vec![0xf6]).expect("valid null CBOR")
    }
    fn on_connected(&self, _peer: &ws_core::server::PeerInfo) {
        self.connected.fetch_add(1, Ordering::Relaxed);
    }
    fn on_lease(&self, _peer: &ws_core::server::PeerInfo, _ttl: Duration) {
        self.leases.fetch_add(1, Ordering::Relaxed);
    }
    fn on_lease_expired(&self, _peer: &ws_core::server::PeerInfo) {
        self.lease_expired.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn server_config(
    listen: Vec<SocketAddr>,
    server: Identity,
    client: ws_core::HostId,
) -> ServerConfig {
    ServerConfig {
        listen,
        identity: server,
        trust: TrustStore::new([client]),
        capabilities: vec![],
        session: SessionParams::default(),
        limits: ServerLimits::default(),
    }
}

pub async fn wait_until(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("condition not met");
}

pub struct UdpProxy {
    pub addr: SocketAddr,
    drop: Arc<AtomicBool>,
    drop_from_target: Arc<AtomicBool>,
    packets: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl UdpProxy {
    pub async fn new(target: SocketAddr) -> Self {
        Self::new_with_delay(target, Duration::ZERO).await
    }
    pub async fn new_with_delay(target: SocketAddr, delay: Duration) -> Self {
        let socket = Arc::new(
            tokio::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap(),
        );
        let addr = socket.local_addr().unwrap();
        let drop = Arc::new(AtomicBool::new(false));
        let drop_from_target = Arc::new(AtomicBool::new(false));
        let packets = Arc::new(AtomicUsize::new(0));
        let drop2 = drop.clone();
        let drop_from_target2 = drop_from_target.clone();
        let packets2 = packets.clone();
        let task = tokio::spawn(async move {
            let mut client_peer: Option<SocketAddr> = None;
            let mut buf = [0u8; 65535];
            loop {
                let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                    break;
                };
                if drop2.load(Ordering::Relaxed) {
                    continue;
                }
                if from == target && drop_from_target2.load(Ordering::Relaxed) {
                    continue;
                }
                let data = buf[..n].to_vec();
                if from == target {
                    if let Some(peer) = client_peer {
                        let socket2 = socket.clone();
                        tokio::spawn(async move {
                            if delay != Duration::ZERO {
                                tokio::time::sleep(delay).await;
                            }
                            let _ = socket2.send_to(&data, peer).await;
                        });
                    }
                } else {
                    client_peer = Some(from);
                    packets2.fetch_add(1, Ordering::Relaxed);
                    let socket2 = socket.clone();
                    tokio::spawn(async move {
                        if delay != Duration::ZERO {
                            tokio::time::sleep(delay).await;
                        }
                        let _ = socket2.send_to(&data, target).await;
                    });
                }
            }
        });
        Self {
            addr,
            drop,
            drop_from_target,
            packets,
            task,
        }
    }
    pub fn drop_packets(&self) {
        self.drop.store(true, Ordering::Relaxed);
    }
    pub fn restore(&self) {
        self.drop.store(false, Ordering::Relaxed);
    }
    /// 只丢 server->client 方向（client 的 close 帧仍能到达 server）。
    pub fn drop_inbound(&self) {
        self.drop_from_target.store(true, Ordering::Relaxed);
    }
    pub fn restore_inbound(&self) {
        self.drop_from_target.store(false, Ordering::Relaxed);
    }
    pub fn packet_count(&self) -> usize {
        self.packets.load(Ordering::Relaxed)
    }
}

impl Drop for UdpProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}
