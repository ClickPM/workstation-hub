//! 主机注册表、`hosts.toml` 唯一写者与 Host Actor 差量协调（04 § 三、规则 7 / 9）。
//!
//! 关键职责与不变量：
//! 1. `ws-agent` 是 `hosts.toml` 的唯一写者：所有落盘均经原子写 + `.bak` 备份，
//!    并配合 [`SelfWriteSuppressor`] 避免触发自写重载循环。
//! 2. 外部编辑热重载：先做完整 Schema 校验（`HostsFile::from_toml_str`）；
//!    通过则按主机差量协调（未变动主机保持连接不断），失败则回滚磁盘文件、
//!    保留最后一份有效运行态并发出告警通知。
//! 3. `via_host` 上下线联动：每台启用主机的状态监听任务将 `ChannelState::Active` 实时写入共享
//!    [`RegistryEnvironment`]，下游依赖端点立即切换无需等待 3 s 超时。
//! 4. `hosts.put` 仅允许修改已建立信任的主机，绝不允许绕过 SSH 引导篡改或凭空注入 SPKI。
//! 5. `hosts.remove` 在裁定门 #2 留钩子（当前保守默认仅移除 ws 注册表信任并关闭 Host Actor，不解绑 Sunshine）。

use crate::check::{CheckOptions, check_host_endpoints, check_hosts, normalize_endpoint_addr};
use crate::paths::AgentPaths;
use crate::win32::egress::Win32NetEnvironment;
use crate::win32::watch::SelfWriteSuppressor;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Mutex as TokioMutex, mpsc};
use ws_core::HostId;
use ws_core::channel::{
    ChannelConfig, ChannelEvent, ChannelHandle, ChannelParams, ChannelState, ChannelStatus,
    EndpointSpec, ForceEndpointError, ManualEnvironment, NetEnvironment, spawn_channel,
};
use ws_core::identity::Identity;
use ws_proto::config::hosts::{EndpointConfig, HostConfig, HostsFile, LinkKind, Os};
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{
    LocalChannelForceResult, LocalChannelSnapshot, LocalChannelState, LocalClipboardSettingsParams,
    LocalEndpointRole, LocalEndpointSpec, LocalEndpointSummary, LocalHostSummary,
    LocalHostsCheckResult, LocalHostsListResult, LocalHostsPutEndpointsParams, LocalHostsPutParams,
    LocalHostsPutResult, LocalHostsRemoveParams, LocalHostsRemoveResult, LocalLinkKind, LocalOs,
    LocalTrustClient, LocalTrustListResult, LocalTrustRemoveResult, SnapshotChannels,
    SnapshotHosts,
};
use ws_proto::wire::Capability;
use ws_proto::wire::ids::{InstanceId, SessionId};
use ws_proto::wire::rpc::{
    ClipOffer, Delivery, HostPrivacyStatusParams, HostPrivacyStatusResult, RpcCall, RpcResult,
};

/// 注册表网络环境抽象（同时支持 Windows 实机 [`Win32NetEnvironment`] 与跨平台测试 [`ManualEnvironment`]）。
pub trait RegistryEnvironment: NetEnvironment {
    /// 登记或清除目标地址对应的 `bind_local_ip`。
    fn register_bind_ip(&self, remote: SocketAddr, bind_local_ip: Option<IpAddr>);
    /// 更新依赖主机的在线状态，触发依赖端点的实时重评估。
    fn set_host_up(&self, host_id: &str, up: bool);
}

impl RegistryEnvironment for Win32NetEnvironment {
    fn register_bind_ip(&self, remote: SocketAddr, bind_local_ip: Option<IpAddr>) {
        Win32NetEnvironment::register_bind_ip(self, remote, bind_local_ip);
    }

    fn set_host_up(&self, host_id: &str, up: bool) {
        Win32NetEnvironment::set_host_up(self, host_id, up);
    }
}

impl RegistryEnvironment for ManualEnvironment {
    fn register_bind_ip(&self, _remote: SocketAddr, _bind_local_ip: Option<IpAddr>) {}

    fn set_host_up(&self, host_id: &str, up: bool) {
        ManualEnvironment::set_host_up(self, host_id, up);
    }
}

/// 注册表错误。
#[derive(Debug, Error)]
pub enum RegistryError {
    /// 主机不存在。
    #[error("host not found: {0}")]
    HostNotFound(String),
    /// 端点不存在。
    #[error("endpoint not found: {0}")]
    EndpointNotFound(String),
    /// 参数或 Schema 校验失败。
    #[error("invalid host configuration: {0}")]
    InvalidParams(String),
    /// 磁盘读/写或原子替换失败。
    #[error("storage error: {0}")]
    Storage(String),
    /// 信道已关闭。
    #[error("channel closed")]
    ChannelClosed,
}

impl RegistryError {
    /// 映射为协议错误码。
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::HostNotFound(_) | Self::EndpointNotFound(_) | Self::InvalidParams(_) => {
                ErrorCode::InvalidParams
            }
            Self::Storage(_) | Self::ChannelClosed => ErrorCode::Internal,
        }
    }
}

/// 外部编辑热重载结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// 校验通过并完成差量协调。
    Applied {
        /// 新增主机 id。
        added: Vec<String>,
        /// 配置变更的主机 id。
        updated: Vec<String>,
        /// 移除的主机 id。
        removed: Vec<String>,
        /// 未受影响、保持原连接的主机 id。
        unchanged: Vec<String>,
    },
    /// 校验失败：已保留最后有效状态并回滚磁盘文件，同时附带告警说明。
    RolledBack {
        /// 校验失败详情。
        reason: String,
        /// 磁盘回滚是否成功执行。
        disk_restored: bool,
    },
}

/// 主机注册表运行时通知事件（供 `local_ipc` 订阅扇出与健康状态上报）。
#[derive(Clone, Debug)]
pub enum RegistryNotification {
    /// 某台主机信道状态变化。
    ChannelStateChanged {
        /// 主机 id。
        host_id: String,
        /// 是否在线（`Active`）。
        active: bool,
    },
    /// 某台在线主机的 Active 端点发生切换（供串流编排触发 `/resume` 切流与 UI 刷新）。
    ActiveEndpointChanged {
        /// 主机 id。
        host_id: String,
        /// 新的 Active 端点 id。
        endpoint_id: String,
    },
    /// 收到远端控制连接事件或快照。
    RemoteEvent {
        /// 主机 id。
        host_id: String,
        /// 控制信道事件。
        event: ChannelEvent,
    },
    /// 远端剪贴板 offer（仅元数据）；路由证明在事件 relay 捕获，actor 替换即失效。
    ClipboardOffer {
        /// 主机 id。
        host_id: String,
        /// 对端 SPKI 身份。
        peer: HostId,
        /// 捕获时的控制会话 id。
        session: SessionId,
        /// 捕获时的服务端实例 id。
        instance: InstanceId,
        /// offer 元数据（绝不含正文）。
        offer: ClipOffer,
    },
    /// 外部编辑校验失败并触发回滚告警。
    ConfigRollbackAlert {
        /// 配置文件名。
        file_name: String,
        /// 失败原因。
        reason: String,
    },
}

/// `HostRegistry` 构造参数。
#[derive(Clone)]
pub struct RegistryConfig {
    /// 路径集合。
    pub paths: AgentPaths,
    /// 本机身份。
    pub identity: Identity,
    /// 共享网络环境。
    pub env: Arc<dyn RegistryEnvironment>,
    /// 信道默认参数。
    pub channel_params: ChannelParams,
    /// 本端声明的能力列表。
    pub capabilities: Vec<Capability>,
    /// 并发诊断选项。
    pub check_options: CheckOptions,
    /// 可选配置文件自写抑制器。
    pub self_write_suppressor: Option<SelfWriteSuppressor>,
    /// 可选异步通知接收端（有界，满时丢弃不阻塞）。
    pub notifications: Option<mpsc::Sender<RegistryNotification>>,
}

/// 剪贴板租约：registry reconciliation 唯一权威失效点。
///
/// `watch::Sender<bool>` 外面套 `StdMutex`：`invalidate` 与 `lock_live` 通过同一把锁排序——
/// 持有 `lock_live` 守卫期间 invalidate 必然阻塞在锁上，因此平台提交（EmptyClipboard +
/// SetClipboardData）与取消 / 设置变更 / 主机替换严格互斥，无锁跨 await 持有。
#[derive(Clone)]
pub struct ClipboardLease(Arc<StdMutex<tokio::sync::watch::Sender<bool>>>);

impl ClipboardLease {
    pub(crate) fn new() -> Self {
        Self(Arc::new(StdMutex::new(tokio::sync::watch::channel(true).0)))
    }

    /// 已失效租约（用于缺失 actor 的兜底，绝不误授权）。
    pub(crate) fn dead() -> Self {
        let lease = Self::new();
        lease.invalidate();
        lease
    }

    pub(crate) fn invalidate(&self) {
        self.0.lock().expect("clipboard lease").send_replace(false);
    }

    /// 同一租约实例判定（active 清理时避免误清他人任务）。
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn live(&self) -> bool {
        *self.0.lock().expect("clipboard lease").borrow()
    }

    /// 加锁并仅在 live 时返回守卫；持有守卫可将 invalidate 排序到提交之后。
    #[cfg(windows)]
    pub(crate) fn lock_live(
        &self,
    ) -> Option<std::sync::MutexGuard<'_, tokio::sync::watch::Sender<bool>>> {
        let guard = self.0.lock().expect("clipboard lease");
        if *guard.borrow() { Some(guard) } else { None }
    }

    /// 在可能启动平台提交线程之前同步建立失效订阅。
    ///
    /// `invalidated()` 会在首次轮询时才取得 `StdMutex`；若平台线程已持有
    /// `lock_live()` 守卫，这会阻塞 Tokio worker。提交等待路径必须先调用本方法，
    /// 再只轮询返回的接收端。
    #[cfg(windows)]
    pub(crate) fn invalidated_receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.0.lock().expect("clipboard lease").subscribe()
    }

    /// 只轮询已建立的接收端，绝不再次同步取得租约 `StdMutex`。
    #[cfg(windows)]
    pub(crate) async fn wait_invalidated(mut receiver: tokio::sync::watch::Receiver<bool>) {
        let _ = receiver.wait_for(|live| !*live).await;
    }

    /// 等待租约失效（订阅即快照，不持锁跨 await）。
    #[cfg(windows)]
    pub(crate) async fn invalidated(&self) {
        Self::wait_invalidated(self.invalidated_receiver()).await;
    }
}

struct HostActorEntry {
    config: HostConfig,
    handle: Option<ChannelHandle>,
    status: Option<tokio::sync::watch::Receiver<ChannelStatus>>,
    relay_task: Option<tokio::task::JoinHandle<()>>,
    event_task: Option<tokio::task::JoinHandle<()>>,
    clipboard_lease: ClipboardLease,
}

struct RegistryState {
    file: HostsFile,
    last_good_toml: String,
    actors: HashMap<String, HostActorEntry>,
    host_revisions: HashMap<String, u64>,
    next_host_revision: u64,
    actor_generations: HashMap<String, u64>,
    next_actor_generation: u64,
}

/// 轻量信道状态快照；用于在装饰期间复核 Hosts/Channels 仍来自同一份状态。
#[derive(Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct ChannelStateSnapshot {
    state: ChannelState,
    active_endpoint_id: Option<String>,
    standby_endpoint_id: Option<String>,
    forced_endpoint_id: Option<String>,
}

impl ChannelStateSnapshot {
    fn from_status(status: &ChannelStatus) -> Self {
        Self {
            state: status.state,
            active_endpoint_id: status.active_endpoint_id().map(ToOwned::to_owned),
            standby_endpoint_id: status.standby_endpoint_id().map(ToOwned::to_owned),
            forced_endpoint_id: status.forced_endpoint.clone(),
        }
    }
}

/// `hosts.check` 探测前的轻量依赖代次快照；所有可达主机与直接依赖边各只保存一次。
pub struct CheckHostsRevisionSnapshot {
    target_ids: Vec<String>,
    host_revisions: HashMap<String, u64>,
    direct_via_hosts: HashMap<String, Vec<String>>,
}

/// 主机行发布代际门禁结果。
pub enum PublishOutcome {
    Published,
    ActorChanged,
    RevisionStale,
}

/// 主机注册表与每主机 Actor 协调器。
pub struct HostRegistry {
    cfg: RegistryConfig,
    state: TokioMutex<RegistryState>,
}

impl HostRegistry {
    /// 从 `paths.hosts_toml()` 加载并启动全部已启用主机的 Host Actor。
    ///
    /// 若 `hosts.toml` 尚不存在，初始化为空表；若存在但解析/校验失败，直接返回错误拒绝盲目覆盖。
    pub async fn load_and_start(cfg: RegistryConfig) -> Result<Self, RegistryError> {
        let path = cfg.paths.hosts_toml();
        let read_res = tokio::task::spawn_blocking(move || std::fs::read_to_string(&path))
            .await
            .map_err(|e| RegistryError::Storage(format!("hosts.toml read task join error: {e}")))?;
        let (file, last_good_toml) = match read_res {
            Ok(raw) => {
                let parsed = HostsFile::from_toml_str(&raw)
                    .map_err(|e| RegistryError::InvalidParams(e.to_string()))?;
                (parsed, raw)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let empty = HostsFile { hosts: Vec::new() };
                let serialized = empty
                    .to_toml_string()
                    .map_err(|e| RegistryError::Storage(e.to_string()))?;
                (empty, serialized)
            }
            Err(err) => return Err(RegistryError::Storage(err.to_string())),
        };

        let registry = Self {
            cfg,
            state: TokioMutex::new(RegistryState {
                file: HostsFile { hosts: Vec::new() },
                last_good_toml,
                actors: HashMap::new(),
                host_revisions: HashMap::new(),
                next_host_revision: 1,
                actor_generations: HashMap::new(),
                next_actor_generation: 1,
            }),
        };
        {
            let mut st = registry.state.lock().await;
            registry.reconcile_locked(&mut st, file).await;
        }
        Ok(registry)
    }

    /// 列出全部主机及其运行时信道/端点摘要（`hosts.list`）。
    pub async fn list_hosts(&self) -> LocalHostsListResult {
        let st = self.state.lock().await;
        let hosts = st
            .file
            .hosts
            .iter()
            .map(|h| build_host_summary(h, st.actors.get(&h.id), self.cfg.env.as_ref()))
            .collect();
        LocalHostsListResult { hosts }
    }

    /// 生成 `state_snapshot.hosts` 节。
    pub async fn hosts_snapshot(&self) -> SnapshotHosts {
        SnapshotHosts {
            items: self.list_hosts().await.hosts,
        }
    }

