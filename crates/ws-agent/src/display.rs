//! 跨端显示器协调器：统一 owner 推导（`active_only`）、`expected_owner` SPKI CAS、
//! `switch_cooldown_s` 冷却与 `<= 3s` 切后回读确认（E13 / PR #3 / 02 § 3.2）。
//!
//! 关键不变量：
//! 1. **只信 `active_only`**：`vcp_readback = unreliable` 的输入口绝不参与 owner 推导；
//!    多个 `active_only` 同时声称活跃（冲突）或全部失败时，owner 记为未知（`None`），绝不盲猜。
//! 2. **SPKI CAS 护栏**：发往远端 `ws-daemon` 的 `display.set_vcp` 始终携带当前推导 owner 的
//!    64 位小写 hex SPKI `host_id` 作为 `expected_owner`，并遵循 `switch_cooldown_s` 冷却。
//! 3. **写入成功 ≠ 确认生效**：切换写入后在 `<= 3s` 确认窗口内经 `active_only` 读回校验目标输入，
//!    未在窗口内读回确认时明确返回 `confirmed = false`。

use crate::registry::HostRegistry;
use crate::win32::ddc::{
    Win32DdcError, Win32Display, list_displays as win32_list_displays, read_vcp, write_vcp,
};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::Mutex as TokioMutex;
use ws_core::client::CallError;
use ws_proto::config::displays::{
    DisplaysFile, HpdOnSwitchAway, InputConfig, MonitorConfig, VcpReadback,
};
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{
    LocalDisplayEnsureCaptureTargetParams, LocalDisplayInput, LocalDisplayListResult,
    LocalDisplayReadVcpParams, LocalDisplaySetVcpParams, LocalDisplaySetVcpResult,
    LocalDisplayState, LocalOwnerConfidence, LocalVcpReadback, SnapshotDisplays,
};
use ws_proto::wire::ids::EdidHash;
use ws_proto::wire::rpc::{
    CaptureTarget, DEFAULT_SWITCH_COOLDOWN_S, Delivery, DisplayInfo, DisplayListParams,
    EnsureCaptureTargetParams, EnsureCaptureTargetResult, ReadVcpParams, RpcCall, RpcResult,
    SetVcpParams, VcpValue,
};

/// Windows 主控端在 `displays.toml` 与 `ws-local` 中使用的固定主机标识。
pub const MASTER_HOST_ID: &str = "master-windows";
/// 标准 DDC/CI 输入源选择 VCP 码。
pub const VCP_INPUT_SELECT: u8 = 0x60;
/// 切换后 `active_only` 读回确认窗口上限（3 s）。
pub const DEFAULT_CONFIRM_WINDOW: Duration = Duration::from_secs(3);
/// 确认窗口内的探测步进间隔（仅在主动切换期间运行，最长 3 s，非空闲轮询）。
pub const DEFAULT_CONFIRM_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// 显示器协调器错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DisplayError {
    /// 找不到目标主机或显示器。
    #[error("display or monitor not found: {0}")]
    NotFound(String),
    /// 参数不合法。
    #[error("invalid display params: {0}")]
    InvalidParams(String),
    /// 当前视频源 owner 与期望不符或未知，拒绝盲写（CAS 护栏）。
    #[error("CAS mismatch: {0}")]
    CasMismatch(String),
    /// 显示器切换冷却期尚未结束。
    #[error("display switch cooldown active")]
    CooldownActive,
    /// 对端或本地显示器不支持该操作 / 非当前视频源。
    #[error("display operation not supported: {0}")]
    NotSupported(String),
    /// 远端或本地通信/调用失败。
    #[error("display RPC/DDC failed: {0}")]
    Remote(String),
}

impl DisplayError {
    /// 映射为协议错误码。
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::NotFound(_) | Self::InvalidParams(_) => ErrorCode::InvalidParams,
            Self::CasMismatch(_) => ErrorCode::CasMismatch,
            Self::CooldownActive => ErrorCode::CooldownActive,
            Self::NotSupported(_) => ErrorCode::NotSupported,
            Self::Remote(_) => ErrorCode::Internal,
        }
    }
}

/// 统一推导出的显示器当前视频源 owner。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DerivedOwner {
    /// 已推导出明确 owner。
    Known {
        /// 配置主机 id（`"master-windows"` 或 `hosts.toml` 主机 id）。
        config_host_id: String,
        /// 对应主机的 64 位小写 hex SPKI `host_id`（用于线协议 `expected_owner`）。
        spki_host_id: String,
        /// 推导置信度。
        confidence: LocalOwnerConfidence,
        /// 若经 `active_only` 读回确认，记录读到的 VCP 值。
        readback_value: Option<u16>,
    },
    /// 当前无法安全确认 owner（无 `active_only` 确认，或存在冲突）。
    Unknown,
}

/// Windows 本机 DDC 后端抽象（默认走 `win32::ddc`，单测可注入 mock）。
pub trait LocalDdcBackend: Send + Sync {
    /// 枚举本机显示器。
    fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError>;
    /// 读取本机指定 `edid_hash` 的 VCP 值。
    fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<(u16, u16), Win32DdcError>;
    /// 写入本机指定 `edid_hash` 的 VCP 值。
    fn set_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), Win32DdcError>;
}

/// 真实 Windows `dxva2` DDC 后端实现。
#[derive(Default)]
pub struct Win32DdcBackend;

impl LocalDdcBackend for Win32DdcBackend {
    fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
        win32_list_displays()
    }

    fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<(u16, u16), Win32DdcError> {
        read_vcp(edid_hash, code)
    }

    fn set_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), Win32DdcError> {
        write_vcp(edid_hash, code, value)
    }
}

