//! ws-core ServiceHandler 实现：RPC 分发、事件、租约与快照。

use crate::rpc::display::{DisplayService, SetVcpWrite};
use crate::rpc::types::DisplayEntry;
use crate::rpc::wire as wiremap;
use crate::sunshine::pairing::Pin;
use crate::sunshine::pairing::{PairError, PairRequest, PairingCoordinator};
use crate::sunshine::{Sunshine, SunshineHost};
use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as TokioMutex;
use tracing::{info, warn};
use ws_core::HostId;
use ws_core::server::{PeerInfo, ServerHandle, ServiceHandler};
use ws_proto::RawCbor;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::event::{DisplayChanged, EventBody, HealthChanged, HealthStatus, OwnerChanged};
use ws_proto::wire::rpc::{
    self, ExecActionResult, HostNetworkInterfacesResult, PowerAction, RpcCall, RpcResult, WireError,
};

/// 可替换的电源后端；mac 是同步 IOKit 调用，Linux 每次调用新建 MutterPower 会话。
/// 返回 boxed future 以保持 dyn 兼容（测试里要 fake）。
pub trait PowerControl: Send + Sync {
    fn display_sleep(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
    fn display_wake(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
}

#[cfg(target_os = "macos")]
pub struct MacPower;

#[cfg(target_os = "macos")]
impl PowerControl for MacPower {
    fn display_sleep(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            crate::platform::macos::power::display_sleep().map_err(|e| e.to_string())
        })
    }
    fn display_wake(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async { crate::platform::macos::power::display_wake().map_err(|e| e.to_string()) })
    }
}

#[cfg(target_os = "linux")]
pub struct LinuxPower;

#[cfg(target_os = "linux")]
impl PowerControl for LinuxPower {
    fn display_sleep(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            let session = crate::platform::linux::power::MutterPower::session()
                .await
                .map_err(|e| e.to_string())?;
            session.display_sleep().await.map_err(|e| e.to_string())
        })
    }
    fn display_wake(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            let session = crate::platform::linux::power::MutterPower::session()
                .await
                .map_err(|e| e.to_string())?;
            session.display_wake().await.map_err(|e| e.to_string())
        })
    }
}

fn wire_err(code: ErrorCode, message: impl Into<String>) -> WireError {
    WireError {
        code,
        message: message.into(),
    }
}

struct HostLease {
    expired: bool,
    touched: Instant,
}

pub struct HandleSlot(pub StdMutex<Option<Arc<ServerHandle>>>);

impl HandleSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(StdMutex::new(None)))
    }
    pub fn set(&self, handle: Arc<ServerHandle>) {
        *self.0.lock().expect("handle slot poisoned") = Some(handle);
    }
    pub fn get(&self) -> Option<Arc<ServerHandle>> {
        self.0.lock().expect("handle slot poisoned").clone()
    }
    pub fn take(&self) -> Option<Arc<ServerHandle>> {
        self.0.lock().expect("handle slot poisoned").take()
    }
    pub fn publish(&self, body: EventBody) {
        if let Some(handle) = self.get() {
            handle.publish(body);
        }
    }
}

/// trust.toml 管理：文件 + TLS TrustStore + 断连；所有写经一把 tokio Mutex 串行。
pub struct TrustManager {
    store: TokioMutex<crate::trust::TrustStore>,
    tls: ws_core::tls::TrustStore,
    handle: Arc<HandleSlot>,
}

impl TrustManager {
    pub fn new(
        store: crate::trust::TrustStore,
        tls: ws_core::tls::TrustStore,
        handle: Arc<HandleSlot>,
    ) -> Self {
        Self {
            store: TokioMutex::new(store),
            tls,
            handle,
        }
    }

    pub fn tls(&self) -> ws_core::tls::TrustStore {
        self.tls.clone()
    }

    pub async fn list(&self) -> Vec<crate::trust::TrustedClient> {
        self.store.lock().await.list()
    }

