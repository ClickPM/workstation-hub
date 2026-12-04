//! ws-core ServiceHandler 实现：RPC 分发、事件、租约与快照。

use crate::rpc::display::{DisplayService, SetVcpWrite};
use crate::sunshine::pairing::Pin;
use crate::sunshine::pairing::{PairError, PairRequest, PairingCoordinator};
use crate::sunshine::{Sunshine, SunshineHost};
use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin as PinType;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as TokioMutex;
use tracing::{info, warn};
use ws_core::HostId;
use ws_core::cpace::{OpenedPairWindow, PairWindowError, PairWindowManager};
use ws_core::pair::{
    PairError as CpacePairError, PairFinishInfo, PairTrustPersistence, handle_pair_connection,
};
use ws_core::server::{PeerInfo, ServerHandle, ServiceHandler};
use ws_proto::RawCbor;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::event::{DisplayChanged, EventBody, HealthChanged, HealthStatus, OwnerChanged};
use ws_proto::wire::rpc::{
    self, DisplayInfo, ExecActionResult, HostNetworkInterfacesResult, PowerAction, RpcCall,
    RpcResult, WireError,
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
            // 平台调用会阻塞（pmset 子进程 / 唤醒断言保持 2 s），不能占用运行时线程。
            tokio::task::spawn_blocking(|| {
                crate::platform::macos::power::display_sleep().map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(format!("display_sleep task join error: {e}")))
        })
    }
    fn display_wake(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async {
            tokio::task::spawn_blocking(|| {
                crate::platform::macos::power::display_wake().map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(format!("display_wake task join error: {e}")))
        })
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

fn end_session_outcome(ended: bool) -> Result<RpcResult, WireError> {
    if !ended {
        return Err(wire_err(
            ErrorCode::Internal,
            "Sunshine did not confirm that the stream session ended",
        ));
    }
    Ok(RpcResult::SunshineEndSession(rpc::EndSessionResult {}))
}

fn wire_err(code: ErrorCode, message: impl Into<String>) -> WireError {
    WireError {
        code,
        message: message.into(),
    }
}

pub(crate) struct HostLease {
    session: ws_proto::wire::ids::SessionId,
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

/// 按 host 的租约与主控状态：TrustManager 与 DaemonService 共享，
/// trust remove 时连同租约一起清除（02 § 1.3 health_changed）。
pub struct PeerStates {
    pub(crate) leases: StdMutex<HashMap<HostId, HostLease>>,
    pub(crate) master_states: StdMutex<HashMap<HostId, rpc::MasterState>>,
}

impl PeerStates {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            leases: StdMutex::new(HashMap::new()),
            master_states: StdMutex::new(HashMap::new()),
        })
    }

    /// 续租：在租约锁内计算并发布健康翻转；`trusted` 是撤销竞态护栏。
    pub fn renew(
        &self,
        host: HostId,
        session: ws_proto::wire::ids::SessionId,
        trusted: impl FnOnce(&HostId) -> bool,
        publish: impl FnOnce(EventBody),
    ) {
        let mut leases = self.leases.lock().expect("leases poisoned");
        if !trusted(&host) {
            return;
        }
        let flipped = lease_renew_locked(&mut leases, host, session);
        if let Some((status, message)) = flipped {
            publish(health_event(status, message));
        }
    }

    /// 到期：在租约锁内计算并发布健康翻转。
    pub fn expire(
        &self,
        host: HostId,
        session: ws_proto::wire::ids::SessionId,
        publish: impl FnOnce(EventBody),
    ) {
        let mut leases = self.leases.lock().expect("leases poisoned");
        let flipped = lease_expire_locked(&mut leases, host, session);
        if let Some((status, message)) = flipped {
            publish(health_event(status, message));
        }
    }

    /// 记录主控状态：与 forget 共用 master_states 锁，锁内复核信任（防撤销后迟到 RPC 写回）。
    pub fn set_master_state(
        &self,
        host: HostId,
        state: rpc::MasterState,
        trusted: impl FnOnce(&HostId) -> bool,
    ) -> bool {
        let mut states = self.master_states.lock().expect("master states poisoned");
        if !trusted(&host) {
            return false;
        }
        states.insert(host, state);
        true
    }

    /// 移除该 host 的租约与主控状态，在租约锁内计算并发布健康翻转。
    pub fn forget(&self, host: &HostId, publish: impl FnOnce(EventBody)) {
        let mut leases = self.leases.lock().expect("leases poisoned");
        let flipped = lease_forget_locked(&mut leases, host);
        if let Some((status, message)) = flipped {
            publish(health_event(status, message));
        }
        drop(leases);
        self.master_states
            .lock()
            .expect("master states poisoned")
            .remove(host);
    }
}

fn health_event(status: HealthStatus, message: &str) -> EventBody {
    EventBody::HealthChanged(HealthChanged {
        status,
        message: Some(message.to_owned()),
    })
}

type PairConnectionMap = HashMap<u64, (u64, quinn::Connection)>;

/// 跟踪在途 `wsh-pair/1` 连接，供本机 `trust.pair_close` 立即断开。
#[derive(Default)]
pub(crate) struct PairConnectionRegistry {
    inner: StdMutex<(u64, PairConnectionMap)>,
}

impl PairConnectionRegistry {
    pub(crate) fn register(
        &self,
        conn: quinn::Connection,
        window_id: u64,
    ) -> PairConnectionGuard<'_> {
        let mut state = self.inner.lock().expect("pair connection registry");
        state.0 = state.0.wrapping_add(1);
        let id = state.0;
        state.1.insert(id, (window_id, conn));
        PairConnectionGuard { registry: self, id }
    }

    pub(crate) fn set_window(&self, conn_id: u64, window_id: u64) {
        if let Some((window, _)) = self
            .inner
            .lock()
            .expect("pair connection registry")
            .1
            .get_mut(&conn_id)
        {
            *window = window_id;
        }
    }

    pub(crate) fn id(&self, guard: &PairConnectionGuard<'_>) -> u64 {
        guard.id
    }

    fn unregister(&self, id: u64) {
        self.inner
            .lock()
            .expect("pair connection registry")
            .1
            .remove(&id);
    }

    /// 只关闭指定窗口的其它连接；旧连接 late drop 只按唯一 conn_id 注销。
    pub(crate) fn close_window(&self, window_id: u64, exclude: Option<u64>) {
        let connections = {
            let state = self.inner.lock().expect("pair connection registry");
            state
                .1
                .iter()
                .filter(|(conn_id, (window, _))| {
                    *window == window_id && Some(*conn_id) != exclude.as_ref()
                })
                .map(|(_, (_, conn))| conn.clone())
                .collect::<Vec<_>>()
        };
        for conn in connections {
            conn.close(0u32.into(), b"pair window committed");
        }
    }

    pub(crate) fn close_all(&self) {
        let connections = {
            let mut state = self.inner.lock().expect("pair connection registry");
            std::mem::take(&mut state.1)
                .into_values()
                .map(|(_, conn)| conn)
                .collect::<Vec<_>>()
        };
        for conn in connections {
            conn.close(0u32.into(), b"pair window closed");
        }
    }
}

/// 在途配对连接的生命周期守卫。
pub(crate) struct PairConnectionGuard<'a> {
    registry: &'a PairConnectionRegistry,
    id: u64,
}

impl Drop for PairConnectionGuard<'_> {
    fn drop(&mut self) {
        self.registry.unregister(self.id);
    }
}

