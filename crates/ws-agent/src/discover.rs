//! R6 按需 mDNS 发现：仅允许 USB4/Thunderbolt 与有线出口，空闲零轮询。

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex;
use tokio::time::Instant;
use ws_core::channel::Egress;
use ws_core::mdns::{
    MAX_MDNS_ADDRS_PER_PREFIX, MAX_MDNS_DISCOVERED_PREFIXES, MdnsError, legacy_query_before,
};
use ws_proto::config::hosts::LinkKind;
use ws_proto::local::{
    LocalDiscoverResult, LocalDiscoverScanParams, LocalDiscoveredAddr, LocalDiscoveredDevice,
    LocalHostSummary, LocalLinkKind,
};

use crate::registry::HostRegistry;

/// 默认发现窗口。
pub const DEFAULT_DISCOVER_TIMEOUT_MS: u32 = 1500;
/// 最小发现窗口。
pub const MIN_DISCOVER_TIMEOUT_MS: u32 = 250;
/// 最大发现窗口。
pub const MAX_DISCOVER_TIMEOUT_MS: u32 = 5000;
/// 每个 SPKI 前缀保留的最大地址数。
pub const MAX_DISCOVERED_ADDRS: usize = MAX_MDNS_ADDRS_PER_PREFIX;

/// 发现查询的聚合结果。
pub type DiscoveryQueryResult = BTreeMap<String, BTreeSet<std::net::SocketAddr>>;

type DiscoveryQuery<'a> =
    Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + 'a>>;

/// 发现平台后端；测试可注入纯内存实现。
pub trait DiscoveryBackend: Send + Sync {
    /// 返回允许用于发现的 IPv4 接口。
    fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface>;
    /// 判定目标地址的运行时出口。
    fn classify(&self, addr: std::net::SocketAddr) -> crate::win32::egress::EgressProbe;
    /// 从指定接口发送 legacy 单播查询。
    fn query(
        &self,
        bind_ip: std::net::Ipv4Addr,
        deadline: Instant,
    ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>>;
}

/// Windows 生产后端。
pub struct Win32DiscoveryBackend;

impl DiscoveryBackend for Win32DiscoveryBackend {
    fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface> {
        crate::win32::egress::allowed_discovery_interfaces()
    }

    fn classify(&self, addr: std::net::SocketAddr) -> crate::win32::egress::EgressProbe {
        crate::win32::egress::probe_egress(addr, None)
    }

    fn query(
        &self,
        bind_ip: std::net::Ipv4Addr,
        deadline: Instant,
    ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>> {
        Box::pin(legacy_query_before(Some(bind_ip), deadline))
    }
}

#[derive(Default)]
struct Cache {
    result: Option<LocalDiscoverResult>,
}

/// 发现缓存与按需扫描服务。
pub struct DiscoveryService {
    registry: Arc<HostRegistry>,
    backend: Arc<dyn DiscoveryBackend>,
    lock: Mutex<()>,
    cache: std::sync::Mutex<Cache>,
}

impl DiscoveryService {
    /// 使用 Windows 生产后端构造。
    pub fn new(registry: Arc<HostRegistry>) -> Arc<Self> {
        Self::with_backend(registry, Arc::new(Win32DiscoveryBackend))
    }

    /// 使用可注入后端构造。
    pub fn with_backend(
        registry: Arc<HostRegistry>,
        backend: Arc<dyn DiscoveryBackend>,
    ) -> Arc<Self> {
        Arc::new(Self {
            registry,
            backend,
            lock: Mutex::new(()),
            cache: std::sync::Mutex::new(Cache::default()),
        })
    }

    /// 校验扫描窗口。
    pub fn timeout_ms(params: &LocalDiscoverScanParams) -> Result<u32, String> {
        let timeout = params.timeout_ms.unwrap_or(DEFAULT_DISCOVER_TIMEOUT_MS);
        if !(MIN_DISCOVER_TIMEOUT_MS..=MAX_DISCOVER_TIMEOUT_MS).contains(&timeout) {
            return Err("timeout_ms must be in 250..=5000".into());
        }
        Ok(timeout)
    }

