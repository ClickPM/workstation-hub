//! 主机端点并发诊断（`hosts.check`，04 § 二、规则 7）。
//!
//! 关键安全不变量：
//! - 严格复用 `ws_core::client::connect_control`（锚定 SPKI + `verify_tls13_signature`），
//!   遇到 SPKI 不符或对端拒收本机证书时明确报告 [`LocalCheckStatus::PinnedKeyMismatch`]，
//!   绝不绕过或降级证书锚定。
//! - 所有并发探测受有界信号量限制（规则 12），且本机不可达或依赖主机下线时立即跳过不拨号。

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use ws_core::HostId;
use ws_core::channel::{Egress, NetEnvironment};
use ws_core::client::{ConnectError, ConnectOptions, connect_control};
use ws_core::identity::Identity;
use ws_proto::config::hosts::{EndpointConfig, HostConfig};
use ws_proto::local::{LocalCheckStatus, LocalEndpointCheck, LocalHostCheckResult, LocalLinkKind};
use ws_proto::wire::rpc::{Delivery, RpcCall, SessionPingParams};

/// 默认控制端口（04 § 二：裸 IP 自动补全为 `:7443`）。
pub const DEFAULT_CONTROL_PORT: u16 = 7443;

/// 并发诊断参数。
#[derive(Clone, Debug)]
pub struct CheckOptions {
    /// 单次 QUIC + mTLS + Hello 超时。
    pub connect_timeout: Duration,
    /// `session.ping` 超时。
    pub ping_timeout: Duration,
    /// 并发探测上限（有界并发，规则 12）。
    pub max_concurrency: usize,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(3),
            ping_timeout: Duration::from_secs(2),
            max_concurrency: 16,
        }
    }
}

/// 规范化端点地址输入：支持显式 `IP:port` 或裸 IP（自动补全 `:7443`）；
/// 拒绝域名、未指定地址（`0.0.0.0` / `::`）与端口 `0`（02 § 3.1、04 § 二）。
pub fn normalize_endpoint_addr(raw: &str) -> Result<SocketAddr, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("endpoint address must not be empty".into());
    }
    let addr = if let Ok(sa) = trimmed.parse::<SocketAddr>() {
        sa
    } else if let Ok(ip) = trimmed.parse::<IpAddr>() {
        SocketAddr::new(ip, DEFAULT_CONTROL_PORT)
    } else if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<IpAddr>()
    {
        SocketAddr::new(ip, DEFAULT_CONTROL_PORT)
    } else {
        return Err(format!(
            "endpoint address must be an explicit IP or IP:port (hostnames are not allowed): {trimmed}"
        ));
    };

    if addr.port() == 0 {
        return Err("endpoint port must not be zero".into());
    }
    if addr.ip().is_unspecified() {
        return Err("unspecified endpoint IP address is not allowed".into());
    }
    Ok(addr)
}

/// 并发探测单台主机的全部端点，结果按原始端点顺序返回。
pub async fn check_host_endpoints(
    host_id: &str,
    pinned_spki: HostId,
    endpoints: &[EndpointConfig],
    identity: &Identity,
    env: Arc<dyn NetEnvironment>,
    opts: &CheckOptions,
) -> LocalHostCheckResult {
    let sem = Arc::new(Semaphore::new(opts.max_concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for (idx, ep) in endpoints.iter().cloned().enumerate() {
        let sem = sem.clone();
        let identity = identity.clone();
        let env = env.clone();
        let opts = opts.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("check semaphore");
            let result =
                probe_single_endpoint(&ep, pinned_spki, &identity, env.as_ref(), &opts).await;
            (idx, result)
        });
    }

    let mut ordered: Vec<Option<LocalEndpointCheck>> = vec![None; endpoints.len()];
    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, res)) = joined {
            ordered[idx] = Some(res);
        }
    }

    LocalHostCheckResult {
        host_id: host_id.to_owned(),
        endpoints: ordered.into_iter().flatten().collect(),
    }
}