/// 异步 Future 别名。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 远端主机显示器 RPC 后端抽象（默认走 [`HostRegistry`]，单测可注入 mock）。
pub trait RemoteDisplayBackend: Send + Sync {
    /// 返回所有已配置的远端主机 id 列表。
    fn known_hosts(&self) -> BoxFuture<'_, Vec<String>>;
    /// 返回指定配置主机 id 对应的 64 位小写 hex SPKI `host_id`。
    fn host_spki(&self, host_id: &str) -> BoxFuture<'_, Option<String>>;
    /// 调用远端 `display.list`。
    fn list_displays(&self, host_id: &str)
    -> BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>>;
    /// 调用远端 `display.read_vcp`。
    fn read_vcp(
        &self,
        host_id: &str,
        edid_hash: &str,
        code: u8,
    ) -> BoxFuture<'_, Result<VcpValue, DisplayError>>;
    /// 调用远端 `display.set_vcp`。
    fn set_vcp(
        &self,
        host_id: &str,
        params: SetVcpParams,
    ) -> BoxFuture<'_, Result<(), DisplayError>>;
    /// 调用远端 `display.ensure_capture_target`。
    fn ensure_capture_target(
        &self,
        host_id: &str,
        target: CaptureTarget,
    ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>>;
}

/// 基于 [`HostRegistry`] 的真实远端显示器 RPC 后端。
pub struct RegistryRemoteDisplay {
    registry: Arc<HostRegistry>,
}

impl RegistryRemoteDisplay {
    /// 创建基于主机注册表的远端显示后端。
    pub fn new(registry: Arc<HostRegistry>) -> Self {
        Self { registry }
    }
}

fn map_call_error(err: CallError) -> DisplayError {
    match err {
        CallError::Remote(w) => match w.code {
            ErrorCode::CasMismatch => DisplayError::CasMismatch(w.message),
            ErrorCode::CooldownActive => DisplayError::CooldownActive,
            ErrorCode::NotSupported => DisplayError::NotSupported(w.message),
            ErrorCode::InvalidParams => DisplayError::InvalidParams(w.message),
            _ => DisplayError::Remote(format!("{:?}: {}", w.code, w.message)),
        },
        other => DisplayError::Remote(other.to_string()),
    }
}

impl RemoteDisplayBackend for RegistryRemoteDisplay {
    fn known_hosts(&self) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            self.registry
                .list_hosts()
                .await
                .hosts
                .into_iter()
                .filter(|h| h.enabled)
                .map(|h| h.id)
                .collect()
        })
    }

    fn host_spki(&self, host_id: &str) -> BoxFuture<'_, Option<String>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            self.registry
                .get_host_config(&host_id)
                .await
                .map(|h| h.pinned_spki_sha256.to_string())
        })
    }

    fn list_displays(
        &self,
        host_id: &str,
    ) -> BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&host_id)
                .await
                .ok_or_else(|| DisplayError::NotFound(format!("host '{host_id}' unavailable")))?;
            let res = handle
                .call(
                    RpcCall::DisplayList(DisplayListParams {}),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::DisplayList(list) => Ok(list.displays),
                other => Err(DisplayError::Remote(format!(
                    "unexpected RPC result: {other:?}"
                ))),
            }
        })
    }

    fn read_vcp(
        &self,
        host_id: &str,
        edid_hash: &str,
        code: u8,
    ) -> BoxFuture<'_, Result<VcpValue, DisplayError>> {
        let host_id = host_id.to_owned();
        let edid_hash = edid_hash.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&host_id)
                .await
                .ok_or_else(|| DisplayError::NotFound(format!("host '{host_id}' unavailable")))?;
            let res = handle
                .call(
                    RpcCall::DisplayReadVcp(ReadVcpParams {
                        edid_hash: EdidHash::from(edid_hash),
                        code,
                    }),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::DisplayReadVcp(val) => Ok(val),
                other => Err(DisplayError::Remote(format!(
                    "unexpected RPC result: {other:?}"
                ))),
            }
        })
    }

    fn set_vcp(
        &self,
        host_id: &str,
        params: SetVcpParams,
    ) -> BoxFuture<'_, Result<(), DisplayError>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&host_id)
                .await
                .ok_or_else(|| DisplayError::NotFound(format!("host '{host_id}' unavailable")))?;
            let res = handle
                .call(RpcCall::DisplaySetVcp(params), Delivery::AtLeastOnce)
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::DisplaySetVcp(_) => Ok(()),
                other => Err(DisplayError::Remote(format!(
                    "unexpected RPC result: {other:?}"
                ))),
            }
        })
    }

    fn ensure_capture_target(
        &self,
        host_id: &str,
        target: CaptureTarget,
    ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&host_id)
                .await
                .ok_or_else(|| DisplayError::NotFound(format!("host '{host_id}' unavailable")))?;
            let res = handle
                .call(
                    RpcCall::DisplayEnsureCaptureTarget(EnsureCaptureTargetParams { target }),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::DisplayEnsureCaptureTarget(out) => Ok(out),
                other => Err(DisplayError::Remote(format!(
                    "unexpected RPC result: {other:?}"
                ))),
            }
        })
    }
}

/// 显示器协调器配置。
#[derive(Clone, Debug)]
pub struct DisplayCoordinatorConfig {
    /// 主控端本机的 64 位小写 hex SPKI `host_id`。
    pub master_spki_hex: String,
    /// `displays.toml` 内容。
    pub displays: DisplaysFile,
    /// 切换后 `active_only` 回读确认窗口上限（默认 3 s）。
    pub confirm_window: Duration,
    /// 确认窗口内回读重试间隔（默认 250 ms）。
    pub confirm_poll_interval: Duration,
}

impl DisplayCoordinatorConfig {
    /// 使用默认 3 s 确认窗口构造配置。
    pub fn new(master_spki_hex: String, displays: DisplaysFile) -> Self {
        Self {
            master_spki_hex,
            displays,
            confirm_window: DEFAULT_CONFIRM_WINDOW,
            confirm_poll_interval: DEFAULT_CONFIRM_POLL_INTERVAL,
        }
    }
}

struct CoordinatorState {
    displays: DisplaysFile,
    last_switch_at: HashMap<String, Instant>,
    cached_owners: HashMap<String, DerivedOwner>,
}

/// 显示器刷新结果及本次成功观测到的主机集合。
#[derive(Clone, Debug, Default)]
pub struct DisplayRefresh {
    /// 本次刷新派生出的本机与远端显示器状态。
    pub displays: Vec<LocalDisplayState>,
    /// 本次确实完成枚举的主机；空显示器列表的成功观测也包含在内。
    pub observed_hosts: Vec<String>,
}

/// 跨端显示器协调器。
pub struct DisplayCoordinator {
    master_spki_hex: String,
    confirm_window: Duration,
    confirm_poll_interval: Duration,
    local: Arc<dyn LocalDdcBackend>,
    remote: Arc<dyn RemoteDisplayBackend>,
    state: TokioMutex<CoordinatorState>,
}

impl DisplayCoordinator {
    /// 创建显示器协调器。
    pub fn new(
        cfg: DisplayCoordinatorConfig,
        local: Arc<dyn LocalDdcBackend>,
        remote: Arc<dyn RemoteDisplayBackend>,
    ) -> Self {
        Self {
            master_spki_hex: cfg.master_spki_hex,
            confirm_window: cfg.confirm_window,
            confirm_poll_interval: cfg.confirm_poll_interval,
            local,
            remote,
            state: TokioMutex::new(CoordinatorState {
                displays: cfg.displays,
                last_switch_at: HashMap::new(),
                cached_owners: HashMap::new(),
            }),
        }
    }

    /// 热更新 `displays.toml` 配置。
    pub async fn update_config(&self, displays: DisplaysFile) {
        let mut st = self.state.lock().await;
        st.displays = displays;
        st.cached_owners.clear();
    }