    /// 生成 `state_snapshot.channels` 节。
    pub async fn channel_snapshots(&self) -> SnapshotChannels {
        let st = self.state.lock().await;
        let items = st
            .file
            .hosts
            .iter()
            .map(|h| build_channel_snapshot(h, st.actors.get(&h.id)))
            .collect();
        SnapshotChannels { items }
    }

    /// 获取指定主机的原始配置副本。
    pub async fn get_host_config(&self, host_id: &str) -> Option<HostConfig> {
        let st = self.state.lock().await;
        st.file.hosts.iter().find(|h| h.id == host_id).cloned()
    }

    /// 获取指定主机的 [`ChannelHandle`]（含尚未进入 Active 的连接，供测试与状态订阅使用）。
    pub async fn channel_handle(&self, host_id: &str) -> Option<ChannelHandle> {
        let st = self.state.lock().await;
        st.actors.get(host_id).and_then(|e| e.handle.clone())
    }

    /// 经当前已认证 Active 信道读取主机隐私状态；身份、启用状态或 Active 状态变化时返回未知。
    pub async fn fetch_privacy_status(&self, host_id: &str) -> Option<HostPrivacyStatusResult> {
        let (pin, handle, observed_status, session_id) = {
            let st = self.state.lock().await;
            let entry = st.actors.get(host_id)?;
            if !entry.config.enabled {
                return None;
            }
            let handle = entry.handle.as_ref()?;
            let status = handle.status();
            let session_id = {
                let observed = status.borrow();
                if observed.state != ChannelState::Active {
                    return None;
                }
                observed.session_id?
            };
            (
                entry.config.pinned_spki_sha256,
                handle.clone(),
                status,
                session_id,
            )
        };
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            handle.call(
                RpcCall::HostPrivacyStatus(HostPrivacyStatusParams {}),
                Delivery::AtLeastOnce,
            ),
        )
        .await
        .ok()?
        .ok()?;
        let RpcResult::HostPrivacyStatus(privacy) = result else {
            return None;
        };
        let st = self.state.lock().await;
        let entry = st.actors.get(host_id)?;
        if !entry.config.enabled || entry.config.pinned_spki_sha256 != pin {
            return None;
        }
        let current_status = entry.handle.as_ref()?.status();
        let current = current_status.borrow();
        if !current_status.same_channel(&observed_status)
            || current.state != ChannelState::Active
            || current.session_id != Some(session_id)
        {
            return None;
        }
        Some(privacy)
    }

    /// 获取指定主机当前处于 [`ChannelState::Active`] 的 [`ChannelHandle`]（供业务 RPC 调用）；
    /// 主机未配置、未启用或通道尚未进入 Active 时立即返回 `None`，避免阻塞等待 RPC 超时。
    pub async fn active_channel_handle(&self, host_id: &str) -> Option<ChannelHandle> {
        let st = self.state.lock().await;
        let handle = st.actors.get(host_id)?.handle.as_ref()?;
        if handle.status().borrow().state == ChannelState::Active {
            Some(handle.clone())
        } else {
            None
        }
    }

    /// 返回指定主机当前 Active 端点的 `(endpoint_id, addr)`；未处于 Active 时返回 `None`。
    pub async fn active_endpoint(&self, host_id: &str) -> Option<(String, SocketAddr)> {
        let st = self.state.lock().await;
        let entry = st.actors.get(host_id)?;
        let handle = entry.handle.as_ref()?;
        let status = handle.status().borrow().clone();
        if status.state != ChannelState::Active {
            return None;
        }
        let ep_id = status.active_endpoint_id()?.to_owned();
        let addr = entry
            .config
            .endpoints
            .iter()
            .find(|e| e.id == ep_id)
            .map(|e| e.addr)?;
        Some((ep_id, addr))
    }

    /// 返回指定主机按优先级排序的首个可达或配置端点（用于 `active_endpoint` 为 `None` 时的提示或查询）。
    pub async fn endpoint_addr(&self, host_id: &str, endpoint_id: &str) -> Option<SocketAddr> {
        let st = self.state.lock().await;
        let entry = st.actors.get(host_id)?;
        entry
            .config
            .endpoints
            .iter()
            .find(|e| e.id == endpoint_id)
            .map(|e| e.addr)
    }

    /// 返回所有主机 `(host_id, pinned_spki_hex)` 映射（供 `display.rs` 将配置 host_id 映射为 64 hex SPKI）。
    pub async fn host_spki_map(&self) -> HashMap<String, String> {
        let st = self.state.lock().await;
        st.file
            .hosts
            .iter()
            .map(|h| (h.id.clone(), h.pinned_spki_sha256.to_string()))
            .collect()
    }

    /// 列出已锚定的主机 SPKI（agent 侧 `trust.list`）。
    pub async fn trust_list(&self) -> LocalTrustListResult {
        let st = self.state.lock().await;
        let clients = st
            .file
            .hosts
            .iter()
            .map(|h| LocalTrustClient {
                spki_sha256: h.pinned_spki_sha256.to_string(),
                label: format!("{} ({})", h.label, h.id),
                added_at: String::new(),
            })
            .collect();
        LocalTrustListResult { clients }
    }

    /// 按 SPKI 指纹移除信任锚点（agent 侧 `trust.remove`）。
    pub async fn trust_remove(
        &self,
        spki_sha256: &str,
    ) -> Result<LocalTrustRemoveResult, RegistryError> {
        let normalized = spki_sha256.trim().to_ascii_lowercase();
        let target_id = {
            let st = self.state.lock().await;
            st.file
                .hosts
                .iter()
                .find(|h| h.pinned_spki_sha256.to_string() == normalized)
                .map(|h| h.id.clone())
        };
        let Some(id) = target_id else {
            return Ok(LocalTrustRemoveResult { removed: false });
        };
        let res = self
            .remove_host(LocalHostsRemoveParams {
                id,
                confirm_streaming: None,
            })
            .await?;
        Ok(LocalTrustRemoveResult {
            removed: res.removed,
        })
    }

    /// 返回本机 Ed25519 身份副本；私钥仅用于内存中的已认证连接。
    pub fn identity(&self) -> Identity {
        self.cfg.identity.clone()
    }

    /// 返回隔离路径集合，供缓存与诊断使用。
    pub fn paths(&self) -> &AgentPaths {
        &self.cfg.paths
    }

    /// 写入或更新已通过信任引导的主机完整条目（供 Batch 3B `bootstrap.rs` 与集成测试调用）。
    pub async fn upsert_trusted_host(
        &self,
        host: HostConfig,
    ) -> Result<LocalHostSummary, RegistryError> {
        let mut st = self.state.lock().await;
        let mut candidate = st.file.clone();
        let mut host = host;
        if let Some(existing) = candidate.hosts.iter_mut().find(|h| h.id == host.id) {
            if existing.pinned_spki_sha256 == host.pinned_spki_sha256
                && existing.os == ws_proto::config::hosts::Os::Macos
                && host.os == ws_proto::config::hosts::Os::Macos
            {
                host.clipboard = existing.clipboard;
            } else {
                host.clipboard = Default::default();
            }
            *existing = host.clone();
        } else {
            candidate.hosts.push(host.clone());
        }
        let serialized = validate_and_serialize(&candidate)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, candidate).await;
        let summary = build_host_summary(
            st.file
                .hosts
                .iter()
                .find(|h| h.id == host.id)
                .expect("upserted host"),
            st.actors.get(&host.id),
            self.cfg.env.as_ref(),
        );
        Ok(summary)
    }

    /// CPace 配对成功后的单写者原子提交。
    ///
    /// 完整 SPKI 是唯一身份键；同 SPKI 幂等合并展示名与端点，不接受改名换身份。
    pub async fn upsert_paired_host(
        &self,
        requested_host_id: Option<String>,
        candidate: HostConfig,
    ) -> Result<(LocalHostSummary, bool), RegistryError> {
        let mut st = self.state.lock().await;
        let mut next = st.file.clone();
        let matching: Vec<usize> = next
            .hosts
            .iter()
            .enumerate()
            .filter_map(|(index, host)| {
                (host.pinned_spki_sha256 == candidate.pinned_spki_sha256).then_some(index)
            })
            .collect();
        if matching.len() > 1 {
            return Err(RegistryError::InvalidParams(
                "multiple hosts are bound to the same SPKI".into(),
            ));
        }
        let existing_index = matching.first().copied();
        let added = existing_index.is_none();
        let host_id = if let Some(index) = existing_index {
            let existing_id = next.hosts[index].id.clone();
            if requested_host_id
                .as_deref()
                .is_some_and(|requested| requested != existing_id)
            {
                return Err(RegistryError::InvalidParams(
                    "host_id does not match the already bound SPKI".into(),
                ));
            }
            existing_id
        } else {
            let id = requested_host_id.unwrap_or(candidate.id.clone());
            validate_paired_host_id(&id)?;
            if next.hosts.iter().any(|host| host.id == id) {
                return Err(RegistryError::InvalidParams(format!(
                    "host_id '{id}' is already bound to a different SPKI"
                )));
            }
            id
        };

        if let Some(index) = existing_index {
            let existing = &mut next.hosts[index];
            if existing.os != candidate.os {
                return Err(RegistryError::InvalidParams(
                    "paired OS conflicts with the existing host".into(),
                ));
            }
            if !candidate.label.is_empty() {
                existing.label = candidate.label;
            }
            existing.endpoints = merge_paired_endpoints(
                std::mem::take(&mut existing.endpoints),
                candidate.endpoints,
            );
            existing.id = host_id.clone();
        } else {
            let mut host = candidate;
            host.id = host_id.clone();
            host.enabled = true;
            host.ssh_bootstrap_target.clear();
            host.endpoints = merge_paired_endpoints(Vec::new(), host.endpoints);
            next.hosts.push(host);
        }
        let serialized = validate_and_serialize(&next)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, next).await;
        let summary = build_host_summary(
            st.file
                .hosts
                .iter()
                .find(|host| host.id == host_id)
                .ok_or_else(|| RegistryError::HostNotFound(host_id.clone()))?,
            st.actors.get(&host_id),
            self.cfg.env.as_ref(),
        );
        Ok((summary, added))
    }

    /// 剪贴板行发布的代际守卫：在 registry 状态锁内比对当前 actor 租约与观察租约
    /// （双双缺失视为匹配），同步执行 publish；回调内不得 await。
    /// 用于防止主机替换 / 删除后过期行复活。
    pub async fn publish_clipboard_if_current(
        &self,
        host_id: &str,
        observed: Option<&ClipboardLease>,
        publish: impl FnOnce(),
    ) {
        let st = self.state.lock().await;
        let current = st.actors.get(host_id).map(|e| &e.clipboard_lease);
        let matches = match (current, observed) {
            (Some(c), Some(o)) => c.same(o),
            (None, None) => true,
            _ => false,
        };
        if matches {
            publish();
        }
    }

    /// 在注册表锁内复核主机提交代次后同步发布；用于丢弃删除或更新提交之后的过期结果。
    pub async fn publish_if_host_revision(
        &self,
        host_id: &str,
        expected_revision: u64,
        publish: impl FnOnce(),
    ) -> bool {
        let st = self.state.lock().await;
        if !st.file.hosts.iter().any(|host| host.id == host_id)
            || st.host_revisions.get(host_id).copied().unwrap_or(0) != expected_revision
        {
            return false;
        }
        publish();
        true
    }

    /// 在注册表状态锁内复核一组主机代次后同步发布；任一主机删除或代次变化即整体丢弃。
    pub async fn publish_if_host_revisions(
        &self,
        expected_revisions: &HashMap<String, u64>,
        publish: impl FnOnce(),
    ) -> bool {
        let st = self.state.lock().await;
        for (host_id, expected_revision) in expected_revisions {
            if !st.file.hosts.iter().any(|host| &host.id == host_id)
                || st.host_revisions.get(host_id).copied().unwrap_or(0) != *expected_revision
            {
                return false;
            }
        }
        publish();
        true
    }

    /// 在单次注册表锁内同时采样主机行、信道行、结构代次与 Actor 代次。
    /// `watch` 状态只读一次，Hosts 与 Channels 必须共享同一份 `ChannelStatus`。
    pub async fn host_and_channel_snapshot(
        &self,
        host_id: &str,
    ) -> Option<(
        u64,
        u64,
        Option<ChannelStateSnapshot>,
        LocalHostSummary,
        LocalChannelSnapshot,
    )> {
        let st = self.state.lock().await;
        let host = st.file.hosts.iter().find(|host| host.id == host_id)?;
        let actor = st.actors.get(host_id);
        let status = actor
            .and_then(|actor| actor.status.as_ref())
            .map(|status| status.borrow().clone());
        let state_snapshot = status.as_ref().map(ChannelStateSnapshot::from_status);
        Some((
            st.host_revisions.get(host_id).copied().unwrap_or(0),
            st.actor_generations.get(host_id).copied().unwrap_or(0),
            state_snapshot,
            build_host_summary_from_status(host, status.as_ref(), self.cfg.env.as_ref()),
            build_channel_snapshot_from_status(host, status.as_ref()),
        ))
    }

    /// 在注册表锁内同时复核主机结构代次、Actor 代次与装饰前信道状态后同步发布。
    pub async fn publish_if_host_and_actor_match(
        &self,
        host_id: &str,
        expected_rev: u64,
        expected_actor_gen: u64,
        expected_status: Option<&ChannelStateSnapshot>,
        publish: impl FnOnce(),
    ) -> PublishOutcome {
        let st = self.state.lock().await;
        if !st.file.hosts.iter().any(|host| host.id == host_id)
            || st.host_revisions.get(host_id).copied().unwrap_or(0) != expected_rev
        {
            return PublishOutcome::RevisionStale;
        }
        if st.actor_generations.get(host_id).copied().unwrap_or(0) != expected_actor_gen {
            return PublishOutcome::ActorChanged;
        }
        let current_status_guard = st
            .actors
            .get(host_id)
            .and_then(|actor| actor.status.as_ref())
            .map(|status| status.borrow());
        let current_snapshot = current_status_guard
            .as_deref()
            .map(ChannelStateSnapshot::from_status);
        if expected_status != current_snapshot.as_ref() {
            return PublishOutcome::ActorChanged;
        }
        publish();
        // 复核与发布期间持有 watch 读守卫，阻塞同一 Actor 的 status_tx.send，避免旧 Active 覆盖新离线态。
        drop(current_status_guard);
        PublishOutcome::Published
    }

    /// 在注册表状态锁内逐主机复核自身及全部 `via_host` 依赖代次，只把仍匹配的主机交给发布闭包。
    pub async fn publish_for_matching_host_revisions(
        &self,
        expected: &CheckHostsRevisionSnapshot,
        publish: impl FnOnce(&HashSet<String>),
    ) {
        let st = self.state.lock().await;
        let current_ids: HashSet<&str> =
            st.file.hosts.iter().map(|host| host.id.as_str()).collect();
        let mut stale = HashSet::new();
        let mut pending = VecDeque::new();
        for (host_id, expected_revision) in &expected.host_revisions {
            let host_id = host_id.as_str();
            if !current_ids.contains(host_id)
                || st.host_revisions.get(host_id).copied().unwrap_or(0) != *expected_revision
            {
                stale.insert(host_id);
                pending.push_back(host_id);
            }
        }

        let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
        for (dependent, via_hosts) in &expected.direct_via_hosts {
            for via_host in via_hosts {
                dependents
                    .entry(via_host.as_str())
                    .or_default()
                    .push(dependent.as_str());
            }
        }
        while let Some(host_id) = pending.pop_front() {
            if let Some(direct_dependents) = dependents.get(host_id) {
                for dependent in direct_dependents {
                    if stale.insert(dependent) {
                        pending.push_back(dependent);
                    }
                }
            }
        }

        let matching: HashSet<String> = expected
            .target_ids
            .iter()
            .filter(|host_id| {
                current_ids.contains(host_id.as_str()) && !stale.contains(host_id.as_str())
            })
            .cloned()
            .collect();
        publish(&matching);
    }

    /// 剪贴板行发布的代际守卫：同时比对主机提交代次与 actor 租约。
    pub async fn publish_clipboard_if_host_revision(
        &self,
        host_id: &str,
        expected_revision: u64,
        observed: Option<&ClipboardLease>,
        publish: impl FnOnce(),
    ) {
        let st = self.state.lock().await;
        if !st.file.hosts.iter().any(|host| host.id == host_id)
            || st.host_revisions.get(host_id).copied().unwrap_or(0) != expected_revision
        {
            return;
        }
        let current = st.actors.get(host_id).map(|e| &e.clipboard_lease);
        let matches = match (current, observed) {
            (Some(c), Some(o)) => c.same(o),
            (None, None) => true,
            _ => false,
        };
        if matches {
            publish();
        }
    }

    /// 更新已存在受信任主机的端点、标签或启停状态（`hosts.put`，04 § 二）。
    ///
    /// 严禁通过本接口凭空新增未信任主机或修改 `pinned_spki_sha256`。
    pub async fn put_host(
        &self,
        params: LocalHostsPutParams,
    ) -> Result<LocalHostsPutResult, RegistryError> {
        self.put_host_with_revision(params)
            .await
            .map(|(result, _)| result)
    }

    /// `put_host` 的内部变体：返回本次提交的主机代次，供发布层丢弃过期结果。
    pub async fn put_host_with_revision(
        &self,
        params: LocalHostsPutParams,
    ) -> Result<(LocalHostsPutResult, u64), RegistryError> {
        let new_endpoints = parse_local_endpoints(&params.endpoints)?;

        // 先在锁内构造候选配置并完成全量 Schema 校验（不提前持锁做网络探测）。
        let put_label = params.label.clone();
        let put_enabled = params.enabled;
        let (pinned_spki, host_id, original_os, original_spki) = {
            let st = self.state.lock().await;
            let mut candidate = st.file.clone();
            let Some(target) = candidate.hosts.iter_mut().find(|h| h.id == params.id) else {
                return Err(RegistryError::HostNotFound(params.id));
            };
            let original_os = target.os;
            if let Some(label) = params.label {
                target.label = label;
            }
            if let Some(enabled) = params.enabled {
                target.enabled = enabled;
            }
            target.endpoints = new_endpoints.clone();
            let pinned = HostId::from_bytes(*target.pinned_spki_sha256.as_bytes());
            let host_id = target.id.clone();
            let spki_clone = target.pinned_spki_sha256;
            // 候选仅用于保存前 Schema 校验，不在探测后保留覆盖（见下方身份复核）。
            let _ = validate_and_serialize(&candidate)?;
            (pinned, host_id, original_os, spki_clone)
        };

        // 临时登记候选端点的 bind_local_ip 并执行保存前并发诊断（不阻断保存，结果随返回回传）。
        for ep in &new_endpoints {
            self.cfg.env.register_bind_ip(ep.addr, ep.bind_local_ip);
        }
        let check_res = check_host_endpoints(
            &host_id,
            pinned_spki,
            &new_endpoints,
            &self.cfg.identity,
            self.cfg.env.clone(),
            &self.cfg.check_options,
        )
        .await;

        // 再次取锁复核目标主机仍存在且身份未在探测期间被并发修改：
        // 绝不保留完整候选覆盖当前行，只在最新配置上应用请求字段。
        let mut st = self.state.lock().await;
        let mut final_file = st.file.clone();
        let Some(target) = final_file.hosts.iter_mut().find(|h| h.id == host_id) else {
            return Err(RegistryError::HostNotFound(host_id));
        };
        if target.pinned_spki_sha256 != original_spki || target.os != original_os {
            return Err(RegistryError::InvalidParams(
                "host identity changed during probe".into(),
            ));
        }
        if let Some(label) = put_label {
            target.label = label;
        }
        if let Some(enabled) = put_enabled {
            target.enabled = enabled;
        }
        target.endpoints = new_endpoints.clone();

        let serialized = validate_and_serialize(&final_file)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, final_file).await;

        let summary = build_host_summary(
            st.file
                .hosts
                .iter()
                .find(|h| h.id == host_id)
                .expect("updated host"),
            st.actors.get(&host_id),
            self.cfg.env.as_ref(),
        );
        let revision = st.host_revisions.get(&host_id).copied().unwrap_or(0);
        Ok((
            LocalHostsPutResult {
                host: summary,
                checks: check_res.endpoints,
            },
            revision,
        ))
    }

    /// 按打开表单时的 SPKI / 端点基线更新已启用主机的端点表。
    ///
    /// `expected_*` 只用于检测并发修改，绝不替换信任锚。探测在锁外进行，且只使用
    /// 候选端点各自的显式绑定；提交前再次核对基线，避免把旧身份或旧端点表的
    /// 探测结果写回最新配置。
    pub async fn put_host_endpoints(
        &self,
        params: LocalHostsPutEndpointsParams,
    ) -> Result<LocalHostsPutResult, RegistryError> {
        self.put_host_endpoints_with_revision(params)
            .await
            .map(|(result, _)| result)
    }

    /// `put_host_endpoints` 的内部变体：返回本次提交的主机代次。
    pub async fn put_host_endpoints_with_revision(
        &self,
        params: LocalHostsPutEndpointsParams,
    ) -> Result<(LocalHostsPutResult, u64), RegistryError> {
        if params.expected_spki_sha256.len() != 64
            || !params
                .expected_spki_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(RegistryError::InvalidParams(
                "expected_spki_sha256 must be 64 lowercase hex characters".into(),
            ));
        }
        if params.expected_endpoints.len() > 32 {
            return Err(RegistryError::InvalidParams(
                "expected_endpoints supports at most 32 entries".into(),
            ));
        }
        if !(1..=32).contains(&params.endpoints.len()) {
            return Err(RegistryError::InvalidParams(
                "endpoints requires 1 to 32 entries".into(),
            ));
        }

        let expected_endpoints = parse_local_endpoints(&params.expected_endpoints)?;
        let new_endpoints = parse_local_endpoints(&params.endpoints)?;
        let expected_spki = params.expected_spki_sha256;

        // 首次取锁：验证目标与打开表单时的基线，并构造仅替换端点的候选配置。
        let (host_id, pinned_spki, original_os) = {
            let st = self.state.lock().await;
            let current = st
                .file
                .hosts
                .iter()
                .find(|h| h.id == params.id)
                .ok_or_else(|| RegistryError::InvalidParams("target host does not exist".into()))?;
            if !current.enabled {
                return Err(RegistryError::InvalidParams(
                    "target host must be enabled".into(),
                ));
            }
            if current.pinned_spki_sha256.to_string() != expected_spki {
                return Err(RegistryError::InvalidParams(
                    "host SPKI does not match the opened baseline".into(),
                ));
            }
            if !endpoint_tables_equal(&current.endpoints, &expected_endpoints) {
                return Err(RegistryError::InvalidParams(
                    "host endpoints do not match the opened baseline".into(),
                ));
            }

            let mut candidate = st.file.clone();
            let target = candidate
                .hosts
                .iter_mut()
                .find(|h| h.id == params.id)
                .expect("target host checked above");
            target.endpoints.clone_from(&new_endpoints);
            let host_id = target.id.clone();
            let pinned_spki = HostId::from_bytes(*target.pinned_spki_sha256.as_bytes());
            let original_os = target.os;
            let _ = validate_and_serialize(&candidate)?;
            (host_id, pinned_spki, original_os)
        };

        // 探测不登记临时绑定：check_host_endpoints 直接使用每个端点的 bind_local_ip。
        // 不可达只影响随响应返回的诊断，不阻断保存，也不作为成功证据。
        let check_res = check_host_endpoints(
            &host_id,
            pinned_spki,
            &new_endpoints,
            &self.cfg.identity,
            self.cfg.env.clone(),
            &self.cfg.check_options,
        )
        .await;

        // 提交前二次取锁：只把端点应用到仍与打开时基线一致的最新配置上。
        let mut st = self.state.lock().await;
        let current = st
            .file
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .ok_or_else(|| RegistryError::InvalidParams("target host no longer exists".into()))?;
        if !current.enabled {
            return Err(RegistryError::InvalidParams(
                "target host was disabled during probe".into(),
            ));
        }
        if current.os != original_os {
            return Err(RegistryError::InvalidParams(
                "host OS changed during probe".into(),
            ));
        }
        if current.pinned_spki_sha256.to_string() != expected_spki {
            return Err(RegistryError::InvalidParams(
                "host SPKI changed during probe".into(),
            ));
        }
        if !endpoint_tables_equal(&current.endpoints, &expected_endpoints) {
            return Err(RegistryError::InvalidParams(
                "host endpoints changed during probe".into(),
            ));
        }

        let mut final_file = st.file.clone();
        let target = final_file
            .hosts
            .iter_mut()
            .find(|h| h.id == host_id)
            .expect("target host checked above");
        target.endpoints.clone_from(&new_endpoints);
        let serialized = validate_and_serialize(&final_file)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, final_file).await;

        let summary = build_host_summary(
            st.file
                .hosts
                .iter()
                .find(|h| h.id == host_id)
                .expect("updated host"),
            st.actors.get(&host_id),
            self.cfg.env.as_ref(),
        );
        let revision = st.host_revisions.get(&host_id).copied().unwrap_or(0);
        Ok((
            LocalHostsPutResult {
                host: summary,
                checks: check_res.endpoints,
            },
            revision,
        ))
    }

    /// 移除已注册主机（`hosts.remove`）。
    ///
    /// **裁定门 #2 留钩子（当前未裁定，按保守默认执行）**：
    /// 本实现仅从 `ws-agent` 注册表删除主机信任锚点、停止 Host Actor（发送 `LeaseDisarm`）
    /// 并原子更新 `hosts.toml`，**不主动向远端 Sunshine 发起解绑**。待所有者对裁定门 #2
    /// 裁定后，可在此处按需接入 Sunshine 解绑回调。
    pub async fn remove_host(
        &self,
        params: LocalHostsRemoveParams,
    ) -> Result<LocalHostsRemoveResult, RegistryError> {
        let mut st = self.state.lock().await;
        if !st.file.hosts.iter().any(|h| h.id == params.id) {
            return Ok(LocalHostsRemoveResult { removed: false });
        }
        let mut candidate = st.file.clone();
        candidate.hosts.retain(|h| h.id != params.id);
        // 若仍有其他主机的端点通过 `via_host` 引用该主机，Schema 校验将直接拒绝，避免产生悬空依赖。
        let serialized = validate_and_serialize(&candidate)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, candidate).await;
        Ok(LocalHostsRemoveResult { removed: true })
    }

    /// 并发诊断全部或指定主机端点（`hosts.check`），同时返回探测前每台主机自身及全部传递 `via_host` 依赖的代次。
    pub async fn check_hosts_with_revisions(
        &self,
        host_id: Option<&str>,
    ) -> Result<(LocalHostsCheckResult, CheckHostsRevisionSnapshot), RegistryError> {
        let (targets, revisions) = {
            let st = self.state.lock().await;
            let targets: Vec<HostConfig> = match host_id {
                Some(id) => {
                    let Some(host) = st.file.hosts.iter().find(|host| host.id == id) else {
                        return Err(RegistryError::HostNotFound(id.to_owned()));
                    };
                    vec![host.clone()]
                }
                None => st.file.hosts.clone(),
            };
            let by_id: HashMap<&str, &HostConfig> = st
                .file
                .hosts
                .iter()
                .map(|host| (host.id.as_str(), host))
                .collect();
            let mut host_revisions = HashMap::new();
            let mut direct_via_hosts = HashMap::new();
            let mut visited = HashSet::new();
            let mut pending: Vec<&str> = targets.iter().map(|host| host.id.as_str()).collect();
            while let Some(required_id) = pending.pop() {
                if !visited.insert(required_id) {
                    continue;
                }
                host_revisions.insert(
                    required_id.to_owned(),
                    st.host_revisions.get(required_id).copied().unwrap_or(0),
                );
                let mut direct = Vec::new();
                let mut direct_seen = HashSet::new();
                if let Some(required_host) = by_id.get(required_id) {
                    for endpoint in &required_host.endpoints {
                        if let Some(via_host) = endpoint.via_host.as_deref()
                            && direct_seen.insert(via_host)
                        {
                            direct.push(via_host.to_owned());
                            pending.push(via_host);
                        }
                    }
                }
                direct_via_hosts.insert(required_id.to_owned(), direct);
            }
            let snapshot = CheckHostsRevisionSnapshot {
                target_ids: targets.iter().map(|host| host.id.clone()).collect(),
                host_revisions,
                direct_via_hosts,
            };
            (targets, snapshot)
        };
        let results = check_hosts(
            &targets,
            &self.cfg.identity,
            self.cfg.env.clone(),
            &self.cfg.check_options,
        )
        .await;
        Ok((
            LocalHostsCheckResult {
                results,
                candidate_checked: None,
            },
            revisions,
        ))
    }

    /// 并发诊断全部或指定主机端点（`hosts.check`）。
    pub async fn check_hosts(
        &self,
        host_id: Option<&str>,
    ) -> Result<LocalHostsCheckResult, RegistryError> {
        Ok(self.check_hosts_with_revisions(host_id).await?.0)
    }

    /// Authenticated, read-only probe of an unsaved endpoint list.
    pub async fn check_candidate_endpoints(
        &self,
        host_id: &str,
        specs: &[LocalEndpointSpec],
    ) -> Result<LocalHostsCheckResult, RegistryError> {
        if !(1..=32).contains(&specs.len()) {
            return Err(RegistryError::InvalidParams(
                "candidate_endpoints requires 1 to 32 entries".into(),
            ));
        }
        let endpoints = parse_local_endpoints(specs)?;
        let (pin, os) = {
            let st = self.state.lock().await;
            let mut proposed = st.file.clone();
            let target = proposed
                .hosts
                .iter_mut()
                .find(|h| h.id == host_id && h.enabled)
                .ok_or_else(|| {
                    RegistryError::InvalidParams(
                        "candidate probe requires an enabled configured host".into(),
                    )
                })?;
            target.endpoints.clone_from(&endpoints);
            let identity = (target.pinned_spki_sha256, target.os);
            validate_and_serialize(&proposed)?;
            identity
        };
        let result = check_host_endpoints(
            host_id,
            HostId::from_bytes(*pin.as_bytes()),
            &endpoints,
            &self.cfg.identity,
            self.cfg.env.clone(),
            &self.cfg.check_options,
        )
        .await;
        let st = self.state.lock().await;
        if !st
            .file
            .hosts
            .iter()
            .any(|h| h.id == host_id && h.enabled && h.pinned_spki_sha256 == pin && h.os == os)
        {
            return Err(RegistryError::InvalidParams(
                "candidate probe host changed; retry".into(),
            ));
        }
        Ok(LocalHostsCheckResult {
            results: vec![result],
            candidate_checked: Some(true),
        })
    }

    /// 全部主机配置、活跃信道句柄与剪贴板租约快照（同一状态锁内克隆，供剪贴板协调器）。
    pub async fn clipboard_hosts(
        &self,
    ) -> Vec<(HostConfig, Option<ChannelHandle>, ClipboardLease)> {
        let st = self.state.lock().await;
        st.file
            .hosts
            .iter()
            .map(|h| {
                (
                    h.clone(),
                    st.actors.get(&h.id).and_then(|e| e.handle.clone()),
                    st.actors
                        .get(&h.id)
                        .map(|e| e.clipboard_lease.clone())
                        .unwrap_or_else(ClipboardLease::dead),
                )
            })
            .collect()
    }

    /// 更新单台 macOS 主机的剪贴板开关（`clipboard.settings`）。
    ///
    /// 至少一项设置必须存在；非 macOS 主机由 `LocalService` 层映射 `not_supported`，
    /// 此处按无效参数拒绝。仅 `text`/`image` 翻转而有效 hello 不变时信道保持不断。
    pub async fn set_clipboard(
        &self,
        params: LocalClipboardSettingsParams,
    ) -> Result<HostConfig, RegistryError> {
        if params.enabled.is_none()
            && params.text.is_none()
            && params.image.is_none()
            && params.auto_fetch_files.is_none()
        {
            return Err(RegistryError::InvalidParams(
                "at least one clipboard setting is required".into(),
            ));
        }
        let mut st = self.state.lock().await;
        let mut candidate = st.file.clone();
        let Some(target) = candidate.hosts.iter_mut().find(|h| h.id == params.host_id) else {
            return Err(RegistryError::HostNotFound(params.host_id));
        };
        if target.os != Os::Macos {
            return Err(RegistryError::InvalidParams(
                "clipboard settings are macOS-only".into(),
            ));
        }
        if let Some(v) = params.enabled {
            target.clipboard.enabled = v;
        }
        if let Some(v) = params.text {
            target.clipboard.text = v;
        }
        if let Some(v) = params.image {
            target.clipboard.image = v;
        }
        if let Some(v) = params.auto_fetch_files {
            target.clipboard.auto_fetch_files = v;
        }
        let updated = target.clone();
        let serialized = validate_and_serialize(&candidate)?;
        self.write_hosts_toml(&serialized).await?;
        st.last_good_toml = serialized;
        self.reconcile_locked(&mut st, candidate).await;
        Ok(updated)
    }

    /// 强制切换某主机的活动端点或解除强制（`channel.force`）。
    pub async fn force_channel(
        &self,
        host_id: &str,
        endpoint_id: Option<String>,
    ) -> Result<LocalChannelForceResult, RegistryError> {
        let handle = {
            let st = self.state.lock().await;
            if !st.file.hosts.iter().any(|h| h.id == host_id) {
                return Err(RegistryError::HostNotFound(host_id.to_owned()));
            }
            st.actors
                .get(host_id)
                .and_then(|e| e.handle.clone())
                .ok_or_else(|| {
                    RegistryError::InvalidParams(format!("host '{host_id}' is disabled"))
                })?
        };
        handle
            .force_endpoint(endpoint_id)
            .await
            .map_err(|err| match err {
                ForceEndpointError::UnknownEndpoint(ep) => RegistryError::EndpointNotFound(ep),
                ForceEndpointError::ChannelClosed => RegistryError::ChannelClosed,
            })?;
        let status = handle.status().borrow().clone();
        Ok(LocalChannelForceResult {
            host_id: host_id.to_owned(),
            forced_endpoint_id: status.forced_endpoint.clone(),
            active_endpoint_id: status.active_endpoint_id().map(ToOwned::to_owned),
        })
    }

    /// 响应外部编辑事件，重新读取并校验 `hosts.toml`：
    /// - 校验通过：差量协调 Host Actor 并更新内存与最后有效快照；
    /// - 校验失败：保持当前所有在线 Host Actor 与内存状态不变，回滚磁盘 `hosts.toml` 并发出告警。
    pub async fn reload_from_disk(&self) -> ReloadOutcome {
        let path = self.cfg.paths.hosts_toml();
        let read_res = tokio::task::spawn_blocking(move || std::fs::read_to_string(&path))
            .await
            .map_err(|e| std::io::Error::other(format!("hosts.toml read join error: {e}")))
            .and_then(|inner| inner);
        let raw = match read_res {
            Ok(s) => s,
            Err(err) => {
                let reason = format!("failed to read hosts.toml: {err}");
                let restored = self.rollback_to_last_good().await;
                self.notify_rollback(&reason);
                return ReloadOutcome::RolledBack {
                    reason,
                    disk_restored: restored,
                };
            }
        };

        let parsed = match HostsFile::from_toml_str(&raw) {
            Ok(f) => f,
            Err(err) => {
                let reason = format!("hosts.toml schema validation failed: {err}");
                let restored = self.rollback_to_last_good().await;
                self.notify_rollback(&reason);
                return ReloadOutcome::RolledBack {
                    reason,
                    disk_restored: restored,
                };
            }
        };

        let mut st = self.state.lock().await;
        let diff = self.reconcile_locked(&mut st, parsed).await;
        st.last_good_toml = raw;
        diff
    }

    /// 优雅关闭全部 Host Actor（每条活跃信道尽力发送 `LeaseDisarm`）。
    pub async fn shutdown(&self) {
        let drained: Vec<(String, HostActorEntry)> = {
            let mut st = self.state.lock().await;
            st.actors.drain().collect()
        };
        // 先失效全部剪贴板租约，再停 actor：在途传输在下一阶段判定即失败。
        for (_, entry) in &drained {
            entry.clipboard_lease.invalidate();
        }
        for (host_id, entry) in drained {
            stop_actor_entry(entry).await;
            self.cfg.env.set_host_up(&host_id, false);
        }
    }

    async fn rollback_to_last_good(&self) -> bool {
        let last_good = self.state.lock().await.last_good_toml.clone();
        let path = self.cfg.paths.hosts_toml();
        let _guard = self
            .cfg
            .self_write_suppressor
            .as_ref()
            .map(|sup| sup.begin("hosts.toml", Some(last_good.as_bytes().to_vec())));
        // 直接原子写回内存保存的权威快照 `last_good`，避免 `.bak` 指向旧版本导致回退与自写抑制失配。
        tokio::task::spawn_blocking(move || atomic_write_file(&path, last_good.as_bytes()).is_ok())
            .await
            .unwrap_or(false)
    }

    fn notify_rollback(&self, reason: &str) {
        if let Some(tx) = &self.cfg.notifications {
            let _ = tx.try_send(RegistryNotification::ConfigRollbackAlert {
                file_name: "hosts.toml".into(),
                reason: reason.to_owned(),
            });
        }
    }

    async fn write_hosts_toml(&self, serialized: &str) -> Result<(), RegistryError> {
        let path = self.cfg.paths.hosts_toml();
        let bytes = serialized.as_bytes().to_vec();
        let _guard = self
            .cfg
            .self_write_suppressor
            .as_ref()
            .map(|sup| sup.begin("hosts.toml", Some(bytes.clone())));
        tokio::task::spawn_blocking(move || atomic_write_file(&path, &bytes))
            .await
            .map_err(|e| RegistryError::Storage(format!("hosts.toml write join error: {e}")))?
            .map_err(RegistryError::Storage)
    }

    async fn reconcile_locked(&self, st: &mut RegistryState, new_file: HostsFile) -> ReloadOutcome {
        let new_ids: HashSet<String> = new_file.hosts.iter().map(|h| h.id.clone()).collect();
        let old_hosts: HashMap<String, HostConfig> = st
            .file
            .hosts
            .iter()
            .cloned()
            .map(|host| (host.id.clone(), host))
            .collect();
        let old_ids: Vec<String> = st.actors.keys().cloned().collect();

        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut removed = Vec::new();
        let mut unchanged = Vec::new();

        // 1. 停止并移除已删除主机的 Actor。
        for id in old_ids {
            if !new_ids.contains(&id)
                && let Some(entry) = st.actors.remove(&id)
            {
                for ep in &entry.config.endpoints {
                    self.cfg.env.register_bind_ip(ep.addr, None);
                }
                // 主机移除：在任何 await 之前先失效剪贴板租约。
                entry.clipboard_lease.invalidate();
                stop_actor_entry(entry).await;
                self.cfg.env.set_host_up(&id, false);
                bump_actor_generation(st, &id);
                st.actor_generations.remove(&id);
                removed.push(id);
            }
        }

        // 2. 差量协调保留与新增主机。
        for host in &new_file.hosts {
            for ep in &host.endpoints {
                self.cfg.env.register_bind_ip(ep.addr, ep.bind_local_ip);
            }

            if let Some(existing) = st.actors.get_mut(&host.id) {
                if existing.config == *host {
                    unchanged.push(host.id.clone());
                    continue;
                }

                let spki_changed = existing.config.pinned_spki_sha256 != host.pinned_spki_sha256;
                let enabled_changed = existing.config.enabled != host.enabled;
                let endpoints_changed = existing.config.endpoints != host.endpoints;
                let clipboard_hello_changed =
                    Self::clipboard_effective(&existing.config) != Self::clipboard_effective(host);

                if !spki_changed
                    && !enabled_changed
                    && !endpoints_changed
                    && !clipboard_hello_changed
                {
                    // 仅修改了 label / os / ssh_bootstrap_target 等展示元数据：不断开信道。
                    // 但 os / 剪贴板设置（未翻转有效 hello 的 text/image 组合）变化仍须
                    // 立即失效旧租约：保留同一 actor 时换入新租约，旧 lease 全部作废。
                    if existing.config.os != host.os || existing.config.clipboard != host.clipboard
                    {
                        existing.clipboard_lease.invalidate();
                        existing.clipboard_lease = ClipboardLease::new();
                    }
                    existing.config = host.clone();
                    updated.push(host.id.clone());
                    continue;
                }

                if !spki_changed
                    && !enabled_changed
                    && !clipboard_hello_changed
                    && host.enabled
                    && let Some(handle) = existing.handle.clone()
                {
                    // 仅端点列表变动：热更新信道端点，未受影响的活跃连接不断开！
                    let specs: Vec<EndpointSpec> =
                        host.endpoints.iter().map(EndpointSpec::from).collect();
                    if handle.update_endpoints(specs).await.is_ok() {
                        if existing.config.clipboard != host.clipboard {
                            existing.clipboard_lease.invalidate();
                            existing.clipboard_lease = ClipboardLease::new();
                        }
                        existing.config = host.clone();
                        updated.push(host.id.clone());
                        continue;
                    }
                }

                // 其余情形（SPKI 变更、启停切换或信道意外关闭）：安全停旧建新。
                let old_entry = st.actors.remove(&host.id).expect("existing entry");
                // actor 替换：在任何 await 之前先失效旧租约。
                old_entry.clipboard_lease.invalidate();
                stop_actor_entry(old_entry).await;
                if !host.enabled {
                    self.cfg.env.set_host_up(&host.id, false);
                }
                let new_entry = self.spawn_actor_entry(host.clone());
                st.actors.insert(host.id.clone(), new_entry);
                bump_actor_generation(st, &host.id);
                updated.push(host.id.clone());
            } else {
                let entry = self.spawn_actor_entry(host.clone());
                st.actors.insert(host.id.clone(), entry);
                bump_actor_generation(st, &host.id);
                added.push(host.id.clone());
            }
        }

        for host in &new_file.hosts {
            if old_hosts
                .get(&host.id)
                .is_none_or(|old| !same_host_structure(old, host))
            {
                bump_host_revision(st, &host.id);
            }
        }
        st.host_revisions
            .retain(|host_id, _| new_ids.contains(host_id));
        st.actor_generations
            .retain(|host_id, _| new_ids.contains(host_id));
        st.file = new_file;
        ReloadOutcome::Applied {
            added,
            updated,
            removed,
            unchanged,
        }
    }

    /// 主机剪贴板能力的有效 hello 断言。
    fn clipboard_effective(host: &HostConfig) -> bool {
        host.enabled
            && host.os == Os::Macos
            && host.clipboard.enabled
            && (host.clipboard.text || host.clipboard.image)
    }

    fn spawn_actor_entry(&self, host: HostConfig) -> HostActorEntry {
        if !host.enabled {
            self.cfg.env.set_host_up(&host.id, false);
            return HostActorEntry {
                config: host,
                handle: None,
                status: None,
                relay_task: None,
                event_task: None,
                clipboard_lease: ClipboardLease::new(),
            };
        }

        let peer = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
        let endpoints: Vec<EndpointSpec> = host.endpoints.iter().map(EndpointSpec::from).collect();
        let mut capabilities = self.cfg.capabilities.clone();
        if !Self::clipboard_effective(&host) {
            capabilities.retain(|c| *c != Capability::Clipboard);
        }
        let (handle, mut event_rx) = spawn_channel(ChannelConfig {
            identity: self.cfg.identity.clone(),
            peer,
            endpoints,
            capabilities,
            params: self.cfg.channel_params.clone(),
            env: self.cfg.env.clone(),
        });

        let host_id = host.id.clone();
        let env = self.cfg.env.clone();
        let notify = self.cfg.notifications.clone();
        let mut status_rx = handle.status();
        let (initial_active, initial_ep) = {
            let st = status_rx.borrow();
            (
                st.state == ChannelState::Active,
                st.active_endpoint_id().map(ToOwned::to_owned),
            )
        };
        env.set_host_up(&host_id, initial_active);

        let relay_task = tokio::spawn(async move {
            let mut last_active = initial_active;
            let mut last_active_ep = initial_ep;
            while status_rx.changed().await.is_ok() {
                let (is_active, cur_ep) = {
                    let st = status_rx.borrow();
                    (
                        st.state == ChannelState::Active,
                        st.active_endpoint_id().map(ToOwned::to_owned),
                    )
                };
                if is_active != last_active {
                    last_active = is_active;
                    env.set_host_up(&host_id, is_active);
                    if let Some(tx) = &notify {
                        let _ = tx.try_send(RegistryNotification::ChannelStateChanged {
                            host_id: host_id.clone(),
                            active: is_active,
                        });
                    }
                }
                if is_active
                    && cur_ep != last_active_ep
                    && let Some(ref ep_id) = cur_ep
                    && let Some(tx) = &notify
                {
                    let _ = tx.try_send(RegistryNotification::ActiveEndpointChanged {
                        host_id: host_id.clone(),
                        endpoint_id: ep_id.clone(),
                    });
                }
                last_active_ep = if is_active { cur_ep } else { None };
            }
        });

        let event_host_id = host.id.clone();
        let event_notify = self.cfg.notifications.clone();
        let event_peer = peer;
        let event_task = tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                // ClipOffer：排序器已在来源连接的已认证 server_hello 上同步捕获
                // 路由证明（session/instance），不再异步采样路由；
                // actor 被替换后证明不再匹配，旧 offer 在协调器侧自然失效（fail closed）。
                if let ChannelEvent::ClipboardOffer {
                    offer,
                    session,
                    instance,
                } = event
                {
                    if let Some(tx) = &event_notify {
                        let _ = tx.try_send(RegistryNotification::ClipboardOffer {
                            host_id: event_host_id.clone(),
                            peer: event_peer,
                            session,
                            instance,
                            offer,
                        });
                    }
                    continue;
                }
                if let Some(tx) = &event_notify {
                    let _ = tx.try_send(RegistryNotification::RemoteEvent {
                        host_id: event_host_id.clone(),
                        event,
                    });
                }
            }
        });

        HostActorEntry {
            config: host,
            status: Some(handle.status()),
            handle: Some(handle),
            relay_task: Some(relay_task),
            event_task: Some(event_task),
            clipboard_lease: ClipboardLease::new(),
        }
    }
}

