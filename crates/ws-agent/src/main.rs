//! Windows 后台进程 `ws-agent` 入口（规则 2 / 6 / 7 / 8 / 12）。
//!
//! 关键约束：
//! - 顶部 `#![forbid(unsafe_code)]`：全部 Win32 不安全调用均封装在 `ws_agent::win32`。
//! - Tokio 多线程运行时固定 `worker_threads(2)`，全部通道有界，空闲零高频轮询（规则 12）。
//! - 支持可选 `run`（默认）、`--root <dir>`（隔离路径）、`--pipe-suffix <suffix>`（隔离管道）。
//! - 非 Windows 平台以退出码 2 干净退出，保持跨三平台 `cargo build --workspace` 通过。
#![forbid(unsafe_code)]

use std::path::PathBuf;

const USAGE: &str = "usage:
  ws-agent [run] [--root <dir>] [--pipe-suffix <suffix>] [--bootstrap-artifact-dir <dir>]
";

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentCli {
    root: Option<PathBuf>,
    pipe_suffix: Option<String>,
    bootstrap_artifact_dir: Option<PathBuf>,
    show_help: bool,
}

fn parse_args(args: &[String]) -> Result<AgentCli, String> {
    let mut cli = AgentCli {
        root: None,
        pipe_suffix: None,
        bootstrap_artifact_dir: None,
        show_help: false,
    };
    let mut i = 0usize;
    if args.first().map(String::as_str) == Some("run") {
        i = 1;
    }
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                cli.show_help = true;
                return Ok(cli);
            }
            "--root" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("--root requires a directory path\n{USAGE}"))?;
                cli.root = Some(PathBuf::from(val));
                i += 2;
            }
            "--pipe-suffix" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| {
                        !s.is_empty()
                            && s.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                            })
                    })
                    .ok_or_else(|| {
                        format!("--pipe-suffix requires a non-empty [A-Za-z0-9._-] suffix\n{USAGE}")
                    })?;
                cli.pipe_suffix = Some(val.clone());
                i += 2;
            }
            "--bootstrap-artifact-dir" => {
                let dir = args
                    .get(i + 1)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .ok_or_else(|| {
                        format!(
                            "--bootstrap-artifact-dir requires an absolute directory path\n{USAGE}"
                        )
                    })?;
                cli.bootstrap_artifact_dir = Some(dir);
                i += 2;
            }
            other => {
                return Err(format!("unknown argument: {other}\n{USAGE}"));
            }
        }
    }
    Ok(cli)
}

#[cfg(windows)]
mod daemon {
    use super::AgentCli;
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::sync::Arc;
    use std::sync::Mutex as StdMutex;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::sync::mpsc;
    use ws_agent::bootstrap::{BootstrapManager, BootstrapOptions, build_onsite_checklist};
    use ws_agent::check::CheckOptions;
    use ws_agent::clipboard::ClipboardCoordinator;
    use ws_agent::discover::DiscoveryService;
    use ws_agent::display::{
        DisplayCoordinator, DisplayCoordinatorConfig, DisplayError, DisplayRefresh,
        RegistryRemoteDisplay, Win32DdcBackend,
    };
    use ws_agent::local_ipc::{
        BoxFuture, LocalIpcConfig, LocalIpcServer, LocalService, SnapshotProvider, StateBroadcaster,
    };
    use ws_agent::pair;
    use ws_agent::paths::AgentPaths;
    use ws_agent::policy::{LivePolicyExecutor, PolicyEngine};
    use ws_agent::registry::{
        HostRegistry, PublishOutcome, RegistryConfig, RegistryNotification, ReloadOutcome,
    };
    use ws_agent::stream::{RealMoonlightBackend, RegistryStreamRemote, StreamManager};
    use ws_agent::win32::crash::{CrashConfig, install_crash_handlers};
    use ws_agent::win32::dpapi::load_or_create_identity;
    use ws_agent::win32::egress::{
        Win32NetEnvironment, local_hostname, local_os_version, probe_local_outlets,
    };
    use ws_agent::win32::horizontal_scroll::HorizontalScrollInverter;
    use ws_agent::win32::ipc::{
        current_user_sid_string, default_pipe_name, test_pipe_name_for_sid,
    };
    use ws_agent::win32::sensors::{SensorConfig, SensorEvent, SensorHub};
    use ws_agent::win32::watch::{ConfigDirWatcher, SelfWriteSuppressor, WatchConfig};
    use ws_core::channel::{ChannelEvent, ChannelParams};
    use ws_proto::config::displays::DisplaysFile;
    use ws_proto::config::hosts::EndpointConfig;
    use ws_proto::error_code::ErrorCode;
    use ws_proto::local::{
        DeltaOp, DeltaOpKind, LocalBootstrapStatus, LocalCancelBootstrapParams,
        LocalCancelBootstrapResult, LocalChannelForceParams, LocalChannelForceResult,
        LocalChannelSnapshot, LocalChannelState, LocalCheckStatus, LocalDiscoverResult,
        LocalDiscoverScanParams, LocalDisplayEnsureCaptureTargetParams, LocalDisplayListParams,
        LocalDisplayListResult, LocalDisplayReadVcpParams, LocalDisplaySetVcpParams,
        LocalDisplaySetVcpResult, LocalDisplayState, LocalEndpointCheck, LocalEndpointSummary,
        LocalEventEntry, LocalEventKind, LocalHealthEntry, LocalHostPrivacyStatusParams,
        LocalHostPrivacyStatusResult, LocalHostSummary, LocalHostsBootstrapParams,
        LocalHostsBootstrapResult, LocalHostsCheckParams, LocalHostsCheckResult,
        LocalHostsListResult, LocalHostsPairCpaceParams, LocalHostsPairCpaceResult,
        LocalHostsPutEndpointsParams, LocalHostsPutParams, LocalHostsPutResult,
        LocalHostsRemoveParams, LocalHostsRemoveResult, LocalLeaseState, LocalOs, LocalOutlets,
        LocalPolicyCheckEnableParams, LocalPolicyCheckEnableResult, LocalPolicyDeleteParams,
        LocalPolicyDeleteResult, LocalPolicyListResult, LocalPolicyPutParams,
        LocalPolicyReloadResult, LocalPolicyRuleSummary, LocalPolicySetEnabledParams,
        LocalPolicyValidateParams, LocalPolicyValidateResult, LocalStreamPairParams,
        LocalStreamPairResult, LocalStreamStartParams, LocalStreamStartResult,
        LocalStreamStopParams, LocalStreamStopResult, LocalSunshineSummary, LocalTrustListResult,
        LocalTrustRemoveParams, LocalTrustRemoveResult, SnapshotChannels, SnapshotDisplays,
        SnapshotEvents, SnapshotHealth, SnapshotHosts, SnapshotPolicies, SnapshotTransfers,
        StateDelta, StateSnapshot, Topic, encode_raw,
    };
    use ws_proto::local::{
        LocalClipboardCancelParams, LocalClipboardCancelResult, LocalClipboardEntryKind,
        LocalClipboardPullParams, LocalClipboardPullResult, LocalClipboardSettingsParams,
        LocalClipboardStatusParams, LocalClipboardStatusResult,
    };
    use ws_proto::wire::Capability;
    use ws_proto::wire::event::{EventBody, HealthStatus};
    use ws_proto::wire::rpc::{
        Delivery, EnsureCaptureTargetResult, HostInfoParams, RpcCall, RpcResult, SunshineStatus,
        SunshineStatusParams, VcpValue, WireError,
    };

    fn wire_err(code: ErrorCode, msg: impl Into<String>) -> WireError {
        WireError {
            code,
            message: msg.into(),
        }
    }