    /// 远端 `display_changed` 到达时失效与该主机相关的 owner 缓存。
    pub async fn invalidate_host_cache(&self, host_id: &str) {
        let mut st = self.state.lock().await;
        let affected_edids: Vec<String> = st
            .displays
            .monitors
            .iter()
            .filter(|m| m.inputs.iter().any(|i| i.host_id == host_id))
            .map(|m| m.edid_hash.as_str().to_owned())
            .collect();
        for edid in affected_edids {
            st.cached_owners.remove(&edid);
        }
        st.cached_owners.retain(|_, owner| {
            !matches!(
                owner,
                DerivedOwner::Known {
                    config_host_id, ..
                } if config_host_id == host_id
            )
        });
    }

    /// 远端 `owner_changed` 到达时失效指定显示器的 owner 缓存。
    pub async fn invalidate_edid_cache(&self, edid_hash: &str) {
        self.state.lock().await.cached_owners.remove(edid_hash);
    }

    /// D1 辅助：判断该主机在 `displays.toml` 中是否配置了 `hpd_on_switch_away = "dropped"` 的输入口。
    ///
    /// 仅在返回 `true` 时 Mac 串流采集才启用虚拟屏；默认（`false`）采集物理屏。
    pub async fn requires_virtual_capture(&self, host_id: &str) -> bool {
        let st = self.state.lock().await;
        st.displays.monitors.iter().any(|m| {
            m.inputs
                .iter()
                .any(|i| i.host_id == host_id && i.hpd_on_switch_away == HpdOnSwitchAway::Dropped)
        })
    }

    /// 返回指定 `edid_hash` 当前缓存的视频源配置主机 id（如 `"master-windows"` 或 `"mac-mini-m4"`）。
    pub async fn cached_owner_config_host_id(&self, edid_hash: &str) -> Option<String> {
        let st = self.state.lock().await;
        match st.cached_owners.get(edid_hash) {
            Some(DerivedOwner::Known { config_host_id, .. }) => Some(config_host_id.clone()),
            _ => None,
        }
    }

    /// 返回策略编辑器使用的已配置显示器与输入主机表。
    pub async fn configured_monitor_inputs(&self) -> Vec<(String, Vec<String>)> {
        let st = self.state.lock().await;
        st.displays
            .monitors
            .iter()
            .map(|monitor| {
                (
                    monitor.id.clone(),
                    monitor
                        .inputs
                        .iter()
                        .map(|input| input.host_id.clone())
                        .collect(),
                )
            })
            .collect()
    }

    /// 返回按 `monitor_id` 解析出的本机 Windows GDI 显示器设备名（供 E6 一次性 `SetWindowPos` 定位）。
    pub async fn local_device_name_for_monitor(&self, monitor_id: &str) -> Option<String> {
        let edid = {
            let st = self.state.lock().await;
            st.displays
                .monitors
                .iter()
                .find(|m| m.id == monitor_id)
                .map(|m| m.edid_hash.as_str().to_owned())
        }?;
        let local = self.local.clone();
        let list = tokio::task::spawn_blocking(move || local.enumerate())
            .await
            .ok()?
            .ok()?;
        list.into_iter()
            .find(|d| d.edid_hash.as_deref() == Some(edid.as_str()))
            .map(|d| d.device_name)
    }

    /// 推导一台已配置显示器的当前视频源 owner（严格遵循 `active_only` 语义）。
    pub async fn derive_owner(&self, monitor: &MonitorConfig) -> DerivedOwner {
        let mut active_candidates: Vec<(String, String, u16)> = Vec::new();

        for input in &monitor.inputs {
            if input.vcp_readback != VcpReadback::ActiveOnly {
                // E13 硬约束：`unreliable` 输入口绝不参与 owner 推导。
                continue;
            }
            let read_val = self
                .read_vcp_by_host(&input.host_id, monitor.edid_hash.as_str(), input.vcp_code)
                .await;
            if let Ok(vcp) = read_val
                && vcp.value == input.vcp_value
                && let Some(spki) = self.resolve_spki_hex(&input.host_id).await
            {
                active_candidates.push((input.host_id.clone(), spki, vcp.value));
            }
        }

        let derived = if active_candidates.len() == 1 {
            let (config_host_id, spki_host_id, readback_value) = active_candidates.remove(0);
            DerivedOwner::Known {
                config_host_id,
                spki_host_id,
                confidence: LocalOwnerConfidence::High,
                readback_value: Some(readback_value),
            }
        } else if active_candidates.len() > 1 {
            // 多个 `active_only` 输入口同时声称活跃：存在冲突，拒绝猜测。
            DerivedOwner::Unknown
        } else {
            // 0 个 `active_only` 确认：仅在所有输入口切走均会掉 HPD（dropped）且恰好 1 台在线时用 HPD 排除法推导。
            self.derive_by_hpd_exclusion(monitor).await
        };

        self.state
            .lock()
            .await
            .cached_owners
            .insert(monitor.edid_hash.as_str().to_owned(), derived.clone());
        derived
    }

    /// 列出本机与/或远端显示器并附加当前推导的 owner 状态（`display.list`）。
    pub async fn list_displays(
        &self,
        host_filter: Option<&str>,
    ) -> Result<LocalDisplayListResult, DisplayError> {
        Ok(LocalDisplayListResult {
            displays: self.refresh_displays(host_filter).await?.displays,
        })
    }