fn validate_paired_host_id(id: &str) -> Result<(), RegistryError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(RegistryError::InvalidParams(
            "host_id must be 1..=64 safe ASCII characters".into(),
        ));
    }
    Ok(())
}

fn link_rank(kind: LinkKind) -> u8 {
    match kind {
        LinkKind::Usb4Tb => 0,
        LinkKind::Wired => 1,
        LinkKind::Wifi => 2,
        LinkKind::Other => 3,
    }
}

fn merge_paired_endpoints(
    existing: Vec<EndpointConfig>,
    incoming: Vec<EndpointConfig>,
) -> Vec<EndpointConfig> {
    let mut merged = existing;
    let mut used_ids: HashSet<String> = merged.iter().map(|endpoint| endpoint.id.clone()).collect();
    let mut used_addrs: HashSet<SocketAddr> = merged.iter().map(|endpoint| endpoint.addr).collect();
    for mut endpoint in incoming {
        if !used_addrs.insert(endpoint.addr) {
            continue;
        }
        if used_ids.contains(&endpoint.id) {
            let base = endpoint.id.clone();
            let mut suffix = 1u32;
            loop {
                endpoint.id = format!("{base}-{suffix}");
                suffix = suffix.saturating_add(1);
                if !used_ids.contains(&endpoint.id) {
                    break;
                }
            }
        }
        used_ids.insert(endpoint.id.clone());
        merged.push(endpoint);
    }
    merged.sort_by_key(|endpoint| (link_rank(endpoint.kind_hint), endpoint.addr.to_string()));
    for (index, endpoint) in merged.iter_mut().enumerate() {
        endpoint.priority = index as u32 + 1;
    }
    merged
}