/// trust.toml 管理：文件 + TLS TrustStore + 断连；所有写经一把 tokio Mutex 串行。
pub struct TrustManager {
    store: Arc<TokioMutex<crate::trust::TrustStore>>,
    tls: ws_core::tls::TrustStore,
    handle: Arc<HandleSlot>,
    peer_states: Arc<PeerStates>,
    pairing: StdMutex<Option<Arc<PairingCoordinator>>>,
    pair_windows: Arc<PairWindowManager>,
    pair_connections: Arc<PairConnectionRegistry>,
    #[cfg(target_os = "macos")]
    clipboard: StdMutex<Option<std::sync::Weak<crate::clipboard::ClipboardService>>>,
}

impl TrustManager {
    pub fn new(
        store: crate::trust::TrustStore,
        tls: ws_core::tls::TrustStore,
        handle: Arc<HandleSlot>,
    ) -> Self {
        Self {
            store: Arc::new(TokioMutex::new(store)),
            tls,
            handle,
            peer_states: PeerStates::new(),
            pairing: StdMutex::new(None),
            pair_windows: Arc::new(PairWindowManager::default()),
            pair_connections: Arc::new(PairConnectionRegistry::default()),
            #[cfg(target_os = "macos")]
            clipboard: StdMutex::new(None),
        }
    }

    /// 绑定剪贴板服务：trust remove 先经 `ClipboardService::revoke` 在状态锁内
    /// 递增撤销纪元并清空传输状态，再在锁内移除 TLS，最后断连。
    #[cfg(target_os = "macos")]
    pub(crate) fn attach_clipboard(&self, clipboard: &Arc<crate::clipboard::ClipboardService>) {
        *self.clipboard.lock().expect("clipboard slot poisoned") = Some(Arc::downgrade(clipboard));
    }

    /// 绑定配对协调器：trust remove 成功时同步取消该 host_id 的在途配对。
    pub(crate) fn attach_pairing(&self, pairing: Arc<PairingCoordinator>) {
        *self.pairing.lock().expect("pairing slot poisoned") = Some(pairing);
    }

    pub fn tls(&self) -> ws_core::tls::TrustStore {
        self.tls.clone()
    }

    pub fn peer_states(&self) -> Arc<PeerStates> {
        self.peer_states.clone()
    }

    /// CPace 单窗口状态机。
    pub fn pair_windows(&self) -> Arc<PairWindowManager> {
        self.pair_windows.clone()
    }

    /// 在途配对连接注册表。
    pub(crate) fn pair_connections(&self) -> Arc<PairConnectionRegistry> {
        self.pair_connections.clone()
    }

    /// 仅由本机 UDS 调用：打开配对窗口。
    pub fn open_pair_window(&self, ttl_s: u32) -> Result<OpenedPairWindow, PairWindowError> {
        self.pair_windows.open(ttl_s, Instant::now())
    }

    /// 仅由本机 UDS 调用：关闭窗口并断开全部在途配对连接。
    pub fn close_pair_window(&self) -> bool {
        let window_id = self.pair_windows.current_window_id();
        let closed = self.pair_windows.close();
        if let Some(window_id) = window_id {
            self.pair_connections.close_window(window_id, None);
        } else {
            self.pair_connections.close_all();
        }
        closed
    }

    pub fn is_trusted(&self, host: &HostId) -> bool {
        self.tls.contains(host)
    }

    pub async fn list(&self) -> Vec<crate::trust::TrustedClient> {
        self.store.lock().await.list()
    }

    #[cfg(test)]
    pub(crate) async fn lock_store_for_test(
        &self,
    ) -> tokio::sync::MutexGuard<'_, crate::trust::TrustStore> {
        self.store.lock().await
    }

    /// 写文件在前，TLS TrustStore 在后。返回 created。
    pub async fn add_client(
        &self,
        spki: &str,
        label: &str,
    ) -> Result<bool, crate::trust::TrustError> {
        let mut store = Arc::clone(&self.store).lock_owned().await;
        let spki_owned = spki.to_owned();
        let label_owned = label.to_owned();
        // 磁盘原子写（含 fsync）移出 Tokio 工作线程。
        let write_result = tokio::task::spawn_blocking(move || {
            let res = store.add_client(&spki_owned, &label_owned);
            (store, res)
        })
        .await
        .map_err(|e| crate::trust::TrustError::Io {
            path: std::path::PathBuf::from("trust.toml"),
            source: std::io::Error::other(format!("trust add_client task join error: {e}")),
        })?;
        let (_store, res) = write_result;
        // NotDurable：rename 已生效，照常同步 TLS，再把持久化错误报给调用方（02 § 3.4）。
        let outcome = match res {
            Err(e @ crate::trust::TrustError::NotDurable { .. }) => Err(e),
            Err(e) => return Err(e),
            ok => ok,
        };
        let normalized = crate::trust::normalize_spki(spki);
        if let Ok(id) = normalized.parse::<HostId>() {
            self.tls.insert(id);
        }
        let short: String = normalized.chars().take(8).collect();
        info!(spki = %short, created = ?outcome.as_ref().ok(), "trust add/update");
        outcome
    }

    /// 写文件在前，TLS 移除与断连在后。返回 removed。
    pub async fn remove(&self, spki: &str) -> Result<bool, crate::trust::TrustError> {
        let mut store = Arc::clone(&self.store).lock_owned().await;
        let spki_owned = spki.to_owned();
        let write_result = tokio::task::spawn_blocking(move || {
            let res = store.remove(&spki_owned);
            (store, res)
        })
        .await
        .map_err(|e| crate::trust::TrustError::Io {
            path: std::path::PathBuf::from("trust.toml"),
            source: std::io::Error::other(format!("trust remove task join error: {e}")),
        })?;
        let (_store, res) = write_result;
        // NotDurable：条目已从生效的文件里移除，照常断连，再报告持久化错误。
        let outcome = match res {
            Err(e @ crate::trust::TrustError::NotDurable { .. }) => Err(e),
            Err(e) => return Err(e),
            ok => ok,
        };
        if matches!(outcome, Ok(true) | Err(_)) {
            let normalized = crate::trust::normalize_spki(spki);
            if let Ok(id) = normalized.parse::<HostId>() {
                #[cfg(target_os = "macos")]
                {
                    // 锁序：app state → sessions → TLS；TLS 移除在剪贴板状态锁内执行，
                    // disconnect 在守卫释放后（绝不嵌套）。
                    let upgraded = self
                        .clipboard
                        .lock()
                        .expect("clipboard slot poisoned")
                        .as_ref()
                        .and_then(|w| w.upgrade());
                    if let Some(clipboard) = upgraded {
                        clipboard.revoke(&id, || self.tls.remove(&id));
                    } else {
                        self.tls.remove(&id);
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.tls.remove(&id);
                }
                if let Some(pairing) = self.pairing.lock().expect("pairing slot poisoned").clone() {
                    pairing.pair_cancel(&id);
                }
                if let Some(handle) = self.handle.get() {
                    handle.disconnect_peer(&id);
                }
                self.peer_states.forget(&id, |ev| self.handle.publish(ev));
            }
            let short: String = normalized.chars().take(8).collect();
            info!(spki = %short, "trust remove");
        }
        outcome
    }
}

impl PairTrustPersistence for TrustManager {
    fn persist<'a>(
        &'a self,
        client_spki_sha256: HostId,
        client_label: &'a str,
    ) -> PinType<Box<dyn Future<Output = Result<(), CpacePairError>> + Send + 'a>> {
        Box::pin(async move {
            self.add_client(&client_spki_sha256.to_string(), client_label)
                .await
                .map(|_| ())
                .map_err(|_| CpacePairError::PersistenceFailed)
        })
    }
}