    /// 写文件在前，TLS TrustStore 在后。返回 created。
    pub async fn add_client(
        &self,
        spki: &str,
        label: &str,
    ) -> Result<bool, crate::trust::TrustError> {
        let mut store = self.store.lock().await;
        let created = store.add_client(spki, label)?;
        let normalized = crate::trust::normalize_spki(spki);
        if let Ok(id) = normalized.parse::<HostId>() {
            self.tls.insert(id);
        }
        let short: String = normalized.chars().take(8).collect();
        info!(spki = %short, created, "trust add/update");
        Ok(created)
    }

    /// 写文件在前，TLS 移除与断连在后。返回 removed。
    pub async fn remove(&self, spki: &str) -> Result<bool, crate::trust::TrustError> {
        let mut store = self.store.lock().await;
        let removed = store.remove(spki)?;
        if removed {
            let normalized = crate::trust::normalize_spki(spki);
            if let Ok(id) = normalized.parse::<HostId>() {
                self.tls.remove(&id);
                if let Some(handle) = self.handle.get() {
                    handle.disconnect_peer(&id);
                }
            }
            let short: String = normalized.chars().take(8).collect();
            info!(spki = %short, "trust remove");
        }
        Ok(removed)
    }
}

pub struct DaemonService<H: SunshineHost> {
    pub displays: Arc<DisplayService>,
    pub power: Arc<dyn PowerControl>,
    pub sunshine: Arc<Sunshine<H>>,
    #[cfg(target_os = "macos")]
    pub capture: Option<Arc<crate::capture::CaptureController<H>>>,
    pub cfg: ws_proto::config::daemon::DaemonConfig,
    pub own_host: HostId,
    pub handle: Arc<HandleSlot>,
    pub trust: Arc<TrustManager>,
    pub pairing: PairingCoordinator,
    pairing_owner: StdMutex<Option<ws_proto::wire::ids::SessionId>>,
    display_cache: StdMutex<Vec<DisplayEntry>>,
    refresh_lock: TokioMutex<()>,
    leases: StdMutex<HashMap<HostId, HostLease>>,
    master_states: StdMutex<HashMap<HostId, rpc::MasterState>>,
    #[cfg(target_os = "macos")]
    capture_target: StdMutex<Option<crate::capture::CaptureState>>,
}