fn same_host_structure(left: &HostConfig, right: &HostConfig) -> bool {
    left.id == right.id
        && left.label == right.label
        && left.os == right.os
        && left.enabled == right.enabled
        && left.pinned_spki_sha256 == right.pinned_spki_sha256
        && left.ssh_bootstrap_target == right.ssh_bootstrap_target
        && left.endpoints == right.endpoints
        && left.stream == right.stream
}

fn bump_host_revision(st: &mut RegistryState, host_id: &str) {
    let revision = st.next_host_revision;
    st.next_host_revision = st.next_host_revision.saturating_add(1);
    st.host_revisions.insert(host_id.to_owned(), revision);
}

fn bump_actor_generation(st: &mut RegistryState, host_id: &str) {
    let generation = st.next_actor_generation;
    st.next_actor_generation = st.next_actor_generation.saturating_add(1);
    st.actor_generations.insert(host_id.to_owned(), generation);
}

async fn stop_actor_entry(entry: HostActorEntry) {
    if let Some(t) = entry.relay_task {
        t.abort();
    }
    if let Some(t) = entry.event_task {
        t.abort();
    }
    if let Some(handle) = entry.handle {
        handle.shutdown().await;
    }
}

fn parse_local_endpoints(
    specs: &[LocalEndpointSpec],
) -> Result<Vec<EndpointConfig>, RegistryError> {
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let addr = normalize_endpoint_addr(&spec.addr).map_err(RegistryError::InvalidParams)?;
        let bind_local_ip = match &spec.bind_local_ip {
            Some(raw) if !raw.trim().is_empty() => {
                Some(raw.trim().parse::<IpAddr>().map_err(|e| {
                    RegistryError::InvalidParams(format!("invalid bind_local_ip '{raw}': {e}"))
                })?)
            }
            _ => None,
        };
        let kind_hint = match spec.kind_hint {
            LocalLinkKind::Usb4Tb => LinkKind::Usb4Tb,
            LocalLinkKind::Wired => LinkKind::Wired,
            LocalLinkKind::Wifi => LinkKind::Wifi,
            LocalLinkKind::Other => LinkKind::Other,
            LocalLinkKind::Unknown => {
                return Err(RegistryError::InvalidParams(format!(
                    "unknown kind_hint on endpoint '{}'",
                    spec.id
                )));
            }
        };
        out.push(EndpointConfig {
            id: spec.id.clone(),
            priority: spec.priority,
            addr,
            kind_hint,
            via_host: spec.via_host.clone(),
            bind_local_ip,
        });
    }
    Ok(out)
}