    /// 刷新显示器列表，并返回本次成功观测到的主机集合。
    ///
    /// 全量刷新中单个远端失败会被跳过；调用方只能用 `observed_hosts`
    /// 区分“成功观测但无显示器”与“主机不可达 / 枚举失败”，不得把未观测主机当作拔屏。
    pub async fn refresh_displays(
        &self,
        host_filter: Option<&str>,
    ) -> Result<DisplayRefresh, DisplayError> {
        let monitors = self.state.lock().await.displays.monitors.clone();
        let mut owners_by_edid: HashMap<String, DerivedOwner> = HashMap::new();
        for mon in &monitors {
            let owner = self.derive_owner(mon).await;
            owners_by_edid.insert(mon.edid_hash.as_str().to_owned(), owner);
        }

        let mut out = Vec::new();
        let mut observed_hosts = Vec::new();
        let include_master = host_filter.is_none() || host_filter == Some(MASTER_HOST_ID);
        if include_master {
            let local = self.local.clone();
            if let Ok(Ok(local_displays)) =
                tokio::task::spawn_blocking(move || local.enumerate()).await
            {
                observed_hosts.push(MASTER_HOST_ID.to_owned());
                for d in local_displays {
                    let matched_mon = d
                        .edid_hash
                        .as_deref()
                        .and_then(|eh| monitors.iter().find(|m| m.edid_hash.as_str() == eh));
                    let matched_owner =
                        d.edid_hash.as_deref().and_then(|eh| owners_by_edid.get(eh));
                    let (owner_spki, confidence) =
                        matched_owner.map(owner_fields).unwrap_or((None, None));
                    let active_cfg_host = matched_owner.and_then(owner_config_host_id);
                    let readback = matched_mon
                        .and_then(|m| m.inputs.iter().find(|i| i.host_id == MASTER_HOST_ID))
                        .map(|i| map_vcp_readback(i.vcp_readback))
                        .unwrap_or(d.vcp_readback);
                    let inputs = matched_mon.map(|m| build_local_inputs(m, active_cfg_host));
                    out.push(LocalDisplayState {
                        host_id: MASTER_HOST_ID.to_owned(),
                        hpd: true,
                        ddc_capable: d.ddc_capable,
                        is_virtual: false,
                        monitor_id: matched_mon.map(|m| m.id.clone()),
                        edid_hash: d.edid_hash.map(EdidHash::from),
                        uuid: None,
                        connector: Some(d.device_name),
                        active_video_owner: owner_spki,
                        owner_confidence: confidence,
                        vcp_readback: Some(readback),
                        label: matched_mon.map(|m| m.label.clone()),
                        inputs,
                    });
                }
            }
        }

        let remote_hosts: Vec<String> = match host_filter {
            Some(MASTER_HOST_ID) => Vec::new(),
            Some(specific) => vec![specific.to_owned()],
            None => self.remote.known_hosts().await,
        };
        for host_id in remote_hosts {
            match self.remote.list_displays(&host_id).await {
                Ok(list) => {
                    observed_hosts.push(host_id.clone());
                    for d in list {
                        let matched_mon = d.edid_hash.as_ref().and_then(|eh| {
                            monitors
                                .iter()
                                .find(|m| m.edid_hash.as_str() == eh.as_str())
                        });
                        let matched_owner = d
                            .edid_hash
                            .as_ref()
                            .and_then(|eh| owners_by_edid.get(eh.as_str()));
                        let (owner_spki, confidence) =
                            matched_owner.map(owner_fields).unwrap_or((None, None));
                        let active_cfg_host = matched_owner.and_then(owner_config_host_id);
                        let readback = matched_mon
                            .and_then(|m| m.inputs.iter().find(|i| i.host_id == host_id))
                            .map(|i| map_vcp_readback(i.vcp_readback));
                        let inputs = matched_mon.map(|m| build_local_inputs(m, active_cfg_host));
                        out.push(LocalDisplayState {
                            host_id: host_id.clone(),
                            hpd: d.hpd,
                            ddc_capable: d.ddc_capable,
                            is_virtual: d.is_virtual,
                            monitor_id: matched_mon.map(|m| m.id.clone()),
                            edid_hash: d.edid_hash,
                            uuid: d.uuid,
                            connector: d.connector,
                            active_video_owner: owner_spki,
                            owner_confidence: confidence,
                            vcp_readback: readback,
                            label: matched_mon.map(|m| m.label.clone()),
                            inputs,
                        });
                    }
                }
                Err(_) if host_filter.is_none() => {
                    // 全量枚举时单台远端离线不阻塞其余主机结果。
                }
                Err(err) => return Err(err),
            }
        }

        Ok(DisplayRefresh {
            displays: out,
            observed_hosts,
        })
    }

    /// 生成 `state_snapshot.displays` 节。
    pub async fn displays_snapshot(&self) -> SnapshotDisplays {
        let items = self
            .list_displays(None)
            .await
            .map(|r| r.displays)
            .unwrap_or_default();
        SnapshotDisplays { items }
    }

    /// 读取指定主机与显示器的 VCP 值（`display.read_vcp`）。
    pub async fn read_vcp(
        &self,
        params: LocalDisplayReadVcpParams,
    ) -> Result<VcpValue, DisplayError> {
        self.read_vcp_by_host(&params.host_id, params.edid_hash.as_str(), params.code)
            .await
    }

    /// 按 `displays.toml` 的 `monitor_id` 将显示器输入切换到 `target_host`（供策略引擎 `ddc_switch` 使用）。
    pub async fn switch_monitor_to_host(
        &self,
        monitor_id: &str,
        target_host: &str,
        force_resync: bool,
    ) -> Result<LocalDisplaySetVcpResult, DisplayError> {
        let (edid_hash, target_input, cooldown_s) = {
            let st = self.state.lock().await;
            let mon = st
                .displays
                .monitors
                .iter()
                .find(|m| m.id == monitor_id)
                .ok_or_else(|| DisplayError::NotFound(format!("monitor '{monitor_id}'")))?;
            let input = mon
                .inputs
                .iter()
                .find(|i| i.host_id == target_host)
                .cloned()
                .ok_or_else(|| {
                    DisplayError::NotFound(format!(
                        "input for host '{target_host}' on monitor '{monitor_id}'"
                    ))
                })?;
            (mon.edid_hash.clone(), input, mon.switch_cooldown_s)
        };
        self.set_vcp(LocalDisplaySetVcpParams {
            edid_hash,
            code: target_input.vcp_code,
            value: target_input.vcp_value,
            host_id: None,
            switch_cooldown_s: Some(cooldown_s),
            force_resync: Some(force_resync),
        })
        .await
    }