impl<H: SunshineHost> DaemonService<H> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        displays: Arc<DisplayService>,
        power: Arc<dyn PowerControl>,
        sunshine: Arc<Sunshine<H>>,
        #[cfg(target_os = "macos")] capture: Option<Arc<crate::capture::CaptureController<H>>>,
        cfg: ws_proto::config::daemon::DaemonConfig,
        own_host: HostId,
        handle: Arc<HandleSlot>,
        trust: Arc<TrustManager>,
        pairing: PairingCoordinator,
    ) -> Self {
        Self {
            displays,
            power,
            sunshine,
            #[cfg(target_os = "macos")]
            capture,
            cfg,
            own_host,
            handle,
            trust,
            pairing,
            pairing_owner: StdMutex::new(None),
            display_cache: StdMutex::new(Vec::new()),
            refresh_lock: TokioMutex::new(()),
            leases: StdMutex::new(HashMap::new()),
            master_states: StdMutex::new(HashMap::new()),
            #[cfg(target_os = "macos")]
            capture_target: StdMutex::new(None),
        }
    }

    fn publish(&self, body: EventBody) {
        self.handle.publish(body);
    }

    /// 初始填充显示器缓存（不发布事件）。
    pub async fn prime_display_cache(&self) {
        let displays = self.displays.clone();
        if let Ok(Ok(out)) = tokio::task::spawn_blocking(move || displays.list()).await {
            *self.display_cache.lock().expect("display cache poisoned") = out.displays;
        }
    }

    /// 序列化的显示器刷新：list（spawn_blocking）→ 对比缓存 → 变更时发布事件。
    pub async fn refresh_displays(&self) -> Vec<DisplayEntry> {
        let _guard = self.refresh_lock.lock().await;
        let displays = self.displays.clone();
        let fresh = match tokio::task::spawn_blocking(move || displays.list()).await {
            Ok(Ok(out)) => out.displays,
            Ok(Err(e)) => {
                warn!(error = %e, "display list failed during refresh");
                return self
                    .display_cache
                    .lock()
                    .expect("display cache poisoned")
                    .clone();
            }
            Err(_) => {
                return self
                    .display_cache
                    .lock()
                    .expect("display cache poisoned")
                    .clone();
            }
        };
        let old = std::mem::replace(
            &mut *self.display_cache.lock().expect("display cache poisoned"),
            fresh.clone(),
        );
        if old != fresh {
            self.publish(EventBody::DisplayChanged(DisplayChanged {
                displays: wiremap::display_list_wire(&fresh),
            }));
            // presence 或 hpd 变化的 hash 各发一条 owner_changed（owner 未知 → None，由主控端重推导）。
            for entry in &fresh {
                let Some(hash) = entry.edid_hash.as_ref().map(|h| h.as_str().to_owned()) else {
                    continue;
                };
                let prev = old
                    .iter()
                    .find(|e| e.edid_hash.as_ref().map(|h| h.as_str()) == Some(hash.as_str()));
                let changed = match prev {
                    None => true,
                    Some(p) => p.hpd != entry.hpd,
                };
                if changed {
                    self.publish(EventBody::OwnerChanged(OwnerChanged {
                        edid_hash: ws_proto::wire::ids::EdidHash::new(&hash),
                        owner: None,
                    }));
                }
            }
            // 消失的 hash 也发。
            for entry in &old {
                let Some(hash) = entry.edid_hash.as_ref().map(|h| h.as_str().to_owned()) else {
                    continue;
                };
                let still = fresh
                    .iter()
                    .any(|e| e.edid_hash.as_ref().map(|h| h.as_str()) == Some(hash.as_str()));
                if !still {
                    self.publish(EventBody::OwnerChanged(OwnerChanged {
                        edid_hash: ws_proto::wire::ids::EdidHash::new(&hash),
                        owner: None,
                    }));
                }
            }
        }
        fresh
    }

    fn lease_transition(&self, host: HostId, expired: bool) {
        let mut publish_status = None;
        {
            let mut leases = self.leases.lock().expect("leases poisoned");
            // 上限 64：淘汰最老的未过期项。
            if !leases.contains_key(&host) && leases.len() >= 64 {
                let victim = leases
                    .iter()
                    .filter(|(_, v)| !v.expired)
                    .min_by_key(|(_, v)| v.touched)
                    .map(|(k, _)| *k);
                if let Some(victim) = victim {
                    leases.remove(&victim);
                }
            }
            let entry = leases.entry(host).or_insert(HostLease {
                expired: false,
                touched: Instant::now(),
            });
            entry.touched = Instant::now();
            if entry.expired != expired {
                entry.expired = expired;
                // 只在全局状态翻转时发布：任一 host 过期即 Degraded。
                if expired {
                    let others_expired = leases.iter().any(|(h, v)| *h != host && v.expired);
                    if !others_expired {
                        publish_status = Some((HealthStatus::Degraded, "presence lease expired"));
                    }
                } else {
                    let any_expired = leases.values().any(|v| v.expired);
                    if !any_expired {
                        publish_status = Some((HealthStatus::Healthy, "presence lease renewed"));
                    }
                }
            }
        }
        if let Some((status, message)) = publish_status {
            self.publish(EventBody::HealthChanged(HealthChanged {
                status,
                message: Some(message.to_owned()),
            }));
        }
    }

    async fn handle_pair_begin(
        &self,
        peer: &PeerInfo,
        params: rpc::PairBeginParams,
    ) -> Result<RpcResult, WireError> {
        // peer IP 集合 = 该 host 全部控制连接地址 ∪ 当前连接地址。
        let mut set: Vec<IpAddr> = vec![peer.remote_addr.ip()];
        if let Some(handle) = self.handle.get() {
            for addr in handle.peer_addrs(&peer.host_id) {
                if !set.contains(&addr.ip()) {
                    set.push(addr.ip());
                }
            }
        }
        let pin =
            Pin::new(params.pin.as_str()).map_err(|e| wire_err(ErrorCode::InvalidParams, e))?;
        let api = self.sunshine.api().map_err(|e| {
            wire_err(
                ErrorCode::Internal,
                format!("sunshine api unavailable: {e}"),
            )
        })?;
        // 只有真正拿到 owner 的调用才装守卫：否则并发撞 Busy 的第二个 pair_begin 返回时，
        // 会把第一个仍在途的 pairing 的 owner 清掉，pair_cancel 就再也够不到它。
        let installed_owner = {
            let mut owner = self.pairing_owner.lock().expect("pairing owner poisoned");
            if owner.is_none() {
                *owner = Some(peer.session_id);
                true
            } else {
                false
            }
        };
        struct OwnerGuard<'a> {
            slot: &'a StdMutex<Option<ws_proto::wire::ids::SessionId>>,
            session: ws_proto::wire::ids::SessionId,
        }
        impl Drop for OwnerGuard<'_> {
            fn drop(&mut self) {
                let mut slot = self.slot.lock().expect("pairing owner poisoned");
                if *slot == Some(self.session) {
                    *slot = None;
                }
            }
        }
        let _guard = installed_owner.then(|| OwnerGuard {
            slot: &self.pairing_owner,
            session: peer.session_id,
        });
        let req = PairRequest {
            pin,
            client_name: params.client_name,
            peers: set,
            timeout: Duration::from_secs(u64::from(params.timeout_s)),
        };
        match self.pairing.pair_begin(&api, req).await {
            Ok(_) => Ok(RpcResult::SunshinePairBegin(rpc::PairBeginResult {})),
            Err(failure) => {
                use crate::sunshine::pairing::Cleanup;
                let cleanup_failed = matches!(failure.cleanup, Cleanup::Failed(_));
                if cleanup_failed {
                    warn!("sunshine pairing cleanup DELETE failed");
                }
                let suffix = if cleanup_failed {
                    "; cleanup DELETE failed"
                } else {
                    ""
                };
                let (code, message) = match failure.error {
                    PairError::InvalidArgument(reason) => {
                        (ErrorCode::InvalidParams, format!("{reason}{suffix}"))
                    }
                    PairError::NoMatchingSession { .. } => (
                        ErrorCode::PairNoPendingSession,
                        format!("no matching pairing session{suffix}"),
                    ),
                    PairError::Ambiguous { .. } => (
                        ErrorCode::PairAmbiguous,
                        format!("ambiguous pairing sessions{suffix}"),
                    ),
                    PairError::PinRejected => {
                        (ErrorCode::PinRejected, format!("PIN rejected{suffix}"))
                    }
                    PairError::Timeout => {
                        (ErrorCode::Timeout, format!("pairing timed out{suffix}"))
                    }
                    // R1 gap #10：Busy/Cancelled 没有专属错误码。
                    PairError::Busy => (
                        ErrorCode::Internal,
                        format!("another pairing is in flight{suffix}"),
                    ),
                    PairError::Cancelled => {
                        (ErrorCode::Internal, format!("pairing cancelled{suffix}"))
                    }
                    PairError::Api(e) => (
                        ErrorCode::Internal,
                        format!("sunshine api error: {e}{suffix}"),
                    ),
                };
                Err(wire_err(code, message))
            }
        }
    }

    fn handle_pair_cancel(&self, peer: &PeerInfo) -> RpcResult {
        // R1 gap #9：params 里的 pairing_id 按当前 ws-proto 仍传输但忽略。
        let owner = *self.pairing_owner.lock().expect("pairing owner poisoned");
        if owner == Some(peer.session_id) {
            self.pairing.pair_cancel();
        }
        // 无在途或属于别人：按 no-op 成功。
        RpcResult::SunshinePairCancel(rpc::PairCancelResult {})
    }

    async fn handle_exec_action(
        &self,
        params: rpc::ExecActionParams,
    ) -> Result<RpcResult, WireError> {
        match params.action {
            PowerAction::DisplaySleep => {
                if !self.cfg.power.allow_remote_display_sleep {
                    return Err(wire_err(
                        ErrorCode::NotSupported,
                        "remote display sleep disabled (power.allow_remote_display_sleep = false)",
                    ));
                }
                self.power.display_sleep().await.map_err(|e| {
                    wire_err(ErrorCode::Internal, format!("display sleep failed: {e}"))
                })?;
                Ok(RpcResult::PolicyExecAction(ExecActionResult {}))
            }
            PowerAction::DisplayWake => {
                // 唤醒始终允许：无安全成本，解锁时主控端必须能唤醒。
                self.power.display_wake().await.map_err(|e| {
                    wire_err(ErrorCode::Internal, format!("display wake failed: {e}"))
                })?;
                Ok(RpcResult::PolicyExecAction(ExecActionResult {}))
            }
            // BACKLOG P2：custom_hook 执行尚未实现。
            PowerAction::CustomHook => Err(wire_err(ErrorCode::UnknownHook, "unknown hook")),
            PowerAction::Unknown => Err(wire_err(ErrorCode::InvalidParams, "unknown power action")),
        }
    }

    fn encode_snapshot(&self, peer: &PeerInfo) -> RawCbor {
        use minicbor::Encoder;
        let displays =
            wiremap::display_list_wire(&self.display_cache.lock().expect("cache poisoned"));
        let leases = self.leases.lock().expect("leases poisoned");
        let any_expired = leases.values().any(|v| v.expired);
        let lease_state = match leases.get(&peer.host_id) {
            None => "none",
            Some(v) if v.expired => "expired",
            Some(_) => "active",
        };
        drop(leases);
        let master = self
            .master_states
            .lock()
            .expect("master states poisoned")
            .get(&peer.host_id)
            .copied();
        #[cfg(target_os = "macos")]
        let capture = *self.capture_target.lock().expect("capture target poisoned");
        let mut keys = 3u64;
        if master.is_some() {
            keys += 1;
        }
        #[cfg(target_os = "macos")]
        if capture.is_some() {
            keys += 1;
        }
        let mut buf = Vec::new();
        use minicbor::Encode as _;
        let mut enc = Encoder::new(&mut buf);
        let _ = enc.map(keys);
        let _ = enc.str("displays");
        let _ = enc.array(displays.len() as u64);
        for d in &displays {
            let _ = d.encode(&mut enc, &mut ());
        }
        let _ = enc.str("health");
        let healthy = !any_expired;
        let _ = enc.map(if healthy { 1 } else { 2 });
        let _ = enc.str("status");
        let _ = enc.str(if healthy { "healthy" } else { "degraded" });
        if !healthy {
            let _ = enc.str("message");
            let _ = enc.str("presence lease expired");
        }
        let _ = enc.str("lease");
        let _ = enc.str(lease_state);
        if let Some(state) = master {
            let text = match state {
                rpc::MasterState::Awake => "awake",
                rpc::MasterState::Idle => "idle",
                rpc::MasterState::Sleeping => "sleeping",
                rpc::MasterState::LidClosed => "lid_closed",
                rpc::MasterState::Unknown => {
                    unreachable!("unknown master state rejected at dispatch")
                }
            };
            let _ = enc.str("master_state");
            let _ = enc.str(text);
        }
        #[cfg(target_os = "macos")]
        if let Some(state) = capture {
            let _ = enc.str("capture_target");
            let _ = enc.map(2);
            let _ = enc.str("target");
            let _ = enc.str(match state.target {
                crate::capture::CaptureTarget::Physical => "physical",
                crate::capture::CaptureTarget::Virtual => "virtual",
            });
            let _ = enc.str("display_id");
            let id = match state.display_id {
                Some(v) => v.to_string(),
                None => objc2_core_graphics::CGMainDisplayID().to_string(),
            };
            let _ = enc.str(&id);
        }
        RawCbor::from_bytes(buf).unwrap_or_else(|_| RawCbor::from_bytes(vec![0xf6]).expect("null"))
    }
}