fn endpoint_tables_equal(current: &[EndpointConfig], expected: &[EndpointConfig]) -> bool {
    if current.len() != expected.len() {
        return false;
    }
    let mut current = current.to_vec();
    let mut expected = expected.to_vec();
    current.sort_by_key(|ep| ep.priority);
    expected.sort_by_key(|ep| ep.priority);
    current == expected
}

fn validate_and_serialize(file: &HostsFile) -> Result<String, RegistryError> {
    let serialized = file
        .to_toml_string()
        .map_err(|e| RegistryError::InvalidParams(e.to_string()))?;
    HostsFile::from_toml_str(&serialized)
        .map_err(|e| RegistryError::InvalidParams(e.to_string()))?;
    Ok(serialized)
}

fn map_channel_state(enabled: bool, status: Option<&ChannelStatus>) -> LocalChannelState {
    if !enabled {
        return LocalChannelState::Disabled;
    }
    match status.map(|s| s.state) {
        Some(ChannelState::Active) => LocalChannelState::Active,
        Some(ChannelState::Disconnected) => LocalChannelState::Disconnected,
        Some(ChannelState::Connecting) | None => LocalChannelState::Connecting,
    }
}

fn build_host_summary(
    host: &HostConfig,
    actor: Option<&HostActorEntry>,
    env: &dyn NetEnvironment,
) -> LocalHostSummary {
    let status = actor
        .and_then(|actor| actor.status.as_ref())
        .map(|status| status.borrow().clone());
    build_host_summary_from_status(host, status.as_ref(), env)
}

fn build_host_summary_from_status(
    host: &HostConfig,
    status: Option<&ChannelStatus>,
    env: &dyn NetEnvironment,
) -> LocalHostSummary {
    let state = map_channel_state(host.enabled, status);

    let active_endpoint_id =
        status.and_then(|status| status.active_endpoint_id().map(ToOwned::to_owned));
    let standby_endpoint_id =
        status.and_then(|status| status.standby_endpoint_id().map(ToOwned::to_owned));
    let endpoints = host
        .endpoints
        .iter()
        .map(|ep| {
            let (runtime_kind, egress_interface) = match env.egress(ep.addr) {
                ws_core::channel::Egress::Interface { name, kind } => {
                    (Some(LocalLinkKind::from(kind)), Some(name))
                }
                ws_core::channel::Egress::NotReachableFromHere => (None, None),
            };
            let role = if active_endpoint_id.as_deref() == Some(ep.id.as_str()) {
                Some(LocalEndpointRole::Active)
            } else if standby_endpoint_id.as_deref() == Some(ep.id.as_str()) {
                Some(LocalEndpointRole::Standby)
            } else {
                Some(LocalEndpointRole::Idle)
            };
            LocalEndpointSummary {
                id: ep.id.clone(),
                priority: ep.priority,
                addr: ep.addr.to_string(),
                kind_hint: LocalLinkKind::from(ep.kind_hint),
                runtime_kind,
                egress_interface,
                via_host: ep.via_host.clone(),
                bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
                role,
                rtt_ms: None,
            }
        })
        .collect();

    LocalHostSummary {
        id: host.id.clone(),
        label: host.label.clone(),
        os: LocalOs::from(host.os),
        enabled: host.enabled,
        pinned_spki_sha256: host.pinned_spki_sha256.to_string(),
        ssh_bootstrap_target: host.ssh_bootstrap_target.clone(),
        state,
        endpoints,
        active_endpoint_id,
        standby_endpoint_id,
        rtt_ms: None,
        os_version: None,
        sunshine: None,
        stream: None,
    }
}

fn build_channel_snapshot(
    host: &HostConfig,
    actor: Option<&HostActorEntry>,
) -> LocalChannelSnapshot {
    let status = actor
        .and_then(|actor| actor.status.as_ref())
        .map(|status| status.borrow().clone());
    build_channel_snapshot_from_status(host, status.as_ref())
}

fn build_channel_snapshot_from_status(
    host: &HostConfig,
    status: Option<&ChannelStatus>,
) -> LocalChannelSnapshot {
    let state = map_channel_state(host.enabled, status);
    let active_kind = status.and_then(|status| {
        status
            .active
            .and_then(|index| status.endpoints.get(index))
            .map(|endpoint| LocalLinkKind::from(endpoint.kind))
    });
    LocalChannelSnapshot {
        host_id: host.id.clone(),
        state,
        active_endpoint_id: status
            .and_then(|status| status.active_endpoint_id().map(ToOwned::to_owned)),
        standby_endpoint_id: status
            .and_then(|status| status.standby_endpoint_id().map(ToOwned::to_owned)),
        forced_endpoint_id: status.and_then(|status| status.forced_endpoint.clone()),
        active_kind,
        rtt_ms: None,
    }
}