    /// 设置显示器 VCP 值（`display.set_vcp`）：
    /// - 强制执行当前 owner 推导 + 64-hex SPKI `expected_owner` CAS 语义；
    /// - 对输入源切换执行 `switch_cooldown_s` 冷却检查；
    /// - 写入成功后在 `<= 3s` 窗口内经 `active_only` 回读确认切换生效（未读回确认则 `confirmed = false`）。
    pub async fn set_vcp(
        &self,
        params: LocalDisplaySetVcpParams,
    ) -> Result<LocalDisplaySetVcpResult, DisplayError> {
        let monitor = {
            let st = self.state.lock().await;
            st.displays
                .monitors
                .iter()
                .find(|m| m.edid_hash == params.edid_hash)
                .cloned()
        };

        let is_input_switch = monitor
            .as_ref()
            .map_or(params.code == VCP_INPUT_SELECT, |m| {
                m.inputs.iter().any(|i| i.vcp_code == params.code)
            });
        let cooldown_s = params.switch_cooldown_s.unwrap_or_else(|| {
            monitor
                .as_ref()
                .map_or(DEFAULT_SWITCH_COOLDOWN_S, |m| m.switch_cooldown_s)
        });

        // 1. 确定当前视频源 owner（若配置了该显示器，总是以 `active_only` 推导或受 force_resync 控制）。
        let current_owner = if let Some(ref mon) = monitor {
            let cached = if params.force_resync.unwrap_or(false) {
                None
            } else {
                self.state
                    .lock()
                    .await
                    .cached_owners
                    .get(mon.edid_hash.as_str())
                    .cloned()
            };
            match cached {
                Some(owner @ DerivedOwner::Known { .. }) => owner,
                _ => self.derive_owner(mon).await,
            }
        } else if let Some(ref explicit_host) = params.host_id {
            let spki = self
                .resolve_spki_hex(explicit_host)
                .await
                .ok_or_else(|| DisplayError::NotFound(format!("host '{explicit_host}'")))?;
            DerivedOwner::Known {
                config_host_id: explicit_host.clone(),
                spki_host_id: spki,
                confidence: LocalOwnerConfidence::Low,
                readback_value: None,
            }
        } else {
            return Err(DisplayError::CasMismatch(format!(
                "monitor '{}' is not configured in displays.toml and no host_id specified",
                params.edid_hash.as_str()
            )));
        };

        let (writer_host_id, expected_owner_spki) = match current_owner {
            DerivedOwner::Known {
                config_host_id,
                spki_host_id,
                ..
            } => {
                if let Some(ref req_host) = params.host_id
                    && req_host != &config_host_id
                {
                    return Err(DisplayError::CasMismatch(format!(
                        "requested host '{req_host}' is not the current video owner '{config_host_id}'"
                    )));
                }
                (config_host_id, spki_host_id)
            }
            DerivedOwner::Unknown => {
                return Err(DisplayError::CasMismatch(
                    "current active video owner is unknown; refusing blind DDC write".into(),
                ));
            }
        };

        // 2. 若本次切源目标就是当前 owner 对应输入值，幂等短路返回已确认。
        if is_input_switch
            && let Some(ref mon) = monitor
            && let Some(target_in) = mon
                .inputs
                .iter()
                .find(|i| i.vcp_code == params.code && i.vcp_value == params.value)
            && target_in.host_id == writer_host_id
        {
            return Ok(LocalDisplaySetVcpResult {
                confirmed: true,
                active_video_owner: Some(expected_owner_spki),
                readback_value: Some(params.value),
            });
        }

        // 3. 切源冷却检查（`switch_cooldown_s`）。
        if is_input_switch && cooldown_s > 0 {
            let now = Instant::now();
            let st = self.state.lock().await;
            if let Some(last) = st.last_switch_at.get(params.edid_hash.as_str())
                && now.duration_since(*last) < Duration::from_secs(u64::from(cooldown_s))
            {
                return Err(DisplayError::CooldownActive);
            }
        }

        // 4. 向当前视频源主机发起写入（远端携带 64-hex SPKI `expected_owner` + `switch_cooldown_s`）。
        if writer_host_id == MASTER_HOST_ID {
            let local = self.local.clone();
            let edid = params.edid_hash.as_str().to_owned();
            let code = params.code;
            let value = params.value;
            tokio::task::spawn_blocking(move || local.set_vcp(&edid, code, value))
                .await
                .map_err(|e| DisplayError::Remote(format!("local DDC task join error: {e}")))?
                .map_err(map_local_ddc_error)?;
        } else {
            self.remote
                .set_vcp(
                    &writer_host_id,
                    SetVcpParams {
                        edid_hash: params.edid_hash.clone(),
                        code: params.code,
                        value: params.value,
                        expected_owner: expected_owner_spki.clone(),
                        switch_cooldown_s: Some(cooldown_s),
                    },
                )
                .await?;
        }

        if is_input_switch {
            self.state
                .lock()
                .await
                .last_switch_at
                .insert(params.edid_hash.as_str().to_owned(), Instant::now());
        }

        // 5. 切源回读确认：写入成功不直接视为确认，在 `<= 3s` 窗口内通过 `active_only` 读回确认。
        if !is_input_switch {
            let rb = self
                .read_vcp_by_host(&writer_host_id, params.edid_hash.as_str(), params.code)
                .await
                .ok();
            let confirmed = rb.as_ref().is_some_and(|v| v.value == params.value);
            return Ok(LocalDisplaySetVcpResult {
                confirmed,
                active_video_owner: Some(expected_owner_spki),
                readback_value: rb.map(|v| v.value),
            });
        }

        let Some(ref mon) = monitor else {
            return Ok(LocalDisplaySetVcpResult {
                confirmed: false,
                active_video_owner: None,
                readback_value: None,
            });
        };

        let target_input = mon
            .inputs
            .iter()
            .find(|i| i.vcp_code == params.code && i.vcp_value == params.value);
        let deadline = Instant::now() + self.confirm_window;

        loop {
            if let Some(target_in) = target_input {
                if target_in.vcp_readback == VcpReadback::ActiveOnly
                    && let Ok(vcp) = self
                        .read_vcp_by_host(
                            &target_in.host_id,
                            mon.edid_hash.as_str(),
                            target_in.vcp_code,
                        )
                        .await
                    && vcp.value == target_in.vcp_value
                    && let Some(target_spki) = self.resolve_spki_hex(&target_in.host_id).await
                {
                    let new_owner = DerivedOwner::Known {
                        config_host_id: target_in.host_id.clone(),
                        spki_host_id: target_spki.clone(),
                        confidence: LocalOwnerConfidence::High,
                        readback_value: Some(vcp.value),
                    };
                    self.state
                        .lock()
                        .await
                        .cached_owners
                        .insert(mon.edid_hash.as_str().to_owned(), new_owner);
                    return Ok(LocalDisplaySetVcpResult {
                        confirmed: true,
                        active_video_owner: Some(target_spki),
                        readback_value: Some(vcp.value),
                    });
                }
            } else if let DerivedOwner::Known {
                spki_host_id,
                readback_value: Some(val),
                ..
            } = self.derive_owner(mon).await
                && val == params.value
            {
                return Ok(LocalDisplaySetVcpResult {
                    confirmed: true,
                    active_video_owner: Some(spki_host_id),
                    readback_value: Some(val),
                });
            }

            let now = Instant::now();
            if now >= deadline {
                // 超过 3 s 仍未通过 `active_only` 读回确认：明确返回 confirmed = false。
                let final_owner = self.derive_owner(mon).await;
                let (owner_spki, _) = owner_fields(&final_owner);
                return Ok(LocalDisplaySetVcpResult {
                    confirmed: false,
                    active_video_owner: owner_spki,
                    readback_value: None,
                });
            }
            let sleep_dur = self
                .confirm_poll_interval
                .min(deadline.saturating_duration_since(now));
            tokio::time::sleep(sleep_dur).await;
        }
    }

    /// 透传远端 `display.ensure_capture_target`（R3 仅直通，不管理 Sunshine 串流状态）。
    pub async fn ensure_capture_target(
        &self,
        params: LocalDisplayEnsureCaptureTargetParams,
    ) -> Result<EnsureCaptureTargetResult, DisplayError> {
        if params.host_id == MASTER_HOST_ID {
            return Err(DisplayError::NotSupported(
                "ensure_capture_target applies only to remote server hosts".into(),
            ));
        }
        self.remote
            .ensure_capture_target(&params.host_id, params.target)
            .await
    }