fn peer8(host: &HostId) -> String {
    host.to_string().chars().take(8).collect()
}

impl<H: SunshineHost> DaemonService<H> {
    async fn dispatch(&self, peer: &PeerInfo, call: RpcCall) -> Result<RpcResult, WireError> {
        let outcome: Result<RpcResult, WireError> = match call {
            RpcCall::HostInfo(_) => {
                let status = crate::rpc::sunshine::sunshine_status(&self.sunshine).await;
                let out = crate::rpc::host::host_info(Some(status));
                Ok(RpcResult::HostInfo(wiremap::host_info_wire(out)))
            }
            RpcCall::HostPrivacyStatus(_) => {
                let out = crate::rpc::host::privacy_status(&self.sunshine).await;
                Ok(RpcResult::HostPrivacyStatus(wiremap::privacy_status_wire(
                    out,
                )))
            }
            RpcCall::HostNetworkInterfaces(_) => {
                let result = tokio::task::spawn_blocking({
                    let listen = self.cfg.network.listen.clone();
                    move || crate::net::network_interfaces(&listen)
                })
                .await
                .map_err(|_| wire_err(ErrorCode::Internal, "net task join failed"))?
                .map_err(WireError::from)?;
                Ok(RpcResult::HostNetworkInterfaces(
                    HostNetworkInterfacesResult {
                        interfaces: result.interfaces,
                    },
                ))
            }
            RpcCall::DisplayList(_) => {
                let fresh = self.refresh_displays().await;
                Ok(RpcResult::DisplayList(rpc::DisplayListResult {
                    displays: wiremap::display_list_wire(&fresh),
                }))
            }
            RpcCall::DisplayReadVcp(params) => {
                let displays = self.displays.clone();
                tokio::task::spawn_blocking(move || displays.read_vcp(&params))
                    .await
                    .map_err(|_| wire_err(ErrorCode::Internal, "ddc task join failed"))?
                    .map(RpcResult::DisplayReadVcp)
                    .map_err(WireError::from)
            }
            RpcCall::DisplaySetVcp(params) => {
                let displays = self.displays.clone();
                let code = params.code;
                let hash = params.edid_hash.as_str().to_owned();
                let outcome = tokio::task::spawn_blocking(move || displays.set_vcp(&params))
                    .await
                    .map_err(|_| wire_err(ErrorCode::Internal, "ddc task join failed"))?
                    .map_err(WireError::from)?;
                if outcome.write == SetVcpWrite::AlreadyAtTarget {
                    info!(edid_hash = %hash, code, "set_vcp already at target: no bus write, no cooldown");
                }
                if outcome.write == SetVcpWrite::Written && code == 0x60 {
                    self.publish(EventBody::OwnerChanged(OwnerChanged {
                        edid_hash: ws_proto::wire::ids::EdidHash::new(&hash),
                        owner: None,
                    }));
                }
                Ok(RpcResult::DisplaySetVcp(outcome.result))
            }
            RpcCall::DisplayEnsureCaptureTarget(params) => {
                #[cfg(target_os = "macos")]
                {
                    let Some(capture) = &self.capture else {
                        return Err(wire_err(
                            ErrorCode::NotSupported,
                            "capture control unavailable",
                        ));
                    };
                    let spec = crate::config::virtual_display_spec(&self.cfg).unwrap_or_default();
                    let target = match params.target {
                        rpc::CaptureTarget::Physical => crate::capture::CaptureTarget::Physical,
                        rpc::CaptureTarget::Virtual => crate::capture::CaptureTarget::Virtual,
                        rpc::CaptureTarget::Unknown => {
                            return Err(wire_err(
                                ErrorCode::InvalidParams,
                                "unknown capture target",
                            ));
                        }
                    };
                    let result = capture.ensure(target, spec).await.map_err(|e| {
                        wire_err(
                            ErrorCode::Internal,
                            format!("ensure capture target failed: {e}"),
                        )
                    });
                    // 无论成败都刷新显示器缓存。
                    self.refresh_displays().await;
                    let state = result?;
                    *self.capture_target.lock().expect("capture target poisoned") = Some(state);
                    let display_id = match state.display_id {
                        Some(id) => id.to_string(),
                        None => objc2_core_graphics::CGMainDisplayID().to_string(),
                    };
                    Ok(RpcResult::DisplayEnsureCaptureTarget(
                        rpc::EnsureCaptureTargetResult {
                            target: params.target,
                            display_id,
                        },
                    ))
                }
                #[cfg(target_os = "linux")]
                {
                    let _ = params;
                    Err(wire_err(
                        ErrorCode::NotSupported,
                        "virtual capture target is macOS-only",
                    ))
                }
            }
            RpcCall::PolicyReportMasterState(params) => {
                if params.state == rpc::MasterState::Unknown {
                    return Err(wire_err(ErrorCode::InvalidParams, "unknown master state"));
                }
                self.master_states
                    .lock()
                    .expect("master states poisoned")
                    .insert(peer.host_id, params.state);
                Ok(RpcResult::PolicyReportMasterState(
                    rpc::ReportMasterStateResult {},
                ))
            }
            RpcCall::PolicyExecAction(params) => self.handle_exec_action(params).await,
            RpcCall::SunshineStatus(_) => {
                let out = crate::rpc::sunshine::sunshine_status(&self.sunshine).await;
                // R1 gap #8：字段未知时整调用报错 internal。
                match wiremap::sunshine_status_wire(out) {
                    Some(status) => Ok(RpcResult::SunshineStatus(status)),
                    None => Err(wire_err(
                        ErrorCode::Internal,
                        "sunshine status incomplete: version/encoder/capture_backend unknown",
                    )),
                }
            }
            RpcCall::SunshinePairBegin(params) => self.handle_pair_begin(peer, params).await,
            RpcCall::SunshinePairCancel(_) => Ok(self.handle_pair_cancel(peer)),
            RpcCall::SunshineEndSession(_) => {
                let api = self.sunshine.api().map_err(|e| {
                    wire_err(
                        ErrorCode::Internal,
                        format!("sunshine api unavailable: {e}"),
                    )
                })?;
                let ended = crate::sunshine::session::end_session(&api)
                    .await
                    .map_err(|e| {
                        wire_err(ErrorCode::Internal, format!("end session failed: {e}"))
                    })?;
                let _ = ended;
                Ok(RpcResult::SunshineEndSession(rpc::EndSessionResult {}))
            }
            RpcCall::SessionPing(_) => Ok(RpcResult::SessionPing(rpc::SessionPingResult {})),
            RpcCall::ClipboardOffer(_) | RpcCall::ClipboardPull(_) => Err(wire_err(
                ErrorCode::NotSupported,
                "clipboard sync not implemented in this round",
            )),
            RpcCall::Unknown { method, .. } => Err(wire_err(
                ErrorCode::UnknownMethod,
                format!("unknown method: {method}"),
            )),
        };
        outcome
    }
}