pub(crate) fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win32::atomic::atomic_write_with_backup(path, bytes).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        use std::io::Write;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| format!("invalid path: {}", path.display()))?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        if let Ok(existing) = std::fs::read(path) {
            let bak = crate::win32::atomic::backup_path_for(path);
            let _ = std::fs::write(&bak, existing);
        }
        let tmp = path.with_extension(format!(
            "tmp.{}.{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex as StdMutex};
    use std::time::{Duration, Instant};
    use ws_core::server::{PeerInfo, ServerConfig, ServiceHandler, serve};
    use ws_core::tls::TrustStore;
    use ws_proto::RawCbor;
    use ws_proto::config::hosts::{HostClipboardConfig, Os, SpkiSha256};
    use ws_proto::wire::rpc::{RpcCall, RpcResult, WireError};

    struct LeaseTrackerHandler {
        lease_ttls: StdMutex<Vec<Duration>>,
    }

    struct BlockingProbeEnvironment {
        inner: ManualEnvironment,
        armed: AtomicBool,
        gate: StdMutex<(bool, bool)>,
        gate_cv: Condvar,
        register_calls: AtomicUsize,
    }

    impl BlockingProbeEnvironment {
        fn new() -> Self {
            Self {
                inner: ManualEnvironment::new(),
                armed: AtomicBool::new(false),
                gate: StdMutex::new((false, false)),
                gate_cv: Condvar::new(),
                register_calls: AtomicUsize::new(0),
            }
        }

        fn arm(&self) {
            *self.gate.lock().unwrap() = (false, false);
            self.armed.store(true, Ordering::SeqCst);
        }

        fn entered(&self) -> bool {
            self.gate.lock().unwrap().0
        }

        fn release(&self) {
            self.armed.store(false, Ordering::SeqCst);
            self.gate.lock().unwrap().1 = true;
            self.gate_cv.notify_all();
        }
    }

    impl NetEnvironment for BlockingProbeEnvironment {
        fn egress(&self, remote: SocketAddr) -> ws_core::channel::Egress {
            self.inner.egress(remote)
        }

        fn egress_with_bind(
            &self,
            remote: SocketAddr,
            bind: Option<IpAddr>,
        ) -> ws_core::channel::Egress {
            if self.armed.load(Ordering::SeqCst) && remote.port() == 17443 {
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

    impl RegistryEnvironment for BlockingProbeEnvironment {
        fn register_bind_ip(&self, remote: SocketAddr, bind_local_ip: Option<IpAddr>) {
            self.register_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.register_bind_ip(remote, bind_local_ip);
        }

        fn set_host_up(&self, host_id: &str, up: bool) {
            self.inner.set_host_up(host_id, up);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum ProbeRaceMutation {
        Endpoints,
        Spki,
        Os,
    }

    impl Default for LeaseTrackerHandler {
        fn default() -> Self {
            Self {
                lease_ttls: StdMutex::new(Vec::new()),
            }
        }
    }

    impl ServiceHandler for LeaseTrackerHandler {
        async fn handle(&self, _peer: &PeerInfo, _call: RpcCall) -> Result<RpcResult, WireError> {
            Err(WireError {
                code: ErrorCode::NotSupported,
                message: "unused".into(),
            })
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).unwrap()
        }

        fn on_lease(&self, _peer: &PeerInfo, ttl: Duration) {
            self.lease_ttls.lock().expect("lease_ttls").push(ttl);
        }
    }

    async fn wait_for(mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("condition timed out");
    }

    fn temp_paths(tag: &str) -> (std::path::PathBuf, AgentPaths) {
        let root = std::env::temp_dir().join(format!(
            "wsh-reg-{tag}-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        (root, paths)
    }

    async fn start_test_server(
        client_id: &Identity,
        listeners: usize,
    ) -> (
        Identity,
        Arc<LeaseTrackerHandler>,
        ws_core::server::ServerHandle,
    ) {
        let srv_id = Identity::generate().unwrap();
        let handler = Arc::new(LeaseTrackerHandler::default());
        let listen = (0..listeners)
            .map(|_| SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .collect();
        let srv = serve(
            ServerConfig {
                listen,
                identity: srv_id.clone(),
                trust: TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            handler.clone(),
        )
        .await
        .unwrap();
        (srv_id, handler, srv)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn publish_holds_watch_read_guard_until_sync_closure_returns() {
        // 并发烟测：发布 closure 执行期间，另一线程的 watch 写入不应完成；
        // 发布返回后该写入应解除阻塞并生效。这里不证明与 OS 调度无关的写锁竞争顺序。
        let (root, paths) = temp_paths("publish-watch-guard");
        let mut host = upsert_host([7; 32], Os::Linux);
        host.enabled = true;
        std::fs::write(
            paths.hosts_toml(),
            HostsFile { hosts: vec![host] }.to_toml_string().unwrap(),
        )
        .unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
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
        .unwrap();
        let initial_status = reg
            .state
            .lock()
            .await
            .actors
            .get("mac")
            .and_then(|actor| actor.handle.as_ref())
            .map(|handle| handle.status().borrow().clone())
            .expect("enabled host actor status");
        let (status_tx, status_rx) = tokio::sync::watch::channel(initial_status);
        {
            let mut st = reg.state.lock().await;
            st.actors.get_mut("mac").expect("enabled host actor").status = Some(status_rx.clone());
        }
        let (revision, actor_generation, expected_status, _, _) =
            reg.host_and_channel_snapshot("mac").await.unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (sent_tx, sent_rx) = std::sync::mpsc::channel::<()>();
        let mut disconnected = status_rx.borrow().clone();
        disconnected.state = ChannelState::Disconnected;
        let mut sender = None;
        let outcome = reg
            .publish_if_host_and_actor_match(
                "mac",
                revision,
                actor_generation,
                expected_status.as_ref(),
                || {
                    sender = Some(std::thread::spawn({
                        let started_tx = started_tx.clone();
                        let sent_tx = sent_tx.clone();
                        move || {
                            started_tx.send(()).unwrap();
                            let _ = status_tx.send(disconnected);
                            sent_tx.send(()).unwrap();
                        }
                    }));
                    started_rx.recv().expect("sender thread must start");
                    assert!(
                        sent_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                        "concurrent smoke test: status write must not complete while publish closure is running"
                    );
                },
            )
            .await;
        assert!(matches!(outcome, PublishOutcome::Published));
        sent_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("concurrent smoke test: status write must unblock after publish returns");
        sender
            .expect("status sender thread")
            .join()
            .expect("status sender thread must finish");
        assert_eq!(
            status_rx.borrow().state,
            ChannelState::Disconnected,
            "concurrent smoke test: status write must take effect after publish returns"
        );

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn check_hosts_revision_snapshot_propagates_transitive_staleness() {
        let (root, paths) = temp_paths("transitive-check-revisions");
        let mut hosts = Vec::new();
        for (index, id) in ["arch", "mac", "linux", "workstation"]
            .into_iter()
            .enumerate()
        {
            let mut host = upsert_host([index as u8 + 1; 32], Os::Linux);
            host.id = id.into();
            host.endpoints[0].via_host = match id {
                "arch" => Some("mac".into()),
                "mac" => Some("linux".into()),
                _ => None,
            };
            hosts.push(host);
        }
        std::fs::write(
            paths.hosts_toml(),
            HostsFile { hosts }.to_toml_string().unwrap(),
        )
        .unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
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
        .unwrap();

        let (_, snapshot) = reg.check_hosts_with_revisions(None).await.unwrap();
        let mut target_ids = snapshot.target_ids.clone();
        target_ids.sort();
        assert_eq!(target_ids, ["arch", "linux", "mac", "workstation"]);
        assert_eq!(snapshot.host_revisions.len(), 4);
        assert_eq!(snapshot.direct_via_hosts.len(), 4);
        assert_eq!(snapshot.direct_via_hosts["arch"], ["mac"]);
        assert_eq!(snapshot.direct_via_hosts["mac"], ["linux"]);
        assert!(snapshot.direct_via_hosts["linux"].is_empty());
        assert!(snapshot.direct_via_hosts["workstation"].is_empty());

        let mut linux = reg.get_host_config("linux").await.unwrap();
        linux.label = "Linux changed".into();
        reg.upsert_trusted_host(linux).await.unwrap();
        let mut matching = None;
        reg.publish_for_matching_host_revisions(&snapshot, |matching_ids| {
            matching = Some(matching_ids.clone());
        })
        .await;
        assert_eq!(
            matching.expect("publish callback"),
            HashSet::from(["workstation".to_owned()]),
            "changing linux must invalidate linux, mac, and transitive dependent arch only"
        );

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn check_hosts_revision_snapshot_is_linear_for_long_dependency_chain() {
        const HOST_COUNT: usize = 64;
        let (root, paths) = temp_paths("linear-check-revisions");
        let mut hosts = Vec::with_capacity(HOST_COUNT);
        for index in 0..HOST_COUNT {
            let mut host = upsert_host([index as u8 + 1; 32], Os::Linux);
            host.id = format!("host-{index:02}");
            host.ssh_bootstrap_target = host.id.clone();
            if index > 0 {
                host.endpoints[0].via_host = Some(format!("host-{:02}", index - 1));
            }
            hosts.push(host);
        }
        std::fs::write(
            paths.hosts_toml(),
            HostsFile { hosts }.to_toml_string().unwrap(),
        )
        .unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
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
        .unwrap();

        let (_, snapshot) = reg.check_hosts_with_revisions(None).await.unwrap();
        assert_eq!(snapshot.target_ids.len(), HOST_COUNT);
        assert_eq!(snapshot.host_revisions.len(), HOST_COUNT);
        assert_eq!(snapshot.direct_via_hosts.len(), HOST_COUNT);
        assert_eq!(
            snapshot
                .direct_via_hosts
                .values()
                .map(Vec::len)
                .sum::<usize>(),
            HOST_COUNT - 1,
            "the snapshot must store each dependency edge once, not every transitive closure"
        );

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn hosts_put_differential_reconcile_keeps_unaffected_host_connected() {
        let (root, paths) = temp_paths("diff");
        let client_id = Identity::generate().unwrap();
        let (srv_a_id, _h_a, srv_a) = start_test_server(&client_id, 1).await;
        let (srv_b_id, _h_b, srv_b) = start_test_server(&client_id, 2).await;

        let initial = HostsFile {
            hosts: vec![
                HostConfig {
                    id: "host-a".into(),
                    label: "Host A".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: SpkiSha256::from_bytes(*srv_a_id.host_id().as_bytes()),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "ep0".into(),
                        priority: 1,
                        addr: srv_a.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                },
                HostConfig {
                    id: "host-b".into(),
                    label: "Host B".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: SpkiSha256::from_bytes(*srv_b_id.host_id().as_bytes()),
                    ssh_bootstrap_target: "130".into(),
                    endpoints: vec![EndpointConfig {
                        id: "ep0".into(),
                        priority: 1,
                        addr: srv_b.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                },
            ],
        };
        std::fs::write(paths.hosts_toml(), initial.to_toml_string().unwrap()).unwrap();

        let env = Arc::new(ManualEnvironment::new());
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: client_id,
            env,
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();

        let handle_a = reg.channel_handle("host-a").await.unwrap();
        let handle_b = reg.channel_handle("host-b").await.unwrap();
        wait_for(|| handle_a.status().borrow().state == ChannelState::Active).await;
        wait_for(|| handle_b.status().borrow().state == ChannelState::Active).await;

        let accepted_a_before = srv_a.stats().connections_accepted;
        let session_a_before = handle_a.status().borrow().session_id;

        // hosts.put 只修改 host-b，并验证对未信任主机 id 返回错误。
        assert!(matches!(
            reg.put_host(LocalHostsPutParams {
                id: "unknown".into(),
                endpoints: vec![],
                label: None,
                enabled: None,
            })
            .await,
            Err(RegistryError::HostNotFound(_))
        ));

        let put_res = reg
            .put_host(LocalHostsPutParams {
                id: "host-b".into(),
                label: Some("Host B Renamed".into()),
                enabled: Some(true),
                endpoints: vec![
                    LocalEndpointSpec {
                        id: "ep0".into(),
                        priority: 1,
                        addr: srv_b.local_addrs()[0].to_string(),
                        kind_hint: LocalLinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    },
                    LocalEndpointSpec {
                        id: "ep1".into(),
                        priority: 2,
                        addr: srv_b.local_addrs()[1].to_string(),
                        kind_hint: LocalLinkKind::Wifi,
                        via_host: None,
                        bind_local_ip: None,
                    },
                ],
            })
            .await
            .expect("hosts.put host-b");
        assert_eq!(put_res.host.label, "Host B Renamed");
        assert_eq!(put_res.checks.len(), 2);

        wait_for(|| handle_b.status().borrow().standby_endpoint_id() == Some("ep1")).await;
        // host-a 必须丝毫不受影响：同一会话、无新建连。
        assert_eq!(srv_a.stats().connections_accepted, accepted_a_before);
        assert_eq!(handle_a.status().borrow().session_id, session_a_before);

        reg.shutdown().await;
        srv_a.shutdown().await;
        srv_b.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn hosts_put_endpoints_hot_updates_only_target_and_atomically_persists() {
        let (root, paths) = temp_paths("put-endpoints-hot");
        let client_id = Identity::generate().unwrap();
        let (srv_id, _handler, srv) = start_test_server(&client_id, 2).await;

        let mut host = upsert_host(*srv_id.host_id().as_bytes(), Os::Macos);
        host.enabled = true;
        host.endpoints = vec![EndpointConfig {
            id: "lan".into(),
            priority: 0,
            addr: srv.local_addrs()[0],
            kind_hint: LinkKind::Wired,
            via_host: None,
            bind_local_ip: None,
        }];
        let mut other = upsert_host([9; 32], Os::Linux);
        other.id = "other".into();
        other.label = "Other".into();
        let initial = HostsFile {
            hosts: vec![host.clone(), other.clone()],
        };
        std::fs::write(paths.hosts_toml(), initial.to_toml_string().unwrap()).unwrap();

        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: client_id,
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();
        let handle = reg.channel_handle("mac").await.unwrap();
        wait_for(|| handle.status().borrow().state == ChannelState::Active).await;

        let new_endpoints = vec![
            EndpointConfig {
                id: "lan".into(),
                priority: 0,
                addr: srv.local_addrs()[0],
                kind_hint: LinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            },
            EndpointConfig {
                id: "tb".into(),
                priority: 1,
                addr: srv.local_addrs()[1],
                kind_hint: LinkKind::Usb4Tb,
                via_host: None,
                bind_local_ip: None,
            },
        ];
        let result = reg
            .put_host_endpoints(put_endpoints_params(&host, &new_endpoints))
            .await
            .expect("put endpoints");
        assert_eq!(result.host.id, "mac");
        assert_eq!(result.host.endpoints.len(), 2);
        assert_eq!(result.checks.len(), 2);
        wait_for(|| handle.status().borrow().standby_endpoint_id() == Some("tb")).await;

        let stored =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        let stored_host = stored.hosts.iter().find(|h| h.id == "mac").unwrap();
        assert_eq!(stored_host.label, host.label);
        assert_eq!(stored_host.os, host.os);
        assert_eq!(stored_host.enabled, host.enabled);
        assert_eq!(stored_host.pinned_spki_sha256, host.pinned_spki_sha256);
        assert_eq!(stored_host.endpoints, new_endpoints);
        assert_eq!(
            stored.hosts.iter().find(|h| h.id == "other").unwrap(),
            &other
        );
        assert!(crate::win32::atomic::backup_path_for(&paths.hosts_toml()).exists());

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn hosts_put_endpoints_rejects_invalid_baselines_identity_and_limits_without_writes() {
        let (root, paths) = temp_paths("put-endpoints-validation");
        let client_id = Identity::generate().unwrap();
        let (srv_id, _handler, srv) = start_test_server(&client_id, 1).await;
        let mut host = upsert_host(*srv_id.host_id().as_bytes(), Os::Macos);
        host.enabled = true;
        host.endpoints[0].addr = srv.local_addrs()[0];
        let mut disabled = upsert_host([8; 32], Os::Linux);
        disabled.id = "disabled".into();
        let file = HostsFile {
            hosts: vec![host.clone(), disabled.clone()],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: client_id,
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();

        let disk_before = std::fs::read(paths.hosts_toml()).unwrap();
        let config_before = reg.get_host_config("mac").await.unwrap();
        let base = put_endpoints_params(&host, &host.endpoints);
        let mut cases = Vec::new();

        let mut uppercase = base.clone();
        uppercase.expected_spki_sha256 = "AB".repeat(32);
        cases.push(uppercase);
        let mut short = base.clone();
        short.expected_spki_sha256 = "ab".repeat(31);
        cases.push(short);
        let mut wrong_pin = base.clone();
        wrong_pin.expected_spki_sha256 = "00".repeat(32);
        cases.push(wrong_pin);

        let mut added = base.clone();
        let mut extra = host.endpoints[0].clone();
        extra.id = "extra".into();
        extra.priority = 1;
        added.expected_endpoints.push(local_endpoint_spec(&extra));
        cases.push(added);
        let mut removed = base.clone();
        removed.expected_endpoints.clear();
        cases.push(removed);
        let mut changed_addr = base.clone();
        changed_addr.expected_endpoints[0].addr = "192.0.2.10:7443".into();
        cases.push(changed_addr);
        let mut changed_priority = base.clone();
        changed_priority.expected_endpoints[0].priority = 7;
        cases.push(changed_priority);
        let mut changed_via = base.clone();
        changed_via.expected_endpoints[0].via_host = Some("other".into());
        cases.push(changed_via);
        let mut changed_bind = base.clone();
        changed_bind.expected_endpoints[0].bind_local_ip = Some("192.0.2.2".into());
        cases.push(changed_bind);

        let mut too_many_expected = base.clone();
        for i in 0..33 {
            too_many_expected
                .expected_endpoints
                .push(LocalEndpointSpec {
                    id: format!("extra-{i}"),
                    priority: i + 1,
                    addr: "192.0.2.10:7443".into(),
                    kind_hint: LocalLinkKind::Wired,
                    via_host: None,
                    bind_local_ip: None,
                });
        }
        cases.push(too_many_expected);
        let mut empty_new = base.clone();
        empty_new.endpoints.clear();
        cases.push(empty_new);
        let mut too_many_new = base.clone();
        for i in 0..33 {
            too_many_new.endpoints.push(LocalEndpointSpec {
                id: format!("new-{i}"),
                priority: i + 1,
                addr: "192.0.2.10:7443".into(),
                kind_hint: LocalLinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            });
        }
        cases.push(too_many_new);
        let mut duplicate_new = base.clone();
        duplicate_new
            .endpoints
            .push(duplicate_new.endpoints[0].clone());
        cases.push(duplicate_new);
        cases.push(put_endpoints_params(&disabled, &disabled.endpoints));
        let mut missing = base.clone();
        missing.id = "missing".into();
        cases.push(missing);

        for params in cases {
            assert!(matches!(
                reg.put_host_endpoints(params).await,
                Err(RegistryError::InvalidParams(_))
            ));
            assert_eq!(std::fs::read(paths.hosts_toml()).unwrap(), disk_before);
            assert_eq!(reg.get_host_config("mac").await.unwrap(), config_before);
        }

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    async fn assert_put_endpoints_probe_race_rejected(mutation: ProbeRaceMutation) {
        let (root, paths) = temp_paths("put-endpoints-race");
        let client_id = Identity::generate().unwrap();
        let (srv_id, _handler, srv) = start_test_server(&client_id, 1).await;
        let mut host = upsert_host(*srv_id.host_id().as_bytes(), Os::Macos);
        host.enabled = true;
        host.endpoints[0].addr = srv.local_addrs()[0];
        let file = HostsFile {
            hosts: vec![host.clone()],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();

        let env = Arc::new(BlockingProbeEnvironment::new());
        let candidate_addr: SocketAddr = "192.0.2.10:17443".parse().unwrap();
        env.inner.set_egress(
            candidate_addr,
            ws_core::channel::Egress::NotReachableFromHere,
        );
        let reg = Arc::new(
            HostRegistry::load_and_start(RegistryConfig {
                paths: paths.clone(),
                identity: client_id,
                env: env.clone(),
                channel_params: ChannelParams::default(),
                capabilities: vec![],
                check_options: CheckOptions::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        let handle = reg.channel_handle("mac").await.unwrap();
        wait_for(|| handle.status().borrow().state == ChannelState::Active).await;

        let disk_before = std::fs::read(paths.hosts_toml()).unwrap();
        let registers_before = env.register_calls.load(Ordering::SeqCst);
        let mut replacement = host.endpoints[0].clone();
        replacement.id = "candidate".into();
        replacement.priority = 0;
        replacement.addr = candidate_addr;
        let params = put_endpoints_params(&host, std::slice::from_ref(&replacement));

        env.arm();
        let task_reg = reg.clone();
        let task = tokio::spawn(async move { task_reg.put_host_endpoints(params).await });
        wait_for(|| env.entered()).await;
        assert_eq!(
            env.register_calls.load(Ordering::SeqCst),
            registers_before,
            "probe must not register temporary bindings"
        );
        {
            let mut st = reg.state.lock().await;
            let target = st.file.hosts.iter_mut().find(|h| h.id == "mac").unwrap();
            match mutation {
                ProbeRaceMutation::Endpoints => {
                    target.endpoints[0].addr = "127.0.0.1:1".parse().unwrap();
                }
                ProbeRaceMutation::Spki => {
                    target.pinned_spki_sha256 = SpkiSha256::from_bytes([7; 32]);
                }
                ProbeRaceMutation::Os => target.os = Os::Linux,
            }
        }
        env.release();
        assert!(matches!(
            task.await.unwrap(),
            Err(RegistryError::InvalidParams(_))
        ));
        assert_eq!(std::fs::read(paths.hosts_toml()).unwrap(), disk_before);
        assert_eq!(
            env.register_calls.load(Ordering::SeqCst),
            registers_before,
            "rejected save must not reconcile or register bindings"
        );

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hosts_put_endpoints_rejects_endpoint_change_during_probe() {
        assert_put_endpoints_probe_race_rejected(ProbeRaceMutation::Endpoints).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hosts_put_endpoints_rejects_identity_change_during_probe() {
        assert_put_endpoints_probe_race_rejected(ProbeRaceMutation::Spki).await;
        assert_put_endpoints_probe_race_rejected(ProbeRaceMutation::Os).await;
    }

    #[tokio::test]
    async fn external_invalid_edit_rolls_back_and_keeps_live_actor_running() {
        let (root, paths) = temp_paths("rollback");
        let client_id = Identity::generate().unwrap();
        let (srv_id, _h, srv) = start_test_server(&client_id, 1).await;

        let valid = HostsFile {
            hosts: vec![HostConfig {
                id: "mac".into(),
                label: "Mac".into(),
                os: Os::Macos,
                enabled: true,
                pinned_spki_sha256: SpkiSha256::from_bytes(*srv_id.host_id().as_bytes()),
                ssh_bootstrap_target: "mac".into(),
                endpoints: vec![EndpointConfig {
                    id: "lan".into(),
                    priority: 1,
                    addr: srv.local_addrs()[0],
                    kind_hint: LinkKind::Wired,
                    via_host: None,
                    bind_local_ip: None,
                }],
                clipboard: Default::default(),
                stream: Default::default(),
            }],
        };
        let valid_toml = valid.to_toml_string().unwrap();
        std::fs::write(paths.hosts_toml(), &valid_toml).unwrap();

        let (notify_tx, mut notify_rx) = mpsc::channel(16);
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: client_id,
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: Some(notify_tx),
        })
        .await
        .unwrap();

        let handle = reg.channel_handle("mac").await.unwrap();
        wait_for(|| handle.status().borrow().state == ChannelState::Active).await;
        let accepted_before = srv.stats().connections_accepted;

        // 模拟外部编辑器把 hosts.toml 改坏（含未知字段与非法 port=0）。
        std::fs::write(
            paths.hosts_toml(),
            "[[hosts]]\nid = \"mac\"\nunknown_field = true\n",
        )
        .unwrap();

        let outcome = reg.reload_from_disk().await;
        assert!(
            matches!(
                outcome,
                ReloadOutcome::RolledBack {
                    disk_restored: true,
                    ..
                }
            ),
            "expected RolledBack with disk_restored=true, got {outcome:?}"
        );

        // 磁盘文件必须已回滚回合法配置，且原在线 Host Actor 未被中断。
        let restored = std::fs::read_to_string(paths.hosts_toml()).unwrap();
        assert_eq!(HostsFile::from_toml_str(&restored).unwrap(), valid);
        assert_eq!(handle.status().borrow().state, ChannelState::Active);
        assert_eq!(srv.stats().connections_accepted, accepted_before);

        // 必须发出 ConfigRollbackAlert 通知。
        let mut saw_alert = false;
        while let Ok(n) = notify_rx.try_recv() {
            if matches!(n, RegistryNotification::ConfigRollbackAlert { .. }) {
                saw_alert = true;
            }
        }
        assert!(saw_alert, "expected ConfigRollbackAlert notification");

        reg.shutdown().await;
        srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn via_host_down_propagates_and_hosts_remove_enforces_dependency_and_disarms_lease() {
        let (root, paths) = temp_paths("via");
        let client_id = Identity::generate().unwrap();
        let (mac_id, mac_handler, mac_srv) = start_test_server(&client_id, 1).await;
        let (arch_id, _arch_handler, arch_srv) = start_test_server(&client_id, 2).await;

        let file = HostsFile {
            hosts: vec![
                HostConfig {
                    id: "mac".into(),
                    label: "Mac".into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: SpkiSha256::from_bytes(*mac_id.host_id().as_bytes()),
                    ssh_bootstrap_target: "mac".into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 1,
                        addr: mac_srv.local_addrs()[0],
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: Default::default(),
                    stream: Default::default(),
                },
                HostConfig {
                    id: "arch".into(),
                    label: "Arch".into(),
                    os: Os::Linux,
                    enabled: true,
                    pinned_spki_sha256: SpkiSha256::from_bytes(*arch_id.host_id().as_bytes()),
                    ssh_bootstrap_target: "130".into(),
                    endpoints: vec![
                        EndpointConfig {
                            id: "tb".into(),
                            priority: 1,
                            addr: arch_srv.local_addrs()[0],
                            kind_hint: LinkKind::Usb4Tb,
                            via_host: Some("mac".into()),
                            bind_local_ip: None,
                        },
                        EndpointConfig {
                            id: "lan".into(),
                            priority: 2,
                            addr: arch_srv.local_addrs()[1],
                            kind_hint: LinkKind::Wifi,
                            via_host: None,
                            bind_local_ip: None,
                        },
                    ],
                    clipboard: Default::default(),
                    stream: Default::default(),
                },
            ],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();

        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: client_id,
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams {
                probe_interval: Duration::from_millis(80),
                promote_k: 2,
                promote_cooldown: Duration::from_millis(100),
                connect_stagger: Duration::from_millis(40),
                ..ChannelParams::default()
            },
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();

        let mac_h = reg.channel_handle("mac").await.unwrap();
        let arch_h = reg.channel_handle("arch").await.unwrap();
        wait_for(|| mac_h.status().borrow().state == ChannelState::Active).await;
        wait_for(|| {
            let st = arch_h.status();
            let st = st.borrow();
            st.active_endpoint_id() == Some("tb") && st.standby_endpoint_id() == Some("lan")
        })
        .await;
        wait_for(|| !mac_handler.lease_ttls.lock().unwrap().is_empty()).await;

        // 1. arch 依赖 mac 时，直接 remove mac 必须被 Schema 校验拒绝。
        assert!(matches!(
            reg.remove_host(LocalHostsRemoveParams {
                id: "mac".into(),
                confirm_streaming: None,
            })
            .await,
            Err(RegistryError::InvalidParams(_))
        ));

        // 2. 停用 mac：mac Actor 优雅关闭（发 LeaseDisarm），via_host 联动立刻把 arch 切至 lan！
        reg.put_host(LocalHostsPutParams {
            id: "mac".into(),
            label: None,
            enabled: Some(false),
            endpoints: vec![LocalEndpointSpec {
                id: "lan".into(),
                priority: 1,
                addr: mac_srv.local_addrs()[0].to_string(),
                kind_hint: LocalLinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            }],
        })
        .await
        .expect("disable mac");

        wait_for(|| {
            let st = arch_h.status();
            let st = st.borrow();
            st.active_endpoint_id() == Some("lan") && st.endpoints[0].blocked_by_dependency
        })
        .await;
        wait_for(|| {
            mac_handler
                .lease_ttls
                .lock()
                .unwrap()
                .contains(&Duration::ZERO)
        })
        .await;

        // 3. 移除 arch 后，再移除 mac 均成功落盘且无连接残留。
        assert!(
            reg.remove_host(LocalHostsRemoveParams {
                id: "arch".into(),
                confirm_streaming: None,
            })
            .await
            .unwrap()
            .removed
        );
        assert!(
            reg.remove_host(LocalHostsRemoveParams {
                id: "mac".into(),
                confirm_streaming: None,
            })
            .await
            .unwrap()
            .removed
        );
        assert!(reg.list_hosts().await.hosts.is_empty());
        wait_for(|| {
            mac_srv.stats().live_connections == 0 && arch_srv.stats().live_connections == 0
        })
        .await;

        reg.shutdown().await;
        mac_srv.shutdown().await;
        arch_srv.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rollback_after_two_puts_restores_v2_not_stale_v1_backup() {
        let root = std::env::temp_dir().join(format!(
            "wsh-reg-r2-1-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let identity = Identity::generate().unwrap();
        let env = Arc::new(ManualEnvironment::new());
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity,
            env,
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions {
                connect_timeout: Duration::from_millis(50),
                ..CheckOptions::default()
            },
            self_write_suppressor: Some(SelfWriteSuppressor::default()),
            notifications: None,
        })
        .await
        .unwrap();

        reg.upsert_trusted_host(HostConfig {
            id: "mac".into(),
            label: "Mac v0".into(),
            os: ws_proto::config::hosts::Os::Macos,
            enabled: false,
            pinned_spki_sha256: "44".repeat(32).parse().unwrap(),
            ssh_bootstrap_target: "mac".into(),
            endpoints: vec![EndpointConfig {
                id: "lan".into(),
                priority: 1,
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

        // 写 v1，再写 v2（此时磁盘 .bak = v1，hosts.toml = v2，内存 last_good_toml = v2）。
        for (label, port) in [("Mac v1", 19992), ("Mac v2", 19993)] {
            reg.put_host(LocalHostsPutParams {
                id: "mac".into(),
                label: Some(label.into()),
                enabled: Some(false),
                endpoints: vec![LocalEndpointSpec {
                    id: "lan".into(),
                    priority: 1,
                    addr: format!("127.0.0.1:{port}"),
                    kind_hint: LocalLinkKind::Wired,
                    via_host: None,
                    bind_local_ip: None,
                }],
            })
            .await
            .unwrap();
        }

        // 外部破坏 hosts.toml 并触发 reload_from_disk。
        std::fs::write(paths.hosts_toml(), "[[hosts\nbroken syntax").unwrap();
        let outcome = reg.reload_from_disk().await;
        assert!(matches!(
            outcome,
            ReloadOutcome::RolledBack {
                disk_restored: true,
                ..
            }
        ));

        let restored_raw = std::fs::read_to_string(paths.hosts_toml()).unwrap();
        let restored = HostsFile::from_toml_str(&restored_raw).unwrap();
        assert_eq!(restored.hosts.len(), 1);
        assert_eq!(
            restored.hosts[0].label, "Mac v2",
            "rollback must restore authoritative v2 snapshot instead of stale v1 .bak"
        );
        assert_eq!(restored.hosts[0].endpoints[0].addr.port(), 19993);

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    fn upsert_host(spki: [u8; 32], os: Os) -> HostConfig {
        HostConfig {
            id: "mac".into(),
            label: "Mac".into(),
            os,
            enabled: false,
            pinned_spki_sha256: SpkiSha256::from_bytes(spki),
            ssh_bootstrap_target: "mac".into(),
            endpoints: vec![EndpointConfig {
                id: "lan".into(),
                priority: 1,
                addr: "127.0.0.1:19991".parse().unwrap(),
                kind_hint: LinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            }],
            clipboard: Default::default(),
            stream: Default::default(),
        }
    }

    fn local_endpoint_spec(ep: &EndpointConfig) -> LocalEndpointSpec {
        LocalEndpointSpec {
            id: ep.id.clone(),
            priority: ep.priority,
            addr: ep.addr.to_string(),
            kind_hint: LocalLinkKind::from(ep.kind_hint),
            via_host: ep.via_host.clone(),
            bind_local_ip: ep.bind_local_ip.map(|ip| ip.to_string()),
        }
    }

    fn put_endpoints_params(
        host: &HostConfig,
        endpoints: &[EndpointConfig],
    ) -> LocalHostsPutEndpointsParams {
        LocalHostsPutEndpointsParams {
            id: host.id.clone(),
            expected_spki_sha256: host.pinned_spki_sha256.to_string(),
            expected_endpoints: host.endpoints.iter().map(local_endpoint_spec).collect(),
            endpoints: endpoints.iter().map(local_endpoint_spec).collect(),
        }
    }

    #[tokio::test]
    async fn upsert_preserves_clipboard_only_for_same_mac_spki() {
        let (root, paths) = temp_paths("clipboard-preserve");
        let spki = [7; 32];
        let mut initial = upsert_host(spki, Os::Macos);
        initial.clipboard = HostClipboardConfig {
            enabled: true,
            text: false,
            image: true,
            auto_fetch_files: false,
            auto_fetch_max_bytes: 8_388_608,
        };
        let file = HostsFile {
            hosts: vec![initial],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: Identity::generate().unwrap(),
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();

        reg.upsert_trusted_host(upsert_host(spki, Os::Macos))
            .await
            .unwrap();
        let stored =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        assert_eq!(
            stored.hosts[0].clipboard,
            HostClipboardConfig {
                enabled: true,
                text: false,
                image: true,
                auto_fetch_files: false,
                auto_fetch_max_bytes: 8_388_608,
            }
        );

        reg.upsert_trusted_host(upsert_host([8; 32], Os::Macos))
            .await
            .unwrap();
        let stored =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        assert_eq!(stored.hosts[0].clipboard, HostClipboardConfig::default());

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    fn clipboard_test_host() -> HostConfig {
        let mut host = upsert_host([7; 32], Os::Macos);
        host.clipboard = HostClipboardConfig {
            enabled: true,
            text: true,
            image: true,
            auto_fetch_files: false,
            auto_fetch_max_bytes: 8_388_608,
        };
        host
    }

    async fn clipboard_test_registry(tag: &str) -> (std::path::PathBuf, AgentPaths, HostRegistry) {
        let (root, paths) = temp_paths(tag);
        let file = HostsFile {
            hosts: vec![clipboard_test_host()],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: Identity::generate().unwrap(),
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();
        (root, paths, reg)
    }

    #[tokio::test]
    async fn cpace_pair_upsert_persists_merges_and_rejects_identity_conflicts() {
        let (root, paths) = temp_paths("cpace-pair");
        std::fs::write(
            paths.hosts_toml(),
            HostsFile { hosts: Vec::new() }.to_toml_string().unwrap(),
        )
        .unwrap();
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: Identity::generate().unwrap(),
            env: Arc::new(ManualEnvironment::new()),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();
        let spki = SpkiSha256::from_bytes([0x11u8; 32]);
        let candidate = HostConfig {
            id: "host-1111111111111111".into(),
            label: "Mac mini".into(),
            os: Os::Macos,
            enabled: true,
            pinned_spki_sha256: spki,
            ssh_bootstrap_target: String::new(),
            endpoints: vec![EndpointConfig {
                id: "lan".into(),
                priority: 1,
                addr: "192.168.1.2:7443".parse().unwrap(),
                kind_hint: LinkKind::Wired,
                via_host: None,
                bind_local_ip: None,
            }],
            clipboard: Default::default(),
            stream: Default::default(),
        };
        let (host, added) = reg
            .upsert_paired_host(Some("mac-mini".into()), candidate.clone())
            .await
            .unwrap();
        assert!(added);
        assert_eq!(host.id, "mac-mini");
        let disk = HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
            .unwrap();
        assert_eq!(disk.hosts.len(), 1);
        assert_eq!(disk.hosts[0].pinned_spki_sha256, spki);

        let mut merge = candidate;
        merge.id = "host-1111111111111111".into();
        merge.label = "Mac mini M4".into();
        merge.endpoints.push(EndpointConfig {
            id: "tb".into(),
            priority: 2,
            addr: "10.0.0.2:7443".parse().unwrap(),
            kind_hint: LinkKind::Usb4Tb,
            via_host: None,
            bind_local_ip: None,
        });
        let (host, added) = reg.upsert_paired_host(None, merge).await.unwrap();
        assert!(!added);
        assert_eq!(host.id, "mac-mini");
        assert_eq!(host.label, "Mac mini M4");
        assert_eq!(host.endpoints.len(), 2);
        assert_eq!(host.endpoints[0].kind_hint, LocalLinkKind::Usb4Tb);
        assert_eq!(host.endpoints[1].kind_hint, LocalLinkKind::Wired);

        let mut conflict = reg.get_host_config("mac-mini").await.unwrap();
        conflict.label = "wrong id".into();
        assert!(matches!(
            reg.upsert_paired_host(Some("other".into()), conflict.clone())
                .await,
            Err(RegistryError::InvalidParams(_))
        ));
        conflict.id = "mac-mini".into();
        conflict.pinned_spki_sha256 = SpkiSha256::from_bytes([0x22u8; 32]);
        assert!(matches!(
            reg.upsert_paired_host(None, conflict).await,
            Err(RegistryError::InvalidParams(_))
        ));
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn clipboard_auto_fetch_files_rejects_linux_without_writing() {
        let (root, paths, reg) = clipboard_test_registry("linux-auto-fetch").await;
        let mut host = reg.get_host_config("mac").await.unwrap();
        host.os = Os::Linux;
        host.clipboard = Default::default();
        reg.upsert_trusted_host(host).await.unwrap();
        let before = std::fs::read(paths.hosts_toml()).unwrap();
        let result = reg
            .set_clipboard(LocalClipboardSettingsParams {
                host_id: "mac".into(),
                enabled: None,
                text: None,
                image: None,
                auto_fetch_files: Some(true),
            })
            .await;
        assert!(matches!(result, Err(RegistryError::InvalidParams(_))));
        assert_eq!(std::fs::read(paths.hosts_toml()).unwrap(), before);
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn candidate_probe_is_read_only_and_identity_bound() {
        let (root, paths) = temp_paths("candidate-probe");
        let mut host = clipboard_test_host();
        host.enabled = true;
        let file = HostsFile { hosts: vec![host] };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let env = ManualEnvironment::new();
        env.set_egress(
            "192.0.2.3:17443".parse().unwrap(),
            ws_core::channel::Egress::NotReachableFromHere,
        );
        env.set_egress(
            "127.0.0.1:19991".parse().unwrap(),
            ws_core::channel::Egress::NotReachableFromHere,
        );
        let reg = HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: Identity::generate().unwrap(),
            env: Arc::new(env),
            channel_params: ChannelParams::default(),
            capabilities: vec![],
            check_options: CheckOptions::default(),
            self_write_suppressor: None,
            notifications: None,
        })
        .await
        .unwrap();
        let disk_before = std::fs::read(paths.hosts_toml()).unwrap();
        let config_before = reg.get_host_config("mac").await.unwrap();
        let spec = LocalEndpointSpec {
            id: "candidate".into(),
            priority: 1,
            addr: "192.0.2.3:17443".into(),
            kind_hint: LocalLinkKind::Wired,
            via_host: None,
            bind_local_ip: Some("192.0.2.2".into()),
        };

        let res = reg
            .check_candidate_endpoints("mac", std::slice::from_ref(&spec))
            .await
            .unwrap();
        assert_eq!(res.candidate_checked, Some(true));
        assert_eq!(res.results.len(), 1);
        assert_eq!(res.results[0].host_id, "mac");
        assert_eq!(res.results[0].endpoints.len(), 1);
        assert_eq!(res.results[0].endpoints[0].endpoint_id, "candidate");
        assert_eq!(
            res.results[0].endpoints[0].status,
            ws_proto::local::LocalCheckStatus::NotReachableFromHere
        );
        assert_eq!(std::fs::read(paths.hosts_toml()).unwrap(), disk_before);
        assert_eq!(reg.get_host_config("mac").await.unwrap(), config_before);

        assert!(matches!(
            reg.check_candidate_endpoints("mac", &[]).await,
            Err(RegistryError::InvalidParams(_))
        ));
        let cycle = LocalEndpointSpec {
            via_host: Some("mac".into()),
            ..spec.clone()
        };
        assert!(matches!(
            reg.check_candidate_endpoints("mac", &[cycle]).await,
            Err(RegistryError::InvalidParams(_))
        ));
        assert!(matches!(
            reg.check_candidate_endpoints("missing", &[spec]).await,
            Err(RegistryError::InvalidParams(_))
        ));
        assert_eq!(std::fs::read(paths.hosts_toml()).unwrap(), disk_before);
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    async fn lease_of(reg: &HostRegistry, host_id: &str) -> ClipboardLease {
        reg.clipboard_hosts()
            .await
            .into_iter()
            .find(|(h, _, _)| h.id == host_id)
            .map(|(_, _, l)| l)
            .expect("lease present")
    }

    #[tokio::test]
    async fn host_revisions_ignore_clipboard_and_track_only_current_hosts() {
        let (root, paths, reg) = clipboard_test_registry("revision-bounded").await;
        let initial_revision = reg
            .state
            .lock()
            .await
            .host_revisions
            .get("mac")
            .copied()
            .unwrap();

        reg.set_clipboard(LocalClipboardSettingsParams {
            host_id: "mac".into(),
            enabled: None,
            text: None,
            image: Some(false),
            auto_fetch_files: None,
        })
        .await
        .unwrap();
        assert_eq!(
            reg.state
                .lock()
                .await
                .host_revisions
                .get("mac")
                .copied()
                .unwrap(),
            initial_revision,
            "pure clipboard settings must not invalidate Hosts/Channels commits"
        );

        for index in 0..16u8 {
            let mut host = upsert_host([index; 32], Os::Linux);
            host.id = format!("host-{index}");
            let file = HostsFile { hosts: vec![host] };
            std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
            assert!(matches!(
                reg.reload_from_disk().await,
                ReloadOutcome::Applied { .. }
            ));
            let st = reg.state.lock().await;
            assert_eq!(st.host_revisions.len(), st.file.hosts.len());
            assert!(!st.host_revisions.contains_key("mac"));
        }
        std::fs::write(
            paths.hosts_toml(),
            HostsFile { hosts: vec![] }.to_toml_string().unwrap(),
        )
        .unwrap();
        assert!(matches!(
            reg.reload_from_disk().await,
            ReloadOutcome::Applied { .. }
        ));
        assert!(reg.state.lock().await.host_revisions.is_empty());

        let file = HostsFile {
            hosts: vec![clipboard_test_host()],
        };
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        assert!(matches!(
            reg.reload_from_disk().await,
            ReloadOutcome::Applied { .. }
        ));
        let st = reg.state.lock().await;
        assert_eq!(st.host_revisions.len(), st.file.hosts.len());
        assert!(
            st.host_revisions.get("mac").copied().unwrap() > initial_revision,
            "recreated host id must receive a fresh monotonic revision"
        );
        drop(st);
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_lease_invalidated_on_settings_toggle() {
        let (root, _paths, reg) = clipboard_test_registry("lease-toggle").await;
        let before = lease_of(&reg, "mac").await;
        assert!(before.live());
        reg.set_clipboard(LocalClipboardSettingsParams {
            host_id: "mac".into(),
            enabled: None,
            text: Some(false),
            image: None,
            auto_fetch_files: None,
        })
        .await
        .unwrap();
        assert!(!before.live(), "text off must invalidate prior lease");
        let after = lease_of(&reg, "mac").await;
        assert!(after.live(), "retained actor must receive a fresh lease");
        assert!(!before.same(&after));
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_lease_invalidated_on_external_reload_and_removal() {
        let (root, paths, reg) = clipboard_test_registry("lease-reload").await;
        let before = lease_of(&reg, "mac").await;
        // 外部编辑：关闭 image（有效 hello 可能仍开）后触发 reload。
        let mut file =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        file.hosts[0].clipboard.image = false;
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let outcome = reg.reload_from_disk().await;
        assert!(matches!(outcome, ReloadOutcome::Applied { .. }));
        assert!(
            !before.live(),
            "external reload clipboard change must invalidate"
        );
        let mid = lease_of(&reg, "mac").await;
        assert!(mid.live());

        // 主机移除：租约失效且无新租约。
        let id_change = lease_of(&reg, "mac").await;
        reg.remove_host(LocalHostsRemoveParams {
            id: "mac".into(),
            confirm_streaming: None,
        })
        .await
        .unwrap();
        assert!(!id_change.live(), "host removal must invalidate lease");
        assert!(
            reg.clipboard_hosts()
                .await
                .into_iter()
                .all(|(h, _, _)| h.id != "mac"),
            "removed host must vanish from clipboard_hosts"
        );
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_lease_survives_pure_label_change() {
        let (root, paths, reg) = clipboard_test_registry("lease-label").await;
        let before = lease_of(&reg, "mac").await;
        // 纯 label 变更（无剪贴板 / os / enabled / spki 变化）：租约保留。
        let mut file =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        file.hosts[0].label = "renamed".into();
        std::fs::write(paths.hosts_toml(), file.to_toml_string().unwrap()).unwrap();
        let outcome = reg.reload_from_disk().await;
        assert!(matches!(outcome, ReloadOutcome::Applied { .. }));
        assert!(
            before.live(),
            "pure metadata change must not invalidate lease"
        );
        let after = lease_of(&reg, "mac").await;
        assert!(before.same(&after));
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clipboard_settings_serde_roundtrip_post_disable() {
        let (root, paths, reg) = clipboard_test_registry("lease-serde").await;
        reg.set_clipboard(LocalClipboardSettingsParams {
            host_id: "mac".into(),
            enabled: Some(false),
            text: None,
            image: None,
            auto_fetch_files: None,
        })
        .await
        .unwrap();
        let stored =
            HostsFile::from_toml_str(&std::fs::read_to_string(paths.hosts_toml()).unwrap())
                .unwrap();
        assert!(!stored.hosts[0].clipboard.enabled);
        assert!(stored.hosts[0].clipboard.text);
        assert!(stored.hosts[0].clipboard.image);
        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