    async fn read_vcp_by_host(
        &self,
        host_id: &str,
        edid_hash: &str,
        code: u8,
    ) -> Result<VcpValue, DisplayError> {
        if host_id == MASTER_HOST_ID {
            let local = self.local.clone();
            let edid = edid_hash.to_owned();
            let (value, max) = tokio::task::spawn_blocking(move || local.read_vcp(&edid, code))
                .await
                .map_err(|e| DisplayError::Remote(format!("local DDC task join error: {e}")))?
                .map_err(map_local_ddc_error)?;
            Ok(VcpValue { value, max })
        } else {
            self.remote.read_vcp(host_id, edid_hash, code).await
        }
    }

    async fn resolve_spki_hex(&self, host_id: &str) -> Option<String> {
        if host_id == MASTER_HOST_ID {
            Some(self.master_spki_hex.clone())
        } else {
            self.remote.host_spki(host_id).await
        }
    }

    async fn derive_by_hpd_exclusion(&self, monitor: &MonitorConfig) -> DerivedOwner {
        if monitor.inputs.is_empty()
            || !monitor
                .inputs
                .iter()
                .all(|i| i.hpd_on_switch_away == HpdOnSwitchAway::Dropped)
        {
            return DerivedOwner::Unknown;
        }
        let mut hpd_present: Vec<&InputConfig> = Vec::new();
        for input in &monitor.inputs {
            let has_hpd = if input.host_id == MASTER_HOST_ID {
                let local = self.local.clone();
                tokio::task::spawn_blocking(move || local.enumerate())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some_and(|list| {
                        list.iter()
                            .any(|d| d.edid_hash.as_deref() == Some(monitor.edid_hash.as_str()))
                    })
            } else {
                self.remote
                    .list_displays(&input.host_id)
                    .await
                    .ok()
                    .is_some_and(|list| {
                        list.iter().any(|d| {
                            d.hpd
                                && d.edid_hash
                                    .as_ref()
                                    .is_some_and(|e| e.as_str() == monitor.edid_hash.as_str())
                        })
                    })
            };
            if has_hpd {
                hpd_present.push(input);
            }
        }
        if hpd_present.len() == 1
            && let Some(spki) = self.resolve_spki_hex(&hpd_present[0].host_id).await
        {
            return DerivedOwner::Known {
                config_host_id: hpd_present[0].host_id.clone(),
                spki_host_id: spki,
                confidence: LocalOwnerConfidence::Medium,
                readback_value: None,
            };
        }
        DerivedOwner::Unknown
    }
}

fn owner_config_host_id(owner: &DerivedOwner) -> Option<&str> {
    match owner {
        DerivedOwner::Known { config_host_id, .. } => Some(config_host_id.as_str()),
        DerivedOwner::Unknown => None,
    }
}

fn build_local_inputs(
    mon: &MonitorConfig,
    active_config_host_id: Option<&str>,
) -> Vec<LocalDisplayInput> {
    mon.inputs
        .iter()
        .map(|i| LocalDisplayInput {
            host_id: i.host_id.clone(),
            port_label: i.port_label.clone(),
            vcp_code: i.vcp_code,
            vcp_value: i.vcp_value,
            selected: active_config_host_id == Some(i.host_id.as_str()),
        })
        .collect()
}

fn map_local_ddc_error(err: Win32DdcError) -> DisplayError {
    match err {
        Win32DdcError::NotFound => DisplayError::NotFound("local display not found".into()),
        Win32DdcError::Ambiguous => {
            DisplayError::InvalidParams("edid_hash matches multiple local displays".into())
        }
        Win32DdcError::NotActiveSource => {
            DisplayError::NotSupported("local display is not on active input source".into())
        }
        Win32DdcError::NotCapable(m) => DisplayError::NotSupported(m),
        Win32DdcError::Os(m) => DisplayError::Remote(m),
        Win32DdcError::UnsupportedPlatform => {
            DisplayError::NotSupported("Win32 DDC unavailable on this platform".into())
        }
    }
}

fn map_vcp_readback(v: VcpReadback) -> LocalVcpReadback {
    match v {
        VcpReadback::ActiveOnly => LocalVcpReadback::ActiveOnly,
        VcpReadback::Unreliable => LocalVcpReadback::Unreliable,
    }
}