pub struct DaemonService<H: SunshineHost> {
    pub displays: Arc<DisplayService>,
    pub power: Arc<dyn PowerControl>,
    pub sunshine: Arc<Sunshine<H>>,
    #[cfg(target_os = "macos")]
    pub capture: Option<Arc<crate::capture::CaptureController<H>>>,
    pub cfg: ws_proto::config::daemon::DaemonConfig,
    #[cfg(target_os = "macos")]
    clipboard: Option<Arc<crate::clipboard::ClipboardService>>,
    pub own_host: HostId,
    pub handle: Arc<HandleSlot>,
    pub trust: Arc<TrustManager>,
    pub pairing: Arc<PairingCoordinator>,
    display_cache: StdMutex<Option<Vec<DisplayInfo>>>,
    refresh_lock: TokioMutex<()>,
    peer_states: Arc<PeerStates>,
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
        let peer_states = trust.peer_states();
        let pairing = Arc::new(pairing);
        trust.attach_pairing(Arc::clone(&pairing));
        #[cfg(target_os = "macos")]
        let clipboard = crate::clipboard::ClipboardService::new(
            &cfg.clipboard,
            trust.tls.clone(),
            handle.clone(),
        );
        #[cfg(target_os = "macos")]
        if let Some(cb) = &clipboard {
            trust.attach_clipboard(cb);
        }
        Self {
            displays,
            power,
            sunshine,
            #[cfg(target_os = "macos")]
            capture,
            cfg,
            #[cfg(target_os = "macos")]
            clipboard,
            own_host,
            handle,
            trust,
            pairing,
            display_cache: StdMutex::new(None),
            refresh_lock: TokioMutex::new(()),
            peer_states,
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn clipboard(&self) -> Option<Arc<crate::clipboard::ClipboardService>> {
        self.clipboard.clone()
    }

    fn publish(&self, body: EventBody) {
        self.handle.publish(body);
    }

    /// 初始填充显示器缓存（不发布事件）。
    pub async fn prime_display_cache(&self) -> bool {
        let displays = self.displays.clone();
        match tokio::task::spawn_blocking(move || displays.list()).await {
            Ok(Ok(out)) => {
                *self.display_cache.lock().expect("display cache poisoned") = Some(out.displays);
                true
            }
            Ok(Err(e)) => {
                warn!(error = %e, "initial display enumeration failed");
                false
            }
            Err(e) => {
                warn!(error = %e, "initial display enumeration task failed");
                false
            }
        }
    }

    /// 序列化的显示器刷新：list（spawn_blocking）→ 对比缓存 → 变更时发布事件。
    /// 枚举失败时有基线回基线、无基线为 Err。
    pub async fn refresh_displays(&self) -> Result<Vec<DisplayInfo>, WireError> {
        let _guard = self.refresh_lock.lock().await;
        let displays = self.displays.clone();
        let cached = |service: &Self| {
            service
                .display_cache
                .lock()
                .expect("display cache poisoned")
                .clone()
        };
        let fresh = match tokio::task::spawn_blocking(move || displays.list()).await {
            Ok(Ok(out)) => out.displays,
            Ok(Err(e)) => {
                warn!(error = %e, "display list failed during refresh");
                return match cached(self) {
                    Some(cached) => Ok(cached),
                    None => Err(wire_err(
                        ErrorCode::Internal,
                        format!("display enumeration failed: {e}"),
                    )),
                };
            }
            Err(e) => {
                return match cached(self) {
                    Some(cached) => Ok(cached),
                    None => Err(wire_err(
                        ErrorCode::Internal,
                        format!("display enumeration failed: {e}"),
                    )),
                };
            }
        };
        let old = self
            .display_cache
            .lock()
            .expect("display cache poisoned")
            .replace(fresh.clone());
        if old.as_ref() != Some(&fresh) {
            self.publish(EventBody::DisplayChanged(DisplayChanged {
                displays: fresh.clone(),
            }));
            let old = old.unwrap_or_default();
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
        Ok(fresh)
    }

    /// 续租：写入（或覆盖）该 host 的会话条目并标记未过期。
    fn lease_renew(&self, host: HostId, session: ws_proto::wire::ids::SessionId) {
        // 竞态护栏：已撤销的 host 不得重新插入（tls 锁在 leases 锁内取，
        // remove 路径不在持有 tls 锁时取 leases，无反向嵌套）。
        self.peer_states.renew(
            host,
            session,
            |h| self.trust.is_trusted(h),
            |ev| self.handle.publish(ev),
        );
    }

    /// 租约到期：只有条目会话匹配才生效；旧会话的到期不离线已在新会话续租的 host。
    fn lease_expire(&self, host: HostId, session: ws_proto::wire::ids::SessionId) {
        self.peer_states
            .expire(host, session, |ev| self.handle.publish(ev));
    }

    async fn handle_pair_begin(
        &self,
        peer: &PeerInfo,
        params: rpc::PairBeginParams,
    ) -> Result<RpcResult, WireError> {
        self.handle_pair_begin_with_api(peer, params, || self.sunshine.api_async())
            .await
    }

    async fn handle_pair_begin_with_api<A, E, F, Fut>(
        &self,
        peer: &PeerInfo,
        params: rpc::PairBeginParams,
        init_api: F,
    ) -> Result<RpcResult, WireError>
    where
        A: crate::sunshine::pairing::PinApi,
        E: std::fmt::Display,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<A, E>>,
    {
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
        let req = PairRequest {
            pin,
            client_name: params.client_name,
            peers: set,
            timeout: Duration::from_secs(u64::from(params.timeout_s)),
        };
        let mut slot = self
            .pairing
            .reserve(peer.host_id, &req)
            .map_err(|failure| {
                let (code, message) = pair_error_mapping(&failure.error);
                wire_err(code, message)
            })?;
        // 竞态护栏：若 trust remove 发生在 reserve 之前，槽位刚登记时对端已失去信任，
        // 立即标为取消并复用统一取消路径（含 3 s 有界清理与清理未确认提示）。
        if !self.trust.is_trusted(&peer.host_id) {
            self.pairing.pair_cancel(&peer.host_id);
        }
        const CLEANUP_UNCONFIRMED_MSG: &str = "pending sessions may remain unconfirmed";
        let api = match init_api().await {
            Ok(api) => api,
            Err(e) => {
                if slot.is_cancelled() {
                    warn!(
                        error = %e,
                        "sunshine api unavailable after pairing cancellation; {CLEANUP_UNCONFIRMED_MSG}"
                    );
                    let (code, message) = pair_error_mapping(&PairError::Cancelled);
                    return Err(wire_err(
                        code,
                        format!("{message}; sunshine api unavailable; {CLEANUP_UNCONFIRMED_MSG}"),
                    ));
                }
                return Err(wire_err(
                    ErrorCode::Internal,
                    format!("sunshine api unavailable: {e}"),
                ));
            }
        };
        match self.pairing.run_reserved(&mut slot, &api, &req).await {
            Ok(_) => Ok(RpcResult::SunshinePairBegin(rpc::PairBeginResult {})),
            Err(failure) => {
                use crate::sunshine::api::ApiError;
                use crate::sunshine::pairing::Cleanup;
                let suffix = match &failure.cleanup {
                    Cleanup::Failed(ApiError::Timeout) => {
                        warn!("sunshine pairing cleanup timed out; {CLEANUP_UNCONFIRMED_MSG}");
                        format!("; cleanup timed out; {CLEANUP_UNCONFIRMED_MSG}")
                    }
                    Cleanup::Failed(_) => {
                        warn!("sunshine pairing cleanup DELETE failed");
                        "; cleanup DELETE failed".to_owned()
                    }
                    _ => String::new(),
                };
                let (code, message) = pair_error_mapping(&failure.error);
                Err(wire_err(code, format!("{message}{suffix}")))
            }
        }
    }

    fn handle_pair_cancel(&self, peer: &PeerInfo) -> RpcResult {
        // 取消范围是同一已认证 host_id（02 § 1.3）。
        self.pairing.pair_cancel(&peer.host_id);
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
        let displays = self.display_cache.lock().expect("cache poisoned").clone();
        let leases = self.peer_states.leases.lock().expect("leases poisoned");
        let any_expired = leases.values().any(|v| v.expired);
        let lease_state = match leases.get(&peer.host_id) {
            None => "none",
            Some(v) if v.expired => "expired",
            Some(_) => "active",
        };
        drop(leases);
        let master = self
            .peer_states
            .master_states
            .lock()
            .expect("master states poisoned")
            .get(&peer.host_id)
            .copied();
        #[cfg(target_os = "macos")]
        let capture = self.capture.as_ref().and_then(|c| c.confirmed());
        let mut keys = 2u64;
        if displays.is_some() {
            keys += 1;
        }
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
        if let Some(displays) = &displays {
            let _ = enc.str("displays");
            let _ = enc.array(displays.len() as u64);
            for d in displays {
                let _ = d.encode(&mut enc, &mut ());
            }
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
            let id = state.display_id.to_string();
            let _ = enc.str(&id);
        }
        RawCbor::from_bytes(buf).unwrap_or_else(|_| RawCbor::from_bytes(vec![0xf6]).expect("null"))
    }
}

/// 续租状态机（锁内）：返回需要发布的 health 翻转。
fn lease_renew_locked(
    leases: &mut HashMap<HostId, HostLease>,
    host: HostId,
    session: ws_proto::wire::ids::SessionId,
) -> Option<(HealthStatus, &'static str)> {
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
        session,
        expired: false,
        touched: Instant::now(),
    });
    entry.session = session;
    entry.touched = Instant::now();
    if entry.expired {
        entry.expired = false;
        // 只在全局状态翻转时发布：任一 host 过期即 Degraded。
        let any_expired = leases.values().any(|v| v.expired);
        if !any_expired {
            return Some((HealthStatus::Healthy, "presence lease renewed"));
        }
    }
    None
}