/// 并发探测多台主机（共享同一个有界并发信号量），结果按输入主机顺序返回。
pub async fn check_hosts(
    hosts: &[HostConfig],
    identity: &Identity,
    env: Arc<dyn NetEnvironment>,
    opts: &CheckOptions,
) -> Vec<LocalHostCheckResult> {
    let sem = Arc::new(Semaphore::new(opts.max_concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for (hi, host) in hosts.iter().enumerate() {
        let pinned = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
        for (ei, ep) in host.endpoints.iter().cloned().enumerate() {
            let sem = sem.clone();
            let identity = identity.clone();
            let env = env.clone();
            let opts = opts.clone();
            join_set.spawn(async move {
                let _permit = sem.acquire_owned().await.expect("check semaphore");
                let res = probe_single_endpoint(&ep, pinned, &identity, env.as_ref(), &opts).await;
                (hi, ei, res)
            });
        }
    }

    let mut buckets: Vec<Vec<Option<LocalEndpointCheck>>> = hosts
        .iter()
        .map(|h| vec![None; h.endpoints.len()])
        .collect();
    while let Some(joined) = join_set.join_next().await {
        if let Ok((hi, ei, res)) = joined {
            buckets[hi][ei] = Some(res);
        }
    }

    hosts
        .iter()
        .zip(buckets)
        .map(|(h, eps)| LocalHostCheckResult {
            host_id: h.id.clone(),
            endpoints: eps.into_iter().flatten().collect(),
        })
        .collect()
}

async fn probe_single_endpoint(
    ep: &EndpointConfig,
    pinned_spki: HostId,
    identity: &Identity,
    env: &dyn NetEnvironment,
    opts: &CheckOptions,
) -> LocalEndpointCheck {
    let (runtime_kind, egress_interface) = match env.egress_with_bind(ep.addr, ep.bind_local_ip) {
        Egress::NotReachableFromHere => {
            return LocalEndpointCheck {
                endpoint_id: ep.id.clone(),
                addr: ep.addr.to_string(),
                status: LocalCheckStatus::NotReachableFromHere,
                rtt_ms: None,
                runtime_kind: None,
                egress_interface: None,
                peer_api_revision: None,
                via_host: ep.via_host.clone(),
                message: Some("no local interface reaches this endpoint subnet".into()),
            };
        }
        Egress::Interface { name, kind } => (Some(LocalLinkKind::from(kind)), Some(name)),
    };

    if let Some(via) = &ep.via_host
        && !env.host_up(via)
    {
        return LocalEndpointCheck {
            endpoint_id: ep.id.clone(),
            addr: ep.addr.to_string(),
            status: LocalCheckStatus::BlockedByDependency,
            rtt_ms: None,
            runtime_kind,
            egress_interface,
            peer_api_revision: None,
            via_host: Some(via.clone()),
            message: Some(format!("dependency host '{via}' is not active")),
        };
    }

    let mut connect_opts = ConnectOptions::new(ep.addr, identity.clone(), pinned_spki);
    connect_opts.bind = ep.bind_local_ip;
    connect_opts.connect_timeout = opts.connect_timeout;

    let client = match connect_control(connect_opts).await {
        Ok(client) => client,
        Err(err) => {
            let (status, message) = classify_connect_error(&err);
            return LocalEndpointCheck {
                endpoint_id: ep.id.clone(),
                addr: ep.addr.to_string(),
                status,
                rtt_ms: None,
                runtime_kind,
                egress_interface,
                peer_api_revision: None,
                via_host: ep.via_host.clone(),
                message: Some(message),
            };
        }
    };

    let peer_api_revision = Some(client.server_hello().api_revision);
    let t0 = Instant::now();
    let ping_res = tokio::time::timeout(
        opts.ping_timeout,
        client.call(
            RpcCall::SessionPing(SessionPingParams {}),
            Delivery::AtMostOnce,
        ),
    )
    .await;
    client.close();

    match ping_res {
        Ok(Ok(_)) => {
            let rtt_ms = u32::try_from(t0.elapsed().as_millis()).unwrap_or(u32::MAX);
            LocalEndpointCheck {
                endpoint_id: ep.id.clone(),
                addr: ep.addr.to_string(),
                status: LocalCheckStatus::Reachable,
                rtt_ms: Some(rtt_ms),
                runtime_kind,
                egress_interface,
                peer_api_revision,
                via_host: ep.via_host.clone(),
                message: None,
            }
        }
        Ok(Err(err)) => LocalEndpointCheck {
            endpoint_id: ep.id.clone(),
            addr: ep.addr.to_string(),
            status: LocalCheckStatus::Down,
            rtt_ms: None,
            runtime_kind,
            egress_interface,
            peer_api_revision,
            via_host: ep.via_host.clone(),
            message: Some(format!("session.ping failed: {err}")),
        },
        Err(_) => LocalEndpointCheck {
            endpoint_id: ep.id.clone(),
            addr: ep.addr.to_string(),
            status: LocalCheckStatus::Timeout,
            rtt_ms: None,
            runtime_kind,
            egress_interface,
            peer_api_revision,
            via_host: ep.via_host.clone(),
            message: Some("session.ping timed out".into()),
        },
    }
}

fn classify_connect_error(err: &ConnectError) -> (LocalCheckStatus, String) {
    match err {
        ConnectError::PinnedKeyMismatch { expected, actual } => {
            let exp_prefix: String = expected.to_string().chars().take(12).collect();
            let act_prefix: String = actual.to_string().chars().take(12).collect();
            (
                LocalCheckStatus::PinnedKeyMismatch,
                format!(
                    "BLOCKED: peer SPKI mismatch (expected {exp_prefix}..., actual {act_prefix}...)"
                ),
            )
        }
        ConnectError::PeerRejectedCertificate => (
            LocalCheckStatus::PinnedKeyMismatch,
            "BLOCKED: peer rejected our client certificate (not in server trust store)".into(),
        ),
        ConnectError::VersionIncompatible { message } => {
            (LocalCheckStatus::VersionIncompatible, message.clone())
        }
        ConnectError::Timeout => (LocalCheckStatus::Timeout, "connect/hello timed out".into()),
        other => (LocalCheckStatus::Down, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::Mutex as StdMutex;
    use tokio::sync::watch;
    use ws_core::channel::ManualEnvironment;
    use ws_core::server::{PeerInfo, ServerConfig, ServiceHandler, serve};
    use ws_core::tls::TrustStore;
    use ws_proto::RawCbor;
    use ws_proto::config::hosts::LinkKind;
    use ws_proto::error_code::ErrorCode;
    use ws_proto::version::API_REVISION;
    use ws_proto::wire::rpc::{RpcResult, WireError};

    struct DummyHandler;
    impl ServiceHandler for DummyHandler {
        async fn handle(&self, _peer: &PeerInfo, _call: RpcCall) -> Result<RpcResult, WireError> {
            Err(WireError {
                code: ErrorCode::NotSupported,
                message: "unused".into(),
            })
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).unwrap()
        }
    }

    struct BindCaptureEnv {
        seen: StdMutex<Option<IpAddr>>,
        changes: watch::Sender<u64>,
    }

    impl NetEnvironment for BindCaptureEnv {
        fn egress(&self, _remote: SocketAddr) -> Egress {
            Egress::Interface {
                name: "unused".into(),
                kind: LinkKind::Wired,
            }
        }

        fn egress_with_bind(&self, _remote: SocketAddr, bind: Option<IpAddr>) -> Egress {
            *self.seen.lock().unwrap() = bind;
            Egress::NotReachableFromHere
        }

        fn host_up(&self, _host: &str) -> bool {
            true
        }

        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
    }

    #[tokio::test]
    async fn probe_single_endpoint_passes_explicit_bind_to_egress() {
        let bind = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8));
        let (tx, _) = watch::channel(0u64);
        let env = BindCaptureEnv {
            seen: StdMutex::new(None),
            changes: tx,
        };
        let ep = EndpointConfig {
            id: "ep-bind".into(),
            priority: 1,
            addr: "192.0.2.10:7443".parse().unwrap(),
            kind_hint: LinkKind::Wired,
            via_host: None,
            bind_local_ip: Some(bind),
        };
        let identity = Identity::generate().unwrap();
        let res = probe_single_endpoint(
            &ep,
            HostId::from_bytes([7u8; 32]),
            &identity,
            &env,
            &CheckOptions::default(),
        )
        .await;
        assert_eq!(res.status, LocalCheckStatus::NotReachableFromHere);
        assert_eq!(*env.seen.lock().unwrap(), Some(bind));
    }

    #[test]
    fn normalize_endpoint_addr_appends_default_7443_and_rejects_invalid() {
        assert_eq!(
            normalize_endpoint_addr("10.0.0.2").unwrap(),
            "10.0.0.2:7443".parse().unwrap()
        );
        assert_eq!(
            normalize_endpoint_addr("10.0.0.2:8443").unwrap(),
            "10.0.0.2:8443".parse().unwrap()
        );
        assert_eq!(
            normalize_endpoint_addr("::1").unwrap(),
            "[::1]:7443".parse().unwrap()
        );
        assert_eq!(
            normalize_endpoint_addr("[::1]").unwrap(),
            "[::1]:7443".parse().unwrap()
        );
        assert!(normalize_endpoint_addr("0.0.0.0:7443").is_err());
        assert!(normalize_endpoint_addr("10.0.0.2:0").is_err());
        assert!(normalize_endpoint_addr("mac.local:7443").is_err());
        assert!(normalize_endpoint_addr("").is_err());
    }

    #[tokio::test]
    async fn check_endpoints_detects_reachable_unreachable_blocked_and_pinned_key_mismatch() {
        let client_id = Identity::generate().unwrap();
        let good_server_id = Identity::generate().unwrap();
        let rogue_server_id = Identity::generate().unwrap();

        let good_srv = serve(
            ServerConfig {
                listen: vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
                identity: good_server_id.clone(),
                trust: TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();

        let rogue_srv = serve(
            ServerConfig {
                listen: vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
                identity: rogue_server_id.clone(),
                trust: TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();

        let good_addr = good_srv.local_addrs()[0];
        let rogue_addr = rogue_srv.local_addrs()[0];
        let unreachable_addr: SocketAddr = "10.255.255.2:7443".parse().unwrap();

        let env = Arc::new(ManualEnvironment::new());
        env.set_egress(
            good_addr,
            Egress::Interface {
                name: "tb0".into(),
                kind: LinkKind::Usb4Tb,
            },
        );
        env.set_egress(unreachable_addr, Egress::NotReachableFromHere);
        env.set_host_up("mac-mini-m4", false);

        let endpoints = vec![
            EndpointConfig {
                id: "ep-ok".into(),
                priority: 1,
                addr: good_addr,
                kind_hint: LinkKind::Usb4Tb,
                via_host: None,
                bind_local_ip: None,
            },
            EndpointConfig {
                id: "ep-mismatch".into(),
                priority: 2,
                addr: rogue_addr,
                kind_hint: LinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            },
            EndpointConfig {
                id: "ep-unreachable".into(),
                priority: 3,
                addr: unreachable_addr,
                kind_hint: LinkKind::Usb4Tb,
                via_host: None,
                bind_local_ip: None,
            },
            EndpointConfig {
                id: "ep-blocked".into(),
                priority: 4,
                addr: good_addr,
                kind_hint: LinkKind::Wired,
                via_host: Some("mac-mini-m4".into()),
                bind_local_ip: None,
            },
        ];

        let opts = CheckOptions {
            connect_timeout: Duration::from_secs(2),
            ping_timeout: Duration::from_secs(2),
            max_concurrency: 8,
        };
        let res = check_host_endpoints(
            "test-host",
            good_server_id.host_id(),
            &endpoints,
            &client_id,
            env,
            &opts,
        )
        .await;

        assert_eq!(res.host_id, "test-host");
        assert_eq!(res.endpoints.len(), 4);

        assert_eq!(res.endpoints[0].endpoint_id, "ep-ok");
        assert_eq!(res.endpoints[0].status, LocalCheckStatus::Reachable);
        assert!(res.endpoints[0].rtt_ms.is_some());
        assert_eq!(res.endpoints[0].peer_api_revision, Some(API_REVISION));
        assert_eq!(res.endpoints[0].runtime_kind, Some(LocalLinkKind::Usb4Tb));
        assert_eq!(res.endpoints[0].egress_interface.as_deref(), Some("tb0"));

        assert_eq!(res.endpoints[1].endpoint_id, "ep-mismatch");
        assert_eq!(res.endpoints[1].status, LocalCheckStatus::PinnedKeyMismatch);
        assert!(
            res.endpoints[1]
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("SPKI mismatch")
        );

        assert_eq!(res.endpoints[2].endpoint_id, "ep-unreachable");
        assert_eq!(
            res.endpoints[2].status,
            LocalCheckStatus::NotReachableFromHere
        );

        assert_eq!(res.endpoints[3].endpoint_id, "ep-blocked");
        assert_eq!(
            res.endpoints[3].status,
            LocalCheckStatus::BlockedByDependency
        );
        assert_eq!(res.endpoints[3].via_host.as_deref(), Some("mac-mini-m4"));

        good_srv.shutdown().await;
        rogue_srv.shutdown().await;
    }
}