fn owner_fields(owner: &DerivedOwner) -> (Option<String>, Option<LocalOwnerConfidence>) {
    match owner {
        DerivedOwner::Known {
            spki_host_id,
            confidence,
            ..
        } => (Some(spki_host_id.clone()), Some(*confidence)),
        DerivedOwner::Unknown => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;
    use ws_proto::config::displays::MonitorMode;

    const TEST_EDID: &str = "xmi27a1-66a124b6238499cd";
    const MASTER_SPKI: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const MAC_SPKI: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    struct MockLocalDdc {
        read_queue: StdMutex<VecDeque<Result<(u16, u16), Win32DdcError>>>,
        default_read: StdMutex<Result<(u16, u16), Win32DdcError>>,
        set_calls: StdMutex<Vec<(String, u8, u16)>>,
    }

    impl MockLocalDdc {
        fn new(default_read: Result<(u16, u16), Win32DdcError>) -> Self {
            Self {
                read_queue: StdMutex::new(VecDeque::new()),
                default_read: StdMutex::new(default_read),
                set_calls: StdMutex::new(Vec::new()),
            }
        }
    }

    impl LocalDdcBackend for MockLocalDdc {
        fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
            Ok(vec![Win32Display {
                device_name: r"\\.\DISPLAY23".into(),
                device_id: "DISPLAY#XMI27A1#test".into(),
                edid_hash: Some(TEST_EDID.into()),
                friendly_name: Some("XMI27A1".into()),
                ddc_capable: true,
                vcp_readback: LocalVcpReadback::ActiveOnly,
            }])
        }

        fn read_vcp(&self, _edid_hash: &str, _code: u8) -> Result<(u16, u16), Win32DdcError> {
            if let Some(next) = self.read_queue.lock().unwrap().pop_front() {
                return next;
            }
            self.default_read.lock().unwrap().clone()
        }

        fn set_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), Win32DdcError> {
            self.set_calls
                .lock()
                .unwrap()
                .push((edid_hash.to_owned(), code, value));
            Ok(())
        }
    }

    struct MockRemote {
        spkis: HashMap<String, String>,
        read_queue: StdMutex<VecDeque<Result<VcpValue, DisplayError>>>,
        default_read: StdMutex<Result<VcpValue, DisplayError>>,
        set_calls: StdMutex<Vec<(String, SetVcpParams)>>,
        set_error: StdMutex<Option<DisplayError>>,
    }

    impl MockRemote {
        fn new(default_read: Result<VcpValue, DisplayError>) -> Self {
            let mut spkis = HashMap::new();
            spkis.insert("mac-mini-m4".into(), MAC_SPKI.into());
            Self {
                spkis,
                read_queue: StdMutex::new(VecDeque::new()),
                default_read: StdMutex::new(default_read),
                set_calls: StdMutex::new(Vec::new()),
                set_error: StdMutex::new(None),
            }
        }
    }

    impl RemoteDisplayBackend for MockRemote {
        fn known_hosts(&self) -> BoxFuture<'_, Vec<String>> {
            let keys: Vec<String> = self.spkis.keys().cloned().collect();
            Box::pin(async move { keys })
        }

        fn host_spki(&self, host_id: &str) -> BoxFuture<'_, Option<String>> {
            let val = self.spkis.get(host_id).cloned();
            Box::pin(async move { val })
        }

        fn list_displays(
            &self,
            _host_id: &str,
        ) -> BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>> {
            Box::pin(async move {
                Ok(vec![DisplayInfo {
                    hpd: true,
                    ddc_capable: true,
                    is_virtual: false,
                    edid_hash: Some(TEST_EDID.into()),
                    uuid: Some("mac-uuid-1".into()),
                    connector: Some("HDMI-1".into()),
                }])
            })
        }

        fn read_vcp(
            &self,
            _host_id: &str,
            _edid_hash: &str,
            _code: u8,
        ) -> BoxFuture<'_, Result<VcpValue, DisplayError>> {
            let res = self
                .read_queue
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| self.default_read.lock().unwrap().clone());
            Box::pin(async move { res })
        }

        fn set_vcp(
            &self,
            host_id: &str,
            params: SetVcpParams,
        ) -> BoxFuture<'_, Result<(), DisplayError>> {
            self.set_calls
                .lock()
                .unwrap()
                .push((host_id.to_owned(), params));
            let err = self.set_error.lock().unwrap().clone();
            Box::pin(async move {
                match err {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            })
        }

        fn ensure_capture_target(
            &self,
            _host_id: &str,
            target: CaptureTarget,
        ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>> {
            Box::pin(async move {
                Ok(EnsureCaptureTargetResult {
                    target,
                    display_id: "display-1".into(),
                })
            })
        }
    }

    fn sample_monitor(mac_readback: VcpReadback) -> MonitorConfig {
        MonitorConfig {
            id: "main-4k".into(),
            label: "XMI27A1".into(),
            mode: MonitorMode::SharedMultiInput,
            edid_hash: TEST_EDID.into(),
            usb_hub_vid_pid: Some("VID_1A86&PID_8091".into()),
            auto_input_scan: true,
            switch_cooldown_s: 4,
            inputs: vec![
                InputConfig {
                    host_id: MASTER_HOST_ID.into(),
                    port_label: "USB-C".into(),
                    vcp_code: 0x60,
                    vcp_value: 16,
                    vcp_readback: VcpReadback::ActiveOnly,
                    hpd_on_switch_away: HpdOnSwitchAway::Kept,
                },
                InputConfig {
                    host_id: "mac-mini-m4".into(),
                    port_label: "HDMI-1".into(),
                    vcp_code: 0x60,
                    vcp_value: 17,
                    vcp_readback: mac_readback,
                    hpd_on_switch_away: HpdOnSwitchAway::Kept,
                },
            ],
        }
    }

    #[tokio::test]
    async fn owner_derivation_respects_active_only_and_ignores_unreliable() {
        // 1. Mac 标为 unreliable，即便它返回 17 也不参与推导；Windows 返回 NotActiveSource → 必须为 Unknown。
        let local = Arc::new(MockLocalDdc::new(Err(Win32DdcError::NotActiveSource)));
        let remote = Arc::new(MockRemote::new(Ok(VcpValue { value: 17, max: 22 })));
        let mon_unreliable = sample_monitor(VcpReadback::Unreliable);
        let coord = DisplayCoordinator::new(
            DisplayCoordinatorConfig::new(
                MASTER_SPKI.into(),
                DisplaysFile {
                    monitors: vec![mon_unreliable.clone()],
                },
            ),
            local.clone(),
            remote.clone(),
        );
        assert_eq!(
            coord.derive_owner(&mon_unreliable).await,
            DerivedOwner::Unknown
        );

        // 2. Mac 标为 active_only 且返回 17，Windows 返回 NotActiveSource → High 置信度确认 Mac SPKI。
        let mon_active = sample_monitor(VcpReadback::ActiveOnly);
        coord
            .update_config(DisplaysFile {
                monitors: vec![mon_active.clone()],
            })
            .await;
        assert_eq!(
            coord.derive_owner(&mon_active).await,
            DerivedOwner::Known {
                config_host_id: "mac-mini-m4".into(),
                spki_host_id: MAC_SPKI.into(),
                confidence: LocalOwnerConfidence::High,
                readback_value: Some(17),
            }
        );

        // 3. 两台 active_only 同时声称匹配（冲突/脑裂）→ 拒绝猜测，返回 Unknown。
        *local.default_read.lock().unwrap() = Ok((16, 22));
        assert_eq!(coord.derive_owner(&mon_active).await, DerivedOwner::Unknown);
    }

    #[tokio::test]
    async fn switch_enforces_spki_cas_cooldown_and_requires_active_only_readback_confirmation() {
        // 当前源为 Mac（17），目标切换到 Windows（16）。
        let local = Arc::new(MockLocalDdc::new(Err(Win32DdcError::NotActiveSource)));
        let remote = Arc::new(MockRemote::new(Ok(VcpValue { value: 17, max: 22 })));
        let mon = sample_monitor(VcpReadback::ActiveOnly);
        let mut cfg = DisplayCoordinatorConfig::new(
            MASTER_SPKI.into(),
            DisplaysFile {
                monitors: vec![mon],
            },
        );
        cfg.confirm_window = Duration::from_millis(300);
        cfg.confirm_poll_interval = Duration::from_millis(40);
        let coord = DisplayCoordinator::new(cfg, local.clone(), remote.clone());

        // 首次回读（derive_owner）返回 NotActiveSource；切换后的第 1 次确认回读仍 NotActiveSource，第 2 次确认返回 16！
        {
            let mut q = local.read_queue.lock().unwrap();
            q.push_back(Err(Win32DdcError::NotActiveSource)); // derive_owner
            q.push_back(Err(Win32DdcError::NotActiveSource)); // confirm attempt 1
            q.push_back(Ok((16, 22))); // confirm attempt 2 → confirmed!
        }

        let res = coord
            .switch_monitor_to_host("main-4k", MASTER_HOST_ID, true)
            .await
            .expect("switch mac -> master");
        assert!(res.confirmed, "expected active_only readback confirmation");
        assert_eq!(res.active_video_owner.as_deref(), Some(MASTER_SPKI));
        assert_eq!(res.readback_value, Some(16));

        // 验证发往 Mac 的 SetVcpParams 携带 64-hex MAC_SPKI 作为 expected_owner。
        {
            let calls = remote.set_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "mac-mini-m4");
            assert_eq!(calls[0].1.expected_owner, MAC_SPKI);
            assert_eq!(calls[0].1.value, 16);
            assert_eq!(calls[0].1.switch_cooldown_s, Some(4));
        }

        // 紧接着在 4 s 冷却期内再次切换 → 必须报 CooldownActive！
        let cd_err = coord
            .switch_monitor_to_host("main-4k", "mac-mini-m4", false)
            .await
            .unwrap_err();
        assert_eq!(cd_err, DisplayError::CooldownActive);
    }

    #[tokio::test]
    async fn switch_write_success_without_active_only_readback_returns_unconfirmed() {
        // 当前源为 Windows（16），写入切换到 Mac（17），但 Mac 始终无法 active_only 读回 17。
        let local = Arc::new(MockLocalDdc::new(Ok((16, 22))));
        let remote = Arc::new(MockRemote::new(Err(DisplayError::NotSupported(
            "invalid DDC reply".into(),
        ))));
        let mon = sample_monitor(VcpReadback::ActiveOnly);
        let mut cfg = DisplayCoordinatorConfig::new(
            MASTER_SPKI.into(),
            DisplaysFile {
                monitors: vec![mon],
            },
        );
        cfg.confirm_window = Duration::from_millis(160);
        cfg.confirm_poll_interval = Duration::from_millis(35);
        let coord = DisplayCoordinator::new(cfg, local.clone(), remote.clone());

        let res = coord
            .switch_monitor_to_host("main-4k", "mac-mini-m4", true)
            .await
            .expect("write succeeded, confirmation window expired");
        assert_eq!(local.set_calls.lock().unwrap().len(), 1);
        assert!(
            !res.confirmed,
            "write success alone must NOT be reported as confirmed without active_only readback"
        );
    }

    #[test]
    fn slow_blocking_local_ddc_does_not_starve_tokio_timer_on_single_worker() {
        struct SlowBlockingLocalDdc;
        impl LocalDdcBackend for SlowBlockingLocalDdc {
            fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
                std::thread::sleep(Duration::from_millis(180));
                Ok(vec![])
            }
            fn read_vcp(&self, _edid_hash: &str, _code: u8) -> Result<(u16, u16), Win32DdcError> {
                std::thread::sleep(Duration::from_millis(180));
                Ok((16, 22))
            }
            fn set_vcp(
                &self,
                _edid_hash: &str,
                _code: u8,
                _value: u16,
            ) -> Result<(), Win32DdcError> {
                std::thread::sleep(Duration::from_millis(180));
                Ok(())
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("single-worker runtime");
        rt.block_on(async {
            let coord = Arc::new(DisplayCoordinator::new(
                DisplayCoordinatorConfig::new(
                    MASTER_SPKI.into(),
                    DisplaysFile { monitors: vec![] },
                ),
                Arc::new(SlowBlockingLocalDdc),
                Arc::new(MockRemote::new(Err(DisplayError::NotSupported("x".into())))),
            ));

            let started = Instant::now();
            let c2 = coord.clone();
            let ddc_task = tokio::spawn(async move {
                c2.read_vcp(LocalDisplayReadVcpParams {
                    host_id: MASTER_HOST_ID.into(),
                    edid_hash: EdidHash::from(TEST_EDID),
                    code: VCP_INPUT_SELECT,
                })
                .await
            });
            // 让出执行权，使 ddc_task 立即开始执行本地 DDC 调用。
            tokio::task::yield_now().await;

            let timer_start = Instant::now();
            tokio::time::sleep(Duration::from_millis(20)).await;
            let timer_elapsed = timer_start.elapsed();
            let total_before_join = started.elapsed();

            assert!(
                timer_elapsed < Duration::from_millis(60)
                    && total_before_join < Duration::from_millis(120),
                "20ms Tokio timer starved by blocking DDC call (timer={timer_elapsed:?}, total={total_before_join:?})"
            );

            let vcp = ddc_task.await.expect("ddc join").expect("ddc ok");
            assert_eq!(vcp.value, 16);
        });
    }

    #[tokio::test]
    async fn displays_snapshot_short_circuits_non_active_remote_hosts_immediately() {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;
        use ws_proto::config::hosts::{EndpointConfig, HostConfig, LinkKind, Os};
        use ws_proto::wire::Capability;

        let root = std::env::temp_dir().join(format!(
            "wsh-display-offline-snap-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let identity = Identity::generate().unwrap();
        let env = Arc::new(ManualEnvironment::new());
        let registry = Arc::new(
            HostRegistry::load_and_start(RegistryConfig {
                paths,
                identity: identity.clone(),
                env,
                channel_params: ChannelParams::default(),
                capabilities: vec![Capability::Ddc],
                check_options: CheckOptions::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );

        for (id, port, hex_byte) in [
            ("mac-mini-m4", 19991u16, "aa"),
            ("arch-130", 19992u16, "bb"),
        ] {
            registry
                .upsert_trusted_host(HostConfig {
                    id: id.into(),
                    label: id.into(),
                    os: Os::Macos,
                    enabled: true,
                    pinned_spki_sha256: hex_byte.repeat(32).parse().unwrap(),
                    ssh_bootstrap_target: id.into(),
                    endpoints: vec![EndpointConfig {
                        id: "lan".into(),
                        priority: 1,
                        addr: format!("127.0.0.1:{port}").parse().unwrap(),
                        kind_hint: LinkKind::Wired,
                        via_host: None,
                        bind_local_ip: None,
                    }],
                    clipboard: ws_proto::config::hosts::HostClipboardConfig::default(),
                    stream: Default::default(),
                })
                .await
                .unwrap();
        }

        // 离线主机在 registry 中已有 Connecting 状态的 ChannelHandle，但 active_channel_handle 必须返回 None。
        for id in ["mac-mini-m4", "arch-130"] {
            assert!(
                registry.channel_handle(id).await.is_some(),
                "channel_handle should still expose Connecting handle for {id}"
            );
            assert!(
                registry.active_channel_handle(id).await.is_none(),
                "active_channel_handle must return None while {id} is not Active"
            );
        }

        let coord = DisplayCoordinator::new(
            DisplayCoordinatorConfig::new(
                identity.host_id().to_string(),
                DisplaysFile { monitors: vec![] },
            ),
            Arc::new(MockLocalDdc::new(Ok((0, 0)))),
            Arc::new(RegistryRemoteDisplay::new(registry.clone())),
        );

        let started = Instant::now();
        let snap = coord.displays_snapshot().await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "displays_snapshot with 2 non-Active hosts must short-circuit immediately, took {elapsed:?}"
        );
        assert!(
            snap.items.iter().all(|d| d.host_id == MASTER_HOST_ID),
            "offline remote hosts should be skipped while preserving local displays: {:?}",
            snap.items
        );

        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