    fn policy_put_delta_ops(
        original_id: Option<&str>,
        summary: &LocalPolicyRuleSummary,
    ) -> Vec<DeltaOp> {
        let mut ops = Vec::new();
        if let Some(original_id) = original_id
            && original_id != summary.id
        {
            ops.push(DeltaOp {
                topic: Topic::Policies,
                op: DeltaOpKind::Remove,
                key: original_id.to_owned(),
                value: None,
            });
        }
        if let Ok(raw) = encode_raw(summary) {
            ops.push(DeltaOp {
                topic: Topic::Policies,
                op: DeltaOpKind::Upsert,
                key: summary.id.clone(),
                value: Some(raw),
            });
        }
        ops
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct EndpointFingerprint {
        addr: String,
        via_host: Option<String>,
        bind_local_ip: Option<String>,
    }

    impl EndpointFingerprint {
        fn from_summary(endpoint: &LocalEndpointSummary) -> Self {
            Self {
                addr: endpoint.addr.clone(),
                via_host: endpoint.via_host.clone(),
                bind_local_ip: endpoint.bind_local_ip.clone(),
            }
        }

        fn from_config(endpoint: &EndpointConfig) -> Self {
            Self {
                addr: endpoint.addr.to_string(),
                via_host: endpoint.via_host.clone(),
                bind_local_ip: endpoint.bind_local_ip.map(|ip| ip.to_string()),
            }
        }
    }

    #[derive(Clone, Debug)]
    struct CachedEndpointRtt {
        fingerprint: EndpointFingerprint,
        rtt_ms: u32,
    }

    #[derive(Clone, Default)]
    struct CachedHostMeta {
        os_version: Option<String>,
        sunshine: Option<SunshineStatus>,
        endpoint_rtts: HashMap<String, CachedEndpointRtt>,
    }

    struct HealthTracker {
        agent_alert: Option<String>,
        local_hostname: String,
        local_os_version: String,
        local_outlets: LocalOutlets,
        host_active: HashMap<String, bool>,
        remote_health: HashMap<String, (HealthStatus, Option<String>)>,
    }

    fn message_implies_lease_expired(message: Option<&str>) -> bool {
        message.is_some_and(|m| m.to_ascii_lowercase().contains("expired"))
    }

    fn build_host_health_entry(
        host_id: &str,
        active: bool,
        remote: Option<&(HealthStatus, Option<String>)>,
    ) -> LocalHealthEntry {
        if !active {
            let (status, message) = match remote {
                Some((HealthStatus::Down, msg)) => (HealthStatus::Down, msg.clone()),
                Some((HealthStatus::Healthy, _)) => (HealthStatus::Degraded, None),
                Some((_, msg)) => (HealthStatus::Degraded, msg.clone()),
                None => (HealthStatus::Degraded, None),
            };
            let lease = if message_implies_lease_expired(message.as_deref()) {
                LocalLeaseState::Expired
            } else {
                LocalLeaseState::None
            };
            return LocalHealthEntry {
                id: host_id.to_owned(),
                status,
                message,
                lease: Some(lease),
                hostname: None,
                os_version: None,
                outlets: None,
            };
        }

        match remote {
            Some((status @ (HealthStatus::Degraded | HealthStatus::Down), msg)) => {
                let lease = if message_implies_lease_expired(msg.as_deref()) {
                    LocalLeaseState::Expired
                } else {
                    LocalLeaseState::Active
                };
                LocalHealthEntry {
                    id: host_id.to_owned(),
                    status: *status,
                    message: msg.clone(),
                    lease: Some(lease),
                    hostname: None,
                    os_version: None,
                    outlets: None,
                }
            }
            Some((HealthStatus::Healthy | HealthStatus::Unknown, msg)) => LocalHealthEntry {
                id: host_id.to_owned(),
                status: HealthStatus::Healthy,
                message: msg.clone(),
                lease: Some(LocalLeaseState::Active),
                hostname: None,
                os_version: None,
                outlets: None,
            },
            None => LocalHealthEntry {
                id: host_id.to_owned(),
                status: HealthStatus::Healthy,
                message: None,
                lease: Some(LocalLeaseState::Active),
                hostname: None,
                os_version: None,
                outlets: None,
            },
        }
    }

    fn parse_snapshot_health(raw: &ws_proto::RawCbor) -> Option<(HealthStatus, Option<String>)> {
        let mut d = minicbor::Decoder::new(raw.as_bytes());
        let len = d.map().ok()??;
        for _ in 0..len {
            let key = d.str().ok()?;
            if key == "health" {
                let hlen = d.map().ok()??;
                let mut status: Option<HealthStatus> = None;
                let mut message: Option<String> = None;
                for _ in 0..hlen {
                    let hk = d.str().ok()?;
                    match hk {
                        "status" => {
                            status = match d.str().ok()? {
                                "healthy" => Some(HealthStatus::Healthy),
                                "degraded" => Some(HealthStatus::Degraded),
                                "down" => Some(HealthStatus::Down),
                                _ => None,
                            };
                        }
                        "message" => {
                            message = d.str().ok().map(ToOwned::to_owned);
                        }
                        _ => {
                            let _ = d.skip();
                        }
                    }
                }
                return status.map(|s| (s, message));
            } else {
                let _ = d.skip();
            }
        }
        None
    }

    fn snapshot_has_displays_key(raw: &ws_proto::RawCbor) -> bool {
        let mut d = minicbor::Decoder::new(raw.as_bytes());
        let Some(len) = d.map().ok().flatten() else {
            return false;
        };
        for _ in 0..len {
            let Ok(key) = d.str() else {
                return false;
            };
            if key == "displays" {
                return true;
            }
            if d.skip().is_err() {
                return false;
            }
        }
        false
    }

    struct LocalStateFeedInner {
        seq: u64,
        events: VecDeque<LocalEventEntry>,
    }

    /// 本地状态发布的唯一序列化点：所有 delta seq 与 events 保留环都在同一短锁内推进。
    struct LocalStateFeed {
        broadcaster: StateBroadcaster,
        inner: StdMutex<LocalStateFeedInner>,
    }

    impl LocalStateFeed {
        fn new(broadcaster: StateBroadcaster) -> Self {
            Self {
                broadcaster,
                inner: StdMutex::new(LocalStateFeedInner {
                    seq: 1,
                    events: VecDeque::with_capacity(64),
                }),
            }
        }

        fn emit(&self, ops: Vec<DeltaOp>) {
            if ops.is_empty() {
                return;
            }
            let mut state = self.inner.lock().expect("local state feed");
            state.seq += 1;
            self.broadcaster.broadcast_delta(StateDelta {
                seq: state.seq,
                ops,
            });
        }

        fn seq(&self) -> u64 {
            self.inner.lock().expect("local state feed").seq
        }

        fn events(&self) -> SnapshotEvents {
            let state = self.inner.lock().expect("local state feed");
            SnapshotEvents {
                items: state.events.iter().cloned().collect(),
            }
        }

        fn record(
            &self,
            kind: LocalEventKind,
            host_id: Option<&str>,
            rule_id: Option<&str>,
            clip: Option<(LocalClipboardEntryKind, u64)>,
        ) {
            let mut state = self.inner.lock().expect("local state feed");
            let id = state.seq + 1;
            let timestamp_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let entry = LocalEventEntry {
                id,
                timestamp_ms,
                kind,
                host_id: host_id.and_then(event_subject),
                rule_id: rule_id.and_then(event_subject),
                clipboard_kind: clip.map(|(kind, _)| kind),
                total_bytes: clip.map(|(_, total)| total),
            };
            let evicted = if state.events.len() == 64 {
                state.events.pop_back()
            } else {
                None
            };
            state.events.push_front(entry.clone());
            let mut ops = Vec::with_capacity(2);
            if let Ok(value) = encode_raw(&entry) {
                ops.push(DeltaOp {
                    topic: Topic::Events,
                    op: DeltaOpKind::Upsert,
                    key: id.to_string(),
                    value: Some(value),
                });
            }
            if let Some(evicted) = evicted {
                ops.push(DeltaOp {
                    topic: Topic::Events,
                    op: DeltaOpKind::Remove,
                    key: evicted.id.to_string(),
                    value: None,
                });
            }
            state.seq = id;
            if !ops.is_empty() {
                self.broadcaster
                    .broadcast_delta(StateDelta { seq: id, ops });
            }
        }
    }

    fn event_subject(id: &str) -> Option<String> {
        let bytes = id.as_bytes();
        if bytes.is_empty() || bytes.len() > 64 {
            return None;
        }
        if bytes.iter().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_uppercase()
                || b.is_ascii_digit()
                || matches!(*b, b'_' | b'.' | b'-')
        }) {
            Some(id.to_owned())
        } else {
            None
        }
    }

    #[cfg(test)]
    type HostDecorationHook = Arc<dyn Fn(&str) + Send + Sync>;

    struct AgentLocalService {
        registry: Arc<HostRegistry>,
        display: Arc<DisplayCoordinator>,
        policy: Arc<PolicyEngine>,
        bootstrap: Arc<BootstrapManager>,
        stream: Arc<StreamManager>,
        feed: Arc<LocalStateFeed>,
        health: Arc<StdMutex<HealthTracker>>,
        clipboard: Arc<ClipboardCoordinator>,
        discover: Arc<DiscoveryService>,
        host_meta: Arc<StdMutex<HashMap<String, CachedHostMeta>>>,
        display_keys: tokio::sync::Mutex<HashMap<String, HashSet<String>>>,
        policy_keys: tokio::sync::Mutex<HashSet<String>>,
        #[cfg(test)]
        host_decoration_hook: StdMutex<Option<HostDecorationHook>>,
    }

    impl AgentLocalService {
        fn emit_topic_upsert(&self, topic: Topic, key: String, value: Option<ws_proto::RawCbor>) {
            self.emit_ops(vec![DeltaOp {
                topic,
                op: DeltaOpKind::Upsert,
                key,
                value,
            }]);
        }

        fn emit_topic_remove(&self, topic: Topic, key: String) {
            self.emit_ops(vec![DeltaOp {
                topic,
                op: DeltaOpKind::Remove,
                key,
                value: None,
            }]);
        }

        fn display_delta_key(d: &LocalDisplayState) -> String {
            let suffix = d
                .edid_hash
                .as_ref()
                .map(|e| e.as_str())
                .or(d.connector.as_deref())
                .unwrap_or("unknown");
            format!("{}:{suffix}", d.host_id)
        }

        fn emit_ops(&self, ops: Vec<DeltaOp>) {
            self.feed.emit(ops);
        }

        fn health_entry_for(&self, id: &str) -> LocalHealthEntry {
            self.build_health_snapshot()
                .items
                .into_iter()
                .find(|e| e.id == id)
                .unwrap_or_else(|| LocalHealthEntry {
                    id: id.to_owned(),
                    status: HealthStatus::Degraded,
                    message: None,
                    lease: Some(LocalLeaseState::None),
                    hostname: None,
                    os_version: None,
                    outlets: None,
                })
        }

        async fn decorate_host_summary(&self, mut host: LocalHostSummary) -> LocalHostSummary {
            let meta = self
                .host_meta
                .lock()
                .expect("host_meta")
                .get(&host.id)
                .cloned();
            if let Some(ref m) = meta {
                host.os_version = m.os_version.clone();
                for ep in &mut host.endpoints {
                    let fingerprint = EndpointFingerprint::from_summary(ep);
                    ep.rtt_ms = m
                        .endpoint_rtts
                        .get(&ep.id)
                        .filter(|cached| cached.fingerprint == fingerprint)
                        .map(|cached| cached.rtt_ms);
                }
                host.rtt_ms = host.active_endpoint_id.as_ref().and_then(|active_id| {
                    let endpoint = host.endpoints.iter().find(|ep| &ep.id == active_id)?;
                    let fingerprint = EndpointFingerprint::from_summary(endpoint);
                    m.endpoint_rtts
                        .get(active_id)
                        .filter(|cached| cached.fingerprint == fingerprint)
                        .map(|cached| cached.rtt_ms)
                });
            }
            let paired = self.stream.is_paired(&host.id).await;
            host.sunshine = match meta.and_then(|m| m.sunshine) {
                Some(ss) => Some(LocalSunshineSummary {
                    running: ss.running,
                    paired,
                    version: ss.version,
                    encoder: ss.encoder,
                    capture_backend: ss.capture_backend,
                }),
                None => Some(LocalSunshineSummary {
                    running: false,
                    paired,
                    version: None,
                    encoder: None,
                    capture_backend: None,
                }),
            };
            host.stream = Some(self.stream.stream_summary(&host.id).await);
            #[cfg(test)]
            {
                let hook = self
                    .host_decoration_hook
                    .lock()
                    .expect("host_decoration_hook")
                    .clone();
                if let Some(hook) = hook {
                    hook(&host.id);
                }
            }
            host
        }

        async fn decorate_channel_snapshot(
            &self,
            mut ch: LocalChannelSnapshot,
        ) -> LocalChannelSnapshot {
            ch.rtt_ms = None;
            let Some(active_id) = ch.active_endpoint_id.as_deref() else {
                return ch;
            };
            let Some(config) = self.registry.get_host_config(&ch.host_id).await else {
                return ch;
            };
            let Some(endpoint) = config.endpoints.iter().find(|ep| ep.id == active_id) else {
                return ch;
            };
            let fingerprint = EndpointFingerprint::from_config(endpoint);
            if let Some(cached) = self
                .host_meta
                .lock()
                .expect("host_meta")
                .get(&ch.host_id)
                .and_then(|meta| meta.endpoint_rtts.get(active_id))
                .filter(|cached| cached.fingerprint == fingerprint)
            {
                ch.rtt_ms = Some(cached.rtt_ms);
            }
            ch
        }

        async fn decorated_hosts_snapshot(&self) -> SnapshotHosts {
            let raw = self.registry.hosts_snapshot().await;
            let mut items = Vec::with_capacity(raw.items.len());
            for h in raw.items {
                items.push(self.decorate_host_summary(h).await);
            }
            SnapshotHosts { items }
        }

        async fn decorated_channel_snapshots(&self) -> SnapshotChannels {
            let raw = self.registry.channel_snapshots().await;
            let mut items = Vec::with_capacity(raw.items.len());
            for channel in raw.items {
                items.push(self.decorate_channel_snapshot(channel).await);
            }
            SnapshotChannels { items }
        }

        fn cache_endpoint_rtts(
            &self,
            host_id: &str,
            endpoints: &[(String, EndpointFingerprint)],
            checks: &[LocalEndpointCheck],
        ) -> bool {
            let mut meta = self.host_meta.lock().expect("host_meta");
            let entry = meta.entry(host_id.to_owned()).or_default();
            let mut changed = false;
            for (endpoint_id, fingerprint) in endpoints {
                let check = checks.iter().find(|check| {
                    check.endpoint_id == *endpoint_id
                        && check.addr == fingerprint.addr
                        && check.via_host.as_deref().unwrap_or("")
                            == fingerprint.via_host.as_deref().unwrap_or("")
                });
                match check {
                    Some(check)
                        if check.status == LocalCheckStatus::Reachable
                            && check.rtt_ms.is_some() =>
                    {
                        let rtt_ms = check.rtt_ms.expect("reachable RTT checked above");
                        let replace = entry.endpoint_rtts.get(endpoint_id).is_none_or(|cached| {
                            cached.fingerprint != *fingerprint || cached.rtt_ms != rtt_ms
                        });
                        if replace {
                            entry.endpoint_rtts.insert(
                                endpoint_id.clone(),
                                CachedEndpointRtt {
                                    fingerprint: fingerprint.clone(),
                                    rtt_ms,
                                },
                            );
                            changed = true;
                        }
                    }
                    _ => {
                        if entry.endpoint_rtts.remove(endpoint_id).is_some() {
                            changed = true;
                        }
                    }
                }
            }
            let live_ids: HashSet<&str> = endpoints
                .iter()
                .map(|(endpoint_id, _)| endpoint_id.as_str())
                .collect();
            let stale_ids: Vec<String> = entry
                .endpoint_rtts
                .keys()
                .filter(|endpoint_id| !live_ids.contains(endpoint_id.as_str()))
                .cloned()
                .collect();
            for endpoint_id in stale_ids {
                entry.endpoint_rtts.remove(&endpoint_id);
                changed = true;
            }
            changed
        }

        fn cache_put_endpoint_rtts(&self, result: &LocalHostsPutResult) {
            let endpoints: Vec<(String, EndpointFingerprint)> = result
                .host
                .endpoints
                .iter()
                .map(|endpoint| {
                    (
                        endpoint.id.clone(),
                        EndpointFingerprint::from_summary(endpoint),
                    )
                })
                .collect();
            self.cache_endpoint_rtts(&result.host.id, &endpoints, &result.checks);
        }

        fn checked_endpoint_rtt(
            endpoint_id: &str,
            fingerprint: &EndpointFingerprint,
            checks: &[LocalEndpointCheck],
        ) -> Option<u32> {
            checks
                .iter()
                .find(|check| {
                    check.endpoint_id == endpoint_id
                        && check.addr == fingerprint.addr
                        && check.via_host.as_deref().unwrap_or("")
                            == fingerprint.via_host.as_deref().unwrap_or("")
                })
                .filter(|check| check.status == LocalCheckStatus::Reachable)
                .and_then(|check| check.rtt_ms)
        }

        fn apply_checked_rtts_to_host(host: &mut LocalHostSummary, checks: &[LocalEndpointCheck]) {
            for endpoint in &mut host.endpoints {
                let fingerprint = EndpointFingerprint::from_summary(endpoint);
                endpoint.rtt_ms = Self::checked_endpoint_rtt(&endpoint.id, &fingerprint, checks);
            }
            host.rtt_ms = host.active_endpoint_id.as_ref().and_then(|active_id| {
                host.endpoints
                    .iter()
                    .find(|endpoint| &endpoint.id == active_id)
                    .and_then(|endpoint| endpoint.rtt_ms)
            });
        }

        fn apply_checked_rtts_to_channel(
            channel: &mut LocalChannelSnapshot,
            checks: &[LocalEndpointCheck],
        ) {
            channel.rtt_ms = channel.active_endpoint_id.as_ref().and_then(|active_id| {
                checks
                    .iter()
                    .find(|check| &check.endpoint_id == active_id)
                    .filter(|check| check.status == LocalCheckStatus::Reachable)
                    .and_then(|check| check.rtt_ms)
            });
        }

        /// `hosts.put` 与 `hosts.put_endpoints` 共用状态装饰和订阅增量发布。
        async fn finish_hosts_put_result(
            &self,
            res: LocalHostsPutResult,
            revision: u64,
        ) -> LocalHostsPutResult {
            if !res.host.enabled {
                self.stop_stream_if_host_unavailable(&res.host.id).await;
            }
            self.registry
                .publish_if_host_revision(&res.host.id, revision, || {
                    self.cache_put_endpoint_rtts(&res);
                })
                .await;
            let mut published = false;
            let mut decorated_host = self.decorate_host_summary(res.host.clone()).await;
            let mut decorated_host_enabled = decorated_host.enabled;

            // Actor 可因剪贴板能力翻转而重建，但主机结构代次不变；发布前必须重采样，
            // 并在 Actor 变化后有限重试，绝不能把旧 Active 行与新 Actor 信道行混发。
            for _ in 0..8 {
                let Some((cur_rev, cur_actor_gen, expected_status, host, channel)) =
                    self.registry.host_and_channel_snapshot(&res.host.id).await
                else {
                    break;
                };
                if cur_rev != revision {
                    break;
                }
                decorated_host = self.decorate_host_summary(host).await;
                decorated_host_enabled = decorated_host.enabled;
                let channel = self.decorate_channel_snapshot(channel).await;
                let decorated_host_id = decorated_host.id.clone();
                let is_active =
                    decorated_host_enabled && decorated_host.state == LocalChannelState::Active;
                let mut ops = Vec::with_capacity(3);
                if let Ok(raw) = encode_raw(&decorated_host) {
                    ops.push(DeltaOp {
                        topic: Topic::Hosts,
                        op: DeltaOpKind::Upsert,
                        key: decorated_host.id.clone(),
                        value: Some(raw),
                    });
                }
                if let Ok(raw) = encode_raw(&channel) {
                    ops.push(DeltaOp {
                        topic: Topic::Channels,
                        op: DeltaOpKind::Upsert,
                        key: channel.host_id.clone(),
                        value: Some(raw),
                    });
                }

                let outcome = self
                    .registry
                    .publish_if_host_and_actor_match(
                        &decorated_host_id,
                        revision,
                        cur_actor_gen,
                        expected_status.as_ref(),
                        || {
                            let prev_active = {
                                let mut guard = self.health.lock().expect("health");
                                let prev = guard
                                    .host_active
                                    .insert(decorated_host_id.clone(), is_active);
                                if !decorated_host_enabled {
                                    guard.remote_health.remove(&decorated_host_id);
                                }
                                prev
                            };
                            if !decorated_host_enabled || prev_active != Some(is_active) {
                                let health_entry = self.health_entry_for(&decorated_host_id);
                                if let Ok(raw) = encode_raw(&health_entry) {
                                    ops.push(DeltaOp {
                                        topic: Topic::Health,
                                        op: DeltaOpKind::Upsert,
                                        key: decorated_host_id.clone(),
                                        value: Some(raw),
                                    });
                                }
                            }
                            self.emit_ops(ops);
                        },
                    )
                    .await;
                match outcome {
                    PublishOutcome::Published => {
                        published = true;
                        break;
                    }
                    PublishOutcome::ActorChanged => continue,
                    PublishOutcome::RevisionStale => break,
                }
            }

            let decorated_host_id = decorated_host.id.clone();
            let (clipboard_row, clipboard_lease) =
                self.clipboard.snapshot_row(&decorated_host_id).await;
            let clipboard_encoded = clipboard_row.and_then(|row| encode_raw(&row).ok());
            let clipboard_key = decorated_host_id.clone();
            self.registry
                .publish_clipboard_if_host_revision(
                    &decorated_host_id,
                    revision,
                    clipboard_lease.as_ref(),
                    || {
                        if let Some(raw) = clipboard_encoded {
                            self.emit_topic_upsert(Topic::Clipboard, clipboard_key, Some(raw));
                        } else {
                            self.emit_topic_remove(Topic::Clipboard, clipboard_key);
                        }
                    },
                )
                .await;

            if published && !decorated_host_enabled {
                self.remove_host_displays_if_unavailable(&decorated_host_id)
                    .await;
            }
            LocalHostsPutResult {
                host: decorated_host,
                checks: res.checks,
            }
        }

        async fn emit_host_upsert(&self, host_id: &str) {
            let snap = self.registry.hosts_snapshot().await;
            if let Some(host) = snap.items.into_iter().find(|h| h.id == host_id) {
                let decorated = self.decorate_host_summary(host).await;
                if let Ok(raw) = encode_raw(&decorated) {
                    self.emit_topic_upsert(Topic::Hosts, decorated.id, Some(raw));
                }
            }
        }

        async fn emit_channel_upsert(&self, host_id: &str) {
            let snap = self.decorated_channel_snapshots().await;
            if let Some(ch) = snap.items.into_iter().find(|c| c.host_id == host_id)
                && let Ok(raw) = encode_raw(&ch)
            {
                self.emit_topic_upsert(Topic::Channels, ch.host_id, Some(raw));
            }
        }

        async fn emit_clipboard_upsert(&self, host_id: &str) {
            // 快照与发布同代际：snapshot_row 观察租约，publish 在 registry 锁内
            // 比对当前代后同步发射；替换 / 删除后的过期行绝不复活。
            let (row, lease) = self.clipboard.snapshot_row(host_id).await;
            let encoded = row.and_then(|state| encode_raw(&state).ok());
            let key = host_id.to_owned();
            self.registry
                .publish_clipboard_if_current(host_id, lease.as_ref(), || {
                    if let Some(raw) = encoded {
                        self.emit_topic_upsert(Topic::Clipboard, key, Some(raw));
                    } else {
                        self.emit_topic_remove(Topic::Clipboard, key);
                    }
                })
                .await;
        }

        /// 主机移除路径的剪贴板行清除：observed=None 仅当当前无 actor 时发布，
        /// 主机被立即重加（新租约）时不清除新行。
        async fn emit_clipboard_remove_guarded(&self, host_id: &str) {
            let key = host_id.to_owned();
            self.registry
                .publish_clipboard_if_current(host_id, None, || {
                    // 历史清除与移除事件在同一 registry 状态快照内：
                    // 仅当主机当前确实不存在（或身份已替换）才清理，
                    // 避免过期 purge 删掉更新身份的记录。
                    self.clipboard.purge_host(&key);
                    self.emit_topic_remove(Topic::Clipboard, key);
                })
                .await;
        }

        /// 刷新显示器全量/过滤列表，并在成功观测集合内协调 display delta key 的增删。
        ///
        /// `publish=false` 只把快照实际携带的 key 并入既有集合：快照可能是新订阅者首次拿到该 key，
        /// 不得消费旧订阅者仍待接收的 Remove。
        async fn refresh_displays(
            &self,
            filter: Option<&str>,
            publish: bool,
        ) -> Result<LocalDisplayListResult, DisplayError> {
            let mut keys = self.display_keys.lock().await;
            let DisplayRefresh {
                displays,
                observed_hosts,
            } = self.display.refresh_displays(filter).await?;
            let mut ops = Vec::new();
            let mut incoming: HashMap<&str, HashSet<String>> = observed_hosts
                .iter()
                .map(|id| (id.as_str(), HashSet::new()))
                .collect();
            for display in &displays {
                let key = Self::display_delta_key(display);
                if let Some(set) = incoming.get_mut(display.host_id.as_str()) {
                    set.insert(key.clone());
                }
                if publish && let Ok(value) = encode_raw(display) {
                    ops.push(DeltaOp {
                        topic: Topic::Displays,
                        op: DeltaOpKind::Upsert,
                        key,
                        value: Some(value),
                    });
                }
            }
            for (host, fresh) in incoming {
                let old = keys.entry(host.to_owned()).or_default();
                if publish {
                    ops.extend(old.difference(&fresh).map(|key| DeltaOp {
                        topic: Topic::Displays,
                        op: DeltaOpKind::Remove,
                        key: key.clone(),
                        value: None,
                    }));
                    *old = fresh;
                } else {
                    // Snapshot may be the first time a key is sent; don't consume an existing subscriber's pending removal.
                    old.extend(fresh);
                }
            }
            keys.retain(|_, set| !set.is_empty());
            if publish {
                self.emit_ops(ops);
            }
            Ok(LocalDisplayListResult { displays })
        }

        /// 权威配置中的主机已移除或禁用时，清除该主机已发布的显示器 key。
        async fn remove_host_displays_if_unavailable(&self, host_id: &str) {
            let mut state = self.display_keys.lock().await;
            if self
                .registry
                .get_host_config(host_id)
                .await
                .is_some_and(|host| host.enabled)
            {
                return;
            }
            let removed = state.remove(host_id);
            if let Some(keys) = removed {
                self.emit_ops(
                    keys.into_iter()
                        .map(|key| DeltaOp {
                            topic: Topic::Displays,
                            op: DeltaOpKind::Remove,
                            key,
                            value: None,
                        })
                        .collect(),
                );
            }
        }

        async fn notify_stream_owners_from_displays(&self, displays: &[LocalDisplayState]) {
            let mut seen_edids = std::collections::HashSet::new();
            for d in displays {
                let Some(ref edid) = d.edid_hash else {
                    continue;
                };
                if seen_edids.insert(edid.as_str()) {
                    let owner = self
                        .display
                        .cached_owner_config_host_id(edid.as_str())
                        .await;
                    self.stream
                        .on_display_owner_changed(edid.as_str(), owner.as_deref())
                        .await;
                }
            }
        }

        async fn refresh_host_metadata(&self, host_id: &str) {
            let Some(handle) = self.registry.active_channel_handle(host_id).await else {
                return;
            };
            let mut os_version: Option<String> = None;
            let mut sunshine: Option<SunshineStatus> = None;
            if let Ok(RpcResult::HostInfo(info)) = handle
                .call(RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce)
                .await
            {
                if !info.os_version.trim().is_empty() {
                    os_version = Some(info.os_version);
                }
                sunshine = info.sunshine;
            }
            if sunshine.is_none()
                && let Ok(RpcResult::SunshineStatus(ss)) = handle
                    .call(
                        RpcCall::SunshineStatus(SunshineStatusParams {}),
                        Delivery::AtLeastOnce,
                    )
                    .await
            {
                sunshine = Some(ss);
            }
            if os_version.is_some() || sunshine.is_some() {
                {
                    let mut guard = self.host_meta.lock().expect("host_meta");
                    let entry = guard.entry(host_id.to_owned()).or_default();
                    if os_version.is_some() {
                        entry.os_version = os_version;
                    }
                    if sunshine.is_some() {
                        entry.sunshine = sunshine;
                    }
                }
                self.emit_host_upsert(host_id).await;
            }
        }

        fn update_local_outlets(&self, outlets: LocalOutlets) {
            let changed = {
                let mut guard = self.health.lock().expect("health");
                if guard.local_outlets != outlets {
                    guard.local_outlets = outlets;
                    true
                } else {
                    false
                }
            };
            if changed {
                let entry = self.health_entry_for("agent");
                if let Ok(raw) = encode_raw(&entry) {
                    self.emit_topic_upsert(Topic::Health, "agent".into(), Some(raw));
                }
            }
        }

        async fn emit_bootstrap_delta(&self, res: &LocalHostsBootstrapResult) {
            if res.status != LocalBootstrapStatus::Completed {
                return;
            }
            let Some(ref host_id) = res.host_id else {
                return;
            };
            let mut ops = Vec::with_capacity(3);
            let snap = self.registry.hosts_snapshot().await;
            let host_present = if let Some(host) = snap.items.into_iter().find(|h| h.id == *host_id)
            {
                let is_active = host.enabled && host.state == LocalChannelState::Active;
                {
                    let mut guard = self.health.lock().expect("health");
                    guard.host_active.insert(host.id.clone(), is_active);
                    if !is_active {
                        guard.remote_health.remove(&host.id);
                    }
                }
                let decorated = self.decorate_host_summary(host).await;
                if let Ok(raw) = encode_raw(&decorated) {
                    ops.push(DeltaOp {
                        topic: Topic::Hosts,
                        op: DeltaOpKind::Upsert,
                        key: decorated.id,
                        value: Some(raw),
                    });
                }
                true
            } else {
                false
            };
            let ch_snap = self.decorated_channel_snapshots().await;
            if let Some(ch) = ch_snap.items.into_iter().find(|c| c.host_id == *host_id)
                && let Ok(raw) = encode_raw(&ch)
            {
                ops.push(DeltaOp {
                    topic: Topic::Channels,
                    op: DeltaOpKind::Upsert,
                    key: ch.host_id,
                    value: Some(raw),
                });
            }
            if host_present {
                let health_entry = self.health_entry_for(host_id);
                if let Ok(raw) = encode_raw(&health_entry) {
                    ops.push(DeltaOp {
                        topic: Topic::Health,
                        op: DeltaOpKind::Upsert,
                        key: host_id.clone(),
                        value: Some(raw),
                    });
                }
                let clip_snap = self.clipboard.snapshot(Some(host_id)).await;
                if let Some(clip) = clip_snap.items.into_iter().next()
                    && let Ok(raw) = encode_raw(&clip)
                {
                    ops.push(DeltaOp {
                        topic: Topic::Clipboard,
                        op: DeltaOpKind::Upsert,
                        key: host_id.clone(),
                        value: Some(raw),
                    });
                }
            }
            self.emit_ops(ops);
            if host_present {
                self.feed
                    .record(LocalEventKind::HostAdded, Some(host_id), None, None);
            }
        }

        async fn stop_stream_if_host_unavailable(&self, host_id: &str) {
            if !self
                .registry
                .get_host_config(host_id)
                .await
                .is_some_and(|host| host.enabled)
            {
                let _ = self
                    .stream
                    .stop(LocalStreamStopParams {
                        host_id: host_id.to_owned(),
                        end_remote_session: Some(false),
                    })
                    .await;
            }
        }

        async fn handle_hosts_reload_outcome(&self, outcome: ReloadOutcome) {
            match outcome {
                ReloadOutcome::Applied {
                    added,
                    updated,
                    removed,
                    ..
                } => {
                    let display_unavailable: Vec<String> =
                        removed.iter().chain(updated.iter()).cloned().collect();
                    for host_id in removed.iter().chain(&updated) {
                        self.stop_stream_if_host_unavailable(host_id).await;
                    }
                    let cleared_alert = {
                        let mut guard = self.health.lock().expect("health");
                        let was_some = guard.agent_alert.take().is_some();
                        for id in &removed {
                            guard.host_active.remove(id);
                            guard.remote_health.remove(id);
                        }
                        was_some
                    };
                    if !removed.is_empty() {
                        let mut meta_guard = self.host_meta.lock().expect("host_meta");
                        for id in &removed {
                            meta_guard.remove(id);
                        }
                    }
                    let hosts_by_id: HashMap<String, _> = self
                        .decorated_hosts_snapshot()
                        .await
                        .items
                        .into_iter()
                        .map(|h| (h.id.clone(), h))
                        .collect();
                    let channels_by_id: HashMap<String, _> = self
                        .decorated_channel_snapshots()
                        .await
                        .items
                        .into_iter()
                        .map(|c| (c.host_id.clone(), c))
                        .collect();
                    let clipboard_by_id: HashMap<String, _> = self
                        .clipboard
                        .snapshot(None)
                        .await
                        .items
                        .into_iter()
                        .map(|c| (c.host_id.clone(), c))
                        .collect();
                    let mut ops = Vec::new();
                    if cleared_alert {
                        let agent_entry = self.health_entry_for("agent");
                        if let Ok(raw) = encode_raw(&agent_entry) {
                            ops.push(DeltaOp {
                                topic: Topic::Health,
                                op: DeltaOpKind::Upsert,
                                key: "agent".into(),
                                value: Some(raw),
                            });
                        }
                    }
                    for id in added.into_iter().chain(updated) {
                        if let Some(host) = hosts_by_id.get(&id) {
                            let is_active = host.enabled && host.state == LocalChannelState::Active;
                            {
                                let mut guard = self.health.lock().expect("health");
                                guard.host_active.insert(id.clone(), is_active);
                                if !host.enabled || !is_active {
                                    guard.remote_health.remove(&id);
                                }
                            }
                            if let Ok(raw) = encode_raw(host) {
                                ops.push(DeltaOp {
                                    topic: Topic::Hosts,
                                    op: DeltaOpKind::Upsert,
                                    key: id.clone(),
                                    value: Some(raw),
                                });
                            }
                        }
                        if let Some(ch) = channels_by_id.get(&id)
                            && let Ok(raw) = encode_raw(ch)
                        {
                            ops.push(DeltaOp {
                                topic: Topic::Channels,
                                op: DeltaOpKind::Upsert,
                                key: id.clone(),
                                value: Some(raw),
                            });
                        }
                        if let Some(clip) = clipboard_by_id.get(&id)
                            && let Ok(raw) = encode_raw(clip)
                        {
                            ops.push(DeltaOp {
                                topic: Topic::Clipboard,
                                op: DeltaOpKind::Upsert,
                                key: id.clone(),
                                value: Some(raw),
                            });
                        }
                        let health_entry = self.health_entry_for(&id);
                        if let Ok(raw) = encode_raw(&health_entry) {
                            ops.push(DeltaOp {
                                topic: Topic::Health,
                                op: DeltaOpKind::Upsert,
                                key: id,
                                value: Some(raw),
                            });
                        }
                    }
                    let mut clip_removed = Vec::new();
                    for id in removed {
                        clip_removed.push(id.clone());
                        ops.push(DeltaOp {
                            topic: Topic::Hosts,
                            op: DeltaOpKind::Remove,
                            key: id.clone(),
                            value: None,
                        });
                        ops.push(DeltaOp {
                            topic: Topic::Channels,
                            op: DeltaOpKind::Remove,
                            key: id.clone(),
                            value: None,
                        });
                        ops.push(DeltaOp {
                            topic: Topic::Health,
                            op: DeltaOpKind::Remove,
                            key: id.clone(),
                            value: None,
                        });
                    }
                    self.emit_ops(ops);
                    for id in &clip_removed {
                        self.emit_clipboard_remove_guarded(id).await;
                    }
                    for id in &display_unavailable {
                        self.remove_host_displays_if_unavailable(id).await;
                    }
                }
                ReloadOutcome::RolledBack { reason, .. } => {
                    tracing::warn!(reason = %reason, "hosts.toml hot reload rolled back");
                }
            }
        }

        async fn handle_displays_reloaded(&self, df: DisplaysFile) {
            self.display.update_config(df).await;
            let _ = self.refresh_displays(None, true).await;
        }

        async fn handle_registry_notification(&self, note: RegistryNotification) {
            match note {
                RegistryNotification::ChannelStateChanged { host_id, active } => {
                    self.health
                        .lock()
                        .expect("health")
                        .host_active
                        .insert(host_id.clone(), active);
                    if !active {
                        // 文件终态同步更新；下面复用 emit_clipboard_upsert 广播，
                        // 不再向剪贴板通知队列重复发送并承担其背压。
                        self.clipboard.on_control_disconnected(&host_id);
                        let mut meta_guard = self.host_meta.lock().expect("host_meta");
                        if let Some(entry) = meta_guard.get_mut(&host_id)
                            && let Some(ref mut ss) = entry.sunshine
                        {
                            ss.running = false;
                        }
                    }
                    let mut ops = Vec::with_capacity(3);
                    let ch_snap = self.decorated_channel_snapshots().await;
                    if let Some(ch) = ch_snap.items.into_iter().find(|c| c.host_id == host_id)
                        && let Ok(raw) = encode_raw(&ch)
                    {
                        ops.push(DeltaOp {
                            topic: Topic::Channels,
                            op: DeltaOpKind::Upsert,
                            key: ch.host_id,
                            value: Some(raw),
                        });
                    }
                    let host_snap = self.decorated_hosts_snapshot().await;
                    if let Some(host) = host_snap.items.into_iter().find(|h| h.id == host_id)
                        && let Ok(raw) = encode_raw(&host)
                    {
                        ops.push(DeltaOp {
                            topic: Topic::Hosts,
                            op: DeltaOpKind::Upsert,
                            key: host.id,
                            value: Some(raw),
                        });
                    }
                    let health_entry = self.health_entry_for(&host_id);
                    if let Ok(raw) = encode_raw(&health_entry) {
                        ops.push(DeltaOp {
                            topic: Topic::Health,
                            op: DeltaOpKind::Upsert,
                            key: host_id.clone(),
                            value: Some(raw),
                        });
                    }
                    self.emit_ops(ops);
                    self.feed.record(
                        if active {
                            LocalEventKind::ChannelOnline
                        } else {
                            LocalEventKind::ChannelOffline
                        },
                        Some(&host_id),
                        None,
                        None,
                    );
                    // 信道状态翻转影响 negotiated clipboard 路由与 supported。
                    self.emit_clipboard_upsert(&host_id).await;
                    if active {
                        self.clipboard.retry_outbound_files_for(&host_id).await;
                        self.refresh_host_metadata(&host_id).await;
                    }
                }
                RegistryNotification::ActiveEndpointChanged {
                    host_id,
                    endpoint_id,
                } => {
                    let mut ops = Vec::with_capacity(2);
                    let ch_snap = self.decorated_channel_snapshots().await;
                    if let Some(ch) = ch_snap.items.into_iter().find(|c| c.host_id == host_id)
                        && let Ok(raw) = encode_raw(&ch)
                    {
                        ops.push(DeltaOp {
                            topic: Topic::Channels,
                            op: DeltaOpKind::Upsert,
                            key: ch.host_id,
                            value: Some(raw),
                        });
                    }
                    let host_snap = self.decorated_hosts_snapshot().await;
                    if let Some(host) = host_snap.items.into_iter().find(|h| h.id == host_id)
                        && let Ok(raw) = encode_raw(&host)
                    {
                        ops.push(DeltaOp {
                            topic: Topic::Hosts,
                            op: DeltaOpKind::Upsert,
                            key: host.id,
                            value: Some(raw),
                        });
                    }
                    self.emit_ops(ops);
                    self.feed
                        .record(LocalEventKind::ChannelSwitched, Some(&host_id), None, None);
                    if let Some(addr) = self.registry.endpoint_addr(&host_id, &endpoint_id).await {
                        self.stream
                            .on_active_endpoint_changed(&host_id, endpoint_id, addr)
                            .await;
                    }
                }
                RegistryNotification::ConfigRollbackAlert { file_name, reason } => {
                    self.health.lock().expect("health").agent_alert =
                        Some(format!("{file_name}: {reason}"));
                    let entry = self.health_entry_for("agent");
                    if let Ok(raw) = encode_raw(&entry) {
                        self.emit_topic_upsert(Topic::Health, "agent".into(), Some(raw));
                    }
                    self.feed
                        .record(LocalEventKind::ConfigRejected, None, None, None);
                }
                RegistryNotification::ClipboardOffer {
                    host_id,
                    peer,
                    session,
                    instance,
                    offer,
                } => {
                    // 仅元数据入队；绝不在这里 await 传输或读取正文。
                    let is_file = offer.kind == ws_proto::wire::rpc::ClipboardKind::File;
                    let accepted = self
                        .clipboard
                        .offer_authenticated(host_id.clone(), peer, session, instance, offer)
                        .await;
                    if accepted && is_file {
                        self.emit_clipboard_upsert(&host_id).await;
                    }
                }
                RegistryNotification::RemoteEvent { host_id, event } => match event {
                    ChannelEvent::Event(ev) => match ev.body {
                        EventBody::HealthChanged(hc) => {
                            self.health
                                .lock()
                                .expect("health")
                                .remote_health
                                .insert(host_id.clone(), (hc.status, hc.message));
                            let entry = self.health_entry_for(&host_id);
                            if let Ok(raw) = encode_raw(&entry) {
                                self.emit_topic_upsert(Topic::Health, host_id, Some(raw));
                            }
                        }
                        EventBody::DisplayChanged(_) => {
                            self.feed.record(
                                LocalEventKind::DisplayChanged,
                                Some(&host_id),
                                None,
                                None,
                            );
                            self.display.invalidate_host_cache(&host_id).await;
                            if let Ok(listed) = self.refresh_displays(None, true).await {
                                self.notify_stream_owners_from_displays(&listed.displays)
                                    .await;
                            }
                        }
                        EventBody::OwnerChanged(oc) => {
                            let edid = oc.edid_hash.as_str().to_owned();
                            self.display.invalidate_edid_cache(&edid).await;
                            let _ = self.refresh_displays(None, true).await;
                            let owner = self.display.cached_owner_config_host_id(&edid).await;
                            self.stream
                                .on_display_owner_changed(&edid, owner.as_deref())
                                .await;
                        }
                        EventBody::ClipOffer(_) | EventBody::Unknown { .. } => {}
                    },
                    // offer 走 RegistryNotification::ClipboardOffer 专用路径；此处不再出现。
                    ChannelEvent::ClipboardOffer { .. } => {}
                    ChannelEvent::Snapshot(snap) => {
                        let mut ops = Vec::new();
                        if let Some((status, msg)) = parse_snapshot_health(&snap.state) {
                            self.health
                                .lock()
                                .expect("health")
                                .remote_health
                                .insert(host_id.clone(), (status, msg));
                            let entry = self.health_entry_for(&host_id);
                            if let Ok(raw) = encode_raw(&entry) {
                                ops.push(DeltaOp {
                                    topic: Topic::Health,
                                    op: DeltaOpKind::Upsert,
                                    key: host_id.clone(),
                                    value: Some(raw),
                                });
                            }
                        }
                        self.emit_ops(ops);
                        let mut refreshed_displays = Vec::new();
                        if snapshot_has_displays_key(&snap.state) {
                            self.display.invalidate_host_cache(&host_id).await;
                            if let Ok(listed) = self.refresh_displays(None, true).await {
                                refreshed_displays = listed.displays;
                            }
                        }
                        if !refreshed_displays.is_empty() {
                            self.notify_stream_owners_from_displays(&refreshed_displays)
                                .await;
                        }
                    }
                },
            }
        }

        fn build_health_snapshot(&self) -> SnapshotHealth {
            let guard = self.health.lock().expect("health tracker");
            let mut host_ids: Vec<String> = guard
                .host_active
                .keys()
                .chain(guard.remote_health.keys())
                .cloned()
                .collect();
            host_ids.sort();
            host_ids.dedup();
            let mut items = Vec::with_capacity(1 + host_ids.len());
            items.push(LocalHealthEntry {
                id: "agent".into(),
                status: if guard.agent_alert.is_some() {
                    HealthStatus::Degraded
                } else {
                    HealthStatus::Healthy
                },
                message: guard.agent_alert.clone(),
                lease: None,
                hostname: Some(guard.local_hostname.clone()),
                os_version: Some(guard.local_os_version.clone()),
                outlets: Some(guard.local_outlets.clone()),
            });
            for host_id in host_ids {
                let active = guard.host_active.get(&host_id).copied().unwrap_or(false);
                let remote = guard.remote_health.get(&host_id);
                items.push(build_host_health_entry(&host_id, active, remote));
            }
            SnapshotHealth { items }
        }
    }

    impl SnapshotProvider for AgentLocalService {
        fn snapshot(&self) -> BoxFuture<'_, StateSnapshot> {
            Box::pin(async move {
                let seq = self.feed.seq();
                let hosts = self.decorated_hosts_snapshot().await;
                let channels = self.decorated_channel_snapshots().await;
                let displays = SnapshotDisplays {
                    items: self
                        .refresh_displays(None, false)
                        .await
                        .map(|r| r.displays)
                        .unwrap_or_default(),
                };
                let transfers = SnapshotTransfers { items: Vec::new() };
                let health = self.build_health_snapshot();
                let clipboard = self.clipboard.snapshot(None).await;
                let policy_rules = {
                    let mut keys = self.policy_keys.lock().await;
                    let rules = self.policy.list_rules().await.rules;
                    keys.extend(rules.iter().map(|rule| rule.id.clone()));
                    rules
                };
                let policies = SnapshotPolicies {
                    items: policy_rules,
                };
                let events = self.feed.events();

                StateSnapshot {
                    seq,
                    hosts: encode_raw(&hosts).expect("encode hosts snapshot"),
                    channels: encode_raw(&channels).expect("encode channels snapshot"),
                    displays: encode_raw(&displays).expect("encode displays snapshot"),
                    transfers: encode_raw(&transfers).expect("encode transfers snapshot"),
                    health: encode_raw(&health).expect("encode health snapshot"),
                    clipboard: Some(encode_raw(&clipboard).expect("encode clipboard snapshot")),
                    policies: Some(encode_raw(&policies).expect("encode policies snapshot")),
                    events: Some(encode_raw(&events).expect("encode events snapshot")),
                }
            })
        }
    }

    impl LocalService for AgentLocalService {
        fn hosts_list(&self) -> BoxFuture<'_, Result<LocalHostsListResult, WireError>> {
            Box::pin(async move {
                let snap = self.decorated_hosts_snapshot().await;
                Ok(LocalHostsListResult { hosts: snap.items })
            })
        }

        fn discover_scan(
            &self,
            params: LocalDiscoverScanParams,
        ) -> BoxFuture<'_, Result<LocalDiscoverResult, WireError>> {
            Box::pin(async move {
                self.discover
                    .scan(&params)
                    .await
                    .map_err(|message| wire_err(ErrorCode::InvalidParams, message))
            })
        }

        fn discover_list(&self) -> BoxFuture<'_, Result<LocalDiscoverResult, WireError>> {
            Box::pin(async move { Ok(self.discover.list().await) })
        }

        fn hosts_pair_cpace(
            &self,
            params: LocalHostsPairCpaceParams,
        ) -> BoxFuture<'_, Result<LocalHostsPairCpaceResult, WireError>> {
            Box::pin(async move {
                let before: HashSet<String> = self
                    .registry
                    .list_hosts()
                    .await
                    .hosts
                    .into_iter()
                    .map(|host| host.id)
                    .collect();
                let mut result = pair::pair_cpace(self.registry.clone(), params).await?;
                if result.status == ws_proto::local::LocalPairCpaceStatus::Paired
                    && let Some(mut host) = result.host.take()
                {
                    let added = !before.contains(&host.id);
                    host = self.decorate_host_summary(host).await;
                    self.emit_host_upsert(&host.id).await;
                    self.emit_channel_upsert(&host.id).await;
                    self.emit_clipboard_upsert(&host.id).await;
                    let health = self.health_entry_for(&host.id);
                    if let Ok(raw) = encode_raw(&health) {
                        self.emit_topic_upsert(Topic::Health, host.id.clone(), Some(raw));
                    }
                    if added {
                        self.feed
                            .record(LocalEventKind::HostAdded, Some(&host.id), None, None);
                    }
                    result.host = Some(host);
                }
                Ok(result)
            })
        }

        fn hosts_put(
            &self,
            params: LocalHostsPutParams,
        ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
            Box::pin(async move {
                let (res, revision) = self
                    .registry
                    .put_host_with_revision(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                Ok(self.finish_hosts_put_result(res, revision).await)
            })
        }

        fn hosts_put_endpoints(
            &self,
            params: LocalHostsPutEndpointsParams,
        ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
            Box::pin(async move {
                let (res, revision) = self
                    .registry
                    .put_host_endpoints_with_revision(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                Ok(self.finish_hosts_put_result(res, revision).await)
            })
        }

        fn hosts_remove(
            &self,
            params: LocalHostsRemoveParams,
        ) -> BoxFuture<'_, Result<LocalHostsRemoveResult, WireError>> {
            Box::pin(async move {
                let id = params.id.clone();
                if self.stream.is_streaming(&id).await {
                    if params.confirm_streaming != Some(true) {
                        return Err(wire_err(
                            ErrorCode::InvalidParams,
                            format!(
                                "host '{id}' is currently streaming; pass confirm_streaming=true to stop and remove"
                            ),
                        ));
                    }
                    let _ = self
                        .stream
                        .stop(LocalStreamStopParams {
                            host_id: id.clone(),
                            end_remote_session: Some(false),
                        })
                        .await;
                }
                let res = self
                    .registry
                    .remove_host(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if res.removed {
                    self.stop_stream_if_host_unavailable(&id).await;
                    {
                        let mut guard = self.health.lock().expect("health");
                        guard.host_active.remove(&id);
                        guard.remote_health.remove(&id);
                    }
                    self.host_meta.lock().expect("host_meta").remove(&id);
                    self.emit_topic_remove(Topic::Hosts, id.clone());
                    self.emit_topic_remove(Topic::Channels, id.clone());
                    self.emit_topic_remove(Topic::Health, id.clone());
                    self.emit_clipboard_remove_guarded(&id).await;
                    self.remove_host_displays_if_unavailable(&id).await;
                }
                Ok(res)
            })
        }

        fn hosts_check(
            &self,
            params: LocalHostsCheckParams,
        ) -> BoxFuture<'_, Result<LocalHostsCheckResult, WireError>> {
            Box::pin(async move {
                if let Some(specs) = params.candidate_endpoints.as_deref() {
                    let host_id = params.host_id.as_deref().ok_or_else(|| {
                        wire_err(ErrorCode::InvalidParams, "candidate probe requires host_id")
                    })?;
                    return self
                        .registry
                        .check_candidate_endpoints(host_id, specs)
                        .await
                        .map_err(|e| wire_err(e.error_code(), e.to_string()));
                }
                let (res, probe_revisions) = self
                    .registry
                    .check_hosts_with_revisions(params.host_id.as_deref())
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                let mut updates = Vec::new();
                for h in &res.results {
                    let Some(config) = self.registry.get_host_config(&h.host_id).await else {
                        continue;
                    };
                    let endpoints: Vec<(String, EndpointFingerprint)> = config
                        .endpoints
                        .iter()
                        .map(|endpoint| {
                            (
                                endpoint.id.clone(),
                                EndpointFingerprint::from_config(endpoint),
                            )
                        })
                        .collect();
                    updates.push((h.host_id.clone(), endpoints));
                }
                if !updates.is_empty() {
                    let hosts_snap = self.decorated_hosts_snapshot().await;
                    let ch_snap = self.decorated_channel_snapshots().await;
                    let mut pending: HashMap<String, (DeltaOp, DeltaOp)> = HashMap::new();
                    for (hid, _) in &updates {
                        let Some(check_result) =
                            res.results.iter().find(|result| &result.host_id == hid)
                        else {
                            continue;
                        };
                        let Some(host) = hosts_snap.items.iter().find(|host| &host.id == hid)
                        else {
                            continue;
                        };
                        let Some(channel) =
                            ch_snap.items.iter().find(|channel| &channel.host_id == hid)
                        else {
                            continue;
                        };
                        let mut host = host.clone();
                        Self::apply_checked_rtts_to_host(&mut host, &check_result.endpoints);
                        let mut channel = channel.clone();
                        Self::apply_checked_rtts_to_channel(&mut channel, &check_result.endpoints);
                        let (Ok(host_raw), Ok(channel_raw)) =
                            (encode_raw(&host), encode_raw(&channel))
                        else {
                            continue;
                        };
                        pending.insert(
                            hid.clone(),
                            (
                                DeltaOp {
                                    topic: Topic::Hosts,
                                    op: DeltaOpKind::Upsert,
                                    key: host.id.clone(),
                                    value: Some(host_raw),
                                },
                                DeltaOp {
                                    topic: Topic::Channels,
                                    op: DeltaOpKind::Upsert,
                                    key: channel.host_id.clone(),
                                    value: Some(channel_raw),
                                },
                            ),
                        );
                    }
                    self.registry
                        .publish_for_matching_host_revisions(&probe_revisions, |matching_ids| {
                            let mut matching_ids: Vec<&String> = matching_ids.iter().collect();
                            matching_ids.sort();
                            let mut ops_to_emit = Vec::new();
                            for host_id in matching_ids {
                                let Some((host_op, channel_op)) = pending.remove(host_id) else {
                                    continue;
                                };
                                let Some((_, endpoints)) =
                                    updates.iter().find(|(id, _)| id == host_id)
                                else {
                                    continue;
                                };
                                let Some(check_result) =
                                    res.results.iter().find(|result| &result.host_id == host_id)
                                else {
                                    continue;
                                };
                                if self.cache_endpoint_rtts(
                                    host_id,
                                    endpoints,
                                    &check_result.endpoints,
                                ) {
                                    ops_to_emit.push(host_op);
                                    ops_to_emit.push(channel_op);
                                }
                            }
                            if !ops_to_emit.is_empty() {
                                self.emit_ops(ops_to_emit);
                            }
                        })
                        .await;
                }
                Ok(res)
            })
        }

        fn hosts_bootstrap(
            &self,
            params: LocalHostsBootstrapParams,
        ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .bootstrap
                    .bootstrap(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                self.emit_bootstrap_delta(&res).await;
                Ok(res)
            })
        }

        fn hosts_bootstrap_observed(
            &self,
            params: LocalHostsBootstrapParams,
            observer: ws_agent::bootstrap::BootstrapObserver,
        ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .bootstrap
                    .bootstrap_observed(params, observer)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.public_summary()))?;
                self.emit_bootstrap_delta(&res).await;
                Ok(res)
            })
        }

        fn hosts_cancel_bootstrap(
            &self,
            params: LocalCancelBootstrapParams,
        ) -> BoxFuture<'_, Result<LocalCancelBootstrapResult, WireError>> {
            Box::pin(async move { Ok(self.bootstrap.cancel(params.bootstrap_id.as_deref()).await) })
        }

        fn channel_force(
            &self,
            params: LocalChannelForceParams,
        ) -> BoxFuture<'_, Result<LocalChannelForceResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .registry
                    .force_channel(&params.host_id, params.endpoint_id)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                self.emit_channel_upsert(&res.host_id).await;
                Ok(res)
            })
        }

        fn display_list(
            &self,
            params: LocalDisplayListParams,
        ) -> BoxFuture<'_, Result<LocalDisplayListResult, WireError>> {
            Box::pin(async move {
                let listed = if params.host_id.is_none() {
                    self.refresh_displays(None, true)
                        .await
                        .map_err(|e| wire_err(e.error_code(), e.to_string()))?
                } else {
                    self.display
                        .list_displays(params.host_id.as_deref())
                        .await
                        .map_err(|e| wire_err(e.error_code(), e.to_string()))?
                };
                if params.host_id.is_none() {
                    self.notify_stream_owners_from_displays(&listed.displays)
                        .await;
                }
                Ok(listed)
            })
        }

        fn display_read_vcp(
            &self,
            params: LocalDisplayReadVcpParams,
        ) -> BoxFuture<'_, Result<VcpValue, WireError>> {
            Box::pin(async move {
                self.display
                    .read_vcp(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn display_set_vcp(
            &self,
            params: LocalDisplaySetVcpParams,
        ) -> BoxFuture<'_, Result<LocalDisplaySetVcpResult, WireError>> {
            Box::pin(async move {
                let edid = params.edid_hash.as_str().to_owned();
                let res = self
                    .display
                    .set_vcp(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                let _ = self.refresh_displays(None, true).await;
                let owner = self.display.cached_owner_config_host_id(&edid).await;
                self.stream
                    .on_display_owner_changed(&edid, owner.as_deref())
                    .await;
                Ok(res)
            })
        }

        fn display_ensure_capture_target(
            &self,
            params: LocalDisplayEnsureCaptureTargetParams,
        ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, WireError>> {
            Box::pin(async move {
                self.display
                    .ensure_capture_target(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn policy_list(&self) -> BoxFuture<'_, Result<LocalPolicyListResult, WireError>> {
            Box::pin(async move { Ok(self.policy.list_rules().await) })
        }

        fn host_privacy_status(
            &self,
            params: LocalHostPrivacyStatusParams,
        ) -> BoxFuture<'_, Result<LocalHostPrivacyStatusResult, WireError>> {
            Box::pin(async move {
                let initial = self
                    .registry
                    .get_host_config(&params.host_id)
                    .await
                    .ok_or_else(|| wire_err(ErrorCode::InvalidParams, "host not found"))?;
                let privacy = self.registry.fetch_privacy_status(&params.host_id).await;
                let current = self
                    .registry
                    .get_host_config(&params.host_id)
                    .await
                    .ok_or_else(|| {
                        wire_err(
                            ErrorCode::InvalidParams,
                            "host configuration changed; retry",
                        )
                    })?;
                if current.pinned_spki_sha256 != initial.pinned_spki_sha256
                    || current.os != initial.os
                {
                    return Err(wire_err(
                        ErrorCode::InvalidParams,
                        "host configuration changed; retry",
                    ));
                }
                let privacy = privacy.filter(|_| current.enabled);
                let onsite_checklist =
                    build_onsite_checklist(LocalOs::from(initial.os), privacy.as_ref(), &[]);
                Ok(LocalHostPrivacyStatusResult {
                    host_id: params.host_id,
                    onsite_checklist,
                    privacy,
                })
            })
        }

        fn policy_check_enable(
            &self,
            params: LocalPolicyCheckEnableParams,
        ) -> BoxFuture<'_, Result<LocalPolicyCheckEnableResult, WireError>> {
            Box::pin(async move {
                let allowed = self
                    .policy
                    .check_enable(&params.id)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                Ok(LocalPolicyCheckEnableResult {
                    id: params.id,
                    allowed,
                })
            })
        }

        fn policy_set_enabled(
            &self,
            params: LocalPolicySetEnabledParams,
        ) -> BoxFuture<'_, Result<LocalPolicyRuleSummary, WireError>> {
            Box::pin(async move {
                let mut keys = self.policy_keys.lock().await;
                let summary = self
                    .policy
                    .set_enabled(&params.id, params.enabled)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if let Ok(raw) = encode_raw(&summary) {
                    keys.insert(summary.id.clone());
                    self.emit_ops(vec![DeltaOp {
                        topic: Topic::Policies,
                        op: DeltaOpKind::Upsert,
                        key: summary.id.clone(),
                        value: Some(raw),
                    }]);
                }
                Ok(summary)
            })
        }

        fn policy_reload(&self) -> BoxFuture<'_, Result<LocalPolicyReloadResult, WireError>> {
            Box::pin(async move {
                let mut keys = self.policy_keys.lock().await;
                let res = self
                    .policy
                    .reload_from_disk()
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                let rules = self.policy.list_rules().await.rules;
                let mut fresh = HashSet::new();
                let mut ops = Vec::new();
                for rule in &rules {
                    fresh.insert(rule.id.clone());
                    if let Ok(raw) = encode_raw(rule) {
                        ops.push(DeltaOp {
                            topic: Topic::Policies,
                            op: DeltaOpKind::Upsert,
                            key: rule.id.clone(),
                            value: Some(raw),
                        });
                    }
                }
                ops.extend(keys.difference(&fresh).map(|id| DeltaOp {
                    topic: Topic::Policies,
                    op: DeltaOpKind::Remove,
                    key: id.clone(),
                    value: None,
                }));
                *keys = fresh;
                self.emit_ops(ops);
                Ok(res)
            })
        }

        fn policy_validate(
            &self,
            params: LocalPolicyValidateParams,
        ) -> BoxFuture<'_, Result<LocalPolicyValidateResult, WireError>> {
            Box::pin(async move {
                self.policy
                    .validate_rule(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn policy_put(
            &self,
            params: LocalPolicyPutParams,
        ) -> BoxFuture<'_, Result<LocalPolicyRuleSummary, WireError>> {
            Box::pin(async move {
                let original_id = params.original_id.clone();
                let mut keys = self.policy_keys.lock().await;
                let summary = self
                    .policy
                    .put_rule(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                let ops = policy_put_delta_ops(original_id.as_deref(), &summary);
                if let Some(original_id) = original_id
                    && original_id != summary.id
                {
                    keys.remove(&original_id);
                }
                keys.insert(summary.id.clone());
                self.emit_ops(ops);
                Ok(summary)
            })
        }

        fn policy_delete(
            &self,
            params: LocalPolicyDeleteParams,
        ) -> BoxFuture<'_, Result<LocalPolicyDeleteResult, WireError>> {
            Box::pin(async move {
                let id = params.id.clone();
                let mut keys = self.policy_keys.lock().await;
                let result = self
                    .policy
                    .delete_rule(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if result.deleted {
                    keys.remove(&id);
                    self.emit_topic_remove(Topic::Policies, id);
                }
                Ok(result)
            })
        }

        fn clipboard_status(
            &self,
            params: LocalClipboardStatusParams,
        ) -> BoxFuture<'_, Result<LocalClipboardStatusResult, WireError>> {
            Box::pin(async move {
                if let Some(ref id) = params.host_id
                    && self.registry.get_host_config(id).await.is_none()
                {
                    return Err(wire_err(ErrorCode::InvalidParams, "host not found"));
                }
                Ok(self.clipboard.snapshot(params.host_id.as_deref()).await)
            })
        }

        fn clipboard_settings(
            &self,
            params: LocalClipboardSettingsParams,
        ) -> BoxFuture<'_, Result<ws_proto::local::LocalClipboardState, WireError>> {
            Box::pin(async move {
                if params.enabled.is_none()
                    && params.text.is_none()
                    && params.image.is_none()
                    && params.auto_fetch_files.is_none()
                {
                    return Err(wire_err(
                        ErrorCode::InvalidParams,
                        "at least one clipboard setting is required",
                    ));
                }
                let Some(before) = self.registry.get_host_config(&params.host_id).await else {
                    return Err(wire_err(ErrorCode::InvalidParams, "host not found"));
                };
                if before.os != ws_proto::config::hosts::Os::Macos {
                    return Err(wire_err(
                        ErrorCode::NotSupported,
                        "clipboard settings are macOS-only",
                    ));
                }
                let updated = self
                    .registry
                    .set_clipboard(params.clone())
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                // 租约失效由 registry reconcile_locked 权威执行（写盘 + 协调完成、
                // 先于本响应返回）；此处仅广播状态增量。
                self.emit_clipboard_upsert(&updated.id).await;
                let snap = self.clipboard.snapshot(Some(&updated.id)).await;
                snap.items.into_iter().next().ok_or_else(|| {
                    wire_err(ErrorCode::Internal, "clipboard state missing after update")
                })
            })
        }

        fn clipboard_cancel(
            &self,
            params: LocalClipboardCancelParams,
        ) -> BoxFuture<'_, Result<LocalClipboardCancelResult, WireError>> {
            Box::pin(async move {
                if self
                    .registry
                    .get_host_config(&params.host_id)
                    .await
                    .is_none()
                {
                    return Err(wire_err(ErrorCode::InvalidParams, "host not found"));
                }
                let cancelled = self.clipboard.cancel(&params.host_id);
                Ok(LocalClipboardCancelResult { cancelled })
            })
        }

        fn clipboard_pull(
            &self,
            params: LocalClipboardPullParams,
        ) -> BoxFuture<'_, Result<LocalClipboardPullResult, WireError>> {
            Box::pin(async move {
                self.clipboard
                    .pull_file(&params.host_id, params.offer_id)
                    .await
                    .map_err(|error| wire_err(error.code, error.message))
            })
        }

        fn trust_list(&self) -> BoxFuture<'_, Result<LocalTrustListResult, WireError>> {
            Box::pin(async move { Ok(self.registry.trust_list().await) })
        }

        fn trust_remove(
            &self,
            params: LocalTrustRemoveParams,
        ) -> BoxFuture<'_, Result<LocalTrustRemoveResult, WireError>> {
            Box::pin(async move {
                let normalized = params.spki_sha256.trim().to_ascii_lowercase();
                let removed_host_id = self
                    .registry
                    .hosts_snapshot()
                    .await
                    .items
                    .into_iter()
                    .find(|h| h.pinned_spki_sha256 == normalized)
                    .map(|h| h.id);
                let res = self
                    .registry
                    .trust_remove(&params.spki_sha256)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if res.removed
                    && let Some(id) = removed_host_id
                {
                    let _ = self
                        .stream
                        .stop(LocalStreamStopParams {
                            host_id: id.clone(),
                            end_remote_session: Some(false),
                        })
                        .await;
                    self.host_meta.lock().expect("host_meta").remove(&id);
                    {
                        let mut guard = self.health.lock().expect("health");
                        guard.host_active.remove(&id);
                        guard.remote_health.remove(&id);
                    }
                    self.emit_topic_remove(Topic::Hosts, id.clone());
                    self.emit_topic_remove(Topic::Channels, id.clone());
                    self.emit_topic_remove(Topic::Health, id.clone());
                    self.emit_clipboard_remove_guarded(&id).await;
                    self.remove_host_displays_if_unavailable(&id).await;
                }
                Ok(res)
            })
        }

        fn stream_pair(
            &self,
            params: LocalStreamPairParams,
        ) -> BoxFuture<'_, Result<LocalStreamPairResult, WireError>> {
            Box::pin(async move {
                self.stream
                    .pair(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn stream_start(
            &self,
            params: LocalStreamStartParams,
        ) -> BoxFuture<'_, Result<LocalStreamStartResult, WireError>> {
            Box::pin(async move {
                self.stream
                    .start(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn stream_stop(
            &self,
            params: LocalStreamStopParams,
        ) -> BoxFuture<'_, Result<LocalStreamStopResult, WireError>> {
            Box::pin(async move {
                self.stream
                    .stop(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }
    }

    fn load_displays_file(paths: &AgentPaths) -> DisplaysFile {
        let path = paths.displays_toml();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match DisplaysFile::from_toml_str(&raw) {
                Ok(file) => file,
                Err(err) => {
                    tracing::warn!(error = %err, "invalid displays.toml; starting with empty monitors");
                    DisplaysFile {
                        monitors: Vec::new(),
                    }
                }
            },
            Err(_) => DisplaysFile {
                monitors: Vec::new(),
            },
        }
    }

    pub fn run(cli: AgentCli) -> i32 {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ws-agent-worker")
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                eprintln!("ws-agent: failed to build Tokio runtime: {err}");
                return 1;
            }
        };
        runtime.block_on(async_main(cli))
    }

    async fn async_main(cli: AgentCli) -> i32 {
        let paths = match cli.root {
            Some(root) => AgentPaths::from_root(root),
            None => match AgentPaths::default_paths() {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("ws-agent: failed to resolve default paths: {err}");
                    return 1;
                }
            },
        };
        if let Err(err) = paths.ensure_dirs() {
            eprintln!("ws-agent: failed to initialize directories: {err}");
            return 1;
        }

        let crash_cfg = CrashConfig {
            dump_dir: paths.crash_dumps_dir(),
            log_path: paths.logs_dir().join("ws-agent-panic.log"),
        };
        if let Err(err) = install_crash_handlers(crash_cfg) {
            eprintln!("ws-agent: warning: crash handler install failed: {err}");
        }

        let _ = tracing_subscriber::fmt()
            .with_target(false)
            .with_max_level(tracing::Level::INFO)
            .try_init();

        let identity = match load_or_create_identity(&paths.identity_dpapi()) {
            Ok(id) => id,
            Err(err) => {
                eprintln!("ws-agent: failed to load DPAPI identity: {err}");
                return 1;
            }
        };
        let host_id_prefix: String = identity.host_id().to_string().chars().take(16).collect();
        tracing::info!(spki_prefix = %host_id_prefix, "ws-agent identity ready");

        let env = Arc::new(Win32NetEnvironment::new());
        let suppressor = SelfWriteSuppressor::default();
        let broadcaster = StateBroadcaster::new();
        let feed = Arc::new(LocalStateFeed::new(broadcaster.clone()));
        let (reg_notify_tx, mut reg_notify_rx) = mpsc::channel::<RegistryNotification>(128);

        // 感知先于注册表启动：剪贴板能力宣告取决于 ClipboardPort 是否可用。
        // AddClipboardFormatListener 失败时 port 为 None，仅降级剪贴板、不影响 R3 功能。
        let (sensor_hub, mut sensor_rx, clipboard_port) =
            match SensorHub::start_with_clipboard(SensorConfig::default()) {
                Ok(tuple) => tuple,
                Err(err) => {
                    eprintln!("ws-agent: failed to start Win32 SensorHub: {err}");
                    return 1;
                }
            };

        let mut capabilities = vec![Capability::Ddc, Capability::PowerDisplay];
        if clipboard_port.is_some() {
            capabilities.push(Capability::Clipboard);
        }

        let registry = match HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: identity.clone(),
            env: env.clone(),
            channel_params: ChannelParams::default(),
            capabilities,
            check_options: CheckOptions::default(),
            self_write_suppressor: Some(suppressor.clone()),
            notifications: Some(reg_notify_tx),
        })
        .await
        {
            Ok(reg) => Arc::new(reg),
            Err(err) => {
                eprintln!("ws-agent: failed to load hosts.toml: {err}");
                let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                return 1;
            }
        };

        let displays_file = load_displays_file(&paths);
        let display = Arc::new(DisplayCoordinator::new(
            DisplayCoordinatorConfig::new(identity.host_id().to_string(), displays_file),
            Arc::new(Win32DdcBackend),
            Arc::new(RegistryRemoteDisplay::new(registry.clone())),
        ));

        let policy_feed = feed.clone();
        let policy = match PolicyEngine::load(
            paths.clone(),
            Arc::new(LivePolicyExecutor::new(registry.clone(), display.clone())),
        ) {
            Ok(p) => Arc::new(p.with_trigger_observer(Arc::new(move |id| {
                policy_feed.record(LocalEventKind::PolicyTriggered, None, Some(id), None);
            }))),
            Err(err) => {
                eprintln!("ws-agent: failed to load policies.toml: {err}");
                registry.shutdown().await;
                return 1;
            }
        };

        let bootstrap = Arc::new(BootstrapManager::new(
            identity.clone(),
            registry.clone(),
            env.clone(),
            BootstrapOptions {
                artifact_dir: cli.bootstrap_artifact_dir,
                ..BootstrapOptions::default()
            },
        ));

        let mut watch_cfg = WatchConfig::new(
            paths.config_dir().to_path_buf(),
            vec![
                "hosts.toml".into(),
                "policies.toml".into(),
                "displays.toml".into(),
            ],
        );
        watch_cfg.suppressor = suppressor;
        let (watcher, mut watch_rx) = match ConfigDirWatcher::start(watch_cfg) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ws-agent: failed to start Win32 ConfigDirWatcher: {err}");
                let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                policy.shutdown().await;
                registry.shutdown().await;
                return 1;
            }
        };

        let host_name = local_hostname();
        let os_ver = local_os_version();
        let initial_outlets = tokio::task::spawn_blocking(probe_local_outlets)
            .await
            .unwrap_or(LocalOutlets {
                tb: false,
                wired: false,
                wifi: false,
            });
        let health = Arc::new(StdMutex::new(HealthTracker {
            agent_alert: None,
            local_hostname: host_name.clone(),
            local_os_version: os_ver,
            local_outlets: initial_outlets,
            host_active: HashMap::new(),
            remote_health: HashMap::new(),
        }));

        let clipboard_feed = feed.clone();
        let clipboard = ClipboardCoordinator::new_with_transfer_observer(
            registry.clone(),
            clipboard_port,
            Some(Arc::new(move |host_id, entry| {
                let kind = match entry.direction {
                    ws_proto::local::ClipboardDirection::Incoming => {
                        LocalEventKind::ClipboardReceived
                    }
                    ws_proto::local::ClipboardDirection::Outgoing => LocalEventKind::ClipboardSent,
                    _ => return,
                };
                clipboard_feed.record(
                    kind,
                    Some(host_id),
                    None,
                    Some((entry.kind, entry.total_bytes)),
                );
            })),
        );
        let (stream_notify_tx, mut stream_notify_rx) = mpsc::channel::<String>(64);
        let stream = Arc::new(StreamManager::new(
            paths.moonlight_dir(),
            host_name,
            Arc::new(RegistryStreamRemote::new(registry.clone(), display.clone())),
            Arc::new(RealMoonlightBackend::default()),
            Some(Arc::new(move |hid| {
                let _ = stream_notify_tx.try_send(hid);
            })),
        ));

        let service = Arc::new(AgentLocalService {
            registry: registry.clone(),
            display: display.clone(),
            policy: policy.clone(),
            bootstrap,
            stream: stream.clone(),
            feed: feed.clone(),
            health: health.clone(),
            clipboard: clipboard.clone(),
            discover: DiscoveryService::new(registry.clone()),
            host_meta: Arc::new(StdMutex::new(HashMap::new())),
            display_keys: Default::default(),
            policy_keys: Default::default(),
            #[cfg(test)]
            host_decoration_hook: StdMutex::new(None),
        });

        let pipe_name = match cli.pipe_suffix {
            Some(ref suffix) => match current_user_sid_string() {
                Ok(sid) => test_pipe_name_for_sid(&sid, suffix),
                Err(err) => {
                    eprintln!("ws-agent: failed to query user SID: {err}");
                    let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                    let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                    policy.shutdown().await;
                    registry.shutdown().await;
                    return 1;
                }
            },
            None => match default_pipe_name() {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("ws-agent: failed to build default pipe name: {err}");
                    let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                    let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                    policy.shutdown().await;
                    registry.shutdown().await;
                    return 1;
                }
            },
        };

        let ipc_server = match LocalIpcServer::start(
            pipe_name.clone(),
            service.clone(),
            broadcaster.clone(),
            LocalIpcConfig::default(),
        ) {
            Ok(srv) => srv,
            Err(err) => {
                eprintln!("ws-agent: failed to bind ws-local named pipe '{pipe_name}': {err}");
                let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                policy.shutdown().await;
                registry.shutdown().await;
                return 1;
            }
        };

        // 感知事件桥接任务（NetworkChanged → 触发出口重评估与本机 outlets 刷新；其余 → PolicyEngine）。
        let sensor_env = env.clone();
        let sensor_policy = policy.clone();
        let sensor_service = service.clone();
        let sensor_task = tokio::spawn(async move {
            while let Some(ev) = sensor_rx.recv().await {
                match ev {
                    SensorEvent::NetworkChanged { initial: false, .. } => {
                        sensor_env.notify_change();
                        if let Ok(outlets) = tokio::task::spawn_blocking(probe_local_outlets).await
                        {
                            sensor_service.update_local_outlets(outlets);
                        }
                    }
                    SensorEvent::NetworkChanged { initial: true, .. } => {}
                    SensorEvent::SessionLocked => {
                        sensor_service.clipboard.on_session_locked();
                        let host_ids: Vec<String> = sensor_service
                            .registry
                            .list_hosts()
                            .await
                            .hosts
                            .into_iter()
                            .map(|host| host.id)
                            .collect();
                        for host_id in host_ids {
                            sensor_service.emit_clipboard_upsert(&host_id).await;
                        }
                        sensor_policy
                            .on_sensor_event(SensorEvent::SessionLocked)
                            .await;
                    }
                    SensorEvent::SessionUnlocked => {
                        sensor_service.clipboard.on_session_unlocked();
                        sensor_policy
                            .on_sensor_event(SensorEvent::SessionUnlocked)
                            .await;
                    }
                    other => {
                        sensor_policy.on_sensor_event(other).await;
                    }
                }
            }
        });

        // 配置文件热监视任务（零轮询 ReadDirectoryChangesW 事件驱动）。
        let watch_service = service.clone();
        let watch_paths = paths.clone();
        let watch_task = tokio::spawn(async move {
            while let Some(ev) = watch_rx.recv().await {
                let lower = ev.file_name.to_ascii_lowercase();
                if lower == "hosts.toml" {
                    let outcome = watch_service.registry.reload_from_disk().await;
                    watch_service.handle_hosts_reload_outcome(outcome).await;
                } else if lower == "policies.toml" {
                    if let Err(err) = watch_service.policy_reload().await {
                        tracing::warn!(error = %err.message, "policies.toml hot reload rejected; keeping previous rules");
                    }
                } else if lower == "displays.toml" {
                    let disp_path = watch_paths.displays_toml();
                    let loaded = tokio::task::spawn_blocking(move || {
                        std::fs::read_to_string(disp_path)
                            .ok()
                            .and_then(|raw| DisplaysFile::from_toml_str(&raw).ok())
                    })
                    .await
                    .ok()
                    .flatten();
                    match loaded {
                        Some(df) => {
                            watch_service.handle_displays_reloaded(df).await;
                        }
                        None => {
                            tracing::warn!(
                                "displays.toml hot reload invalid; keeping previous config"
                            );
                        }
                    }
                }
            }
        });

        // 注册表状态/告警通知桥接任务。
        let bridge_service = service.clone();
        let bridge_task = tokio::spawn(async move {
            while let Some(note) = reg_notify_rx.recv().await {
                bridge_service.handle_registry_notification(note).await;
            }
        });

        // 剪贴板协调器 worker + 元数据变更桥接（仅有界 host_id，绝无正文）。
        let (clip_notify_tx, mut clip_notify_rx) = mpsc::channel::<String>(64);
        let clip_runner = clipboard.clone();
        let clipboard_task = tokio::spawn(async move {
            clip_runner.run(clip_notify_tx).await;
        });
        let clip_bridge_service = service.clone();
        let clip_bridge_task = tokio::spawn(async move {
            while let Some(host_id) = clip_notify_rx.recv().await {
                clip_bridge_service.emit_clipboard_upsert(&host_id).await;
            }
        });

        // 串流状态变更桥接任务（有界 64，零轮询，及时广播 Topic::Hosts 增量）。
        let stream_service = service.clone();
        let stream_bridge_task = tokio::spawn(async move {
            while let Some(host_id) = stream_notify_rx.recv().await {
                stream_service.emit_host_upsert(&host_id).await;
            }
        });

        // 在 Moonlight 的 SDL 串流窗口目标上优化滚轮体验（横向侧滚轮反转 + 修饰键缩放前沿量化）。
        let mut horizontal_scroll = match HorizontalScrollInverter::start() {
            Ok(inverter) => Some(inverter),
            Err(err) => {
                tracing::warn!(error = %err, "horizontal scroll inverter unavailable");
                None
            }
        };

        tracing::info!(pipe = %pipe_name, "ws-agent listening");

        // 等待 Ctrl+C 信号并逆序优雅关停全部组件（含尽力 LeaseDisarm 与按精确 PID 停串流）。
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "ctrl_c listener exited");
        }
        tracing::info!("ws-agent shutting down");

        // 先停止串流并清理托管 INI：此时命名管道与目录独占锁仍未释放。
        stream.shutdown().await;
        if let Some(inverter) = horizontal_scroll.as_mut() {
            inverter.shutdown().await;
        }
        ipc_server.shutdown().await;
        sensor_task.abort();
        watch_task.abort();
        bridge_task.abort();
        clip_bridge_task.abort();
        stream_bridge_task.abort();
        // 剪贴板关停顺序：先失效当前任务租约与 registry 租约（在途传输下一阶段即失败），
        // 再 abort worker 并等待其退出，最后才销毁 Win32 窗口——
        // 确保 pending spawn_blocking 不会在 hwnd 销毁后触碰它
        // （平台提交前的 lock_live 判定此刻必然失败，读取路径对失效 hwnd 仅 OpenClipboard 失败）。
        clipboard.shutdown();
        registry.shutdown().await;
        clipboard_task.abort();
        let _ = clipboard_task.await;
        let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
        let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
        policy.shutdown().await;
        0
    }

    #[cfg(test)]
    mod delta_tests {
        use super::*;
        use std::sync::Condvar;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::{Duration, Instant};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::sync::watch;
        use ws_agent::display::{
            DisplayError, LocalDdcBackend, MASTER_HOST_ID, RemoteDisplayBackend,
        };
        use ws_agent::local_ipc::serve_connection;
        use ws_agent::win32::ddc::{Win32DdcError, Win32Display};
        use ws_core::channel::{ChannelEvent, Egress, ManualEnvironment, NetEnvironment};
        use ws_core::identity::Identity;
        use ws_proto::config::hosts::{EndpointConfig, HostConfig, HostsFile, LinkKind, Os};
        use ws_proto::frame::{
            MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header,
        };
        use ws_proto::local::{
            ClientKind, LocalBootstrapStatus, LocalChannelSnapshot, LocalDisplayState,
            LocalEndpointSpec, LocalHello, LocalHostSummary, LocalLinkKind, LocalMessage,
            LocalMethod, LocalRequest, LocalResponse, LocalVcpReadback, Subscribe, decode_raw,
        };
        use ws_proto::version::API_REVISION;
        use ws_proto::wire::event::{DisplayChanged, Event, EventBody, HealthChanged};
        use ws_proto::wire::ids::{EdidHash, RequestId};
        use ws_proto::wire::rpc::{CaptureTarget, Delivery, DisplayInfo, SetVcpParams, VcpValue};

        const TEST_EDID: &str = "xmi27a1-66a124b6238499cd";
        const TEST_CONNECTOR_ONLY: &str = r"\\.\DISPLAY2";

        #[test]
        fn policy_rename_delta_is_remove_then_upsert() {
            let summary = LocalPolicyRuleSummary {
                id: "new-rule".into(),
                trigger: "master_lid_closed".into(),
                actions_count: 1,
                match_vid_pid: None,
                coalesce_ms: None,
                last_triggered_at: None,
                enabled: Some(true),
                actions: Some(vec![ws_proto::local::LocalPolicyActionKind::DisplayWake]),
                action_specs: Some(vec![ws_proto::local::LocalPolicyActionSpec {
                    r#type: ws_proto::local::LocalPolicyActionKind::DisplayWake,
                    monitor_id: None,
                    target_host: None,
                    host: Some("mac".into()),
                    name: None,
                    delivery: None,
                }]),
            };
            let ops = policy_put_delta_ops(Some("old-rule"), &summary);
            assert_eq!(ops.len(), 2);
            assert_eq!(ops[0].op, DeltaOpKind::Remove);
            assert_eq!(ops[0].key, "old-rule");
            assert_eq!(ops[1].op, DeltaOpKind::Upsert);
            assert_eq!(ops[1].key, "new-rule");
        }

        struct CheckGateEnvironment {
            inner: ManualEnvironment,
            armed: AtomicBool,
            gate: StdMutex<(bool, bool)>,
            gate_cv: Condvar,
        }

        impl CheckGateEnvironment {
            fn new() -> Self {
                Self {
                    inner: ManualEnvironment::new(),
                    armed: AtomicBool::new(false),
                    gate: StdMutex::new((false, false)),
                    gate_cv: Condvar::new(),
                }
            }

            fn arm(&self) {
                *self.gate.lock().unwrap() = (false, false);
                self.armed.store(true, Ordering::SeqCst);
            }

            fn wait_entered(&self) {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut gate = self.gate.lock().unwrap();
                while !gate.0 {
                    let now = Instant::now();
                    if now >= deadline {
                        panic!("hosts.check did not enter the probe gate");
                    }
                    let (next, _) = self
                        .gate_cv
                        .wait_timeout(gate, deadline.saturating_duration_since(now))
                        .unwrap();
                    gate = next;
                }
            }

            fn release(&self) {
                self.armed.store(false, Ordering::SeqCst);
                self.gate.lock().unwrap().1 = true;
                self.gate_cv.notify_all();
            }
        }

        impl NetEnvironment for CheckGateEnvironment {
            fn egress(&self, remote: std::net::SocketAddr) -> Egress {
                self.inner.egress(remote)
            }

            fn egress_with_bind(
                &self,
                remote: std::net::SocketAddr,
                bind: Option<std::net::IpAddr>,
            ) -> Egress {
                if self.armed.load(Ordering::SeqCst) {
                    let mut gate = self.gate.lock().unwrap();
                    gate.0 = true;
                    self.gate_cv.notify_all();
                    while !gate.1 {
                        gate = self.gate_cv.wait(gate).unwrap();
                    }
                }
                self.inner.egress_with_bind(remote, bind)
            }

            fn host_up(&self, host: &str) -> bool {
                self.inner.host_up(host)
            }

            fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
                self.inner.changes()
            }
        }

        impl ws_agent::registry::RegistryEnvironment for CheckGateEnvironment {
            fn register_bind_ip(
                &self,
                remote: std::net::SocketAddr,
                bind_local_ip: Option<std::net::IpAddr>,
            ) {
                self.inner.register_bind_ip(remote, bind_local_ip);
            }

            fn set_host_up(&self, host_id: &str, up: bool) {
                self.inner.set_host_up(host_id, up);
            }
        }

        struct CheckPingHandler;

        impl ws_core::server::ServiceHandler for CheckPingHandler {
            async fn handle(
                &self,
                _peer: &ws_core::server::PeerInfo,
                _call: ws_proto::wire::rpc::RpcCall,
            ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError>
            {
                Err(ws_proto::wire::rpc::WireError {
                    code: ws_proto::error_code::ErrorCode::NotSupported,
                    message: "unused".into(),
                })
            }

            async fn state_snapshot(&self, _peer: &ws_core::server::PeerInfo) -> ws_proto::RawCbor {
                ws_proto::RawCbor::from_bytes(vec![0xf6]).unwrap()
            }
        }

        struct StaticLocalDdc;
        impl LocalDdcBackend for StaticLocalDdc {
            fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
                Ok(vec![
                    Win32Display {
                        device_name: r"\\.\DISPLAY1".into(),
                        device_id: "MONITOR\\XMI27A1".into(),
                        friendly_name: Some("XMI27A1".into()),
                        edid_hash: Some(TEST_EDID.into()),
                        ddc_capable: true,
                        vcp_readback: LocalVcpReadback::ActiveOnly,
                    },
                    Win32Display {
                        device_name: TEST_CONNECTOR_ONLY.into(),
                        device_id: "MONITOR\\GENERIC".into(),
                        friendly_name: Some("Generic".into()),
                        edid_hash: None,
                        ddc_capable: false,
                        vcp_readback: LocalVcpReadback::Unreliable,
                    },
                ])
            }
            fn read_vcp(&self, _edid_hash: &str, _code: u8) -> Result<(u16, u16), Win32DdcError> {
                Ok((0x1B, 0xFF))
            }
            fn set_vcp(
                &self,
                _edid_hash: &str,
                _code: u8,
                _value: u16,
            ) -> Result<(), Win32DdcError> {
                Ok(())
            }
        }

        #[derive(Default)]
        struct EmptyRemoteDisplay {
            state: Arc<AtomicUsize>,
        }
        impl RemoteDisplayBackend for EmptyRemoteDisplay {
            fn known_hosts(&self) -> ws_agent::display::BoxFuture<'_, Vec<String>> {
                Box::pin(async { vec!["mac".into()] })
            }
            fn host_spki(
                &self,
                _host_id: &str,
            ) -> ws_agent::display::BoxFuture<'_, Option<String>> {
                Box::pin(async { None })
            }
            fn list_displays(
                &self,
                host_id: &str,
            ) -> ws_agent::display::BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>>
            {
                let is_mac = host_id == "mac";
                let state = self.state.load(Ordering::SeqCst);
                Box::pin(async move {
                    match state {
                        0 if is_mac => Ok(vec![DisplayInfo {
                            hpd: true,
                            ddc_capable: true,
                            is_virtual: false,
                            edid_hash: Some(EdidHash::from(TEST_EDID)),
                            uuid: Some("mac-uuid".into()),
                            connector: Some("HDMI-1".into()),
                        }]),
                        0 | 1 => Ok(Vec::new()),
                        _ => Err(DisplayError::Remote(
                            "injected remote display enumeration failure".into(),
                        )),
                    }
                })
            }
            fn read_vcp(
                &self,
                _host_id: &str,
                _edid_hash: &str,
                _code: u8,
            ) -> ws_agent::display::BoxFuture<'_, Result<VcpValue, DisplayError>> {
                Box::pin(async { Err(DisplayError::NotSupported("unused".into())) })
            }
            fn set_vcp(
                &self,
                _host_id: &str,
                _params: SetVcpParams,
            ) -> ws_agent::display::BoxFuture<'_, Result<(), DisplayError>> {
                Box::pin(async { Ok(()) })
            }
            fn ensure_capture_target(
                &self,
                _host_id: &str,
                _target: CaptureTarget,
            ) -> ws_agent::display::BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>>
            {
                Box::pin(async { Err(DisplayError::NotSupported("unused".into())) })
            }
        }

        async fn read_msg_timeout(
            client: &mut tokio::io::DuplexStream,
            wait: Duration,
        ) -> Option<LocalMessage> {
            let mut hdr = [0u8; 4];
            tokio::time::timeout(wait, client.read_exact(&mut hdr))
                .await
                .ok()?
                .ok()?;
            let len = parse_frame_header(hdr, MAX_CONTROL_FRAME_LEN).ok()?;
            let mut body = vec![0u8; len];
            tokio::time::timeout(wait, client.read_exact(&mut body))
                .await
                .ok()?
                .ok()?;
            decode_payload::<LocalMessage>(&body).ok()
        }

        async fn recv_delta(client: &mut tokio::io::DuplexStream) -> StateDelta {
            match read_msg_timeout(client, Duration::from_secs(2))
                .await
                .expect("expected StateDelta frame")
            {
                LocalMessage::StateDelta(delta) => delta,
                other => panic!("expected StateDelta, got {other:?}"),
            }
        }

        async fn local_request_collect(
            client: &mut tokio::io::DuplexStream,
            id_byte: u8,
            method: LocalMethod,
            params: ws_proto::RawCbor,
        ) -> (LocalResponse, Vec<StateDelta>) {
            let request_id = RequestId::from([id_byte; 16]);
            let frame = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id,
                delivery: Delivery::AtLeastOnce,
                method,
                params: Some(params),
            }))
            .unwrap();
            client.write_all(&frame).await.unwrap();
            let mut deltas = Vec::new();
            for _ in 0..12 {
                match read_msg_timeout(client, Duration::from_secs(2))
                    .await
                    .expect("expected response or delta")
                {
                    LocalMessage::StateDelta(delta) => deltas.push(delta),
                    LocalMessage::Response(response) if response.request_id == request_id => {
                        return (response, deltas);
                    }
                    other => panic!("unexpected local frame while waiting for response: {other:?}"),
                }
            }
            panic!("timed out waiting for matching local response")
        }

        async fn build_test_service() -> (
            Arc<AgentLocalService>,
            tokio::io::DuplexStream,
            watch::Sender<bool>,
            std::path::PathBuf,
        ) {
            build_test_service_with_remote(Arc::new(EmptyRemoteDisplay::default())).await
        }

        async fn build_test_service_with_remote(
            remote_display: Arc<dyn RemoteDisplayBackend>,
        ) -> (
            Arc<AgentLocalService>,
            tokio::io::DuplexStream,
            watch::Sender<bool>,
            std::path::PathBuf,
        ) {
            build_test_service_with_remote_and_env(
                remote_display,
                Identity::generate().unwrap(),
                Arc::new(ManualEnvironment::new()),
            )
            .await
        }

        async fn build_test_service_with_remote_and_env<E>(
            remote_display: Arc<dyn RemoteDisplayBackend>,
            identity: Identity,
            env: Arc<E>,
        ) -> (
            Arc<AgentLocalService>,
            tokio::io::DuplexStream,
            watch::Sender<bool>,
            std::path::PathBuf,
        )
        where
            E: ws_agent::registry::RegistryEnvironment + 'static,
        {
            let root = std::env::temp_dir().join(format!(
                "wsh-main-delta-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            let paths = AgentPaths::from_root(&root);
            paths.ensure_dirs().unwrap();
            let registry = Arc::new(
                HostRegistry::load_and_start(RegistryConfig {
                    paths: paths.clone(),
                    identity: identity.clone(),
                    env: env.clone(),
                    channel_params: ChannelParams::default(),
                    capabilities: vec![Capability::Ddc],
                    check_options: CheckOptions::default(),
                    self_write_suppressor: None,
                    notifications: None,
                })
                .await
                .unwrap(),
            );
            registry
                .upsert_trusted_host(HostConfig {
                    id: "mac".into(),
                    label: "Mac".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: "33".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19991".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            let displays_toml = format!(
                r#"
[[monitors]]
id = "main-4k"
label = "XMI27A1"
mode = "shared_multi_input"
edid_hash = "{TEST_EDID}"
switch_cooldown_s = 0

[[monitors.inputs]]
host_id = "{MASTER_HOST_ID}"
port_label = "USB-C"
vcp_code = 0x60
vcp_value = 0x1B
vcp_readback = "active_only"
hpd_on_switch_away = "kept"
"#
            );
            let df = DisplaysFile::from_toml_str(&displays_toml).unwrap();
            let display = Arc::new(DisplayCoordinator::new(
                DisplayCoordinatorConfig::new(identity.host_id().to_string(), df),
                Arc::new(StaticLocalDdc),
                remote_display,
            ));
            let policy = Arc::new(
                PolicyEngine::load(
                    paths.clone(),
                    Arc::new(LivePolicyExecutor::new(registry.clone(), display.clone())),
                )
                .unwrap(),
            );
            let bootstrap = Arc::new(BootstrapManager::new(
                identity,
                registry.clone(),
                env,
                BootstrapOptions::default(),
            ));
            let broadcaster = StateBroadcaster::new();
            let stream = Arc::new(StreamManager::new(
                paths.moonlight_dir(),
                "TEST-MASTER".into(),
                Arc::new(RegistryStreamRemote::new(registry.clone(), display.clone())),
                Arc::new(RealMoonlightBackend::default()),
                None,
            ));
            let service = Arc::new(AgentLocalService {
                clipboard: ClipboardCoordinator::new(registry.clone(), None),
                discover: DiscoveryService::new(registry.clone()),
                registry,
                display,
                policy,
                bootstrap,
                stream,
                feed: Arc::new(LocalStateFeed::new(broadcaster.clone())),
                health: Arc::new(StdMutex::new(HealthTracker {
                    agent_alert: None,
                    local_hostname: "TEST-MASTER".into(),
                    local_os_version: "Windows 11".into(),
                    local_outlets: LocalOutlets {
                        tb: true,
                        wired: false,
                        wifi: true,
                    },
                    host_active: HashMap::new(),
                    remote_health: HashMap::new(),
                })),
                host_meta: Arc::new(StdMutex::new(HashMap::new())),
                display_keys: Default::default(),
                policy_keys: Default::default(),
                host_decoration_hook: StdMutex::new(None),
            });

            let (mut client, server) = tokio::io::duplex(64 * 1024);
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            tokio::spawn(serve_connection(
                server,
                service.clone(),
                broadcaster,
                LocalIpcConfig::default(),
                shutdown_rx,
            ));

            // 握手并订阅全部 4 个主题。
            let hello = encode_frame(&LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }))
            .unwrap();
            client.write_all(&hello).await.unwrap();
            let sub_req = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([7u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![
                            Topic::Hosts,
                            Topic::Channels,
                            Topic::Displays,
                            Topic::Health,
                            Topic::Policies,
                        ],
                    })
                    .unwrap(),
                ),
            }))
            .unwrap();
            client.write_all(&sub_req).await.unwrap();
            // 消耗初始 Response + StateSnapshot。
            let first = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();
            assert!(matches!(first, LocalMessage::Response(_)));
            let snap = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();
            assert!(matches!(snap, LocalMessage::StateSnapshot(_)));

            (service, client, shutdown_tx, root)
        }

        async fn subscribe_events_client(
            service: Arc<AgentLocalService>,
            shutdown_tx: &watch::Sender<bool>,
        ) -> tokio::io::DuplexStream {
            let (mut client, server) = tokio::io::duplex(64 * 1024);
            let broadcaster = service.feed.broadcaster.clone();
            tokio::spawn(serve_connection(
                server,
                service,
                broadcaster,
                LocalIpcConfig::default(),
                shutdown_tx.subscribe(),
            ));
            let hello = encode_frame(&LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }))
            .unwrap();
            client.write_all(&hello).await.unwrap();
            let sub_req = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([91u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![Topic::Events],
                    })
                    .unwrap(),
                ),
            }))
            .unwrap();
            client.write_all(&sub_req).await.unwrap();
            let first = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();
            assert!(matches!(first, LocalMessage::Response(_)));
            let snap = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();
            assert!(matches!(snap, LocalMessage::StateSnapshot(_)));
            client
        }

        #[tokio::test]
        async fn r5_events_delta_retention_eviction_sanitization_and_snapshot_resubscribe() {
            let (service, mut _state_client, shutdown_tx, root) = build_test_service().await;
            let mut client = subscribe_events_client(service.clone(), &shutdown_tx).await;

            let mut deltas = Vec::new();
            for i in 0..65u64 {
                let host_id = if i == 10 { "BAD\nUNTRUSTED" } else { "mac" };
                service
                    .feed
                    .record(LocalEventKind::ChannelOnline, Some(host_id), None, None);
                deltas.push(recv_delta(&mut client).await);
            }

            let first_id: u64 = deltas[0].ops[0]
                .key
                .parse()
                .expect("event delta key must be decimal id");
            for (i, delta) in deltas.iter().enumerate().take(64) {
                assert_eq!(
                    delta.ops.len(),
                    1,
                    "pre-eviction delta {i} must only upsert"
                );
                assert_eq!(delta.ops[0].topic, Topic::Events);
                assert_eq!(delta.ops[0].op, DeltaOpKind::Upsert);
            }
            let eviction = &deltas[64];
            assert!(
                eviction.ops.iter().any(|op| op.topic == Topic::Events
                    && op.op == DeltaOpKind::Upsert
                    && op.key == (first_id + 64).to_string()
                    && op.value.is_some()),
                "65th event delta must upsert the new id: {eviction:?}"
            );
            assert!(
                eviction.ops.iter().any(|op| op.topic == Topic::Events
                    && op.op == DeltaOpKind::Remove
                    && op.key == first_id.to_string()
                    && op.value.is_none()),
                "65th event delta must evict the oldest id in the same delta: {eviction:?}"
            );

            let snap = service.snapshot().await;
            let retained: SnapshotEvents =
                decode_raw(&snap.events.expect("snapshot must include retained events")).unwrap();
            assert_eq!(retained.items.len(), 64);
            assert_eq!(retained.items[0].id, first_id + 64, "newest id first");
            assert_eq!(retained.items[63].id, first_id + 1, "oldest id evicted");
            assert!(retained.items.iter().all(|item| item.id != first_id));
            let invalid = retained
                .items
                .iter()
                .find(|item| item.id == first_id + 10)
                .expect("sanitized invalid-host event itself must remain");
            assert_eq!(invalid.host_id, None);
            assert!(
                retained
                    .items
                    .iter()
                    .all(|item| item.clipboard_kind.is_none() && item.total_bytes.is_none()),
                "channel events must not invent clipboard-only fields"
            );

            // 重新订阅同一主题必须收到内存中保留的同一份最新 64 条历史。
            let resub = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([92u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![Topic::Events],
                    })
                    .unwrap(),
                ),
            }))
            .unwrap();
            client.write_all(&resub).await.unwrap();
            let response = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .expect("expected re-subscribe response");
            assert!(matches!(response, LocalMessage::Response(_)));
            let snapshot_msg = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .expect("expected re-subscribe snapshot");
            let LocalMessage::StateSnapshot(resnapshot) = snapshot_msg else {
                panic!("expected re-subscribe StateSnapshot, got {snapshot_msg:?}");
            };
            let retained_after: SnapshotEvents = decode_raw(
                &resnapshot
                    .events
                    .expect("re-subscribe snapshot must include events"),
            )
            .unwrap();
            let before_ids: Vec<u64> = retained.items.iter().map(|item| item.id).collect();
            let after_ids: Vec<u64> = retained_after.items.iter().map(|item| item.id).collect();
            assert_eq!(after_ids, before_ids);

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r5_displays_delta_removes_unplugged_and_removed_hosts_not_transient_errors() {
            let remote_state = Arc::new(AtomicUsize::new(0));
            let remote_display = Arc::new(EmptyRemoteDisplay {
                state: remote_state.clone(),
            });
            let (service, mut client, shutdown_tx, root) =
                build_test_service_with_remote(remote_display).await;
            let mac_key = format!("mac:{TEST_EDID}");

            let initial = service.snapshot().await;
            let initial_displays: SnapshotDisplays = decode_raw(&initial.displays).unwrap();
            assert!(
                initial_displays.items.iter().any(|d| d.host_id == "mac"
                    && d.edid_hash.as_ref().map(EdidHash::as_str) == Some(TEST_EDID)),
                "initial snapshot must contain the remote fixture display"
            );

            let display_changed = |seq| {
                ChannelEvent::Event(Event {
                    seq,
                    body: EventBody::DisplayChanged(DisplayChanged {
                        displays: Vec::new(),
                    }),
                })
            };

            // 远端枚举失败不是完整样本：不得把它误判为拔屏。
            remote_state.store(2, Ordering::SeqCst);
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: display_changed(1),
                })
                .await;
            let transient_delta = recv_delta(&mut client).await;
            assert!(
                !transient_delta.ops.iter().any(|o| {
                    o.topic == Topic::Displays && o.op == DeltaOpKind::Remove && o.key == mac_key
                }),
                "transient remote enumeration error must not remove {mac_key}: {:?}",
                transient_delta.ops
            );

            // 同一主机成功返回空列表才是完整样本：只移除该主机自己的显示器 key。
            remote_state.store(1, Ordering::SeqCst);
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: display_changed(2),
                })
                .await;
            let empty_delta = recv_delta(&mut client).await;
            let display_removes: Vec<&DeltaOp> = empty_delta
                .ops
                .iter()
                .filter(|o| o.topic == Topic::Displays && o.op == DeltaOpKind::Remove)
                .collect();
            assert_eq!(display_removes.len(), 1);
            assert_eq!(display_removes[0].key, mac_key);
            assert!(display_removes[0].value.is_none());
            assert!(
                empty_delta.ops.iter().any(|o| o.topic == Topic::Displays
                    && o.op == DeltaOpKind::Upsert
                    && o.key == format!("{MASTER_HOST_ID}:{TEST_EDID}")),
                "local display keys must be untouched by the remote removal"
            );

            // 下一次成功观测到显示器后，同一 key 必须重新 Upsert。
            remote_state.store(0, Ordering::SeqCst);
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: display_changed(3),
                })
                .await;
            let restored_delta = recv_delta(&mut client).await;
            assert!(
                restored_delta.ops.iter().any(|o| o.topic == Topic::Displays
                    && o.op == DeltaOpKind::Upsert
                    && o.key == mac_key),
                "restored remote display must be upserted"
            );

            // 权威主机移除也清除该主机已发布显示器 key；不得碰其他 host 的 display key。
            let removed = service
                .hosts_remove(LocalHostsRemoveParams {
                    id: "mac".into(),
                    confirm_streaming: None,
                })
                .await
                .unwrap();
            assert!(removed.removed);
            let mut removal_ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                removal_ops.extend(delta.ops);
            }
            let host_display_removes: Vec<&DeltaOp> = removal_ops
                .iter()
                .filter(|o| o.topic == Topic::Displays && o.op == DeltaOpKind::Remove)
                .collect();
            assert_eq!(host_display_removes.len(), 1);
            assert_eq!(host_display_removes[0].key, mac_key);
            assert!(host_display_removes[0].value.is_none());

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r5_policy_enabled_delta_snapshot_reload_remove_and_offline_privacy_unknown() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;
            let paths = AgentPaths::from_root(&root);
            std::fs::write(
                paths.policies_toml(),
                r#"
[[rules]]
id = "toggle-test"
trigger = "master_session_locked"
actions = [{ host = "mac", type = "display_wake" }]
"#,
            )
            .unwrap();

            let loaded = service.policy_reload().await.unwrap();
            assert_eq!(loaded.rules_loaded, 1);
            let initial_delta = recv_delta(&mut client).await;
            assert!(
                initial_delta
                    .ops
                    .iter()
                    .any(|op| op.topic == Topic::Policies
                        && op.op == DeltaOpKind::Upsert
                        && op.key == "toggle-test")
            );

            let (response, mut deltas) = local_request_collect(
                &mut client,
                41,
                LocalMethod::PolicySetEnabled,
                encode_raw(&LocalPolicySetEnabledParams {
                    id: "toggle-test".into(),
                    enabled: false,
                })
                .unwrap(),
            )
            .await;
            let raw = response.outcome.expect("policy.set_enabled must succeed");
            let summary: LocalPolicyRuleSummary = decode_raw(&raw).unwrap();
            assert_eq!(summary.id, "toggle-test");
            assert_eq!(summary.enabled, Some(false));
            assert_eq!(
                summary.actions,
                Some(vec![ws_proto::local::LocalPolicyActionKind::DisplayWake])
            );
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(40)).await
            {
                deltas.push(delta);
            }
            let set_op = deltas
                .iter()
                .flat_map(|delta| delta.ops.iter())
                .find(|op| op.topic == Topic::Policies && op.key == "toggle-test")
                .expect("policy.set_enabled must publish policies upsert");
            assert_eq!(set_op.op, DeltaOpKind::Upsert);
            let published: LocalPolicyRuleSummary =
                decode_raw(set_op.value.as_ref().unwrap()).unwrap();
            assert_eq!(published.enabled, Some(false));

            // 新快照必须携带与刚发布增量一致的 enabled=false 状态。
            let snap = service.snapshot().await;
            let policies_raw = snap
                .policies
                .expect("snapshot must include policies section");
            let policies: SnapshotPolicies = decode_raw(&policies_raw).unwrap();
            let stored = policies
                .items
                .iter()
                .find(|rule| rule.id == "toggle-test")
                .expect("snapshot must contain toggled rule");
            assert_eq!(stored.enabled, Some(false));

            // 重载删除规则时必须精确发送 remove；空 policies.toml 是合法空表。
            std::fs::write(paths.policies_toml(), "").unwrap();
            let reloaded = service.policy_reload().await.unwrap();
            assert_eq!(reloaded.rules_loaded, 0);
            let removal_delta = recv_delta(&mut client).await;
            assert!(
                removal_delta
                    .ops
                    .iter()
                    .any(|op| op.topic == Topic::Policies
                        && op.op == DeltaOpKind::Remove
                        && op.key == "toggle-test"
                        && op.value.is_none())
            );

            // 离线主机通过同一方法返回 checklist，但 privacy 必须省略：未知绝不能当作已授权。
            let (privacy_response, _) = local_request_collect(
                &mut client,
                42,
                LocalMethod::HostPrivacyStatus,
                encode_raw(&LocalHostPrivacyStatusParams {
                    host_id: "mac".into(),
                })
                .unwrap(),
            )
            .await;
            let privacy_raw = privacy_response
                .outcome
                .expect("offline registered host privacy query must still return checklist");
            let privacy: LocalHostPrivacyStatusResult = decode_raw(&privacy_raw).unwrap();
            assert_eq!(privacy.host_id, "mac");
            assert!(
                privacy.privacy.is_none(),
                "offline privacy must be unknown, not authorized"
            );
            assert!(!privacy.onsite_checklist.is_empty());

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn bootstrap_dry_run_emits_no_delta_and_completed_carries_host_summary() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. DryRunOk 绝不能发增量。
            let dry_res = LocalHostsBootstrapResult {
                status: LocalBootstrapStatus::DryRunOk,
                bootstrap_id: Some("bs-dry".into()),
                host: None,
                port: None,
                key_type: None,
                sha256_fingerprint: None,
                known_hosts_line: None,
                host_id: Some("mac".into()),
                pinned_spki_sha256: None,
                os: None,
                suggested_endpoints: None,
                suggested_listen: None,
                checks: None,
                onsite_checklist: None,
                steps: None,
            };
            service.emit_bootstrap_delta(&dry_res).await;
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(120))
                    .await
                    .is_none(),
                "DryRunOk must not emit any StateDelta"
            );

            // 2. Completed 必须携带可解码的 LocalHostSummary、LocalChannelSnapshot 与 LocalHealthEntry。
            let mut done_res = dry_res;
            done_res.status = LocalBootstrapStatus::Completed;
            service.emit_bootstrap_delta(&done_res).await;
            let delta = recv_delta(&mut client).await;
            assert_eq!(delta.ops.len(), 3);
            assert_eq!(delta.ops[0].topic, Topic::Hosts);
            assert_eq!(delta.ops[0].op, DeltaOpKind::Upsert);
            assert_eq!(delta.ops[0].key, "mac");
            let raw = delta.ops[0]
                .value
                .as_ref()
                .expect("Completed Hosts Upsert must carry LocalHostSummary value");
            let host: LocalHostSummary = decode_raw(raw).expect("decode LocalHostSummary");
            assert_eq!(host.id, "mac");
            assert_eq!(delta.ops[1].topic, Topic::Channels);
            let ch: LocalChannelSnapshot =
                decode_raw(delta.ops[1].value.as_ref().expect("channel payload"))
                    .expect("decode LocalChannelSnapshot");
            assert_eq!(ch.host_id, "mac");
            assert_eq!(delta.ops[2].topic, Topic::Health);
            assert_eq!(delta.ops[2].op, DeltaOpKind::Upsert);
            assert_eq!(delta.ops[2].key, "mac");
            let health: LocalHealthEntry =
                decode_raw(delta.ops[2].value.as_ref().expect("health payload"))
                    .expect("decode LocalHealthEntry");
            assert_eq!(health.id, "mac");
            assert_eq!(health.status, HealthStatus::Degraded);
            assert_eq!(health.lease, Some(LocalLeaseState::None));

            // 3. hosts.toml 重载 Applied 必须携带 LocalHostSummary + Channels + Health。
            service
                .handle_hosts_reload_outcome(ReloadOutcome::Applied {
                    added: vec!["mac".into()],
                    updated: vec![],
                    removed: vec![],
                    unchanged: vec![],
                })
                .await;
            let reload_delta = recv_delta(&mut client).await;
            assert_eq!(reload_delta.ops.len(), 3);
            let raw = reload_delta.ops[0]
                .value
                .as_ref()
                .expect("hosts reload Upsert must carry LocalHostSummary");
            let reloaded_host: LocalHostSummary =
                decode_raw(raw).expect("decode reloaded LocalHostSummary");
            assert_eq!(reloaded_host.id, "mac");

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn channel_display_and_health_upserts_carry_typed_values_and_spec_keys() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. channel_force 携带 LocalChannelSnapshot。
            service
                .channel_force(LocalChannelForceParams {
                    host_id: "mac".into(),
                    endpoint_id: Some("lan".into()),
                })
                .await
                .unwrap();
            let ch_delta = recv_delta(&mut client).await;
            assert_eq!(ch_delta.ops.len(), 1);
            assert_eq!(ch_delta.ops[0].topic, Topic::Channels);
            assert_eq!(ch_delta.ops[0].key, "mac");
            let ch_snap: LocalChannelSnapshot = decode_raw(
                ch_delta.ops[0]
                    .value
                    .as_ref()
                    .expect("channel_force Upsert must carry LocalChannelSnapshot"),
            )
            .expect("decode LocalChannelSnapshot");
            assert_eq!(ch_snap.host_id, "mac");

            // 2. ChannelStateChanged 携带 LocalChannelSnapshot。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: true,
                })
                .await;
            let ch_note_delta = recv_delta(&mut client).await;
            assert_eq!(ch_note_delta.ops[0].topic, Topic::Channels);
            let ch_snap2: LocalChannelSnapshot = decode_raw(
                ch_note_delta.ops[0]
                    .value
                    .as_ref()
                    .expect("ChannelStateChanged Upsert must carry LocalChannelSnapshot"),
            )
            .expect("decode ChannelStateChanged LocalChannelSnapshot");
            assert_eq!(ch_snap2.host_id, "mac");

            // 3. display_set_vcp 携带 LocalDisplayState 且 key 为 <host_id>:<edid_hash_or_connector>。
            service
                .display_set_vcp(LocalDisplaySetVcpParams {
                    host_id: Some(MASTER_HOST_ID.into()),
                    edid_hash: EdidHash::from(TEST_EDID),
                    code: 0x10,
                    value: 50,
                    force_resync: Some(false),
                    switch_cooldown_s: Some(0),
                })
                .await
                .unwrap();
            let disp_delta = recv_delta(&mut client).await;
            assert!(disp_delta.ops.iter().all(|o| o.topic == Topic::Displays));
            let master_op = disp_delta
                .ops
                .iter()
                .find(|o| o.key == format!("{MASTER_HOST_ID}:{TEST_EDID}"))
                .expect("display_set_vcp must emit master-windows display delta");
            let disp_state: LocalDisplayState = decode_raw(
                master_op
                    .value
                    .as_ref()
                    .expect("display_set_vcp Upsert must carry LocalDisplayState"),
            )
            .expect("decode LocalDisplayState");
            assert_eq!(disp_state.host_id, MASTER_HOST_ID);
            assert_eq!(
                disp_state.edid_hash.as_ref().map(EdidHash::as_str),
                Some(TEST_EDID)
            );
            assert!(
                disp_delta
                    .ops
                    .iter()
                    .any(|o| o.key == format!("mac:{TEST_EDID}")),
                "display_set_vcp must also refresh remote host display sharing the same EDID"
            );

            // 4. displays.toml 重载携带每块屏的 LocalDisplayState，并覆盖 edid_hash 与 connector 回退键。
            service
                .handle_displays_reloaded(DisplaysFile {
                    monitors: Vec::new(),
                })
                .await;
            let reload_disp = recv_delta(&mut client).await;
            assert_eq!(reload_disp.ops.len(), 3);
            let keys: Vec<String> = reload_disp.ops.iter().map(|o| o.key.clone()).collect();
            assert!(keys.contains(&format!("{MASTER_HOST_ID}:{TEST_EDID}")));
            assert!(keys.contains(&format!("{MASTER_HOST_ID}:{TEST_CONNECTOR_ONLY}")));
            assert!(keys.contains(&format!("mac:{TEST_EDID}")));
            for op in &reload_disp.ops {
                assert_eq!(op.topic, Topic::Displays);
                let st: LocalDisplayState = decode_raw(
                    op.value
                        .as_ref()
                        .expect("displays reload Upsert must carry LocalDisplayState"),
                )
                .expect("decode reloaded LocalDisplayState");
                assert!(st.host_id == MASTER_HOST_ID || st.host_id == "mac");
            }

            // 5. ConfigRollbackAlert 携带 "agent" 的 LocalHealthEntry。
            service
                .handle_registry_notification(RegistryNotification::ConfigRollbackAlert {
                    file_name: "hosts.toml".into(),
                    reason: "bad syntax".into(),
                })
                .await;
            let alert_delta = recv_delta(&mut client).await;
            assert_eq!(alert_delta.ops[0].topic, Topic::Health);
            assert_eq!(alert_delta.ops[0].key, "agent");
            let agent_health: LocalHealthEntry = decode_raw(
                alert_delta.ops[0]
                    .value
                    .as_ref()
                    .expect("ConfigRollbackAlert Upsert must carry LocalHealthEntry"),
            )
            .expect("decode agent LocalHealthEntry");
            assert_eq!(agent_health.id, "agent");
            assert_eq!(agent_health.status, HealthStatus::Degraded);

            // 6. RemoteEvent 携带对应 host_id 的 LocalHealthEntry。
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 1,
                        body: EventBody::HealthChanged(HealthChanged {
                            status: HealthStatus::Healthy,
                            message: None,
                        }),
                    }),
                })
                .await;
            let ev_delta = recv_delta(&mut client).await;
            assert_eq!(ev_delta.ops[0].topic, Topic::Health);
            assert_eq!(ev_delta.ops[0].key, "mac");
            let host_health: LocalHealthEntry = decode_raw(
                ev_delta.ops[0]
                    .value
                    .as_ref()
                    .expect("RemoteEvent Upsert must carry LocalHealthEntry"),
            )
            .expect("decode host LocalHealthEntry");
            assert_eq!(host_health.id, "mac");
            assert_eq!(host_health.status, HealthStatus::Healthy);

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r2_3_remote_events_and_complete_delta_coverage() {
            use ws_proto::wire::event::{ControlStateSnapshot, DisplayChanged, OwnerChanged};
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. ChannelStateChanged 同步发射 Channels / Hosts / Health 三主题 Upsert。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: true,
                })
                .await;
            let d1 = recv_delta(&mut client).await;
            let topics1: Vec<Topic> = d1.ops.iter().map(|o| o.topic).collect();
            assert!(
                topics1.contains(&Topic::Channels)
                    && topics1.contains(&Topic::Hosts)
                    && topics1.contains(&Topic::Health),
                "ChannelStateChanged must emit Channels, Hosts, and Health Upserts; got {topics1:?}"
            );

            // 2. 远端 HealthChanged(Degraded, "presence lease expired") 不被在线状态覆盖，且 lease = Expired。
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 2,
                        body: EventBody::HealthChanged(HealthChanged {
                            status: HealthStatus::Degraded,
                            message: Some("presence lease expired".into()),
                        }),
                    }),
                })
                .await;
            let d2 = recv_delta(&mut client).await;
            assert_eq!(d2.ops.len(), 1);
            assert_eq!(d2.ops[0].topic, Topic::Health);
            let h2: LocalHealthEntry = decode_raw(d2.ops[0].value.as_ref().unwrap()).unwrap();
            assert_eq!(h2.status, HealthStatus::Degraded);
            assert_eq!(h2.message.as_deref(), Some("presence lease expired"));
            assert_eq!(h2.lease, Some(LocalLeaseState::Expired));

            // 2b. 不含 health 恢复字段的 ControlStateSnapshot 不得覆盖已记录的 Degraded，且不误发 Health。
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Snapshot(ControlStateSnapshot {
                        seq: 3,
                        state: ws_proto::RawCbor::from_bytes(vec![0xa0]).unwrap(), // empty CBOR map {}
                    }),
                })
                .await;
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(120))
                    .await
                    .is_none(),
                "Snapshot without health field must not emit bogus Health delta"
            );
            assert_eq!(
                service.health_entry_for("mac").status,
                HealthStatus::Degraded
            );

            // 3. DisplayChanged & OwnerChanged 推 Topic::Displays（含 <host_id>:<edid_hash>）且不误推 Health。
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 4,
                        body: EventBody::DisplayChanged(DisplayChanged {
                            displays: Vec::new(),
                        }),
                    }),
                })
                .await;
            let d3 = recv_delta(&mut client).await;
            assert!(d3.ops.iter().all(|o| o.topic == Topic::Displays));
            assert!(
                d3.ops.iter().any(|o| o.key == format!("mac:{TEST_EDID}")),
                "DisplayChanged must emit mac:{TEST_EDID}, got {:?}",
                d3.ops
            );

            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 5,
                        body: EventBody::OwnerChanged(OwnerChanged {
                            edid_hash: EdidHash::from(TEST_EDID),
                            owner: None,
                        }),
                    }),
                })
                .await;
            let d3b = recv_delta(&mut client).await;
            assert!(d3b.ops.iter().all(|o| o.topic == Topic::Displays));
            assert!(
                d3b.ops
                    .iter()
                    .any(|o| o.key == format!("{MASTER_HOST_ID}:{TEST_EDID}"))
            );

            // 3b. Unknown 事件不得误推 Health。
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 6,
                        body: EventBody::Unknown {
                            event: "future_event".into(),
                            data: None,
                        },
                    }),
                })
                .await;
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(120))
                    .await
                    .is_none(),
                "Unknown remote event must not emit Health delta"
            );

            // 4. hosts.toml 重载 Applied：清空 agent_alert 时发 "agent" Healthy；added/updated 补 Channels+Health；removed 清 Health/Channels。
            service
                .handle_registry_notification(RegistryNotification::ConfigRollbackAlert {
                    file_name: "hosts.toml".into(),
                    reason: "syntax".into(),
                })
                .await;
            let _ = recv_delta(&mut client).await;
            service
                .display_keys
                .lock()
                .await
                .entry("old-host".into())
                .or_default()
                .insert("old-host:old-edid".into());
            service
                .handle_hosts_reload_outcome(ReloadOutcome::Applied {
                    added: vec!["mac".into()],
                    updated: vec![],
                    removed: vec!["old-host".into()],
                    unchanged: vec![],
                })
                .await;
            let mut ops4 = recv_delta(&mut client).await.ops;
            while let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                ops4.extend(extra.ops);
            }
            assert!(ops4.iter().any(|o| {
                o.topic == Topic::Health
                    && o.op == DeltaOpKind::Upsert
                    && o.key == "agent"
                    && decode_raw::<LocalHealthEntry>(o.value.as_ref().unwrap())
                        .unwrap()
                        .status
                        == HealthStatus::Healthy
            }));
            assert!(ops4.iter().any(|o| o.topic == Topic::Channels
                && o.key == "mac"
                && o.op == DeltaOpKind::Upsert));
            assert!(ops4.iter().any(|o| o.topic == Topic::Health
                && o.key == "mac"
                && o.op == DeltaOpKind::Upsert));
            assert!(ops4.iter().any(|o| o.topic == Topic::Hosts
                && o.key == "old-host"
                && o.op == DeltaOpKind::Remove));
            assert!(ops4.iter().any(|o| o.topic == Topic::Channels
                && o.key == "old-host"
                && o.op == DeltaOpKind::Remove));
            assert!(ops4.iter().any(|o| o.topic == Topic::Health
                && o.key == "old-host"
                && o.op == DeltaOpKind::Remove));
            assert!(ops4.iter().any(|o| o.topic == Topic::Displays
                && o.key == "old-host:old-edid"
                && o.op == DeltaOpKind::Remove
                && o.value.is_none()));

            // 5. hosts_put 同步发 Hosts + Channels Upsert。
            service
                .hosts_put(LocalHostsPutParams {
                    id: "mac".into(),
                    label: Some("Mac 2".into()),
                    enabled: Some(true),
                    endpoints: vec![ws_proto::local::LocalEndpointSpec {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19991".into(),
                        kind_hint: ws_proto::local::LocalLinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                })
                .await
                .unwrap();
            let d5 = recv_delta(&mut client).await;
            let mut ops5 = d5.ops;
            if let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                ops5.extend(extra.ops);
            }
            assert!(
                ops5.iter().any(|o| o.topic == Topic::Hosts
                    && o.key == "mac"
                    && o.op == DeltaOpKind::Upsert)
            );
            assert!(ops5.iter().any(|o| o.topic == Topic::Channels
                && o.key == "mac"
                && o.op == DeltaOpKind::Upsert));

            // 6. hosts_remove 补发 Health Remove，清理 remote_health。
            service
                .hosts_remove(LocalHostsRemoveParams {
                    id: "mac".into(),
                    confirm_streaming: None,
                })
                .await
                .unwrap();
            let mut rem_ops = recv_delta(&mut client).await.ops;
            while let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                rem_ops.extend(extra.ops);
            }
            assert!(
                rem_ops.iter().any(|o| o.topic == Topic::Hosts
                    && o.key == "mac"
                    && o.op == DeltaOpKind::Remove)
            );
            assert!(rem_ops.iter().any(|o| o.topic == Topic::Channels
                && o.key == "mac"
                && o.op == DeltaOpKind::Remove));
            assert!(rem_ops.iter().any(|o| o.topic == Topic::Health
                && o.key == "mac"
                && o.op == DeltaOpKind::Remove));

            // 7. 重新注册一台主机并经 trust_remove 删除，必须发射 Hosts / Channels / Health 三主题 Remove。
            let spki2 = "55".repeat(32);
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "arch".into(),
                    label: "Arch".into(),
                    os: Os::Linux,
                    enabled: false,
                    pinned_spki_sha256: spki2.parse().unwrap(),
                    ssh_bootstrap_target: "130".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19995".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
            service
                .display_keys
                .lock()
                .await
                .entry("arch".into())
                .or_default()
                .insert("arch:arch-edid".into());
            let tr = service
                .trust_remove(LocalTrustRemoveParams { spki_sha256: spki2 })
                .await
                .unwrap();
            assert!(tr.removed);
            let mut trust_rem_ops = recv_delta(&mut client).await.ops;
            while let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                trust_rem_ops.extend(extra.ops);
            }
            assert!(trust_rem_ops.iter().any(|o| o.topic == Topic::Hosts
                && o.key == "arch"
                && o.op == DeltaOpKind::Remove));
            assert!(trust_rem_ops.iter().any(|o| o.topic == Topic::Channels
                && o.key == "arch"
                && o.op == DeltaOpKind::Remove));
            assert!(trust_rem_ops.iter().any(|o| o.topic == Topic::Health
                && o.key == "arch"
                && o.op == DeltaOpKind::Remove));
            assert!(trust_rem_ops.iter().any(|o| o.topic == Topic::Displays
                && o.key == "arch:arch-edid"
                && o.op == DeltaOpKind::Remove
                && o.value.is_none()));

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn hosts_put_endpoints_emits_host_channel_clipboard_and_health_deltas() {
            let (service, _state_client, shutdown_tx, root) = build_test_service().await;
            let (mut client, server) = tokio::io::duplex(64 * 1024);
            let server_task = tokio::spawn(serve_connection(
                server,
                service.clone(),
                service.feed.broadcaster.clone(),
                LocalIpcConfig::default(),
                shutdown_tx.subscribe(),
            ));
            let hello = encode_frame(&LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }))
            .unwrap();
            client.write_all(&hello).await.unwrap();
            let subscribe = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([88u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![
                            Topic::Hosts,
                            Topic::Channels,
                            Topic::Clipboard,
                            Topic::Health,
                        ],
                    })
                    .unwrap(),
                ),
            }))
            .unwrap();
            client.write_all(&subscribe).await.unwrap();
            assert!(matches!(
                read_msg_timeout(&mut client, Duration::from_secs(2)).await,
                Some(LocalMessage::Response(_))
            ));
            assert!(matches!(
                read_msg_timeout(&mut client, Duration::from_secs(2)).await,
                Some(LocalMessage::StateSnapshot(_))
            ));

            let host = service.registry.get_host_config("mac").await.unwrap();
            let mut endpoints = host.endpoints.clone();
            endpoints.push(EndpointConfig {
                id: "candidate".into(),
                priority: 11,
                addr: "127.0.0.1:19992".parse().unwrap(),
                kind_hint: LinkKind::Wifi,
                via_host: None,
                bind_local_ip: None,
            });
            let result = service
                .hosts_put_endpoints(LocalHostsPutEndpointsParams {
                    id: host.id.clone(),
                    expected_spki_sha256: host.pinned_spki_sha256.to_string(),
                    expected_endpoints: host
                        .endpoints
                        .iter()
                        .map(|ep| LocalEndpointSpec {
                            id: ep.id.clone(),
                            priority: ep.priority,
                            addr: ep.addr.to_string(),
                            kind_hint: LocalLinkKind::from(ep.kind_hint),
                            via_host: ep.via_host.clone(),
                            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                        })
                        .collect(),
                    endpoints: endpoints
                        .iter()
                        .map(|ep| LocalEndpointSpec {
                            id: ep.id.clone(),
                            priority: ep.priority,
                            addr: ep.addr.to_string(),
                            kind_hint: LocalLinkKind::from(ep.kind_hint),
                            via_host: ep.via_host.clone(),
                            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                        })
                        .collect(),
                })
                .await
                .unwrap();
            assert_eq!(result.host.endpoints.len(), 2);
            assert_eq!(result.checks.len(), 2);
            assert!(result.host.sunshine.is_some());
            assert!(result.host.stream.is_some());

            let mut ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                ops.extend(delta.ops);
            }
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Hosts
                    && op.op == DeltaOpKind::Upsert
                    && op.key == "mac"
                    && decode_raw::<LocalHostSummary>(op.value.as_ref().unwrap())
                        .unwrap()
                        .endpoints
                        .len()
                        == 2
            }));
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Channels && op.op == DeltaOpKind::Upsert && op.key == "mac"
            }));
            assert!(
                ops.iter()
                    .any(|op| { op.topic == Topic::Clipboard && op.key == "mac" })
            );
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Health && op.op == DeltaOpKind::Upsert && op.key == "mac"
            }));

            let _ = shutdown_tx.send(true);
            drop(client);
            let _ = server_task.await;
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn clipboard_settings_do_not_swallow_in_flight_hosts_delta() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;
            let mut host = service.registry.get_host_config("mac").await.unwrap();
            host.clipboard.enabled = true;
            service
                .registry
                .upsert_trusted_host(host.clone())
                .await
                .unwrap();
            let (mut result, revision) = service
                .registry
                .put_host_endpoints_with_revision(LocalHostsPutEndpointsParams {
                    id: host.id.clone(),
                    expected_spki_sha256: host.pinned_spki_sha256.to_string(),
                    expected_endpoints: host
                        .endpoints
                        .iter()
                        .map(|ep| LocalEndpointSpec {
                            id: ep.id.clone(),
                            priority: ep.priority,
                            addr: ep.addr.to_string(),
                            kind_hint: LocalLinkKind::from(ep.kind_hint),
                            via_host: ep.via_host.clone(),
                            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                        })
                        .collect(),
                    endpoints: vec![
                        LocalEndpointSpec {
                            id: "lan".into(),
                            priority: 10,
                            addr: "127.0.0.1:19991".into(),
                            kind_hint: LocalLinkKind::Wired,
                            via_host: None,
                            bind_local_ip: None,
                        },
                        LocalEndpointSpec {
                            id: "backup".into(),
                            priority: 20,
                            addr: "127.0.0.1:19992".into(),
                            kind_hint: LocalLinkKind::Wifi,
                            via_host: None,
                            bind_local_ip: None,
                        },
                    ],
                })
                .await
                .unwrap();
            // 模拟保存前采样到的旧 Actor Active 行；随后剪贴板能力翻转会重建 Actor，
            // 但不会推进主机结构代次。
            result.host.state = LocalChannelState::Active;
            service
                .registry
                .set_clipboard(LocalClipboardSettingsParams {
                    host_id: "mac".into(),
                    enabled: Some(false),
                    text: None,
                    image: None,
                    auto_fetch_files: None,
                })
                .await
                .unwrap();

            service.finish_hosts_put_result(result, revision).await;
            let mut ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(150)).await
            {
                ops.extend(delta.ops);
            }
            let published_host = ops
                .iter()
                .rev()
                .find(|op| {
                    op.topic == Topic::Hosts && op.key == "mac" && op.op == DeltaOpKind::Upsert
                })
                .map(|op| decode_raw::<LocalHostSummary>(op.value.as_ref().unwrap()).unwrap())
                .expect("hosts delta must be published");
            let published_channel = ops
                .iter()
                .rev()
                .find(|op| {
                    op.topic == Topic::Channels && op.key == "mac" && op.op == DeltaOpKind::Upsert
                })
                .map(|op| decode_raw::<LocalChannelSnapshot>(op.value.as_ref().unwrap()).unwrap())
                .expect("channels delta must be published");
            let published_health = ops
                .iter()
                .rev()
                .find(|op| {
                    op.topic == Topic::Health && op.key == "mac" && op.op == DeltaOpKind::Upsert
                })
                .map(|op| decode_raw::<LocalHealthEntry>(op.value.as_ref().unwrap()).unwrap())
                .expect("health delta must be published");

            assert_eq!(
                published_host.endpoints.len(),
                2,
                "endpoint update must not be lost"
            );
            assert_ne!(published_host.state, LocalChannelState::Active);
            assert_eq!(published_host.state, published_channel.state);
            assert_eq!(published_health.status, HealthStatus::Degraded);
            assert_eq!(
                service
                    .health
                    .lock()
                    .unwrap()
                    .host_active
                    .get("mac")
                    .copied(),
                Some(false)
            );

            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn hosts_put_resamples_same_actor_status_before_publishing_hosts_channels_health() {
            let identity = Identity::generate().unwrap();
            let (service, mut client, shutdown_tx, root) = build_test_service_with_remote_and_env(
                Arc::new(EmptyRemoteDisplay::default()),
                identity.clone(),
                Arc::new(ManualEnvironment::new()),
            )
            .await;
            let server_identity = Identity::generate().unwrap();
            let server = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            let mut host = service.registry.get_host_config("mac").await.unwrap();
            host.pinned_spki_sha256 = server_identity.host_id().to_string().parse().unwrap();
            host.endpoints[0].addr = server.local_addrs()[0];
            service
                .registry
                .upsert_trusted_host(host.clone())
                .await
                .unwrap();
            let handle = service.registry.channel_handle("mac").await.unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while handle.status().borrow().state != ws_core::channel::ChannelState::Active {
                assert!(Instant::now() < deadline, "test host did not become Active");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let (result, revision) = service
                .registry
                .put_host_with_revision(LocalHostsPutParams {
                    id: "mac".into(),
                    label: None,
                    enabled: None,
                    endpoints: vec![LocalEndpointSpec {
                        id: "lan".into(),
                        priority: 10,
                        addr: host.endpoints[0].addr.to_string(),
                        kind_hint: LocalLinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                })
                .await
                .unwrap();

            let server = Arc::new(server);
            let hook_server = server.clone();
            let hook_handle = handle.clone();
            let hook_calls = Arc::new(AtomicUsize::new(0));
            let hook_calls_for_hook = hook_calls.clone();
            *service.host_decoration_hook.lock().unwrap() = Some(Arc::new(move |_| {
                // 第一次装饰在重采样前；第二次装饰故意在同一 Actor 上把 Active 翻成 Disconnected。
                if hook_calls_for_hook.fetch_add(1, Ordering::SeqCst) == 1 {
                    let server = hook_server.clone();
                    let handle = hook_handle.clone();
                    let shutdown = std::thread::spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap();
                        runtime.block_on(server.shutdown());
                    });
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while handle.status().borrow().state
                        != ws_core::channel::ChannelState::Disconnected
                    {
                        assert!(
                            Instant::now() < deadline,
                            "same Actor did not flip to Disconnected during decoration"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    shutdown.join().unwrap();
                }
            }));

            let finished = service.finish_hosts_put_result(result, revision).await;
            assert_eq!(finished.host.state, LocalChannelState::Disconnected);
            assert_eq!(hook_calls.load(Ordering::SeqCst), 3);

            let mut deltas = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(200)).await
            {
                deltas.push(delta);
            }
            let mut final_host = None;
            let mut final_channel = None;
            let mut final_health = None;
            for delta in deltas {
                let host = delta.ops.iter().rev().find(|op| {
                    op.topic == Topic::Hosts && op.key == "mac" && op.op == DeltaOpKind::Upsert
                });
                let channel = delta.ops.iter().rev().find(|op| {
                    op.topic == Topic::Channels && op.key == "mac" && op.op == DeltaOpKind::Upsert
                });
                if let (Some(host), Some(channel)) = (host, channel) {
                    let host: LocalHostSummary = decode_raw(host.value.as_ref().unwrap()).unwrap();
                    let channel: LocalChannelSnapshot =
                        decode_raw(channel.value.as_ref().unwrap()).unwrap();
                    assert_eq!(
                        host.state, channel.state,
                        "Hosts and Channels from one delta must never mix channel states"
                    );
                    final_host = Some(host);
                    final_channel = Some(channel);
                }
                if let Some(health) = delta.ops.iter().rev().find(|op| {
                    op.topic == Topic::Health && op.key == "mac" && op.op == DeltaOpKind::Upsert
                }) {
                    final_health = Some(
                        decode_raw::<LocalHealthEntry>(health.value.as_ref().unwrap()).unwrap(),
                    );
                }
            }
            assert_eq!(final_host.unwrap().state, LocalChannelState::Disconnected);
            assert_eq!(
                final_channel.unwrap().state,
                LocalChannelState::Disconnected
            );
            assert_eq!(final_health.unwrap().status, HealthStatus::Degraded);
            assert_eq!(
                service
                    .health
                    .lock()
                    .unwrap()
                    .host_active
                    .get("mac")
                    .copied(),
                Some(false)
            );

            server.shutdown().await;
            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn hosts_check_discards_rtt_when_host_identity_changes_during_probe() {
            let identity = Identity::generate().unwrap();
            let env = Arc::new(CheckGateEnvironment::new());
            let (service, mut client, shutdown_tx, root) = build_test_service_with_remote_and_env(
                Arc::new(EmptyRemoteDisplay::default()),
                identity.clone(),
                env.clone(),
            )
            .await;
            let server_identity = Identity::generate().unwrap();
            let server = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            let mut host = service.registry.get_host_config("mac").await.unwrap();
            host.pinned_spki_sha256 = server_identity.host_id().to_string().parse().unwrap();
            host.endpoints[0].addr = server.local_addrs()[0];
            service
                .registry
                .upsert_trusted_host(host.clone())
                .await
                .unwrap();

            env.arm();
            let check_service = service.clone();
            let check = tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(check_service.hosts_check(LocalHostsCheckParams {
                    host_id: Some("mac".into()),
                    candidate_endpoints: None,
                }))
            });
            env.wait_entered();

            let replacement_identity = Identity::generate().unwrap();
            let mut replacement = host;
            replacement.pinned_spki_sha256 =
                replacement_identity.host_id().to_string().parse().unwrap();
            service
                .registry
                .upsert_trusted_host(replacement)
                .await
                .unwrap();
            env.release();

            let result = tokio::time::timeout(Duration::from_secs(5), check)
                .await
                .expect("hosts.check must finish")
                .unwrap()
                .unwrap();
            assert_eq!(result.results.len(), 1);
            assert_eq!(
                result.results[0].endpoints[0].status,
                LocalCheckStatus::Reachable,
                "the in-flight probe must have succeeded against the old identity"
            );
            assert!(result.results[0].endpoints[0].rtt_ms.is_some());
            assert!(
                service.host_meta.lock().expect("host_meta").is_empty(),
                "stale identity RTT must not be written into the replacement host metadata"
            );
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(200))
                    .await
                    .is_none(),
                "stale hosts.check result must not publish Hosts/Channels deltas"
            );
            assert_eq!(
                service
                    .registry
                    .get_host_config("mac")
                    .await
                    .unwrap()
                    .pinned_spki_sha256
                    .to_string(),
                replacement_identity.host_id().to_string()
            );

            server.shutdown().await;
            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn hosts_check_publishes_unchanged_host_when_another_host_changes_during_probe() {
            let identity = Identity::generate().unwrap();
            let env = Arc::new(CheckGateEnvironment::new());
            let (service, mut client, shutdown_tx, root) = build_test_service_with_remote_and_env(
                Arc::new(EmptyRemoteDisplay::default()),
                identity.clone(),
                env.clone(),
            )
            .await;

            let server_a_identity = Identity::generate().unwrap();
            let server_a = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_a_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            let server_b_identity = Identity::generate().unwrap();
            let server_b = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_b_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();

            let mut host_a = service.registry.get_host_config("mac").await.unwrap();
            host_a.pinned_spki_sha256 = server_a_identity.host_id().to_string().parse().unwrap();
            host_a.endpoints[0].addr = server_a.local_addrs()[0];
            service
                .registry
                .upsert_trusted_host(host_a.clone())
                .await
                .unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "arch".into(),
                    label: "Arch".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: server_b_identity.host_id().to_string().parse().unwrap(),
                    ssh_bootstrap_target: "arch".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: server_b.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            env.arm();
            let check_service = service.clone();
            let check = tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(check_service.hosts_check(LocalHostsCheckParams {
                    host_id: None,
                    candidate_endpoints: None,
                }))
            });
            env.wait_entered();

            let replacement_identity = Identity::generate().unwrap();
            let mut replacement = host_a;
            replacement.pinned_spki_sha256 =
                replacement_identity.host_id().to_string().parse().unwrap();
            service
                .registry
                .upsert_trusted_host(replacement)
                .await
                .unwrap();
            env.release();

            let result = tokio::time::timeout(Duration::from_secs(5), check)
                .await
                .expect("hosts.check must finish")
                .unwrap()
                .unwrap();
            assert_eq!(result.results.len(), 2);
            assert!(result.results.iter().all(|result| {
                result.endpoints[0].status == LocalCheckStatus::Reachable
                    && result.endpoints[0].rtt_ms.is_some()
            }));
            {
                let meta = service.host_meta.lock().expect("host_meta");
                assert!(!meta.contains_key("mac"), "changed host A must be skipped");
                assert!(
                    meta.contains_key("arch"),
                    "unchanged host B RTT must be cached"
                );
            }

            let mut ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(200)).await
            {
                ops.extend(delta.ops);
            }
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Hosts && op.key == "arch" && op.op == DeltaOpKind::Upsert
            }));
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Channels && op.key == "arch" && op.op == DeltaOpKind::Upsert
            }));
            assert!(
                ops.iter().all(
                    |op| op.key != "mac" || !matches!(op.topic, Topic::Hosts | Topic::Channels)
                ),
                "changed host A must not receive a stale RTT delta"
            );

            server_a.shutdown().await;
            server_b.shutdown().await;
            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn hosts_check_skips_transitive_via_host_dependents_but_publishes_independent_host() {
            let identity = Identity::generate().unwrap();
            let env = Arc::new(CheckGateEnvironment::new());
            let (service, mut client, shutdown_tx, root) = build_test_service_with_remote_and_env(
                Arc::new(EmptyRemoteDisplay::default()),
                identity.clone(),
                env.clone(),
            )
            .await;

            let server_a_identity = Identity::generate().unwrap();
            let server_a = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_a_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            let server_c_identity = Identity::generate().unwrap();
            let server_c = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_c_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();

            let server_d_identity = Identity::generate().unwrap();
            let server_d = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_d_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "linux".into(),
                    label: "Linux dependency C".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: server_c_identity.host_id().to_string().parse().unwrap(),
                    ssh_bootstrap_target: "linux".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: server_c.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "workstation".into(),
                    label: "Independent D".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: server_d_identity.host_id().to_string().parse().unwrap(),
                    ssh_bootstrap_target: "workstation".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: server_d.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
            let mut host_a = service.registry.get_host_config("mac").await.unwrap();
            host_a.pinned_spki_sha256 = server_a_identity.host_id().to_string().parse().unwrap();
            host_a.endpoints[0].addr = server_a.local_addrs()[0];
            host_a.endpoints[0].via_host = Some("linux".into());
            service
                .registry
                .upsert_trusted_host(host_a.clone())
                .await
                .unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "arch".into(),
                    label: "Arch via mac".into(),
                    os: Os::Linux,
                    enabled: false,
                    pinned_spki_sha256: "44".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "arch".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19999".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: Some("mac".into()),
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            env.arm();
            let check_service = service.clone();
            let check = tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(check_service.hosts_check(LocalHostsCheckParams {
                    host_id: None,
                    candidate_endpoints: None,
                }))
            });
            env.wait_entered();

            let mut disabled_dependency = service.registry.get_host_config("linux").await.unwrap();
            disabled_dependency.enabled = false;
            service
                .registry
                .upsert_trusted_host(disabled_dependency)
                .await
                .expect("disable transitive dependency C during probe");
            env.release();

            let result = tokio::time::timeout(Duration::from_secs(5), check)
                .await
                .expect("hosts.check must finish")
                .unwrap()
                .unwrap();
            assert_eq!(result.results.len(), 4);
            let status = |host_id: &str| {
                result
                    .results
                    .iter()
                    .find(|result| result.host_id == host_id)
                    .unwrap()
                    .endpoints[0]
                    .status
            };
            assert_eq!(status("linux"), LocalCheckStatus::Reachable);
            assert_eq!(status("workstation"), LocalCheckStatus::Reachable);
            assert!(
                result
                    .results
                    .iter()
                    .find(|result| result.host_id == "workstation")
                    .unwrap()
                    .endpoints[0]
                    .rtt_ms
                    .is_some()
            );
            {
                let meta = service.host_meta.lock().expect("host_meta");
                assert!(!meta.contains_key("linux"), "changed C must be skipped");
                assert!(
                    !meta.contains_key("mac"),
                    "A must be skipped when direct dependency C changed"
                );
                assert!(
                    !meta.contains_key("arch"),
                    "B must be skipped when transitive dependency C changed"
                );
                assert!(
                    meta.get("workstation")
                        .is_some_and(|entry| entry.endpoint_rtts.contains_key("lan")),
                    "independent D RTT must still be cached"
                );
            }

            let mut ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(200)).await
            {
                ops.extend(delta.ops);
            }
            for topic in [Topic::Hosts, Topic::Channels] {
                assert!(ops.iter().any(|op| {
                    op.topic == topic && op.key == "workstation" && op.op == DeltaOpKind::Upsert
                }));
                assert!(ops.iter().all(|op| {
                    op.topic != topic || !matches!(op.key.as_str(), "linux" | "mac" | "arch")
                }));
            }

            server_a.shutdown().await;
            server_c.shutdown().await;
            server_d.shutdown().await;
            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn hosts_check_emits_only_hosts_whose_cached_rtt_changed() {
            let identity = Identity::generate().unwrap();
            let (service, mut client, shutdown_tx, root) = build_test_service_with_remote_and_env(
                Arc::new(EmptyRemoteDisplay::default()),
                identity.clone(),
                Arc::new(ManualEnvironment::new()),
            )
            .await;
            let server_identity = Identity::generate().unwrap();
            let server = ws_core::server::serve(
                ws_core::server::ServerConfig {
                    listen: vec![std::net::SocketAddr::from((
                        std::net::Ipv4Addr::LOCALHOST,
                        0,
                    ))],
                    identity: server_identity.clone(),
                    trust: ws_core::tls::TrustStore::new([identity.host_id()]),
                    capabilities: vec![],
                    session: Default::default(),
                    limits: Default::default(),
                },
                Arc::new(CheckPingHandler),
            )
            .await
            .unwrap();
            let mut host_a = service.registry.get_host_config("mac").await.unwrap();
            host_a.pinned_spki_sha256 = server_identity.host_id().to_string().parse().unwrap();
            host_a.endpoints[0].addr = server.local_addrs()[0];
            service.registry.upsert_trusted_host(host_a).await.unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "arch".into(),
                    label: "Arch unavailable".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: "44".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "arch".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19999".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            let result = service
                .hosts_check(LocalHostsCheckParams {
                    host_id: None,
                    candidate_endpoints: None,
                })
                .await
                .unwrap();
            assert_eq!(result.results.len(), 2);
            assert_eq!(
                result.results[0].endpoints[0].status,
                LocalCheckStatus::Reachable
            );
            assert_ne!(
                result.results[1].endpoints[0].status,
                LocalCheckStatus::Reachable
            );
            {
                let meta = service.host_meta.lock().expect("host_meta");
                assert!(meta.contains_key("mac"));
                assert!(
                    meta.get("arch")
                        .is_none_or(|entry| entry.endpoint_rtts.is_empty()),
                    "unreachable host B must not gain a cached RTT"
                );
            }

            let mut ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(200)).await
            {
                ops.extend(delta.ops);
            }
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Hosts && op.key == "mac" && op.op == DeltaOpKind::Upsert
            }));
            assert!(ops.iter().any(|op| {
                op.topic == Topic::Channels && op.key == "mac" && op.op == DeltaOpKind::Upsert
            }));
            assert!(
                ops.iter().all(|op| {
                    op.key != "arch" || !matches!(op.topic, Topic::Hosts | Topic::Channels)
                }),
                "unchanged/unreachable host B must not receive a full-row Upsert"
            );

            server.shutdown().await;
            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn stale_hosts_put_result_does_not_resurrect_removed_host() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;
            let host = service.registry.get_host_config("mac").await.unwrap();
            let (result, revision) = service
                .registry
                .put_host_with_revision(LocalHostsPutParams {
                    id: "mac".into(),
                    label: Some("Mac updated".into()),
                    enabled: Some(true),
                    endpoints: host
                        .endpoints
                        .iter()
                        .map(|ep| LocalEndpointSpec {
                            id: ep.id.clone(),
                            priority: ep.priority,
                            addr: ep.addr.to_string(),
                            kind_hint: LocalLinkKind::from(ep.kind_hint),
                            via_host: ep.via_host.clone(),
                            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                        })
                        .collect(),
                })
                .await
                .unwrap();

            let removed = service
                .hosts_remove(LocalHostsRemoveParams {
                    id: "mac".into(),
                    confirm_streaming: None,
                })
                .await
                .unwrap();
            assert!(removed.removed);
            let mut removal_ops = Vec::new();
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                removal_ops.extend(delta.ops);
            }
            assert!(removal_ops.iter().any(|op| {
                op.topic == Topic::Hosts && op.op == DeltaOpKind::Remove && op.key == "mac"
            }));

            service.finish_hosts_put_result(result, revision).await;
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(150))
                    .await
                    .is_none(),
                "a stale put result must not emit any delta after Hosts Remove"
            );
            assert!(service.registry.get_host_config("mac").await.is_none());

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn endpoint_rtt_is_not_reused_after_same_id_address_replacement() {
            let (service, _client, shutdown_tx, root) = build_test_service().await;
            let host = service.registry.get_host_config("mac").await.unwrap();
            let old_endpoint = host.endpoints[0].clone();
            service.host_meta.lock().expect("host_meta").insert(
                "mac".into(),
                CachedHostMeta {
                    endpoint_rtts: HashMap::from([(
                        old_endpoint.id.clone(),
                        CachedEndpointRtt {
                            fingerprint: EndpointFingerprint::from_config(&old_endpoint),
                            rtt_ms: 9,
                        },
                    )]),
                    ..CachedHostMeta::default()
                },
            );
            let before = service
                .decorate_host_summary(service.registry.list_hosts().await.hosts.remove(0))
                .await;
            assert_eq!(before.endpoints[0].rtt_ms, Some(9));
            let channel_before = service
                .decorate_channel_snapshot(LocalChannelSnapshot {
                    host_id: "mac".into(),
                    state: LocalChannelState::Active,
                    active_endpoint_id: Some("lan".into()),
                    standby_endpoint_id: None,
                    forced_endpoint_id: None,
                    active_kind: None,
                    rtt_ms: None,
                })
                .await;
            assert_eq!(channel_before.rtt_ms, Some(9));

            let replacement = EndpointConfig {
                addr: "127.0.0.1:19992".parse().unwrap(),
                ..old_endpoint.clone()
            };
            let result = service
                .hosts_put_endpoints(LocalHostsPutEndpointsParams {
                    id: host.id.clone(),
                    expected_spki_sha256: host.pinned_spki_sha256.to_string(),
                    expected_endpoints: host
                        .endpoints
                        .iter()
                        .map(|ep| LocalEndpointSpec {
                            id: ep.id.clone(),
                            priority: ep.priority,
                            addr: ep.addr.to_string(),
                            kind_hint: LocalLinkKind::from(ep.kind_hint),
                            via_host: ep.via_host.clone(),
                            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                        })
                        .collect(),
                    endpoints: vec![LocalEndpointSpec {
                        id: replacement.id.clone(),
                        priority: replacement.priority,
                        addr: replacement.addr.to_string(),
                        kind_hint: LocalLinkKind::from(replacement.kind_hint),
                        via_host: replacement.via_host.clone(),
                        bind_local_ip: replacement.bind_local_ip.map(|ip| ip.to_string()),
                    }],
                })
                .await
                .unwrap();
            assert!(
                result
                    .checks
                    .iter()
                    .all(|check| { check.status != LocalCheckStatus::Reachable })
            );
            assert!(result.host.endpoints[0].rtt_ms.is_none());
            assert!(result.host.rtt_ms.is_none());

            let after = service
                .decorate_host_summary(service.registry.list_hosts().await.hosts.remove(0))
                .await;
            assert!(after.endpoints[0].rtt_ms.is_none());
            let channel_after = service
                .decorate_channel_snapshot(LocalChannelSnapshot {
                    host_id: "mac".into(),
                    state: LocalChannelState::Active,
                    active_endpoint_id: Some("lan".into()),
                    standby_endpoint_id: None,
                    forced_endpoint_id: None,
                    active_kind: None,
                    rtt_ms: None,
                })
                .await;
            assert!(channel_after.rtt_ms.is_none());

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r3_1_hosts_put_disable_reload_and_bootstrap_sync_health_tracker() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. 让 "mac" 先处于在线 Healthy/Active 状态，再经 hosts_put(enabled = false) 禁用。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: true,
                })
                .await;
            let _ = recv_delta(&mut client).await;

            service
                .hosts_put(LocalHostsPutParams {
                    id: "mac".into(),
                    label: None,
                    enabled: Some(false),
                    endpoints: vec![ws_proto::local::LocalEndpointSpec {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19991".into(),
                        kind_hint: ws_proto::local::LocalLinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                })
                .await
                .unwrap();

            let mut put_ops = recv_delta(&mut client).await.ops;
            while let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                put_ops.extend(extra.ops);
            }
            let health_op = put_ops
                .iter()
                .find(|o| o.topic == Topic::Health && o.op == DeltaOpKind::Upsert && o.key == "mac")
                .expect("hosts_put(enabled=false) must emit Topic::Health Upsert for mac");
            let put_health: LocalHealthEntry =
                decode_raw(health_op.value.as_ref().unwrap()).unwrap();
            assert_eq!(put_health.status, HealthStatus::Degraded);
            assert_eq!(put_health.lease, Some(LocalLeaseState::None));
            assert!(
                put_ops.iter().any(|o| o.topic == Topic::Displays
                    && o.op == DeltaOpKind::Remove
                    && o.key == format!("mac:{TEST_EDID}")
                    && o.value.is_none()),
                "hosts_put(enabled=false) must remove mac display keys"
            );

            let snap1 = service.snapshot().await;
            let snap1_health: SnapshotHealth = decode_raw(&snap1.health).unwrap();
            let mac_snap1 = snap1_health
                .items
                .iter()
                .find(|e| e.id == "mac")
                .expect("StateSnapshot.health must contain mac after hosts_put disable");
            assert_eq!(mac_snap1.status, HealthStatus::Degraded);
            assert_eq!(mac_snap1.lease, Some(LocalLeaseState::None));

            // 2. 模拟 "mac" 原在线且带远端告警，随后 hosts.toml 重载 Applied 禁用 "mac" 并新增 "new-host"。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: true,
                })
                .await;
            let _ = recv_delta(&mut client).await;
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 10,
                        body: EventBody::HealthChanged(HealthChanged {
                            status: HealthStatus::Degraded,
                            message: Some("stale remote reason".into()),
                        }),
                    }),
                })
                .await;
            let _ = recv_delta(&mut client).await;

            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "mac".into(),
                    label: "Mac".into(),
                    os: Os::Macos,
                    enabled: false,
                    pinned_spki_sha256: "33".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19991".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "new-host".into(),
                    label: "New Host".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: "66".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "new-host".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19996".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            service
                .display_keys
                .lock()
                .await
                .entry("mac".into())
                .or_default()
                .insert(format!("mac:{TEST_EDID}"));
            service
                .handle_hosts_reload_outcome(ReloadOutcome::Applied {
                    added: vec!["new-host".into()],
                    updated: vec!["mac".into()],
                    removed: vec![],
                    unchanged: vec![],
                })
                .await;
            let reload_delta = recv_delta(&mut client).await;
            let mac_reload_h: LocalHealthEntry = decode_raw(
                reload_delta
                    .ops
                    .iter()
                    .find(|o| {
                        o.topic == Topic::Health && o.op == DeltaOpKind::Upsert && o.key == "mac"
                    })
                    .expect("Applied must emit Health Upsert for disabled mac")
                    .value
                    .as_ref()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(mac_reload_h.status, HealthStatus::Degraded);
            assert_eq!(mac_reload_h.lease, Some(LocalLeaseState::None));
            assert_eq!(mac_reload_h.message, None);

            let new_reload_h: LocalHealthEntry = decode_raw(
                reload_delta
                    .ops
                    .iter()
                    .find(|o| {
                        o.topic == Topic::Health
                            && o.op == DeltaOpKind::Upsert
                            && o.key == "new-host"
                    })
                    .expect("Applied must emit Health Upsert for added new-host")
                    .value
                    .as_ref()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(new_reload_h.status, HealthStatus::Degraded);
            assert_eq!(new_reload_h.lease, Some(LocalLeaseState::None));
            let reload_display_delta = recv_delta(&mut client).await;
            assert!(
                reload_display_delta.ops.iter().any(|o| {
                    o.topic == Topic::Displays
                        && o.op == DeltaOpKind::Remove
                        && o.key == format!("mac:{TEST_EDID}")
                        && o.value.is_none()
                }),
                "reload disabling mac must remove its display keys"
            );

            let snap2 = service.snapshot().await;
            let snap2_health: SnapshotHealth = decode_raw(&snap2.health).unwrap();
            let mac_snap2 = snap2_health
                .items
                .iter()
                .find(|e| e.id == "mac")
                .expect("StateSnapshot.health must contain disabled mac");
            assert_eq!(mac_snap2.status, HealthStatus::Degraded);
            assert_eq!(mac_snap2.lease, Some(LocalLeaseState::None));
            assert_eq!(mac_snap2.message, None);
            let new_snap2 = snap2_health
                .items
                .iter()
                .find(|e| e.id == "new-host")
                .expect("StateSnapshot.health must initialize added new-host");
            assert_eq!(new_snap2.status, HealthStatus::Degraded);
            assert_eq!(new_snap2.lease, Some(LocalLeaseState::None));

            // 3. Completed 引导必须初始化新主机到 HealthTracker，使 StateSnapshot.health 包含该主机。
            service
                .registry
                .upsert_trusted_host(HostConfig {
                    id: "boot-host".into(),
                    label: "Boot Host".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: "77".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "boot-host".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 10,
                        addr: "127.0.0.1:19997".parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
            service
                .emit_bootstrap_delta(&LocalHostsBootstrapResult {
                    status: LocalBootstrapStatus::Completed,
                    bootstrap_id: Some("bs-boot".into()),
                    host: None,
                    port: None,
                    key_type: None,
                    sha256_fingerprint: None,
                    known_hosts_line: None,
                    host_id: Some("boot-host".into()),
                    pinned_spki_sha256: None,
                    os: None,
                    suggested_endpoints: None,
                    suggested_listen: None,
                    checks: None,
                    onsite_checklist: None,
                    steps: None,
                })
                .await;
            let _ = recv_delta(&mut client).await;
            let snap3 = service.snapshot().await;
            let snap3_health: SnapshotHealth = decode_raw(&snap3.health).unwrap();
            let boot_snap3 = snap3_health
                .items
                .iter()
                .find(|e| e.id == "boot-host")
                .expect("StateSnapshot.health must contain Completed bootstrapped host");
            assert_eq!(boot_snap3.status, HealthStatus::Degraded);
            assert_eq!(boot_snap3.lease, Some(LocalLeaseState::None));

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r3_2_renewed_lease_message_not_misclassified_as_expired_on_disconnect() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. 主机在线时收到 ws-daemon 续租成功的 Healthy("presence lease renewed")。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: true,
                })
                .await;
            let _ = recv_delta(&mut client).await;
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 1,
                        body: EventBody::HealthChanged(HealthChanged {
                            status: HealthStatus::Healthy,
                            message: Some("presence lease renewed".into()),
                        }),
                    }),
                })
                .await;
            let _ = recv_delta(&mut client).await;

            // 2. 随后断连：不得把 Healthy 恢复文案带作降级原因，也不得误判为 Lease Expired。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: false,
                })
                .await;
            let disc_delta = recv_delta(&mut client).await;
            let h_op = disc_delta
                .ops
                .iter()
                .find(|o| o.topic == Topic::Health && o.key == "mac")
                .expect("disconnect must emit Health Upsert for mac");
            let entry: LocalHealthEntry = decode_raw(h_op.value.as_ref().unwrap()).unwrap();
            assert_eq!(entry.status, HealthStatus::Degraded);
            assert_eq!(
                entry.message, None,
                "Healthy recovery message must not be carried as offline degraded reason"
            );
            assert_eq!(
                entry.lease,
                Some(LocalLeaseState::None),
                "\"presence lease renewed\" must not be misclassified as Expired"
            );

            // 3. 纯文案判定：含 "lease" 但不含 "expired" 不应判为 Expired；含 "expired" 仍应判为 Expired。
            assert!(!message_implies_lease_expired(Some(
                "presence lease renewed"
            )));
            assert!(message_implies_lease_expired(Some(
                "presence lease expired"
            )));

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r3_3_snapshot_with_displays_key_emits_displays_delta() {
            use ws_proto::wire::event::ControlStateSnapshot;
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. 构造仅含 "displays" 顶层键的 ControlStateSnapshot CBOR map：{"displays": []}。
            let mut buf = Vec::new();
            {
                let mut enc = minicbor::Encoder::new(&mut buf);
                enc.map(1).unwrap();
                enc.str("displays").unwrap();
                enc.array(0).unwrap();
            }
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Snapshot(ControlStateSnapshot {
                        seq: 1,
                        state: ws_proto::RawCbor::from_bytes(buf).unwrap(),
                    }),
                })
                .await;

            let disp_delta = match read_msg_timeout(&mut client, Duration::from_millis(300)).await {
                Some(LocalMessage::StateDelta(delta)) => delta,
                other => panic!(
                    "Snapshot with \"displays\" key must emit Topic::Displays delta, got {other:?}"
                ),
            };
            assert!(
                disp_delta.ops.iter().any(|o| o.topic == Topic::Displays
                    && o.op == DeltaOpKind::Upsert
                    && o.key == format!("mac:{TEST_EDID}")),
                "expected Topic::Displays Upsert for mac:{TEST_EDID}, got {:?}",
                disp_delta.ops
            );
            assert!(
                disp_delta.ops.iter().all(|o| o.topic == Topic::Displays),
                "Snapshot without health key must not emit Health delta"
            );

            // 2. 同时包含 "displays" 与 "health" 时，两者均应补发增量。
            let mut both_buf = Vec::new();
            {
                let mut enc = minicbor::Encoder::new(&mut both_buf);
                enc.map(2).unwrap();
                enc.str("displays").unwrap();
                enc.array(0).unwrap();
                enc.str("health").unwrap();
                enc.map(1).unwrap();
                enc.str("status").unwrap();
                enc.str("healthy").unwrap();
            }
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Snapshot(ControlStateSnapshot {
                        seq: 2,
                        state: ws_proto::RawCbor::from_bytes(both_buf).unwrap(),
                    }),
                })
                .await;
            let mut both_ops = recv_delta(&mut client).await.ops;
            while let Some(LocalMessage::StateDelta(extra)) =
                read_msg_timeout(&mut client, Duration::from_millis(80)).await
            {
                both_ops.extend(extra.ops);
            }
            assert!(both_ops.iter().any(|o| o.topic == Topic::Health
                && o.op == DeltaOpKind::Upsert
                && o.key == "mac"));
            assert!(both_ops.iter().any(|o| o.topic == Topic::Displays
                && o.op == DeltaOpKind::Upsert
                && o.key == format!("mac:{TEST_EDID}")));

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r4_1_rebootstrap_active_host_resets_health_and_emits_health_delta() {
            let (service, mut client, shutdown_tx, root) = build_test_service().await;

            // 1. 预置已有在线主机的 Healthy / Active 与远端健康文案。
            {
                let mut guard = service.health.lock().expect("health");
                guard.host_active.insert("mac".into(), true);
                guard.remote_health.insert(
                    "mac".into(),
                    (HealthStatus::Healthy, Some("presence lease renewed".into())),
                );
            }

            // 2. 注册表中 "mac" 尚未 Active，此时重引导 Completed 必须重置 HealthTracker、清空旧 remote_health 并发射 Topic::Health Upsert。
            let completed_mac = LocalHostsBootstrapResult {
                status: LocalBootstrapStatus::Completed,
                bootstrap_id: Some("bs-rebootstrap".into()),
                host: None,
                port: None,
                key_type: None,
                sha256_fingerprint: None,
                known_hosts_line: None,
                host_id: Some("mac".into()),
                pinned_spki_sha256: None,
                os: None,
                suggested_endpoints: None,
                suggested_listen: None,
                checks: None,
                onsite_checklist: None,
                steps: None,
            };
            service.emit_bootstrap_delta(&completed_mac).await;
            let delta = recv_delta(&mut client).await;
            let health_op = delta
                .ops
                .iter()
                .find(|o| o.topic == Topic::Health && o.op == DeltaOpKind::Upsert && o.key == "mac")
                .expect("Completed re-bootstrap must emit Topic::Health Upsert for mac");
            let entry: LocalHealthEntry =
                decode_raw(health_op.value.as_ref().expect("health payload"))
                    .expect("decode LocalHealthEntry");
            assert_eq!(entry.status, HealthStatus::Degraded);
            assert_eq!(entry.message, None);
            assert_eq!(entry.lease, Some(LocalLeaseState::None));

            let snap = service.snapshot().await;
            let snap_health: SnapshotHealth = decode_raw(&snap.health).unwrap();
            let mac_snap = snap_health
                .items
                .iter()
                .find(|e| e.id == "mac")
                .expect("StateSnapshot.health must contain mac after re-bootstrap");
            assert_eq!(mac_snap.status, HealthStatus::Degraded);
            assert_eq!(mac_snap.message, None);
            assert_eq!(mac_snap.lease, Some(LocalLeaseState::None));

            // 3. 对未知 host_id（不在 hosts_snapshot 中）调用 emit_bootstrap_delta 不得发射幽灵 StateDelta。
            let mut completed_unknown = completed_mac;
            completed_unknown.host_id = Some("ghost-host".into());
            service.emit_bootstrap_delta(&completed_unknown).await;
            assert!(
                read_msg_timeout(&mut client, Duration::from_millis(120))
                    .await
                    .is_none(),
                "Completed for unknown host_id must not emit ghost StateDelta"
            );
            let snap2 = service.snapshot().await;
            let snap2_health: SnapshotHealth = decode_raw(&snap2.health).unwrap();
            assert!(
                snap2_health.items.iter().all(|e| e.id != "ghost-host"),
                "unknown host_id must not pollute StateSnapshot.health"
            );

            let _ = shutdown_tx.send(true);
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn r4_snapshot_carries_agent_outlets_display_inputs_and_confirm_streaming_guard() {
            use std::net::{IpAddr, Ipv4Addr, SocketAddr};
            use std::path::{Path, PathBuf};
            use tokio::sync::Notify;
            use ws_agent::stream::{
                MoonlightProcessBackend, SpawnedProcess, StreamError, StreamLaunchOpts,
                StreamRemoteBackend,
            };
            use ws_proto::local::{
                LocalOs, LocalStreamDisplayMode, LocalStreamState, SnapshotDisplays,
                SnapshotHealth, SnapshotHosts,
            };
            use ws_proto::wire::rpc::PairPin;

            struct FakeProc {
                pid: u32,
                exit_immediately: bool,
                notify: Arc<Notify>,
            }
            impl SpawnedProcess for FakeProc {
                fn pid(&self) -> u32 {
                    self.pid
                }
                fn wait_exit(
                    &mut self,
                ) -> ws_agent::stream::BoxFuture<'_, Result<i32, StreamError>> {
                    let immediate = self.exit_immediately;
                    let n = self.notify.clone();
                    Box::pin(async move {
                        if !immediate {
                            n.notified().await;
                        }
                        Ok(0)
                    })
                }
                fn kill_by_pid(
                    &mut self,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    let n = self.notify.clone();
                    Box::pin(async move {
                        n.notify_waiters();
                        Ok(())
                    })
                }
            }

            struct FakeRunner;
            impl MoonlightProcessBackend for FakeRunner {
                fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                    Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
                }
                fn spawn_pair(
                    &self,
                    _exe: &Path,
                    cwd: &Path,
                    target_ip: IpAddr,
                    _pin: &PairPin,
                ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                    let ini_path = cwd
                        .join("Moonlight Game Streaming Project")
                        .join("Moonlight.ini");
                    let ini = format!(
                        "[General]\ncertificate=\"@ByteArray(C)\"\nkey=\"@ByteArray(K)\"\nuniqueid=1122334455667788\nmdns=false\n\n[hosts]\nsize=1\n1\\hostname=mac\n1\\uuid=11111111-2222-3333-4444-555555555555\n1\\mac=AA:BB:CC:DD:EE:FF\n1\\localaddress={target_ip}\n1\\localport=47989\n1\\manualaddress={target_ip}\n1\\manualport=47989\n1\\srvcert=\"@ByteArray(S)\"\n1\\nvidiasw=false\n"
                    );
                    std::fs::write(ini_path, ini).unwrap();
                    Ok(Box::new(FakeProc {
                        pid: 5001,
                        exit_immediately: true,
                        notify: Arc::new(Notify::new()),
                    }))
                }
                fn spawn_stream(
                    &self,
                    _exe: &Path,
                    _cwd: &Path,
                    _target_ip: IpAddr,
                    _opts: &StreamLaunchOpts,
                ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                    Ok(Box::new(FakeProc {
                        pid: 5002,
                        exit_immediately: false,
                        notify: Arc::new(Notify::new()),
                    }))
                }
                fn place_window(
                    &self,
                    _pid: u32,
                    _device_name: &str,
                    _borderless: bool,
                ) -> Result<bool, String> {
                    Ok(true)
                }
            }

            struct FakeRemote {
                end_session_calls: Arc<AtomicUsize>,
            }
            impl StreamRemoteBackend for FakeRemote {
                fn host_exists(&self, host_id: &str) -> ws_agent::stream::BoxFuture<'_, bool> {
                    let ok = host_id == "mac";
                    Box::pin(async move { ok })
                }
                fn host_os(
                    &self,
                    host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<LocalOs>> {
                    let os = (host_id == "mac").then_some(LocalOs::Macos);
                    Box::pin(async move { os })
                }
                fn active_endpoint(
                    &self,
                    host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<(String, SocketAddr)>> {
                    let ep = (host_id == "mac").then(|| {
                        (
                            "tb".into(),
                            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 19991),
                        )
                    });
                    Box::pin(async move { ep })
                }
                fn pair_begin(
                    &self,
                    _host_id: &str,
                    _pin: PairPin,
                    _client_name: String,
                    _timeout_s: u32,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    Box::pin(async { Ok(()) })
                }
                fn pair_cancel(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    Box::pin(async { Ok(()) })
                }
                fn end_session(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    self.end_session_calls.fetch_add(1, Ordering::Relaxed);
                    Box::pin(async { Ok(()) })
                }
                fn ensure_capture_target(
                    &self,
                    _host_id: &str,
                    target: CaptureTarget,
                ) -> ws_agent::stream::BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>>
                {
                    Box::pin(async move {
                        Ok(EnsureCaptureTargetResult {
                            target,
                            display_id: "1".into(),
                        })
                    })
                }
                fn requires_virtual_capture(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, bool> {
                    Box::pin(async { false })
                }
                fn monitor_device_name(
                    &self,
                    _monitor_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<String>> {
                    Box::pin(async { None })
                }
            }

            let root = std::env::temp_dir().join(format!(
                "wsh-main-r4-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            let paths = AgentPaths::from_root(&root);
            paths.ensure_dirs().unwrap();
            let identity = Identity::generate().unwrap();
            let env = Arc::new(ManualEnvironment::new());
            let registry = Arc::new(
                HostRegistry::load_and_start(RegistryConfig {
                    paths: paths.clone(),
                    identity: identity.clone(),
                    env: env.clone(),
                    channel_params: ChannelParams::default(),
                    capabilities: vec![Capability::Ddc],
                    check_options: CheckOptions::default(),
                    self_write_suppressor: None,
                    notifications: None,
                })
                .await
                .unwrap(),
            );
            registry
                .upsert_trusted_host(HostConfig {
                    id: "mac".into(),
                    label: "Mac mini M4".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: "33".repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "tb".into(),
                        priority: 1,
                        addr: "127.0.0.1:19991".parse().unwrap(),
                        kind_hint: LinkKind::Usb4Tb,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: ws_proto::config::hosts::HostClipboardConfig::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            let displays_toml = format!(
                r#"
[[monitors]]
id = "main-4k"
label = "工位主屏 4K"
mode = "shared_multi_input"
edid_hash = "{TEST_EDID}"
switch_cooldown_s = 0

[[monitors.inputs]]
host_id = "{MASTER_HOST_ID}"
port_label = "USB-C"
vcp_code = 0x60
vcp_value = 0x1B
vcp_readback = "active_only"
hpd_on_switch_away = "kept"
"#
            );
            let display = Arc::new(DisplayCoordinator::new(
                DisplayCoordinatorConfig::new(
                    identity.host_id().to_string(),
                    DisplaysFile::from_toml_str(&displays_toml).unwrap(),
                ),
                Arc::new(StaticLocalDdc),
                Arc::new(RegistryRemoteDisplay::new(registry.clone())),
            ));
            let policy = Arc::new(
                PolicyEngine::load(
                    paths.clone(),
                    Arc::new(LivePolicyExecutor::new(registry.clone(), display.clone())),
                )
                .unwrap(),
            );
            let bootstrap = Arc::new(BootstrapManager::new(
                identity,
                registry.clone(),
                env,
                BootstrapOptions::default(),
            ));
            let end_session_calls = Arc::new(AtomicUsize::new(0));
            let stream = Arc::new(StreamManager::new(
                paths.moonlight_dir(),
                "CKROG14AIR".into(),
                Arc::new(FakeRemote {
                    end_session_calls: end_session_calls.clone(),
                }),
                Arc::new(FakeRunner),
                None,
            ));
            let service = Arc::new(AgentLocalService {
                clipboard: ClipboardCoordinator::new(registry.clone(), None),
                discover: DiscoveryService::new(registry.clone()),
                registry,
                display,
                policy,
                bootstrap,
                stream,
                feed: Arc::new(LocalStateFeed::new(StateBroadcaster::new())),
                health: Arc::new(StdMutex::new(HealthTracker {
                    agent_alert: None,
                    local_hostname: "CKROG14AIR".into(),
                    local_os_version: "Windows 11".into(),
                    local_outlets: LocalOutlets {
                        tb: true,
                        wired: false,
                        wifi: true,
                    },
                    host_active: HashMap::new(),
                    remote_health: HashMap::new(),
                })),
                host_meta: Arc::new(StdMutex::new(HashMap::new())),
                display_keys: Default::default(),
                policy_keys: Default::default(),
                host_decoration_hook: StdMutex::new(None),
            });

            // 1. 快照携带 agent 的 hostname / os_version / outlets 与显示器的 label / inputs，
            //    且在远端主机处于非 Active（Connecting）状态时立即返回不阻塞 10s RPC 超时。
            let snap_started = std::time::Instant::now();
            let snap = service.snapshot().await;
            let snap_elapsed = snap_started.elapsed();
            assert!(
                snap_elapsed < Duration::from_millis(500),
                "AgentLocalService::snapshot with non-Active host must complete immediately, took {snap_elapsed:?}"
            );
            let health: SnapshotHealth = decode_raw(&snap.health).unwrap();
            let agent_entry = health.items.iter().find(|e| e.id == "agent").unwrap();
            assert_eq!(agent_entry.hostname.as_deref(), Some("CKROG14AIR"));
            assert_eq!(agent_entry.os_version.as_deref(), Some("Windows 11"));
            assert_eq!(
                agent_entry.outlets,
                Some(LocalOutlets {
                    tb: true,
                    wired: false,
                    wifi: true,
                })
            );

            let displays: SnapshotDisplays = decode_raw(&snap.displays).unwrap();
            let main_disp = displays
                .items
                .iter()
                .find(|d| d.monitor_id.as_deref() == Some("main-4k"))
                .unwrap();
            assert_eq!(main_disp.label.as_deref(), Some("工位主屏 4K"));
            let inputs = main_disp.inputs.as_ref().expect("configured inputs");
            assert_eq!(inputs.len(), 1);
            assert_eq!(inputs[0].port_label, "USB-C");
            assert!(inputs[0].selected);

            // 2. stream.pair + stream.start 后，快照显示 streaming 且 hosts.remove 拒绝未确认删除。
            let pair = service
                .stream_pair(LocalStreamPairParams {
                    host_id: "mac".into(),
                    timeout_s: Some(15),
                })
                .await
                .unwrap();
            assert!(pair.paired);

            let started = service
                .stream_start(LocalStreamStartParams {
                    host_id: "mac".into(),
                    display_mode: Some(LocalStreamDisplayMode::Windowed),
                    resolution: Some("2880x1800".into()),
                    fps: Some(120),
                    bitrate_kbps: None,
                    absolute_mouse: None,
                    monitor_id: None,
                })
                .await
                .unwrap();
            assert_eq!(started.state, LocalStreamState::Streaming);

            let snap2 = service.snapshot().await;
            let hosts2: SnapshotHosts = decode_raw(&snap2.hosts).unwrap();
            let mac = hosts2.items.iter().find(|h| h.id == "mac").unwrap();
            assert!(mac.sunshine.as_ref().is_some_and(|s| s.paired));
            assert_eq!(
                mac.stream.as_ref().map(|s| s.state),
                Some(LocalStreamState::Streaming)
            );

            // active=false 通知不走移除/禁用停止路径；disable/update/remove 三种权威路径均只停本地进程。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: false,
                })
                .await;
            assert!(service.stream.is_streaming("mac").await);
            let endpoint_spec = || ws_proto::local::LocalEndpointSpec {
                id: "tb".into(),
                priority: 1,
                addr: "127.0.0.1:19991".into(),
                kind_hint: ws_proto::local::LocalLinkKind::Usb4Tb,
                via_host: None,
                bind_local_ip: None,
            };
            let start_params = || LocalStreamStartParams {
                host_id: "mac".into(),
                display_mode: None,
                resolution: None,
                fps: None,
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: None,
            };
            let host_config = |enabled| HostConfig {
                id: "mac".into(),
                label: "Mac mini M4".into(),
                os: Os::Macos,
                enabled,
                pinned_spki_sha256: "33".repeat(32).parse().unwrap(),
                ssh_bootstrap_target: "mac".into(),
                endpoints: vec![EndpointConfig {
                    id: "tb".into(),
                    priority: 1,
                    addr: "127.0.0.1:19991".parse().unwrap(),
                    kind_hint: LinkKind::Usb4Tb,
                    via_host: None,
                    bind_local_ip: None,
                }],
                clipboard: Default::default(),
                stream: Default::default(),
            };
            let write_hosts_file = |hosts: Vec<HostConfig>| {
                std::fs::write(
                    paths.hosts_toml(),
                    HostsFile { hosts }.to_toml_string().unwrap(),
                )
                .unwrap();
            };
            service
                .hosts_put(LocalHostsPutParams {
                    id: "mac".into(),
                    label: None,
                    enabled: Some(false),
                    endpoints: vec![endpoint_spec()],
                })
                .await
                .unwrap();
            assert!(!service.stream.is_streaming("mac").await);
            service
                .hosts_put(LocalHostsPutParams {
                    id: "mac".into(),
                    label: None,
                    enabled: Some(true),
                    endpoints: vec![endpoint_spec()],
                })
                .await
                .unwrap();
            service.stream_start(start_params()).await.unwrap();
            write_hosts_file(vec![host_config(false)]);
            let outcome = service.registry.reload_from_disk().await;
            assert!(matches!(
                &outcome,
                ReloadOutcome::Applied {
                    added,
                    updated,
                    removed,
                    ..
                } if added.is_empty() && updated == &vec!["mac".to_string()] && removed.is_empty()
            ));
            service.handle_hosts_reload_outcome(outcome).await;
            assert!(!service.stream.is_streaming("mac").await);
            write_hosts_file(vec![host_config(true)]);
            let outcome = service.registry.reload_from_disk().await;
            assert!(matches!(
                &outcome,
                ReloadOutcome::Applied {
                    added,
                    updated,
                    removed,
                    ..
                } if added.is_empty() && updated == &vec!["mac".to_string()] && removed.is_empty()
            ));
            service.handle_hosts_reload_outcome(outcome).await;
            service.stream_start(start_params()).await.unwrap();
            write_hosts_file(vec![]);
            let outcome = service.registry.reload_from_disk().await;
            assert!(matches!(
                &outcome,
                ReloadOutcome::Applied {
                    added,
                    updated,
                    removed,
                    ..
                } if added.is_empty() && updated.is_empty() && removed == &vec!["mac".to_string()]
            ));
            service.handle_hosts_reload_outcome(outcome).await;
            assert!(!service.stream.is_streaming("mac").await);
            write_hosts_file(vec![host_config(true)]);
            let outcome = service.registry.reload_from_disk().await;
            assert!(matches!(
                &outcome,
                ReloadOutcome::Applied {
                    added,
                    updated,
                    removed,
                    ..
                } if added == &vec!["mac".to_string()] && updated.is_empty() && removed.is_empty()
            ));
            service.handle_hosts_reload_outcome(outcome).await;
            service.stream_start(start_params()).await.unwrap();
            assert_eq!(end_session_calls.load(Ordering::Relaxed), 0);

            // 未传 confirm_streaming=true 拒绝删除。
            let err = service
                .hosts_remove(LocalHostsRemoveParams {
                    id: "mac".into(),
                    confirm_streaming: None,
                })
                .await
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidParams);

            // 传 confirm_streaming=true 停止串流并成功移除。
            let removed = service
                .hosts_remove(LocalHostsRemoveParams {
                    id: "mac".into(),
                    confirm_streaming: Some(true),
                })
                .await
                .unwrap();
            assert!(removed.removed);
            assert!(!service.stream.is_streaming("mac").await);
            assert_eq!(end_session_calls.load(Ordering::Relaxed), 0);

            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn review_r1_display_list_remote_events_d1_and_decorated_deltas() {
            use std::net::{IpAddr, Ipv4Addr, SocketAddr};
            use std::path::{Path, PathBuf};
            use std::sync::atomic::AtomicU16;
            use tokio::sync::Notify;
            use ws_agent::stream::{
                MoonlightProcessBackend, SpawnedProcess, StreamError, StreamLaunchOpts,
                StreamRemoteBackend,
            };
            use ws_proto::local::{
                LocalDisplayListParams, LocalDisplayState, LocalEndpointSpec, LocalHostSummary,
                LocalLinkKind, LocalOs, LocalStreamDisplayMode, LocalStreamState,
            };
            use ws_proto::wire::rpc::PairPin;

            struct SwitchableLocalDdc {
                vcp_value: Arc<AtomicU16>,
            }
            impl LocalDdcBackend for SwitchableLocalDdc {
                fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
                    Ok(vec![Win32Display {
                        device_name: r"\\.\DISPLAY1".into(),
                        device_id: "MONITOR\\XMI27A1".into(),
                        friendly_name: Some("XMI27A1".into()),
                        edid_hash: Some(TEST_EDID.into()),
                        ddc_capable: true,
                        vcp_readback: LocalVcpReadback::ActiveOnly,
                    }])
                }
                fn read_vcp(
                    &self,
                    _edid_hash: &str,
                    _code: u8,
                ) -> Result<(u16, u16), Win32DdcError> {
                    Ok((self.vcp_value.load(Ordering::Relaxed), 0xFF))
                }
                fn set_vcp(
                    &self,
                    _edid_hash: &str,
                    _code: u8,
                    value: u16,
                ) -> Result<(), Win32DdcError> {
                    self.vcp_value.store(value, Ordering::Relaxed);
                    Ok(())
                }
            }

            struct FakeProc {
                pid: u32,
                exit_immediately: bool,
                notify: Arc<Notify>,
            }
            impl SpawnedProcess for FakeProc {
                fn pid(&self) -> u32 {
                    self.pid
                }
                fn wait_exit(
                    &mut self,
                ) -> ws_agent::stream::BoxFuture<'_, Result<i32, StreamError>> {
                    let immediate = self.exit_immediately;
                    let n = self.notify.clone();
                    Box::pin(async move {
                        if !immediate {
                            n.notified().await;
                        }
                        Ok(0)
                    })
                }
                fn kill_by_pid(
                    &mut self,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    let n = self.notify.clone();
                    Box::pin(async move {
                        n.notify_waiters();
                        Ok(())
                    })
                }
            }

            struct FakeRunner;
            impl MoonlightProcessBackend for FakeRunner {
                fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                    Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
                }
                fn spawn_pair(
                    &self,
                    _exe: &Path,
                    cwd: &Path,
                    target_ip: IpAddr,
                    _pin: &PairPin,
                ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                    let ini_path = cwd
                        .join("Moonlight Game Streaming Project")
                        .join("Moonlight.ini");
                    let ini = format!(
                        "[General]\ncertificate=\"@ByteArray(C)\"\nkey=\"@ByteArray(K)\"\nuniqueid=1122334455667788\nmdns=false\n\n[hosts]\nsize=1\n1\\hostname=mac\n1\\uuid=11111111-2222-3333-4444-555555555555\n1\\mac=AA:BB:CC:DD:EE:FF\n1\\localaddress={target_ip}\n1\\localport=47989\n1\\manualaddress={target_ip}\n1\\manualport=47989\n1\\srvcert=\"@ByteArray(S)\"\n1\\nvidiasw=false\n"
                    );
                    std::fs::write(ini_path, ini).unwrap();
                    Ok(Box::new(FakeProc {
                        pid: 6101,
                        exit_immediately: true,
                        notify: Arc::new(Notify::new()),
                    }))
                }
                fn spawn_stream(
                    &self,
                    _exe: &Path,
                    _cwd: &Path,
                    _target_ip: IpAddr,
                    _opts: &StreamLaunchOpts,
                ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                    Ok(Box::new(FakeProc {
                        pid: 6102,
                        exit_immediately: false,
                        notify: Arc::new(Notify::new()),
                    }))
                }
                fn place_window(
                    &self,
                    _pid: u32,
                    _device_name: &str,
                    _borderless: bool,
                ) -> Result<bool, String> {
                    Ok(true)
                }
            }

            struct FakeRemote {
                vcp_value: Arc<AtomicU16>,
            }
            impl StreamRemoteBackend for FakeRemote {
                fn host_exists(&self, host_id: &str) -> ws_agent::stream::BoxFuture<'_, bool> {
                    let ok = host_id == "mac";
                    Box::pin(async move { ok })
                }
                fn host_os(
                    &self,
                    host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<LocalOs>> {
                    let os = (host_id == "mac").then_some(LocalOs::Macos);
                    Box::pin(async move { os })
                }
                fn active_endpoint(
                    &self,
                    host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<(String, SocketAddr)>> {
                    let ep = (host_id == "mac").then(|| {
                        (
                            "tb".into(),
                            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 7443),
                        )
                    });
                    Box::pin(async move { ep })
                }
                fn pair_begin(
                    &self,
                    _host_id: &str,
                    _pin: PairPin,
                    _client_name: String,
                    _timeout_s: u32,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    Box::pin(async { Ok(()) })
                }
                fn pair_cancel(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    Box::pin(async { Ok(()) })
                }
                fn end_session(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Result<(), StreamError>> {
                    Box::pin(async { Ok(()) })
                }
                fn ensure_capture_target(
                    &self,
                    _host_id: &str,
                    target: CaptureTarget,
                ) -> ws_agent::stream::BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>>
                {
                    let _ = &self.vcp_value;
                    Box::pin(async move {
                        Ok(EnsureCaptureTargetResult {
                            target,
                            display_id: "1".into(),
                        })
                    })
                }
                fn requires_virtual_capture(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, bool> {
                    Box::pin(async { false })
                }
                fn monitor_device_name(
                    &self,
                    _monitor_id: &str,
                ) -> ws_agent::stream::BoxFuture<'_, Option<String>> {
                    Box::pin(async { None })
                }
            }

            // 远端显示器 mock：返回同一个 EDID 与当前 VCP 读回，用于测试跨主机 owner 推导。
            struct SwitchableRemoteDisplay {
                vcp_value: Arc<AtomicU16>,
                mac_spki: String,
            }
            impl RemoteDisplayBackend for SwitchableRemoteDisplay {
                fn known_hosts(&self) -> ws_agent::display::BoxFuture<'_, Vec<String>> {
                    Box::pin(async { vec!["mac".into()] })
                }
                fn host_spki(
                    &self,
                    host_id: &str,
                ) -> ws_agent::display::BoxFuture<'_, Option<String>> {
                    let spki = (host_id == "mac").then(|| self.mac_spki.clone());
                    Box::pin(async move { spki })
                }
                fn list_displays(
                    &self,
                    _host_id: &str,
                ) -> ws_agent::display::BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>>
                {
                    Box::pin(async { Ok(vec![]) })
                }
                fn read_vcp(
                    &self,
                    _host_id: &str,
                    _edid_hash: &str,
                    _code: u8,
                ) -> ws_agent::display::BoxFuture<'_, Result<VcpValue, DisplayError>>
                {
                    let val = self.vcp_value.load(Ordering::Relaxed);
                    Box::pin(async move {
                        Ok(VcpValue {
                            value: val,
                            max: 0xFF,
                        })
                    })
                }
                fn set_vcp(
                    &self,
                    _host_id: &str,
                    _params: SetVcpParams,
                ) -> ws_agent::display::BoxFuture<'_, Result<(), DisplayError>> {
                    Box::pin(async { Ok(()) })
                }
                fn ensure_capture_target(
                    &self,
                    _host_id: &str,
                    target: CaptureTarget,
                ) -> ws_agent::display::BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>>
                {
                    Box::pin(async move {
                        Ok(EnsureCaptureTargetResult {
                            target,
                            display_id: "1".into(),
                        })
                    })
                }
            }

            let root = std::env::temp_dir().join(format!(
                "wsh-main-review-r1-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            let paths = AgentPaths::from_root(&root);
            paths.ensure_dirs().unwrap();
            let identity = Identity::generate().unwrap();
            let env = Arc::new(ManualEnvironment::new());
            let registry = Arc::new(
                HostRegistry::load_and_start(RegistryConfig {
                    paths: paths.clone(),
                    identity: identity.clone(),
                    env: env.clone(),
                    channel_params: ChannelParams::default(),
                    capabilities: vec![Capability::Ddc],
                    check_options: CheckOptions::default(),
                    self_write_suppressor: None,
                    notifications: None,
                })
                .await
                .unwrap(),
            );
            let mac_spki = "33".repeat(32);
            registry
                .upsert_trusted_host(HostConfig {
                    id: "mac".into(),
                    label: "Mac mini M4".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: mac_spki.parse().unwrap(),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "tb".into(),
                        priority: 1,
                        addr: "10.0.0.2:7443".parse().unwrap(),
                        kind_hint: LinkKind::Usb4Tb,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: ws_proto::config::hosts::HostClipboardConfig::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();

            let displays_toml = format!(
                r#"
[[monitors]]
id = "main-4k"
label = "工位主屏 4K"
mode = "shared_multi_input"
edid_hash = "{TEST_EDID}"
switch_cooldown_s = 0

[[monitors.inputs]]
host_id = "{MASTER_HOST_ID}"
port_label = "USB-C"
vcp_code = 0x60
vcp_value = 0x1B
vcp_readback = "active_only"
hpd_on_switch_away = "kept"

[[monitors.inputs]]
host_id = "mac"
port_label = "HDMI-1"
vcp_code = 0x60
vcp_value = 0x11
vcp_readback = "active_only"
hpd_on_switch_away = "kept"
"#
            );
            let vcp_value = Arc::new(AtomicU16::new(0x1B));
            let display = Arc::new(DisplayCoordinator::new(
                DisplayCoordinatorConfig::new(
                    identity.host_id().to_string(),
                    DisplaysFile::from_toml_str(&displays_toml).unwrap(),
                ),
                Arc::new(SwitchableLocalDdc {
                    vcp_value: vcp_value.clone(),
                }),
                Arc::new(SwitchableRemoteDisplay {
                    vcp_value: vcp_value.clone(),
                    mac_spki,
                }),
            ));
            let policy = Arc::new(
                PolicyEngine::load(
                    paths.clone(),
                    Arc::new(LivePolicyExecutor::new(registry.clone(), display.clone())),
                )
                .unwrap(),
            );
            let bootstrap = Arc::new(BootstrapManager::new(
                identity,
                registry.clone(),
                env,
                BootstrapOptions::default(),
            ));
            let stream = Arc::new(StreamManager::new(
                paths.moonlight_dir(),
                "CKROG14AIR".into(),
                Arc::new(FakeRemote {
                    vcp_value: vcp_value.clone(),
                }),
                Arc::new(FakeRunner),
                None,
            ));

            let mut meta_map = HashMap::new();
            let mut rtts = HashMap::new();
            rtts.insert(
                "tb".to_owned(),
                CachedEndpointRtt {
                    fingerprint: EndpointFingerprint {
                        addr: "10.0.0.2:7443".into(),
                        via_host: None,
                        bind_local_ip: None,
                    },
                    rtt_ms: 2,
                },
            );
            meta_map.insert(
                "mac".to_owned(),
                CachedHostMeta {
                    os_version: Some("macOS 15.4".into()),
                    sunshine: Some(SunshineStatus {
                        running: true,
                        version: Some("2025.924".into()),
                        encoder: Some("videotoolbox".into()),
                        capture_backend: Some(ws_proto::wire::rpc::CaptureBackend::Sck),
                        sessions: 0,
                    }),
                    endpoint_rtts: rtts,
                },
            );

            let broadcaster = StateBroadcaster::new();
            let service = Arc::new(AgentLocalService {
                clipboard: ClipboardCoordinator::new(registry.clone(), None),
                discover: DiscoveryService::new(registry.clone()),
                registry,
                display,
                policy,
                bootstrap,
                stream,
                feed: Arc::new(LocalStateFeed::new(broadcaster.clone())),
                health: Arc::new(StdMutex::new(HealthTracker {
                    agent_alert: None,
                    local_hostname: "CKROG14AIR".into(),
                    local_os_version: "Windows 11".into(),
                    local_outlets: LocalOutlets {
                        tb: true,
                        wired: false,
                        wifi: true,
                    },
                    host_active: HashMap::new(),
                    remote_health: HashMap::new(),
                })),
                host_meta: Arc::new(StdMutex::new(meta_map)),
                display_keys: Default::default(),
                policy_keys: Default::default(),
                host_decoration_hook: StdMutex::new(None),
            });

            let (mut client, server) = tokio::io::duplex(64 * 1024);
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            tokio::spawn(serve_connection(
                server,
                service.clone(),
                broadcaster,
                LocalIpcConfig::default(),
                shutdown_rx,
            ));
            let hello = encode_frame(&LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }))
            .unwrap();
            client.write_all(&hello).await.unwrap();
            let sub_req = encode_frame(&LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([9u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![
                            Topic::Hosts,
                            Topic::Channels,
                            Topic::Displays,
                            Topic::Health,
                        ],
                    })
                    .unwrap(),
                ),
            }))
            .unwrap();
            client.write_all(&sub_req).await.unwrap();
            let _ = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();
            let _ = read_msg_timeout(&mut client, Duration::from_secs(2))
                .await
                .unwrap();

            // 先配对并启动对 mac 的串流。
            service
                .stream_pair(LocalStreamPairParams {
                    host_id: "mac".into(),
                    timeout_s: Some(15),
                })
                .await
                .unwrap();
            service
                .stream_start(LocalStreamStartParams {
                    host_id: "mac".into(),
                    display_mode: Some(LocalStreamDisplayMode::Windowed),
                    resolution: Some("1920x1080".into()),
                    fps: Some(60),
                    bitrate_kbps: None,
                    absolute_mouse: None,
                    monitor_id: None,
                })
                .await
                .unwrap();
            assert!(service.stream.is_streaming("mac").await);
            while read_msg_timeout(&mut client, Duration::from_millis(60))
                .await
                .is_some()
            {}

            // 1. [high #1] 模拟手动切屏到 mac (VCP=0x11)，调用 display.list(host_id=None)：
            //    应广播 master-windows:* Display delta，并触发 D1 暂停 mac 本地串流。
            vcp_value.store(0x11, Ordering::Relaxed);
            service
                .display_list(LocalDisplayListParams { host_id: None })
                .await
                .unwrap();
            let mut saw_master_display = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Displays && op.key.starts_with("master-windows:") {
                        let d: LocalDisplayState = decode_raw(op.value.as_ref().unwrap()).unwrap();
                        assert!(
                            d.inputs
                                .as_ref()
                                .unwrap()
                                .iter()
                                .any(|i| i.host_id == "mac" && i.selected)
                        );
                        saw_master_display = true;
                    }
                }
            }
            assert!(
                saw_master_display,
                "display.list(None) must broadcast Topic::Displays"
            );
            assert!(
                !service.stream.is_streaming("mac").await,
                "display.list(None) must invoke on_display_owner_changed and pause mac stream"
            );

            // 2. [high #2] 模拟切回 master-windows (VCP=0x1B) 后收到远端 DisplayChanged：
            //    必须刷新并广播 master-windows:* 且自动恢复 mac 串流。
            vcp_value.store(0x1B, Ordering::Relaxed);
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Event(Event {
                        seq: 10,
                        body: EventBody::DisplayChanged(ws_proto::wire::event::DisplayChanged {
                            displays: vec![],
                        }),
                    }),
                })
                .await;
            let mut saw_master_after_changed = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Displays && op.key.starts_with("master-windows:") {
                        saw_master_after_changed = true;
                    }
                }
            }
            assert!(
                saw_master_after_changed,
                "DisplayChanged must refresh master-windows display"
            );
            assert!(
                service.stream.is_streaming("mac").await,
                "DisplayChanged must trigger D1 resume when owner returns to master-windows"
            );

            // 3. [high #2] 模拟切到 mac (VCP=0x11) 后收到远端 Snapshot（含 displays 键）：
            //    必须刷新并广播 master-windows:* 且触发 D1 暂停 mac 串流。
            vcp_value.store(0x11, Ordering::Relaxed);
            let mut snap_buf = Vec::new();
            {
                let mut enc = minicbor::Encoder::new(&mut snap_buf);
                enc.map(1)
                    .unwrap()
                    .str("displays")
                    .unwrap()
                    .array(0)
                    .unwrap();
            }
            let snap_state = ws_proto::RawCbor::from_bytes(snap_buf).unwrap();
            service
                .handle_registry_notification(RegistryNotification::RemoteEvent {
                    host_id: "mac".into(),
                    event: ChannelEvent::Snapshot(ws_proto::wire::event::ControlStateSnapshot {
                        seq: 11,
                        state: snap_state,
                    }),
                })
                .await;
            let mut saw_master_after_snap = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Displays && op.key.starts_with("master-windows:") {
                        saw_master_after_snap = true;
                    }
                }
            }
            assert!(
                saw_master_after_snap,
                "Snapshot must refresh master-windows display"
            );
            assert!(
                !service.stream.is_streaming("mac").await,
                "Snapshot with displays must trigger D1 pause when owner is mac"
            );

            // 4. [P2 #7] hosts_put / reload / bootstrap / ChannelStateChanged(active=false) 均须广播装饰后摘要。
            while read_msg_timeout(&mut client, Duration::from_millis(60))
                .await
                .is_some()
            {}
            let put_res = service
                .hosts_put(LocalHostsPutParams {
                    id: "mac".into(),
                    label: Some("Mac mini M4 Renamed".into()),
                    enabled: Some(true),
                    endpoints: vec![LocalEndpointSpec {
                        id: "tb".into(),
                        priority: 1,
                        addr: "10.0.0.2:7443".into(),
                        kind_hint: LocalLinkKind::Usb4Tb,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                })
                .await
                .unwrap();
            assert_eq!(put_res.host.os_version.as_deref(), Some("macOS 15.4"));
            assert!(
                put_res
                    .host
                    .sunshine
                    .as_ref()
                    .is_some_and(|s| s.running && s.paired)
            );
            assert!(put_res.host.stream.is_some());
            assert!(
                put_res.host.endpoints[0].rtt_ms.is_none(),
                "unreachable put probe must invalidate the seeded RTT instead of reusing it"
            );
            let mut saw_decorated_put = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Hosts && op.key == "mac" {
                        let h: LocalHostSummary = decode_raw(op.value.as_ref().unwrap()).unwrap();
                        assert_eq!(h.os_version.as_deref(), Some("macOS 15.4"));
                        assert!(h.sunshine.as_ref().is_some_and(|s| s.running && s.paired));
                        assert!(h.stream.is_some());
                        saw_decorated_put = true;
                    }
                }
            }
            assert!(
                saw_decorated_put,
                "hosts_put must emit decorated Topic::Hosts delta"
            );

            // hosts reload 也必须发射装饰后的 Topic::Hosts delta。
            service
                .handle_hosts_reload_outcome(ReloadOutcome::Applied {
                    added: Vec::new(),
                    updated: vec!["mac".into()],
                    removed: Vec::new(),
                    unchanged: Vec::new(),
                })
                .await;
            let mut saw_decorated_reload = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Hosts && op.key == "mac" {
                        let h: LocalHostSummary = decode_raw(op.value.as_ref().unwrap()).unwrap();
                        assert_eq!(h.os_version.as_deref(), Some("macOS 15.4"));
                        assert!(h.sunshine.as_ref().is_some_and(|s| s.running && s.paired));
                        assert!(h.stream.is_some());
                        saw_decorated_reload = true;
                    }
                }
            }
            assert!(
                saw_decorated_reload,
                "handle_hosts_reload_outcome must emit decorated Topic::Hosts delta"
            );

            // emit_bootstrap_delta 也必须发射装饰后的 Topic::Hosts delta。
            service
                .emit_bootstrap_delta(&LocalHostsBootstrapResult {
                    status: LocalBootstrapStatus::Completed,
                    bootstrap_id: Some("bs-1".into()),
                    host: None,
                    port: None,
                    key_type: None,
                    sha256_fingerprint: None,
                    known_hosts_line: None,
                    host_id: Some("mac".into()),
                    pinned_spki_sha256: None,
                    os: None,
                    suggested_endpoints: None,
                    suggested_listen: None,
                    checks: None,
                    onsite_checklist: None,
                    steps: None,
                })
                .await;
            let mut saw_decorated_boot = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Hosts && op.key == "mac" {
                        let h: LocalHostSummary = decode_raw(op.value.as_ref().unwrap()).unwrap();
                        assert_eq!(h.os_version.as_deref(), Some("macOS 15.4"));
                        assert!(h.sunshine.as_ref().is_some_and(|s| s.running && s.paired));
                        assert!(h.stream.is_some());
                        saw_decorated_boot = true;
                    }
                }
            }
            assert!(
                saw_decorated_boot,
                "emit_bootstrap_delta must emit decorated Topic::Hosts delta"
            );

            // ChannelStateChanged { active: false } 必须将 sunshine.running 置为 false 并广播装饰摘要。
            service
                .handle_registry_notification(RegistryNotification::ChannelStateChanged {
                    host_id: "mac".into(),
                    active: false,
                })
                .await;
            let mut saw_sunshine_stopped = false;
            while let Some(LocalMessage::StateDelta(delta)) =
                read_msg_timeout(&mut client, Duration::from_millis(100)).await
            {
                for op in delta.ops {
                    if op.topic == Topic::Hosts && op.key == "mac" {
                        let h: LocalHostSummary = decode_raw(op.value.as_ref().unwrap()).unwrap();
                        assert_eq!(h.os_version.as_deref(), Some("macOS 15.4"));
                        assert!(h.sunshine.as_ref().is_some_and(|s| !s.running && s.paired));
                        assert_eq!(
                            h.stream.as_ref().map(|s| s.state),
                            Some(LocalStreamState::Idle)
                        );
                        saw_sunshine_stopped = true;
                    }
                }
            }
            assert!(
                saw_sunshine_stopped,
                "ChannelStateChanged(active=false) must clear sunshine.running to false in delta"
            );

            // 5. [Review R2 P2 #4] trust_remove 必须停止对应主机的活跃串流并清理 host_meta。
            vcp_value.store(0x1B, Ordering::Relaxed);
            service
                .stream_start(LocalStreamStartParams {
                    host_id: "mac".into(),
                    display_mode: Some(LocalStreamDisplayMode::Windowed),
                    resolution: Some("1920x1080".into()),
                    fps: Some(60),
                    bitrate_kbps: None,
                    absolute_mouse: None,
                    monitor_id: None,
                })
                .await
                .unwrap();
            assert!(service.stream.is_streaming("mac").await);
            assert!(service.host_meta.lock().unwrap().contains_key("mac"));
            while read_msg_timeout(&mut client, Duration::from_millis(60))
                .await
                .is_some()
            {}
            let tr = service
                .trust_remove(LocalTrustRemoveParams {
                    spki_sha256: "33".repeat(32),
                })
                .await
                .unwrap();
            assert!(tr.removed);
            assert!(
                !service.stream.is_streaming("mac").await,
                "trust_remove must stop active stream for the removed host"
            );
            assert!(
                !service.host_meta.lock().unwrap().contains_key("mac"),
                "trust_remove must clear host_meta for the removed host"
            );

            let _ = shutdown_tx.send(true);
            service.stream.shutdown().await;
            service.policy.shutdown().await;
            service.registry.shutdown().await;
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_args(&args) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    if cli.show_help {
        print!("{USAGE}");
        return;
    }

    #[cfg(windows)]
    {
        std::process::exit(daemon::run(cli));
    }
    #[cfg(not(windows))]
    {
        let _ = cli;
        eprintln!("ws-agent: only supported on Windows");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_supports_default_run_root_and_pipe_suffix() {
        assert_eq!(
            parse_args(&[]).unwrap(),
            AgentCli {
                root: None,
                pipe_suffix: None,
                bootstrap_artifact_dir: None,
                show_help: false,
            }
        );
        let parsed = parse_args(&[
            "run".into(),
            "--root".into(),
            r"D:\tmp\ws".into(),
            "--pipe-suffix".into(),
            "smoke-1".into(),
        ])
        .unwrap();
        assert_eq!(parsed.root, Some(PathBuf::from(r"D:\tmp\ws")));
        assert_eq!(parsed.pipe_suffix.as_deref(), Some("smoke-1"));
        assert!(parse_args(&["--pipe-suffix".into(), "bad/name".into()]).is_err());
        assert!(parse_args(&["--unknown".into()]).is_err());
    }

    #[test]
    fn parse_args_bootstrap_artifact_dir_requires_absolute_path() {
        assert_eq!(parse_args(&[]).unwrap().bootstrap_artifact_dir, None);
        let abs = std::env::temp_dir().join("ws-artifacts");
        let parsed = parse_args(&[
            "--bootstrap-artifact-dir".into(),
            abs.to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert_eq!(parsed.bootstrap_artifact_dir, Some(abs));
        assert!(parse_args(&["--bootstrap-artifact-dir".into(), "relative".into()]).is_err());
        assert!(parse_args(&["--bootstrap-artifact-dir".into()]).is_err());
    }
}