impl<H: SunshineHost> ServiceHandler for DaemonService<H> {
    async fn handle(&self, peer: &PeerInfo, call: RpcCall) -> Result<RpcResult, WireError> {
        let started = Instant::now();
        let method = call.method();
        let outcome = self.dispatch(peer, call).await;
        let elapsed = started.elapsed();
        let outcome_text = match &outcome {
            Ok(_) => "ok".to_owned(),
            Err(e) => format!("{:?}", e.code),
        };
        info!(
            method = %method.as_str(),
            peer = %peer8(&peer.host_id),
            connection_id = peer.connection_id,
            outcome = %outcome_text,
            elapsed_ms = elapsed.as_millis() as u64,
            "rpc"
        );
        outcome
    }

    async fn state_snapshot(&self, peer: &PeerInfo) -> RawCbor {
        self.encode_snapshot(peer)
    }

    fn on_connected(&self, peer: &PeerInfo) {
        info!(
            peer = %peer8(&peer.host_id),
            addr = %peer.remote_addr,
            session = %hex8(peer.session_id.as_bytes()),
            "peer connected"
        );
    }

    fn on_disconnected(&self, peer: &PeerInfo) {
        let stats = self.handle.get().map(|h| h.stats());
        info!(
            peer = %peer8(&peer.host_id),
            addr = %peer.remote_addr,
            session = %hex8(peer.session_id.as_bytes()),
            requests_received = stats.map(|s| s.requests_received).unwrap_or(0),
            dedup_hits = stats.map(|s| s.dedup_hits).unwrap_or(0),
            handler_executions = stats.map(|s| s.handler_executions).unwrap_or(0),
            "peer disconnected"
        );
    }

    fn on_lease(&self, peer: &PeerInfo, _ttl: Duration) {
        self.lease_transition(peer.host_id, false);
    }

    fn on_lease_expired(&self, peer: &PeerInfo) {
        self.lease_transition(peer.host_id, true);
    }
}

fn hex8(bytes: &[u8]) -> String {
    bytes.iter().take(4).map(|b| format!("{b:02x}")).collect()
}