/// 到期状态机（锁内）：会话不匹配或无条目时忽略。
fn lease_expire_locked(
    leases: &mut HashMap<HostId, HostLease>,
    host: HostId,
    session: ws_proto::wire::ids::SessionId,
) -> Option<(HealthStatus, &'static str)> {
    let entry = leases.get_mut(&host)?;
    if entry.session != session {
        return None;
    }
    entry.touched = Instant::now();
    if entry.expired {
        return None;
    }
    entry.expired = true;
    let others_expired = leases.iter().any(|(h, v)| *h != host && v.expired);
    if !others_expired {
        return Some((HealthStatus::Degraded, "presence lease expired"));
    }
    None
}

/// 撤销状态机（锁内）：移除该 host 的租约条目；
/// 只有它已过期且移除后无其他过期条目时，返回 healthy 翻转。
fn lease_forget_locked(
    leases: &mut HashMap<HostId, HostLease>,
    host: &HostId,
) -> Option<(HealthStatus, &'static str)> {
    let entry = leases.remove(host)?;
    if !entry.expired {
        return None;
    }
    if leases.values().any(|v| v.expired) {
        return None;
    }
    Some((HealthStatus::Healthy, "presence lease removed"))
}

/// PairError → 线协议错误码与消息（不含 cleanup 后缀）。
fn pair_error_mapping(error: &PairError) -> (ErrorCode, String) {
    match error {
        PairError::InvalidArgument(reason) => (ErrorCode::InvalidParams, reason.to_string()),
        PairError::NoMatchingSession { .. } => (
            ErrorCode::PairNoPendingSession,
            "no matching pairing session".to_owned(),
        ),
        PairError::Ambiguous { .. } => (
            ErrorCode::PairAmbiguous,
            "ambiguous pairing sessions".to_owned(),
        ),
        PairError::PinRejected => (ErrorCode::PinRejected, "PIN rejected".to_owned()),
        PairError::Timeout => (ErrorCode::Timeout, "pairing timed out".to_owned()),
        PairError::Busy => (
            ErrorCode::PairBusy,
            "another pairing is in flight".to_owned(),
        ),
        PairError::Cancelled => (ErrorCode::PairCancelled, "pairing cancelled".to_owned()),
        PairError::Api(e) => (ErrorCode::Internal, format!("sunshine api error: {e}")),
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
                let out = crate::rpc::host::host_info_async(Some(status))
                    .await
                    .map_err(|_| wire_err(ErrorCode::Internal, "host info task join failed"))?;
                Ok(RpcResult::HostInfo(out))
            }
            RpcCall::HostPrivacyStatus(_) => {
                let mut out = crate::rpc::host::privacy_status(&self.sunshine).await;
                out.allow_remote_display_sleep = Some(self.cfg.power.allow_remote_display_sleep);
                Ok(RpcResult::HostPrivacyStatus(out))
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
                let fresh = self.refresh_displays().await?;
                Ok(RpcResult::DisplayList(rpc::DisplayListResult {
                    displays: fresh,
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
                    let _ = self.refresh_displays().await;
                    let state = result?;
                    let display_id = state.display_id.to_string();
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
                if !self
                    .peer_states
                    .set_master_state(peer.host_id, params.state, |h| self.trust.is_trusted(h))
                {
                    return Err(wire_err(ErrorCode::PinnedKeyMismatch, "peer trust revoked"));
                }
                Ok(RpcResult::PolicyReportMasterState(
                    rpc::ReportMasterStateResult {},
                ))
            }
            RpcCall::PolicyExecAction(params) => self.handle_exec_action(params).await,
            RpcCall::SunshineStatus(_) => {
                let out = crate::rpc::sunshine::sunshine_status(&self.sunshine).await;
                Ok(RpcResult::SunshineStatus(out))
            }
            RpcCall::SunshinePairBegin(params) => self.handle_pair_begin(peer, params).await,
            RpcCall::SunshinePairCancel(_) => Ok(self.handle_pair_cancel(peer)),
            RpcCall::SunshineEndSession(_) => {
                let api = self.sunshine.api_async().await.map_err(|e| {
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
                end_session_outcome(ended)
            }
            RpcCall::SessionPing(_) => Ok(RpcResult::SessionPing(rpc::SessionPingResult {})),
            RpcCall::ClipboardOffer(offer) => {
                #[cfg(not(target_os = "macos"))]
                let _ = offer;
                #[cfg(target_os = "macos")]
                if let Some(clipboard) = self.clipboard() {
                    return clipboard
                        .offer(peer, offer)
                        .await
                        .map(RpcResult::ClipboardOffer);
                }
                Err(wire_err(
                    ErrorCode::NotSupported,
                    "clipboard sync not configured",
                ))
            }
            RpcCall::ClipboardPull(params) => {
                #[cfg(not(target_os = "macos"))]
                let _ = params;
                #[cfg(target_os = "macos")]
                if let Some(clipboard) = self.clipboard() {
                    return clipboard
                        .pull(peer, params)
                        .await
                        .map(RpcResult::ClipboardPull);
                }
                Err(wire_err(
                    ErrorCode::NotSupported,
                    "clipboard sync not configured",
                ))
            }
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
        self.lease_renew(peer.host_id, peer.session_id);
    }

    fn on_lease_expired(&self, peer: &PeerInfo) {
        self.lease_expire(peer.host_id, peer.session_id);
    }

    #[cfg(target_os = "macos")]
    async fn on_data_connection(
        &self,
        host_id: HostId,
        _remote_addr: std::net::SocketAddr,
        conn: ws_core::clipboard::DataConnection,
    ) {
        if let Some(clipboard) = self.clipboard() {
            clipboard.serve_data(host_id, conn).await;
        } else {
            conn.close(0u32.into(), b"unsupported");
        }
    }

    async fn on_pair_connection(&self, conn: quinn::Connection) {
        let registry = self.trust.pair_connections();
        let window_id = self.trust.pair_windows().current_window_id().unwrap_or(0);
        let guard = registry.register(conn.clone(), window_id);
        let conn_id = registry.id(&guard);
        let commit_registry = registry.clone();
        let on_commit: ws_core::pair::PairCommitHook = Arc::new(move |window_id| {
            commit_registry.set_window(conn_id, window_id);
            commit_registry.close_window(window_id, Some(conn_id));
        });
        let hostname = crate::platform::unix_hostname()
            .filter(|name| {
                !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
            })
            .unwrap_or_else(|| "WorkstationHub".to_owned());
        let finish = PairFinishInfo {
            os: if cfg!(target_os = "macos") {
                ws_proto::wire::pair::PairOs::Macos
            } else {
                ws_proto::wire::pair::PairOs::Linux
            },
            hostname,
            listen_addrs: self
                .cfg
                .network
                .listen
                .iter()
                .map(ToString::to_string)
                .collect(),
        };
        match handle_pair_connection(
            conn,
            self.trust.pair_windows(),
            self.trust.clone(),
            finish,
            self.own_host,
            Some(on_commit),
        )
        .await
        {
            Ok(()) => {}
            Err(error) => {
                // 窗口提交 / 关闭由核心按 window_id 精确处理；这里绝不 close_all，
                // 否则旧连接晚退可能误关随后打开的新窗口。
                warn!(error = %error, "pair connection rejected");
            }
        }
    }
}

fn hex8(bytes: &[u8]) -> String {
    bytes.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::wire::ids::SessionId;

    fn host() -> HostId {
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .parse()
            .unwrap()
    }

    struct HoldPairHandler;

    impl ws_core::server::ServiceHandler for HoldPairHandler {
        async fn handle(
            &self,
            _peer: &PeerInfo,
            _call: ws_proto::wire::rpc::RpcCall,
        ) -> Result<ws_proto::wire::rpc::RpcResult, ws_proto::wire::rpc::WireError> {
            Err(ws_proto::wire::rpc::WireError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "unused".into(),
            })
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> ws_proto::RawCbor {
            ws_proto::RawCbor::from_bytes(vec![0xf6]).unwrap()
        }

        async fn on_pair_connection(&self, conn: quinn::Connection) {
            let _ = conn.closed().await;
        }
    }

    #[tokio::test]
    async fn pair_registry_closes_only_same_window_and_excludes_committing_connection() {
        let server_id = ws_core::identity::Identity::generate().unwrap();
        let clients = (0..3)
            .map(|_| ws_core::identity::Identity::generate().unwrap())
            .collect::<Vec<_>>();
        let trust = ws_core::tls::TrustStore::new(
            clients
                .iter()
                .map(|identity| identity.host_id())
                .collect::<Vec<_>>(),
        );
        let server = ws_core::server::serve(
            ws_core::server::ServerConfig {
                listen: vec![std::net::SocketAddr::from((
                    std::net::Ipv4Addr::LOCALHOST,
                    0,
                ))],
                identity: server_id.clone(),
                trust,
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(HoldPairHandler),
        )
        .await
        .unwrap();
        let addr = server.local_addrs()[0];
        let mut quic_connections = Vec::new();
        for client in &clients {
            let opts =
                ws_core::client::ConnectOptions::new(addr, client.clone(), server_id.host_id());
            quic_connections.push(
                ws_core::client::connect_quic(&opts, ws_core::ALPN_PAIR)
                    .await
                    .unwrap(),
            );
        }
        let connections = quic_connections
            .iter()
            .map(|connection| connection.connection().clone())
            .collect::<Vec<_>>();
        let registry = PairConnectionRegistry::default();
        let first = registry.register(connections[0].clone(), 10);
        let first_id = registry.id(&first);
        let second = registry.register(connections[1].clone(), 10);
        let _other_window = registry.register(connections[2].clone(), 11);
        registry.close_window(10, Some(first_id));
        tokio::time::timeout(Duration::from_secs(1), connections[1].closed())
            .await
            .unwrap();
        assert!(connections[0].close_reason().is_none());
        assert!(connections[2].close_reason().is_none());
        drop(first);
        drop(second);
        let _new_window = registry.register(connections[0].clone(), 12);
        registry.close_window(10, None);
        assert!(connections[0].close_reason().is_none());
        for conn in connections {
            conn.close(0u32.into(), b"test done");
        }
        server.shutdown().await;
    }

    #[test]
    fn lease_expire_only_applies_to_current_session() {
        let mut leases = HashMap::new();
        let s1 = SessionId::from([1u8; 16]);
        let s2 = SessionId::from([2u8; 16]);
        let h = host();
        assert!(lease_renew_locked(&mut leases, h, s1).is_none());
        assert!(lease_renew_locked(&mut leases, h, s2).is_none());
        // 旧会话到期被忽略：无 degraded 发布，条目不标过期（快照 lease 保持 active）。
        assert!(lease_expire_locked(&mut leases, h, s1).is_none());
        assert!(!leases.get(&h).unwrap().expired);
        // 当前会话到期 ⇒ degraded。
        let flipped = lease_expire_locked(&mut leases, h, s2);
        assert_eq!(
            flipped.map(|(s, _)| s),
            Some(HealthStatus::Degraded),
            "current-session expiry must degrade"
        );
        assert!(leases.get(&h).unwrap().expired);
    }

    #[test]
    fn lease_renew_on_new_session_recovers() {
        let mut leases = HashMap::new();
        let s1 = SessionId::from([1u8; 16]);
        let s2 = SessionId::from([2u8; 16]);
        let h = host();
        lease_renew_locked(&mut leases, h, s1);
        assert!(lease_expire_locked(&mut leases, h, s1).is_some());
        let flipped = lease_renew_locked(&mut leases, h, s2);
        assert_eq!(flipped.map(|(s, _)| s), Some(HealthStatus::Healthy));
    }

    #[test]
    fn lease_forget_only_expired_recovers() {
        let mut leases = HashMap::new();
        let s1 = SessionId::from([1u8; 16]);
        let h = host();
        lease_renew_locked(&mut leases, h, s1);
        assert!(lease_expire_locked(&mut leases, h, s1).is_some());
        let flipped = lease_forget_locked(&mut leases, &h);
        assert_eq!(
            flipped.map(|(s, _)| s),
            Some(HealthStatus::Healthy),
            "removing the only expired entry must recover health"
        );
        assert!(!leases.contains_key(&h));
    }

    #[test]
    fn lease_forget_active_entry_no_flip() {
        let mut leases = HashMap::new();
        let s1 = SessionId::from([1u8; 16]);
        let h = host();
        lease_renew_locked(&mut leases, h, s1);
        assert!(lease_forget_locked(&mut leases, &h).is_none());
        assert!(!leases.contains_key(&h));
    }

    #[test]
    fn lease_forget_other_expired_no_flip() {
        let mut leases = HashMap::new();
        let s1 = SessionId::from([1u8; 16]);
        let h = host();
        let h2: HostId = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            .parse()
            .unwrap();
        lease_renew_locked(&mut leases, h, s1);
        lease_renew_locked(&mut leases, h2, s1);
        lease_expire_locked(&mut leases, h, s1);
        lease_expire_locked(&mut leases, h2, s1);
        assert!(lease_forget_locked(&mut leases, &h).is_none());
    }

    #[test]
    fn lease_forget_unknown_host_none() {
        let mut leases = HashMap::new();
        let h = host();
        assert!(lease_forget_locked(&mut leases, &h).is_none());
    }

    #[test]
    fn pair_error_busy_and_cancelled_codes() {
        let (code, _) = pair_error_mapping(&PairError::Busy);
        assert_eq!(code, ErrorCode::PairBusy);
        let (code, _) = pair_error_mapping(&PairError::Cancelled);
        assert_eq!(code, ErrorCode::PairCancelled);
    }

    #[cfg(unix)]
    // (#7) remove 的 NotDurable 同样保持内存与 TLS 同步。
    #[tokio::test]
    async fn not_durable_trust_remove_keeps_memory_and_tls_in_sync() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("trustdir");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trust.toml");
        let store = crate::trust::TrustStore::load(&path).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let mgr = TrustManager::new(store, tls, HandleSlot::new());
        let spki = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        mgr.add_client(spki, "t").await.unwrap();
        let id: HostId = spki.parse().unwrap();
        assert!(mgr.is_trusted(&id));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
        let result = mgr.remove(spki).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err(), "dir fsync must fail under 0o300");
        assert!(
            !mgr.is_trusted(&id),
            "tls trust must be removed on NotDurable"
        );
        assert!(
            !mgr.list()
                .await
                .iter()
                .any(|c| c.spki_sha256.to_string() == spki),
            "memory list must drop the entry on NotDurable"
        );
        let reloaded = crate::trust::TrustStore::load(&path).unwrap();
        assert!(
            !reloaded
                .list()
                .iter()
                .any(|c| c.spki_sha256.to_string() == spki),
            "disk must agree with memory after restoring 0o700"
        );
    }

    #[tokio::test]
    async fn not_durable_trust_write_keeps_memory_and_tls_in_sync() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("trustdir");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trust.toml");
        let store = crate::trust::TrustStore::load(&path).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let handle_slot = HandleSlot::new();
        let mgr = TrustManager::new(store, tls, handle_slot);
        let spki = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        // chmod 0o300（w+x 无 r）：tmp 创建与 rename 成功，目录 fsync 打开失败。
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
        let result = mgr.add_client(spki, "t").await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err(), "dir fsync must fail under 0o300");
        // 替换已生效：内存与 TLS 照常同步。
        let id: HostId = spki.parse().unwrap();
        assert!(
            mgr.is_trusted(&id),
            "tls trust must be updated on NotDurable"
        );
        assert!(
            mgr.list()
                .await
                .iter()
                .any(|c| c.spki_sha256.to_string() == spki),
            "memory list must be updated on NotDurable"
        );
        // 磁盘内容与内存一致（rename 已成功）。
        let reloaded = crate::trust::TrustStore::load(&path).unwrap();
        assert!(
            reloaded
                .list()
                .iter()
                .any(|c| c.spki_sha256.to_string() == spki)
        );
    }

    fn states_with_expired(h: HostId) -> Arc<PeerStates> {
        let states = PeerStates::new();
        let s = SessionId::from([1u8; 16]);
        states.renew(h, s, |_| true, |_| {});
        states.expire(h, s, |_| {});
        states
    }

    #[test]
    fn renew_publishes_under_lease_lock() {
        let states = PeerStates::new();
        let h = host();
        let s = SessionId::from([1u8; 16]);
        states.expire(h, s, |_| {}); // 无条目，忽略
        states.renew(h, s, |_| true, |_| {});
        states.expire(h, s, |_| {});
        let probe = states.clone();
        let mut events = Vec::new();
        states.renew(
            h,
            s,
            |_| true,
            |ev| {
                assert!(
                    probe.leases.try_lock().is_err(),
                    "publish must run while the leases lock is held"
                );
                events.push(ev);
            },
        );
        assert_eq!(events.len(), 1, "expired→renew must flip healthy");
    }

    #[test]
    fn expire_publishes_under_lease_lock() {
        let states = PeerStates::new();
        let h = host();
        let s = SessionId::from([1u8; 16]);
        states.renew(h, s, |_| true, |_| {});
        let probe = states.clone();
        let mut events = Vec::new();
        states.expire(h, s, |ev| {
            assert!(
                probe.leases.try_lock().is_err(),
                "publish must run while the leases lock is held"
            );
            events.push(ev);
        });
        assert_eq!(events.len(), 1, "active→expire must flip degraded");
    }

    #[test]
    fn forget_publishes_under_lease_lock() {
        let h = host();
        let states = states_with_expired(h);
        let probe = states.clone();
        let mut events = Vec::new();
        states.forget(&h, |ev| {
            assert!(
                probe.leases.try_lock().is_err(),
                "publish must run while the leases lock is held"
            );
            events.push(ev);
        });
        assert_eq!(
            events.len(),
            1,
            "forget of sole expired entry must flip healthy"
        );
    }

    // (#18) Sunshine 返回 status:false 必须变成 RPC internal 错误，不得报成功。
    // (review-4 #7) end_session 未获确认（status: false 或空响应体）时错误文案应表述为未确认结束，
    // 不得声称 Sunshine 明确返回了 status: false。
    #[test]
    fn end_session_status_false_is_error() {
        let err = super::end_session_outcome(false)
            .expect_err("unconfirmed end_session must be an RPC error");
        assert_eq!(err.code, ws_proto::error_code::ErrorCode::Internal);
        assert!(
            err.message
                .contains("Sunshine did not confirm that the stream session ended"),
            "unexpected message: {}",
            err.message
        );
        assert!(
            !err.message.contains("status: false"),
            "message must not claim explicit status: false: {}",
            err.message
        );
        assert!(super::end_session_outcome(true).is_ok());
    }

    // (review-2 #2) set_master_state 在 master_states 锁内复核信任，撤销后不写入。
    #[test]
    fn set_master_state_rechecks_trust_under_lock() {
        let states = PeerStates::new();
        let h = host();
        let probe = states.clone();
        assert!(
            !states.set_master_state(h, rpc::MasterState::Sleeping, |_| {
                assert!(
                    probe.master_states.try_lock().is_err(),
                    "trust check must run while master_states lock is held"
                );
                false
            })
        );
        assert!(!states.master_states.lock().unwrap().contains_key(&h));
        assert!(states.set_master_state(h, rpc::MasterState::Awake, |_| true));
        assert_eq!(
            states.master_states.lock().unwrap().get(&h),
            Some(&rpc::MasterState::Awake)
        );
    }

    // (review-2 #5) 快照使用已确认保存的物理屏 display_id，不再现调 CGMainDisplayID()。
    #[cfg(target_os = "macos")]
    #[test]
    fn snapshot_uses_stored_confirmed_physical_display_id() {
        struct DummyHost;
        impl SunshineHost for DummyHost {
            fn verify_install(
                &self,
            ) -> Result<crate::sunshine::install::InstallInfo, crate::sunshine::install::InstallError>
            {
                unimplemented!()
            }
            fn set_credentials(
                &self,
                _: &crate::sunshine::creds::AdminCredentials,
            ) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
            fn restart(&self) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
        }
        struct DummyDdc;
        impl crate::display::DdcBackend for DummyDdc {
            fn list(&self) -> Result<Vec<crate::display::DisplayInfo>, crate::display::DdcError> {
                Ok(Vec::new())
            }
            fn read_vcp(
                &self,
                _: &str,
                _: u8,
            ) -> Result<crate::display::VcpValue, crate::display::DdcError> {
                unimplemented!()
            }
            fn write_vcp(&self, _: &str, _: u8, _: u16) -> Result<(), crate::display::DdcError> {
                unimplemented!()
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let sunshine = Arc::new(Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(tmp.path().join("sc"), tmp.path().join("ss")),
            Arc::new(DummyHost),
        ));
        let capture = Arc::new(crate::capture::CaptureController::new(sunshine.clone()));
        // 故意写入一个不可能是当前 CGMainDisplayID() 的编号。
        capture.seed_confirmed_for_test(crate::capture::CaptureState {
            target: crate::capture::CaptureTarget::Physical,
            display_id: 987_654,
        });
        let store = crate::trust::TrustStore::load(&tmp.path().join("trust.toml")).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let slot = HandleSlot::new();
        let tm = Arc::new(TrustManager::new(store, tls, slot.clone()));
        let cfg = crate::config::parse_daemon_config("[network]\nlisten = [\"127.0.0.1:7443\"]\n")
            .unwrap();
        let svc = DaemonService::new(
            Arc::new(DisplayService::new(Arc::new(DummyDdc), host().to_string())),
            Arc::new(MacPower),
            sunshine,
            Some(capture),
            cfg,
            host(),
            slot,
            tm,
            PairingCoordinator::new(Duration::from_secs(1)),
        );
        let peer = PeerInfo {
            host_id: host(),
            remote_addr: "127.0.0.1:9999".parse().unwrap(),
            session_id: SessionId::from([1u8; 16]),
            connection_id: 1,
            clipboard_capable: false,
        };
        let raw = svc.encode_snapshot(&peer);
        let mut d = minicbor::Decoder::new(raw.as_bytes());
        let len = d.map().unwrap().unwrap();
        let mut found = None;
        for _ in 0..len {
            let k = d.str().unwrap().to_owned();
            if k == "capture_target" {
                let inner = d.map().unwrap().unwrap();
                let mut target = None;
                let mut id = None;
                for _ in 0..inner {
                    match d.str().unwrap() {
                        "target" => target = Some(d.str().unwrap().to_owned()),
                        "display_id" => id = Some(d.str().unwrap().to_owned()),
                        _ => d.skip().unwrap(),
                    }
                }
                found = Some((target, id));
            } else {
                d.skip().unwrap();
            }
        }
        assert_eq!(
            found,
            Some((Some("physical".to_owned()), Some("987654".to_owned())))
        );
    }

    // (review-3 #2) API 初始化期间收到 pair_cancel 不得丢失：放行后应立即返回 pair_cancelled、
    // 不提交 PIN，并清理已出现的匹配会话。
    #[tokio::test]
    async fn pair_cancel_during_api_init_cancels_pairing() {
        use crate::sunshine::api::ApiError;
        use crate::sunshine::pairing::{PairingId, PendingPairing, PinApi};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct DummyHost;
        impl SunshineHost for DummyHost {
            fn verify_install(
                &self,
            ) -> Result<crate::sunshine::install::InstallInfo, crate::sunshine::install::InstallError>
            {
                unimplemented!()
            }
            fn set_credentials(
                &self,
                _: &crate::sunshine::creds::AdminCredentials,
            ) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
            fn restart(&self) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
        }
        struct DummyDdc;
        impl crate::display::DdcBackend for DummyDdc {
            fn list(&self) -> Result<Vec<crate::display::DisplayInfo>, crate::display::DdcError> {
                Ok(Vec::new())
            }
            fn read_vcp(
                &self,
                _: &str,
                _: u8,
            ) -> Result<crate::display::VcpValue, crate::display::DdcError> {
                unimplemented!()
            }
            fn write_vcp(&self, _: &str, _: u8, _: u16) -> Result<(), crate::display::DdcError> {
                unimplemented!()
            }
        }
        struct DummyPower;
        impl PowerControl for DummyPower {
            fn display_sleep(
                &self,
            ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>
            {
                Box::pin(async { Ok(()) })
            }
            fn display_wake(
                &self,
            ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>
            {
                Box::pin(async { Ok(()) })
            }
        }
        #[derive(Clone)]
        struct RecordingPinApi {
            submitted: Arc<AtomicBool>,
            deleted: Arc<AtomicUsize>,
        }
        impl PinApi for RecordingPinApi {
            async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
                Ok(vec![PendingPairing {
                    id: "11111111111111111111111111111111".parse().unwrap(),
                    name: "roth".to_owned(),
                    address: "127.0.0.1".to_owned(),
                }])
            }
            async fn submit_pin(
                &self,
                _: &PairingId,
                _: &Pin,
                _: &str,
                _: tokio::time::Instant,
            ) -> Result<bool, ApiError> {
                self.submitted.store(true, Ordering::SeqCst);
                Ok(true)
            }
            async fn cancel_pairing(&self, _: &PairingId) -> Result<bool, ApiError> {
                self.deleted.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let sunshine = Arc::new(Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(tmp.path().join("sc"), tmp.path().join("ss")),
            Arc::new(DummyHost),
        ));
        let store = crate::trust::TrustStore::load(&tmp.path().join("trust.toml")).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![host()]);
        let slot = HandleSlot::new();
        let tm = Arc::new(TrustManager::new(store, tls, slot.clone()));
        let cfg = crate::config::parse_daemon_config("[network]\nlisten = [\"127.0.0.1:7443\"]\n")
            .unwrap();
        let svc = Arc::new(DaemonService::new(
            Arc::new(DisplayService::new(Arc::new(DummyDdc), host().to_string())),
            Arc::new(DummyPower),
            sunshine,
            #[cfg(target_os = "macos")]
            None,
            cfg,
            host(),
            slot,
            tm,
            PairingCoordinator::new(Duration::from_secs(1)),
        ));
        let peer = PeerInfo {
            host_id: host(),
            remote_addr: "127.0.0.1:9999".parse().unwrap(),
            session_id: SessionId::from([1u8; 16]),
            connection_id: 1,
            clipboard_capable: false,
        };
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let api = RecordingPinApi {
            submitted: Arc::new(AtomicBool::new(false)),
            deleted: Arc::new(AtomicUsize::new(0)),
        };

        let svc_task = Arc::clone(&svc);
        let peer_task = peer.clone();
        let started_task = Arc::clone(&started);
        let release_task = Arc::clone(&release);
        let api_task = api.clone();
        let task = tokio::spawn(async move {
            svc_task
                .handle_pair_begin_with_api(
                    &peer_task,
                    rpc::PairBeginParams {
                        pin: rpc::PairPin::new("1234"),
                        client_name: "wsc".to_owned(),
                        timeout_s: 10,
                    },
                    move || async move {
                        started_task.notify_one();
                        release_task.notified().await;
                        Ok::<_, &'static str>(api_task)
                    },
                )
                .await
        });

        started.notified().await;
        // 正在等待 API 初始化：此时发起 pair_cancel 必须命中在途槽位。
        assert!(
            svc.pairing.pair_cancel(&peer.host_id),
            "pair_cancel during API init must match the inflight pairing"
        );
        release.notify_one();

        let err = task
            .await
            .unwrap()
            .expect_err("cancelled pairing must fail");
        assert_eq!(err.code, ErrorCode::PairCancelled);
        assert!(
            !api.submitted.load(Ordering::SeqCst),
            "cancelled pairing must never submit PIN"
        );
        assert_eq!(
            api.deleted.load(Ordering::SeqCst),
            1,
            "pending session discovered on cancel must be cleaned up"
        );

        // (review-4 #5) 初始化期间取消且 API 初始化失败：错误码仍为 PairCancelled，
        // 但 message 必须带上清理未确认提示。
        let started2 = Arc::new(tokio::sync::Notify::new());
        let release2 = Arc::new(tokio::sync::Notify::new());
        let svc_task2 = Arc::clone(&svc);
        let peer_task2 = peer.clone();
        let started2_task = Arc::clone(&started2);
        let release2_task = Arc::clone(&release2);
        let task2 = tokio::spawn(async move {
            svc_task2
                .handle_pair_begin_with_api(
                    &peer_task2,
                    rpc::PairBeginParams {
                        pin: rpc::PairPin::new("1234"),
                        client_name: "wsc".to_owned(),
                        timeout_s: 10,
                    },
                    move || async move {
                        started2_task.notify_one();
                        release2_task.notified().await;
                        Err::<RecordingPinApi, _>("cert read failed")
                    },
                )
                .await
        });
        started2.notified().await;
        assert!(svc.pairing.pair_cancel(&peer.host_id));
        release2.notify_one();

        let err2 = task2
            .await
            .unwrap()
            .expect_err("cancelled pairing with failed API init must fail");
        assert_eq!(err2.code, ErrorCode::PairCancelled);
        assert!(
            err2.message
                .contains("pending sessions may remain unconfirmed"),
            "must report unconfirmed cleanup when API init fails after cancel, got: {}",
            err2.message
        );
    }

    // (PR review #4) 撤销信任必须同步取消该 host_id 的在途配对：
    // A 发起 pair_begin 进入发现阶段后被 trust remove，必须返回 PairCancelled、不提交 PIN，并清理挂起会话。
    #[tokio::test]
    async fn trust_remove_cancels_inflight_pairing_during_discovery() {
        use crate::sunshine::api::ApiError;
        use crate::sunshine::pairing::{PairingId, PendingPairing, PinApi};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct DummyHost;
        impl SunshineHost for DummyHost {
            fn verify_install(
                &self,
            ) -> Result<crate::sunshine::install::InstallInfo, crate::sunshine::install::InstallError>
            {
                unimplemented!()
            }
            fn set_credentials(
                &self,
                _: &crate::sunshine::creds::AdminCredentials,
            ) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
            fn restart(&self) -> Result<(), crate::sunshine::HostError> {
                unimplemented!()
            }
        }
        struct DummyDdc;
        impl crate::display::DdcBackend for DummyDdc {
            fn list(&self) -> Result<Vec<crate::display::DisplayInfo>, crate::display::DdcError> {
                Ok(Vec::new())
            }
            fn read_vcp(
                &self,
                _: &str,
                _: u8,
            ) -> Result<crate::display::VcpValue, crate::display::DdcError> {
                unimplemented!()
            }
            fn write_vcp(&self, _: &str, _: u8, _: u16) -> Result<(), crate::display::DdcError> {
                unimplemented!()
            }
        }
        struct DummyPower;
        impl PowerControl for DummyPower {
            fn display_sleep(
                &self,
            ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>
            {
                Box::pin(async { Ok(()) })
            }
            fn display_wake(
                &self,
            ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>
            {
                Box::pin(async { Ok(()) })
            }
        }
        #[derive(Clone)]
        struct DiscoveryPinApi {
            polls: Arc<AtomicUsize>,
            in_discovery: Arc<tokio::sync::Notify>,
            submitted: Arc<AtomicBool>,
            deleted: Arc<AtomicUsize>,
        }
        impl PinApi for DiscoveryPinApi {
            async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
                let n = self.polls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    self.in_discovery.notify_one();
                    Ok(Vec::new())
                } else {
                    Ok(vec![PendingPairing {
                        id: "22222222222222222222222222222222".parse().unwrap(),
                        name: "moonlight".to_owned(),
                        address: "127.0.0.1".to_owned(),
                    }])
                }
            }
            async fn submit_pin(
                &self,
                _: &PairingId,
                _: &Pin,
                _: &str,
                _: tokio::time::Instant,
            ) -> Result<bool, ApiError> {
                self.submitted.store(true, Ordering::SeqCst);
                Ok(true)
            }
            async fn cancel_pairing(&self, _: &PairingId) -> Result<bool, ApiError> {
                self.deleted.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let sunshine = Arc::new(Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(tmp.path().join("sc"), tmp.path().join("ss")),
            Arc::new(DummyHost),
        ));
        let peer_a = host();
        let peer_a_spki = peer_a.to_string();
        let store = crate::trust::TrustStore::load(&tmp.path().join("trust.toml")).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let slot = HandleSlot::new();
        let tm = Arc::new(TrustManager::new(store, tls, slot.clone()));
        tm.add_client(&peer_a_spki, "client-a").await.unwrap();
        let cfg = crate::config::parse_daemon_config("[network]\nlisten = [\"127.0.0.1:7443\"]\n")
            .unwrap();
        let svc = Arc::new(DaemonService::new(
            Arc::new(DisplayService::new(Arc::new(DummyDdc), host().to_string())),
            Arc::new(DummyPower),
            sunshine,
            #[cfg(target_os = "macos")]
            None,
            cfg,
            host(),
            slot,
            tm,
            PairingCoordinator::new(Duration::from_secs(1)),
        ));
        let peer = PeerInfo {
            host_id: peer_a,
            remote_addr: "127.0.0.1:9999".parse().unwrap(),
            session_id: SessionId::from([2u8; 16]),
            connection_id: 2,
            clipboard_capable: false,
        };
        let in_discovery = Arc::new(tokio::sync::Notify::new());
        let api = DiscoveryPinApi {
            polls: Arc::new(AtomicUsize::new(0)),
            in_discovery: Arc::clone(&in_discovery),
            submitted: Arc::new(AtomicBool::new(false)),
            deleted: Arc::new(AtomicUsize::new(0)),
        };

        let svc_task = Arc::clone(&svc);
        let peer_task = peer.clone();
        let api_task = api.clone();
        let task = tokio::spawn(async move {
            svc_task
                .handle_pair_begin_with_api(
                    &peer_task,
                    rpc::PairBeginParams {
                        pin: rpc::PairPin::new("1234"),
                        client_name: "wsc".to_owned(),
                        timeout_s: 10,
                    },
                    move || async move { Ok::<_, &'static str>(api_task) },
                )
                .await
        });

        in_discovery.notified().await;
        // 发现阶段中撤销 A：必须立即取消在途配对，绝不提交 PIN。
        assert!(svc.trust.remove(&peer_a_spki).await.unwrap());

        let err = task
            .await
            .unwrap()
            .expect_err("pairing for revoked host must fail with pair_cancelled");
        assert_eq!(err.code, ErrorCode::PairCancelled);
        assert!(
            !api.submitted.load(Ordering::SeqCst),
            "revoked host pairing must never submit PIN"
        );
        assert_eq!(
            api.deleted.load(Ordering::SeqCst),
            1,
            "pending session must be cleaned up when trust remove cancels pairing"
        );
    }
}