    /// 执行一次按需扫描；不创建常驻轮询任务。
    pub async fn scan(
        &self,
        params: &LocalDiscoverScanParams,
    ) -> Result<LocalDiscoverResult, String> {
        let timeout_ms = Self::timeout_ms(params)?;
        let _scan_guard = self.lock.lock().await;
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let deadline = Instant::now() + timeout;
        let interfaces = self.backend.interfaces();
        let mut found: BTreeMap<String, BTreeSet<std::net::SocketAddr>> = BTreeMap::new();
        let mut queries: Vec<(DiscoveryQuery<'_>, bool)> = Vec::new();
        for interface in interfaces {
            if !matches!(interface.kind, LinkKind::Usb4Tb | LinkKind::Wired) {
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            queries.push((Box::pin(self.backend.query(interface.ip, deadline)), true));
        }
        // 同一个全局 deadline 内并发轮询所有允许接口；慢接口不能饿死后续接口。
        // deadline 当轮先收割所有已就绪结果；若内层恰在共同截止返回，给极短收尾窗口，
        // 绝不因外层定时器先就绪而丢弃接口刚聚合出的响应。
        let deadline_timer = tokio::time::sleep_until(deadline);
        let grace_timer = tokio::time::sleep_until(deadline + Duration::from_millis(100));
        tokio::pin!(deadline_timer, grace_timer);
        let mut deadline_passed = false;
        let collect = std::future::poll_fn(|cx| {
            if !deadline_passed && deadline_timer.as_mut().poll(cx).is_ready() {
                deadline_passed = true;
            }
            let grace_elapsed = deadline_passed && grace_timer.as_mut().poll(cx).is_ready();
            let mut all_done = true;
            for (query, active) in &mut queries {
                if !*active {
                    continue;
                }
                match query.as_mut().poll(cx) {
                    Poll::Ready(result) => {
                        *active = false;
                        if let Ok(result) = result {
                            for (prefix, addrs) in result.into_iter() {
                                if !valid_spki_prefix(&prefix) || addrs.is_empty() {
                                    continue;
                                }
                                let addrs = addrs
                                    .into_iter()
                                    .filter(|addr| {
                                        addr.ip().is_ipv4()
                                            && addr.port() != 0
                                            && !addr.ip().is_unspecified()
                                            && !addr.ip().is_multicast()
                                    })
                                    .collect::<BTreeSet<_>>();
                                if addrs.is_empty() {
                                    continue;
                                }
                                if found.len() >= MAX_MDNS_DISCOVERED_PREFIXES
                                    && !found.contains_key(&prefix)
                                {
                                    continue;
                                }
                                let entry = found.entry(prefix).or_default();
                                for addr in addrs {
                                    if entry.len() < MAX_DISCOVERED_ADDRS {
                                        entry.insert(addr);
                                    }
                                }
                            }
                        }
                    }
                    Poll::Pending => all_done = false,
                }
            }
            if all_done || grace_elapsed {
                if grace_elapsed {
                    for (_, active) in &mut queries {
                        *active = false;
                    }
                }
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        });
        let _ = collect.await;
        let mut items = aggregate_discoveries(found, |addr| self.backend.classify(addr));
        let hosts = self.registry.list_hosts().await.hosts;
        bind_to_hosts(&mut items, &hosts);
        let result = LocalDiscoverResult {
            items,
            allowed_kinds: vec![LocalLinkKind::Usb4Tb, LocalLinkKind::Wired],
            scanned_at_ms: now_ms(),
        };
        *self.cache.lock().expect("discovery cache") = Cache {
            result: Some(result.clone()),
        };
        Ok(result)
    }

    /// 只读最近缓存，绝不发包。
    pub async fn list(&self) -> LocalDiscoverResult {
        let cached = self.cache.lock().expect("discovery cache").result.clone();
        let Some(mut result) = cached else {
            return LocalDiscoverResult {
                items: Vec::new(),
                allowed_kinds: vec![LocalLinkKind::Usb4Tb, LocalLinkKind::Wired],
                scanned_at_ms: 0,
            };
        };
        let hosts = self.registry.list_hosts().await.hosts;
        bind_to_hosts(&mut result.items, &hosts);
        result
    }
}

/// 聚合原始发现结果，按运行时允许出口过滤并限制每前缀最多 32 个地址。
pub fn aggregate_discoveries(
    found: BTreeMap<String, BTreeSet<std::net::SocketAddr>>,
    classify: impl Fn(std::net::SocketAddr) -> crate::win32::egress::EgressProbe,
) -> Vec<LocalDiscoveredDevice> {
    let mut items = Vec::with_capacity(found.len());
    for (prefix, addrs) in found {
        if !valid_spki_prefix(&prefix) {
            continue;
        }
        let mut accepted = Vec::new();
        for addr in addrs {
            if !addr.ip().is_ipv4()
                || addr.port() == 0
                || addr.ip().is_unspecified()
                || addr.ip().is_multicast()
            {
                continue;
            }
            let Egress::Interface { name, kind } = classify(addr).egress else {
                continue;
            };
            if !matches!(kind, LinkKind::Usb4Tb | LinkKind::Wired) {
                continue;
            }
            accepted.push(LocalDiscoveredAddr {
                addr: addr.to_string(),
                runtime_kind: kind.into(),
                egress_interface: Some(name),
            });
            if accepted.len() == MAX_DISCOVERED_ADDRS {
                break;
            }
        }
        accepted.sort_by_key(|addr| {
            (
                addr.runtime_kind != LocalLinkKind::Usb4Tb,
                addr.addr.clone(),
            )
        });
        if !accepted.is_empty() {
            if items.len() >= MAX_MDNS_DISCOVERED_PREFIXES {
                break;
            }
            items.push(LocalDiscoveredDevice {
                spki_prefix: prefix,
                addrs: accepted,
                new_addrs: Vec::new(),
                bound_host_id: None,
                bound_host_label: None,
            });
        }
    }
    items.sort_by(|a, b| a.spki_prefix.cmp(&b.spki_prefix));
    items
}

/// SPKI 前缀必须精确为 16 位小写 hex。
pub fn valid_spki_prefix(prefix: &str) -> bool {
    prefix.len() == 16
        && prefix
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// 将发现结果与已绑定主机对照；多主机共享前缀时不猜测。
pub fn bind_to_hosts(items: &mut [LocalDiscoveredDevice], hosts: &[LocalHostSummary]) {
    for item in items.iter_mut() {
        let matches: Vec<&LocalHostSummary> = hosts
            .iter()
            .filter(|host| host.pinned_spki_sha256.starts_with(&item.spki_prefix))
            .collect();
        item.bound_host_id = None;
        item.bound_host_label = None;
        item.new_addrs.clear();
        if matches.len() != 1 {
            continue;
        }
        let host = matches[0];
        item.bound_host_id = Some(host.id.clone());
        item.bound_host_label = Some(host.label.clone());
        let existing: BTreeSet<&str> = host
            .endpoints
            .iter()
            .map(|endpoint| endpoint.addr.as_str())
            .collect();
        item.new_addrs = item
            .addrs
            .iter()
            .filter(|addr| !existing.contains(addr.addr.as_str()))
            .cloned()
            .collect();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use ws_proto::local::{LocalChannelState, LocalEndpointSummary, LocalOs};

    struct FakeBackend {
        interfaces: Vec<crate::win32::egress::LocalIpv4Interface>,
        results: BTreeMap<String, BTreeSet<SocketAddr>>,
    }

    impl DiscoveryBackend for FakeBackend {
        fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface> {
            self.interfaces.clone()
        }

        fn classify(&self, addr: SocketAddr) -> crate::win32::egress::EgressProbe {
            let wired = addr.ip().to_string().starts_with("192.168.");
            crate::win32::egress::EgressProbe {
                egress: if wired {
                    Egress::Interface {
                        name: "Ethernet".into(),
                        kind: LinkKind::Wired,
                    }
                } else {
                    Egress::Interface {
                        name: "Wi-Fi".into(),
                        kind: LinkKind::Wifi,
                    }
                },
                luid: None,
            }
        }

        fn query(
            &self,
            _bind_ip: Ipv4Addr,
            _deadline: Instant,
        ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>>
        {
            Box::pin(async { Ok(self.results.clone()) })
        }
    }

    struct PerInterfacePrefixBackend;

    impl DiscoveryBackend for PerInterfacePrefixBackend {
        fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface> {
            vec![
                crate::win32::egress::LocalIpv4Interface {
                    ip: Ipv4Addr::new(192, 168, 2, 2),
                    name: "Ethernet".into(),
                    kind: LinkKind::Wired,
                },
                crate::win32::egress::LocalIpv4Interface {
                    ip: Ipv4Addr::new(10, 0, 0, 2),
                    name: "USB4".into(),
                    kind: LinkKind::Usb4Tb,
                },
            ]
        }

        fn classify(&self, _addr: SocketAddr) -> crate::win32::egress::EgressProbe {
            crate::win32::egress::EgressProbe {
                egress: Egress::Interface {
                    name: "Ethernet".into(),
                    kind: LinkKind::Wired,
                },
                luid: None,
            }
        }

        fn query(
            &self,
            bind_ip: Ipv4Addr,
            _deadline: Instant,
        ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>>
        {
            Box::pin(async move {
                if bind_ip == Ipv4Addr::new(192, 168, 2, 2) {
                    let mut invalid = BTreeMap::new();
                    for index in 0..MAX_MDNS_DISCOVERED_PREFIXES {
                        let ip = if index % 2 == 0 {
                            Ipv4Addr::UNSPECIFIED
                        } else {
                            Ipv4Addr::new(224, 0, 0, 251)
                        };
                        invalid.insert(
                            format!("{index:016x}"),
                            BTreeSet::from([SocketAddr::from((ip, 7443))]),
                        );
                    }
                    return Ok(invalid);
                }
                tokio::task::yield_now().await;
                Ok(BTreeMap::from([(
                    "ffffffffffffffff".to_owned(),
                    BTreeSet::from([SocketAddr::from((Ipv4Addr::new(192, 168, 2, 9), 7443))]),
                )]))
            })
        }
    }

    fn host(id: &str, prefix: &str, addrs: &[&str]) -> LocalHostSummary {
        LocalHostSummary {
            id: id.into(),
            label: format!("Label {id}"),
            os: LocalOs::Macos,
            enabled: true,
            pinned_spki_sha256: format!("{prefix}{}", "0".repeat(48)),
            ssh_bootstrap_target: String::new(),
            state: LocalChannelState::Active,
            endpoints: addrs
                .iter()
                .enumerate()
                .map(|(index, addr)| LocalEndpointSummary {
                    id: format!("ep{index}"),
                    priority: index as u32 + 1,
                    addr: (*addr).into(),
                    kind_hint: LocalLinkKind::Wired,
                    runtime_kind: Some(LocalLinkKind::Wired),
                    egress_interface: None,
                    role: Some(ws_proto::local::LocalEndpointRole::Idle),
                    rtt_ms: None,
                    via_host: None,
                    bind_local_ip: None,
                })
                .collect(),
            active_endpoint_id: None,
            standby_endpoint_id: None,
            rtt_ms: None,
            os_version: None,
            sunshine: None,
            stream: None,
        }
    }

    struct SlowSecondInterfaceBackend {
        calls: Arc<std::sync::Mutex<Vec<Ipv4Addr>>>,
    }

    impl DiscoveryBackend for SlowSecondInterfaceBackend {
        fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface> {
            vec![
                crate::win32::egress::LocalIpv4Interface {
                    ip: Ipv4Addr::new(10, 0, 0, 1),
                    name: "USB4".into(),
                    kind: LinkKind::Usb4Tb,
                },
                crate::win32::egress::LocalIpv4Interface {
                    ip: Ipv4Addr::new(192, 168, 2, 2),
                    name: "Ethernet".into(),
                    kind: LinkKind::Wired,
                },
            ]
        }

        fn classify(&self, _addr: SocketAddr) -> crate::win32::egress::EgressProbe {
            crate::win32::egress::EgressProbe {
                egress: Egress::Interface {
                    name: "Ethernet".into(),
                    kind: LinkKind::Wired,
                },
                luid: None,
            }
        }

        fn query(
            &self,
            bind_ip: Ipv4Addr,
            deadline: Instant,
        ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>>
        {
            self.calls.lock().unwrap().push(bind_ip);
            Box::pin(async move {
                if bind_ip == Ipv4Addr::new(10, 0, 0, 1) {
                    tokio::time::sleep_until(deadline).await;
                    return Ok(BTreeMap::new());
                }
                Ok(BTreeMap::from([(
                    "0123456789abcdef".to_owned(),
                    BTreeSet::from(["192.168.2.9:7443".parse::<SocketAddr>().unwrap()]),
                )]))
            })
        }
    }

    struct DeadlineResultBackend;

    impl DiscoveryBackend for DeadlineResultBackend {
        fn interfaces(&self) -> Vec<crate::win32::egress::LocalIpv4Interface> {
            vec![crate::win32::egress::LocalIpv4Interface {
                ip: Ipv4Addr::new(192, 168, 2, 2),
                name: "Ethernet".into(),
                kind: LinkKind::Wired,
            }]
        }

        fn classify(&self, _addr: SocketAddr) -> crate::win32::egress::EgressProbe {
            crate::win32::egress::EgressProbe {
                egress: Egress::Interface {
                    name: "Ethernet".into(),
                    kind: LinkKind::Wired,
                },
                luid: None,
            }
        }

        fn query(
            &self,
            _bind_ip: Ipv4Addr,
            deadline: Instant,
        ) -> Pin<Box<dyn Future<Output = Result<DiscoveryQueryResult, MdnsError>> + Send + '_>>
        {
            Box::pin(async move {
                // 模拟内层在共同截止附近才交回已聚合结果。
                tokio::time::sleep_until(deadline + Duration::from_millis(10)).await;
                Ok(BTreeMap::from([(
                    "0123456789abcdef".to_owned(),
                    BTreeSet::from(["192.168.2.9:7443".parse::<SocketAddr>().unwrap()]),
                )]))
            })
        }
    }

    #[tokio::test]
    async fn scan_keeps_interface_result_returning_at_shared_deadline() {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;

        let root = std::env::temp_dir().join(format!(
            "wsh-discover-deadline-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let registry = Arc::new(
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
        let service =
            DiscoveryService::with_backend(registry.clone(), Arc::new(DeadlineResultBackend));
        let result = service
            .scan(&LocalDiscoverScanParams {
                timeout_ms: Some(250),
            })
            .await
            .unwrap();
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].addrs[0].addr, "192.168.2.9:7443");
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn scan_queries_all_interfaces_concurrently_under_one_global_timeout() {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;

        let root = std::env::temp_dir().join(format!(
            "wsh-discover-concurrent-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let registry = Arc::new(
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
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = DiscoveryService::with_backend(
            registry.clone(),
            Arc::new(SlowSecondInterfaceBackend {
                calls: calls.clone(),
            }),
        );
        let started = Instant::now();
        let result = service
            .scan(&LocalDiscoverScanParams {
                timeout_ms: Some(250),
            })
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].addrs[0].addr, "192.168.2.9:7443");
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn binding_requires_exactly_one_matching_host_and_marks_only_new_addrs() {
        let mut items = vec![LocalDiscoveredDevice {
            spki_prefix: "0123456789abcdef".into(),
            addrs: vec![
                LocalDiscoveredAddr {
                    addr: "192.168.1.2:7443".into(),
                    runtime_kind: LocalLinkKind::Wired,
                    egress_interface: None,
                },
                LocalDiscoveredAddr {
                    addr: "192.168.1.3:7443".into(),
                    runtime_kind: LocalLinkKind::Wired,
                    egress_interface: None,
                },
            ],
            new_addrs: Vec::new(),
            bound_host_id: None,
            bound_host_label: None,
        }];
        bind_to_hosts(
            &mut items,
            &[host("mac", "0123456789abcdef", &["192.168.1.2:7443"])],
        );
        assert_eq!(items[0].bound_host_id.as_deref(), Some("mac"));
        assert_eq!(items[0].new_addrs.len(), 1);
        assert_eq!(items[0].new_addrs[0].addr, "192.168.1.3:7443");

        bind_to_hosts(
            &mut items,
            &[
                host("a", "0123456789abcdef", &[]),
                host("b", "0123456789abcdef", &[]),
            ],
        );
        assert!(items[0].bound_host_id.is_none());
        assert!(items[0].new_addrs.is_empty());
    }

    #[test]
    fn fake_backend_exercises_interface_and_egress_filtering() {
        let backend = FakeBackend {
            interfaces: vec![crate::win32::egress::LocalIpv4Interface {
                ip: Ipv4Addr::new(192, 168, 1, 10),
                name: "Ethernet".into(),
                kind: LinkKind::Wired,
            }],
            results: BTreeMap::new(),
        };
        assert_eq!(backend.interfaces().len(), 1);
        assert!(matches!(
            backend.classify("192.168.1.2:7443".parse().unwrap()).egress,
            Egress::Interface {
                kind: LinkKind::Wired,
                ..
            }
        ));
        assert!(matches!(
            backend.classify("10.0.0.2:7443".parse().unwrap()).egress,
            Egress::Interface {
                kind: LinkKind::Wifi,
                ..
            }
        ));
    }

    #[test]
    fn aggregation_deduplicates_filters_wifi_and_caps_at_32() {
        let backend = FakeBackend {
            interfaces: Vec::new(),
            results: BTreeMap::new(),
        };
        let prefix = "0123456789abcdef";
        let mut addrs = BTreeSet::new();
        addrs.insert("192.168.1.2:7443".parse().unwrap());
        addrs.insert("192.168.1.2:7443".parse().unwrap());
        addrs.insert("10.0.0.2:7443".parse().unwrap());
        for last in 3..=40u8 {
            addrs.insert(format!("192.168.2.{last}:7443").parse().unwrap());
        }
        let mut raw = BTreeMap::new();
        raw.insert(prefix.to_owned(), addrs);
        raw.insert("BAD".into(), BTreeSet::new());
        let items = aggregate_discoveries(raw, |addr| backend.classify(addr));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].addrs.len(), MAX_DISCOVERED_ADDRS);
        assert!(
            items[0]
                .addrs
                .iter()
                .all(|addr| addr.runtime_kind == LocalLinkKind::Wired)
        );
    }

    #[test]
    fn aggregation_caps_total_spki_prefixes_at_64() {
        let backend = FakeBackend {
            interfaces: Vec::new(),
            results: BTreeMap::new(),
        };
        let mut raw = BTreeMap::new();
        for index in 0..80u8 {
            raw.insert(
                format!("{index:016x}"),
                BTreeSet::from([format!("192.168.2.{}:7443", index + 1).parse().unwrap()]),
            );
        }
        let items = aggregate_discoveries(raw, |addr| backend.classify(addr));
        assert_eq!(items.len(), MAX_MDNS_DISCOVERED_PREFIXES);
    }

    #[tokio::test]
    async fn scan_ignores_unavailable_ipv4_before_prefix_budget() {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;

        let root = std::env::temp_dir().join(format!(
            "wsh-discover-prefix-budget-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let registry = Arc::new(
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
        let service =
            DiscoveryService::with_backend(registry.clone(), Arc::new(PerInterfacePrefixBackend));
        let result = service
            .scan(&LocalDiscoverScanParams {
                timeout_ms: Some(250),
            })
            .await
            .unwrap();
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].spki_prefix, "ffffffffffffffff");
        assert_eq!(result.items[0].addrs[0].addr, "192.168.2.9:7443");
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn aggregation_keeps_usb4_but_filters_same_host_on_wifi() {
        let mut addrs = BTreeSet::new();
        addrs.insert("10.0.0.2:17447".parse().unwrap());
        addrs.insert("192.168.100.169:17447".parse().unwrap());
        let mut raw = BTreeMap::new();
        raw.insert("0123456789abcdef".to_owned(), addrs);
        let items = aggregate_discoveries(raw, |addr| {
            if addr.ip() == Ipv4Addr::new(10, 0, 0, 2) {
                crate::win32::egress::EgressProbe {
                    egress: Egress::Interface {
                        name: "以太网 4".into(),
                        kind: LinkKind::Usb4Tb,
                    },
                    luid: None,
                }
            } else {
                crate::win32::egress::EgressProbe {
                    egress: Egress::Interface {
                        name: "WLAN".into(),
                        kind: LinkKind::Wifi,
                    },
                    luid: None,
                }
            }
        });
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].addrs.len(), 1);
        assert_eq!(items[0].addrs[0].addr, "10.0.0.2:17447");
        assert_eq!(items[0].addrs[0].runtime_kind, LocalLinkKind::Usb4Tb);
    }

    #[test]
    fn timeout_bounds_are_enforced() {
        assert!(
            DiscoveryService::timeout_ms(&LocalDiscoverScanParams {
                timeout_ms: Some(249)
            })
            .is_err()
        );
        assert!(
            DiscoveryService::timeout_ms(&LocalDiscoverScanParams {
                timeout_ms: Some(5001)
            })
            .is_err()
        );
        assert_eq!(
            DiscoveryService::timeout_ms(&LocalDiscoverScanParams { timeout_ms: None }).unwrap(),
            1500
        );
    }
}
