//! 环境感知策略引擎（`policies.toml`、M1 三条核心规则、`custom_hook` `at_most_once`、
//! `initial = true` 抑制、`coalesce_ms` 防抖、`policy.report_master_state`，02 § 3.3）。
//!
//! 关键不变量：
//! 1. 所有带 `initial = true` 的 Win32 注册即回调事件（`DisplayState` / `LidState` / `NetworkChanged`）
//!    只用于初始化内部状态，**绝不触发任何策略动作**。
//! 2. `master_display_off` 带 `coalesce_ms` 防抖：窗口内若收到亮屏（`DisplayState { state: 1 }`）
//!    或解锁（`SessionUnlocked`），立即取消待执行的熄屏动作。
//! 3. `custom_hook` 强制使用 `Delivery::AtMostOnce`（Schema 校验 + 运行时双保险）。
//! 4. 远端因 `allow_remote_display_sleep = false` 返回 `ErrorCode::NotSupported` 属预期非致命响应，
//!    不中断其余动作执行。

use crate::display::DisplayCoordinator;
use crate::paths::AgentPaths;
use crate::registry::HostRegistry;
use crate::win32::sensors::{DeviceInterfaceClass, SensorEvent};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::sync::Mutex as TokioMutex;
use ws_core::client::CallError;
use ws_proto::config::policies::{Action, PoliciesFile, PolicyDelivery, Rule, Trigger};
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{
    LocalPolicyActionKind, LocalPolicyActionSpec, LocalPolicyDeleteParams, LocalPolicyDeleteResult,
    LocalPolicyListResult, LocalPolicyPutParams, LocalPolicyReloadResult, LocalPolicyRuleSummary,
    LocalPolicyTrigger, LocalPolicyValidateParams, LocalPolicyValidateResult,
};
use ws_proto::wire::rpc::{
    Delivery, ExecActionParams, MasterState, PowerAction, ReportMasterStateParams, RpcCall,
};

/// 策略加载与执行错误。
#[derive(Debug, Error)]
pub enum PolicyError {
    /// `policies.toml` 解析或 Schema 校验失败。
    #[error("invalid policies.toml: {0}")]
    InvalidConfig(String),
    /// 磁盘读取/写入或原子替换错误。
    #[error("policies.toml I/O failed: {0}")]
    Io(String),
    /// 当前操作不受支持或未获远端授权。
    #[error("operation not supported: {0}")]
    NotSupported(String),
    /// 参数无效或磁盘配置与活动状态冲突。
    #[error("invalid policy params: {0}")]
    InvalidParams(String),
}

impl PolicyError {
    /// 映射为协议错误码。
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::InvalidConfig(_) | Self::InvalidParams(_) => ErrorCode::InvalidParams,
            Self::NotSupported(_) => ErrorCode::NotSupported,
            Self::Io(_) => ErrorCode::Internal,
        }
    }
}

/// 策略动作单次执行错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolicyExecError {
    /// 对端未启用或不支持（如 `allow_remote_display_sleep = false`）。
    #[error("action not supported: {0}")]
    NotSupported(String),
    /// 其他执行或通信错误。
    #[error("action execution failed: {0}")]
    Failed(String),
}

/// 异步 Future 别名。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type TriggerObserver = Arc<dyn Fn(&str) + Send + Sync>;

/// 策略动作执行后端抽象（生产环境接线 `HostRegistry` + `DisplayCoordinator`，单测可注入 mock）。
pub trait PolicyExecutor: Send + Sync {
    /// 执行显示器 DDC 切换动作。
    fn ddc_switch(
        &self,
        monitor_id: &str,
        target_host: &str,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>>;
    /// 向远端主机下发电源或自定义 hook 动作（`policy.exec_action`）。
    fn exec_action(
        &self,
        host_id: &str,
        action: PowerAction,
        hook_name: Option<String>,
        delivery: Delivery,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>>;
    /// 向远端主机上报主控端电源状态（`policy.report_master_state`）。
    fn report_master_state(
        &self,
        host_id: &str,
        state: MasterState,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>>;
    /// 返回当前已启用/活跃的远端主机 id 列表。
    fn active_hosts(&self) -> BoxFuture<'_, Vec<String>>;
    /// 实时查询目标是否明确允许远端熄屏；默认 fail-closed。
    fn display_sleep_allowed(&self, _host_id: &str) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }
    /// 返回全部已配置主机 id（含禁用主机），供编辑器校验目标存在性。
    fn known_hosts(&self) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async { Vec::new() })
    }
    /// 返回 `(monitor_id, input_host_ids)`，供 DDC 动作校验。
    fn known_monitors(&self) -> BoxFuture<'_, Vec<(String, Vec<String>)>> {
        Box::pin(async { Vec::new() })
    }
}

/// 生产环境策略执行器：委托给 [`HostRegistry`] 与 [`DisplayCoordinator`]。
pub struct LivePolicyExecutor {
    registry: Arc<HostRegistry>,
    display: Arc<DisplayCoordinator>,
}

impl LivePolicyExecutor {
    /// 构造生产环境策略执行器。
    pub fn new(registry: Arc<HostRegistry>, display: Arc<DisplayCoordinator>) -> Self {
        Self { registry, display }
    }
}

impl PolicyExecutor for LivePolicyExecutor {
    fn ddc_switch(
        &self,
        monitor_id: &str,
        target_host: &str,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
        let monitor_id = monitor_id.to_owned();
        let target_host = target_host.to_owned();
        Box::pin(async move {
            self.display
                .switch_monitor_to_host(&monitor_id, &target_host, true)
                .await
                .map(|_| ())
                .map_err(|e| match e.error_code() {
                    ErrorCode::NotSupported => PolicyExecError::NotSupported(e.to_string()),
                    _ => PolicyExecError::Failed(e.to_string()),
                })
        })
    }

    fn exec_action(
        &self,
        host_id: &str,
        action: PowerAction,
        hook_name: Option<String>,
        delivery: Delivery,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            let Some(handle) = self.registry.active_channel_handle(&host_id).await else {
                return Err(PolicyExecError::Failed(format!(
                    "host '{host_id}' has no active channel"
                )));
            };
            handle
                .call(
                    RpcCall::PolicyExecAction(ExecActionParams { action, hook_name }),
                    delivery,
                )
                .await
                .map(|_| ())
                .map_err(|err| match err {
                    CallError::Remote(w) if w.code == ErrorCode::NotSupported => {
                        PolicyExecError::NotSupported(w.message)
                    }
                    other => PolicyExecError::Failed(other.to_string()),
                })
        })
    }

    fn report_master_state(
        &self,
        host_id: &str,
        state: MasterState,
    ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            let Some(handle) = self.registry.active_channel_handle(&host_id).await else {
                return Ok(());
            };
            handle
                .call(
                    RpcCall::PolicyReportMasterState(ReportMasterStateParams { state }),
                    Delivery::AtLeastOnce,
                )
                .await
                .map(|_| ())
                .map_err(|e| PolicyExecError::Failed(e.to_string()))
        })
    }

    fn active_hosts(&self) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            self.registry
                .list_hosts()
                .await
                .hosts
                .into_iter()
                .filter(|h| h.enabled && h.state == ws_proto::local::LocalChannelState::Active)
                .map(|h| h.id)
                .collect()
        })
    }

    fn display_sleep_allowed(&self, host_id: &str) -> BoxFuture<'_, bool> {
        let host_id = host_id.to_owned();
        Box::pin(async move {
            self.registry
                .fetch_privacy_status(&host_id)
                .await
                .and_then(|status| status.allow_remote_display_sleep)
                == Some(true)
        })
    }

    fn known_hosts(&self) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            self.registry
                .list_hosts()
                .await
                .hosts
                .into_iter()
                .map(|host| host.id)
                .collect()
        })
    }

    fn known_monitors(&self) -> BoxFuture<'_, Vec<(String, Vec<String>)>> {
        Box::pin(async move { self.display.configured_monitor_inputs().await })
    }
}

struct PolicyState {
    file: PoliciesFile,
    rule_generations: HashMap<String, u64>,
    next_rule_generation: u64,
    unverified_sleep_rules: HashSet<String>,
    last_triggered_at: HashMap<String, String>,
    pending_display_off: HashMap<String, (u64, Trigger, tokio::task::AbortHandle)>,
    next_pending_token: u64,
    last_master_state: Option<MasterState>,
    last_display_state: Option<u32>,
    last_lid_open: Option<bool>,
}

impl PolicyState {
    fn new(file: PoliciesFile) -> Self {
        let mut rule_generations = HashMap::with_capacity(file.rules.len());
        let mut unverified_sleep_rules = HashSet::new();
        let mut next_rule_generation: u64 = 1;
        for rule in &file.rules {
            rule_generations.insert(rule.id.clone(), next_rule_generation);
            next_rule_generation = next_rule_generation.saturating_add(1);
            if rule.effective_enabled() && has_display_sleep(rule) {
                unverified_sleep_rules.insert(rule.id.clone());
            }
        }
        Self {
            file,
            rule_generations,
            next_rule_generation,
            unverified_sleep_rules,
            last_triggered_at: HashMap::new(),
            pending_display_off: HashMap::new(),
            next_pending_token: 1,
            last_master_state: None,
            last_display_state: None,
            last_lid_open: None,
        }
    }
}

fn has_display_sleep(rule: &Rule) -> bool {
    rule.actions
        .iter()
        .any(|action| matches!(action, Action::DisplaySleep { .. }))
}

/// 策略引擎：负责规则加载、热重载、防抖调度与 `SensorEvent` 驱动执行。
pub struct PolicyEngine {
    paths: AgentPaths,
    executor: Arc<dyn PolicyExecutor>,
    state: Arc<TokioMutex<PolicyState>>,
    config_lock: TokioMutex<()>,
    on_trigger: Option<TriggerObserver>,
}

impl PolicyEngine {
    /// 从 `paths.policies_toml()` 加载规则；文件不存在时初始化为空规则表。
    pub fn load(paths: AgentPaths, executor: Arc<dyn PolicyExecutor>) -> Result<Self, PolicyError> {
        let file = load_policies_file(&paths)?;
        Ok(Self {
            paths,
            executor,
            state: Arc::new(TokioMutex::new(PolicyState::new(file))),
            config_lock: TokioMutex::new(()),
            on_trigger: None,
        })
    }

    /// 使用内存中的 [`PoliciesFile`] 直接构造引擎（用于测试）。
    pub fn from_file(
        paths: AgentPaths,
        file: PoliciesFile,
        executor: Arc<dyn PolicyExecutor>,
    ) -> Self {
        Self {
            paths,
            executor,
            state: Arc::new(TokioMutex::new(PolicyState::new(file))),
            config_lock: TokioMutex::new(()),
            on_trigger: None,
        }
    }

    /// 注册规则触发观察者；参数仅为已配置规则 id，回调在动作开始前触发。
    pub fn with_trigger_observer(mut self, observer: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        self.on_trigger = Some(observer);
        self
    }

    /// 重新加载并校验 `policies.toml`（`policy.reload`）；失败时保留原有规则不破坏运行态。
    pub async fn reload_from_disk(&self) -> Result<LocalPolicyReloadResult, PolicyError> {
        let _config_guard = self.config_lock.lock().await;
        let paths = self.paths.clone();
        let new_file = tokio::task::spawn_blocking(move || load_policies_file(&paths))
            .await
            .map_err(|e| PolicyError::Io(format!("policies.toml reload join error: {e}")))??;
        let count = u32::try_from(new_file.rules.len()).unwrap_or(u32::MAX);
        let current_file = self.state.lock().await.file.clone();
        if current_file == new_file {
            return Ok(LocalPolicyReloadResult {
                rules_loaded: count,
            });
        }

        // 热重载同样受实时授权门禁约束：新增、启用或修改含 display_sleep 的规则时，
        // 必须逐个目标重新查询远端授权；失败则完整保留当前内存配置。
        let sleep_rules: Vec<Rule> = new_file
            .rules
            .iter()
            .filter(|rule| {
                rule.effective_enabled()
                    && has_display_sleep(rule)
                    && current_file.rules.iter().find(|old| old.id == rule.id) != Some(*rule)
            })
            .cloned()
            .collect();
        for rule in &sleep_rules {
            if !self.sleep_targets_allowed(rule).await {
                return Err(PolicyError::NotSupported(
                    "remote display sleep is not authorized".into(),
                ));
            }
        }

        let current_ids: HashSet<String> = new_file.rules.iter().map(|r| r.id.clone()).collect();
        let mut st = self.state.lock().await;
        for (_, (_, _, h)) in st.pending_display_off.drain() {
            h.abort();
        }
        st.last_triggered_at
            .retain(|id, _| current_ids.contains(id));
        update_rule_generations(&mut st, &current_file, &new_file);
        st.unverified_sleep_rules.retain(|id| {
            new_file
                .rules
                .iter()
                .any(|rule| &rule.id == id && rule.effective_enabled() && has_display_sleep(rule))
        });
        for rule in sleep_rules {
            st.unverified_sleep_rules.remove(&rule.id);
        }
        st.file = new_file;
        Ok(LocalPolicyReloadResult {
            rules_loaded: count,
        })
    }

    /// 列出当前加载的策略规则摘要（`policy.list`）。
    pub async fn list_rules(&self) -> LocalPolicyListResult {
        let st = self.state.lock().await;
        let rules = st.file.rules.iter().map(|r| rule_summary(&st, r)).collect();
        LocalPolicyListResult { rules }
    }

    /// 只读校验编辑器规则；不写盘、不执行动作。
    pub async fn validate_rule(
        &self,
        params: LocalPolicyValidateParams,
    ) -> Result<LocalPolicyValidateResult, PolicyError> {
        let _config_guard = self.config_lock.lock().await;
        Ok(self.validate_params(&params).await.0)
    }

    /// 新增或更新规则，原子写盘并热生效。
    pub async fn put_rule(
        &self,
        params: LocalPolicyPutParams,
    ) -> Result<LocalPolicyRuleSummary, PolicyError> {
        let _config_guard = self.config_lock.lock().await;
        let validation_params = LocalPolicyValidateParams {
            rule: params.rule.clone(),
            original_id: params.original_id.clone(),
        };
        let (validation, rule) = self.validate_params(&validation_params).await;
        if !validation.errors.is_empty() {
            return Err(PolicyError::InvalidParams(validation.errors.join("; ")));
        }
        let rule = rule.ok_or_else(|| PolicyError::InvalidParams("invalid rule".into()))?;
        if validation.requires_remote_sleep_auth && validation.remote_sleep_allowed != Some(true) {
            return Err(PolicyError::NotSupported(
                "remote display sleep is not authorized".into(),
            ));
        }
        let before = self.state.lock().await.file.clone();
        if let Some(original_id) = params.original_id.as_deref()
            && !before
                .rules
                .iter()
                .any(|existing| existing.id == original_id)
        {
            return Err(PolicyError::InvalidParams(format!(
                "unknown original policy rule '{original_id}'"
            )));
        }
        let mut after = before.clone();
        if let Some(original_id) = params.original_id.as_deref() {
            let index = after
                .rules
                .iter()
                .position(|existing| existing.id == original_id)
                .expect("original rule existence checked above");
            after.rules[index] = rule.clone();
        } else {
            after.rules.push(rule.clone());
        }
        let paths = self.paths.clone();
        let after_for_write = after.clone();
        let before_for_write = before.clone();
        tokio::task::spawn_blocking(move || {
            let current = load_policies_file(&paths)?;
            if current != before_for_write {
                return Err(PolicyError::InvalidParams(
                    "policies.toml changed on disk".into(),
                ));
            }
            let serialized = after_for_write
                .to_toml_string()
                .map_err(|error| PolicyError::Io(error.to_string()))?;
            crate::registry::atomic_write_file(
                paths.policies_toml().as_path(),
                serialized.as_bytes(),
            )
            .map_err(PolicyError::Io)
        })
        .await
        .map_err(|error| PolicyError::Io(format!("policies.toml write join error: {error}")))??;

        let mut st = self.state.lock().await;
        for id in std::iter::once(rule.id.clone())
            .chain(params.original_id)
            .collect::<HashSet<_>>()
        {
            if let Some((_, _, handle)) = st.pending_display_off.remove(&id) {
                handle.abort();
            }
        }
        update_rule_generations(&mut st, &before, &after);
        st.unverified_sleep_rules.remove(&rule.id);
        st.file = after;
        let stored = st
            .file
            .rules
            .iter()
            .find(|stored| stored.id == rule.id)
            .cloned()
            .ok_or_else(|| PolicyError::InvalidParams("rule disappeared after save".into()))?;
        Ok(rule_summary(&st, &stored))
    }

    /// 删除规则，取消待执行防抖并原子写盘热生效。
    pub async fn delete_rule(
        &self,
        params: LocalPolicyDeleteParams,
    ) -> Result<LocalPolicyDeleteResult, PolicyError> {
        let _config_guard = self.config_lock.lock().await;
        let before = self.state.lock().await.file.clone();
        if !before.rules.iter().any(|rule| rule.id == params.id) {
            return Ok(LocalPolicyDeleteResult { deleted: false });
        }
        let mut after = before.clone();
        after.rules.retain(|rule| rule.id != params.id);
        let paths = self.paths.clone();
        let after_for_write = after.clone();
        let before_for_write = before.clone();
        tokio::task::spawn_blocking(move || {
            let current = load_policies_file(&paths)?;
            if current != before_for_write {
                return Err(PolicyError::InvalidParams(
                    "policies.toml changed on disk".into(),
                ));
            }
            let serialized = after_for_write
                .to_toml_string()
                .map_err(|error| PolicyError::Io(error.to_string()))?;
            crate::registry::atomic_write_file(
                paths.policies_toml().as_path(),
                serialized.as_bytes(),
            )
            .map_err(PolicyError::Io)
        })
        .await
        .map_err(|error| PolicyError::Io(format!("policies.toml write join error: {error}")))??;
        let mut st = self.state.lock().await;
        if let Some((_, _, handle)) = st.pending_display_off.remove(&params.id) {
            handle.abort();
        }
        update_rule_generations(&mut st, &before, &after);
        st.unverified_sleep_rules.remove(&params.id);
        st.last_triggered_at.remove(&params.id);
        st.file = after;
        Ok(LocalPolicyDeleteResult { deleted: true })
    }

    async fn validate_params(
        &self,
        params: &LocalPolicyValidateParams,
    ) -> (LocalPolicyValidateResult, Option<Rule>) {
        let current = self.state.lock().await.file.clone();
        let known_hosts = self.executor.known_hosts().await;
        let known_monitors = self.executor.known_monitors().await;
        let (mut result, rule) =
            validate_rule_spec(params, &current, &known_hosts, &known_monitors);
        if result.valid
            && let Some(rule) = rule.as_ref()
            && rule.effective_enabled()
            && has_display_sleep(rule)
        {
            result.requires_remote_sleep_auth = true;
            result.remote_sleep_allowed = Some(self.sleep_targets_allowed(rule).await);
        }
        (result, rule)
    }

    async fn sleep_targets_allowed(&self, rule: &Rule) -> bool {
        sleep_targets_allowed(self.executor.as_ref(), rule).await
    }

    /// 只读预检一条规则当前是否允许从禁用切换为启用；不写盘、不执行动作。
    pub async fn check_enable(&self, id: &str) -> Result<bool, PolicyError> {
        let rule = {
            let st = self.state.lock().await;
            st.file
                .rules
                .iter()
                .find(|r| r.id == id)
                .cloned()
                .ok_or_else(|| PolicyError::InvalidParams(format!("unknown policy rule '{id}'")))?
        };
        let allowed = self.sleep_targets_allowed(&rule).await;
        let st = self.state.lock().await;
        let current_rule = st.file.rules.iter().find(|r| r.id == id);
        Ok(allowed && current_rule == Some(&rule))
    }

    /// 原子启用/禁用一条既有策略规则并持久化；启用 `display_sleep` 规则前实时核验远端授权。
    pub async fn set_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<LocalPolicyRuleSummary, PolicyError> {
        let _config_guard = self.config_lock.lock().await;
        let before = self.state.lock().await.file.clone();
        let Some(index) = before.rules.iter().position(|r| r.id == id) else {
            return Err(PolicyError::InvalidParams(format!(
                "unknown policy rule '{id}'"
            )));
        };
        let rule = before.rules[index].clone();
        if enabled && !rule.effective_enabled() && !self.sleep_targets_allowed(&rule).await {
            return Err(PolicyError::NotSupported(
                "remote display sleep is not authorized".into(),
            ));
        }
        if rule.effective_enabled() == enabled {
            let st = self.state.lock().await;
            if st.file.rules.get(index).map(|r| r.id.as_str()) != Some(id) {
                return Err(PolicyError::InvalidParams(format!(
                    "unknown policy rule '{id}'"
                )));
            }
            return Ok(rule_summary(&st, &st.file.rules[index]));
        }

        let before_for_check = before.clone();
        let mut after = before;
        after.rules[index].enabled = Some(enabled);
        let paths = self.paths.clone();
        let after_for_write = after.clone();
        let before_for_write = before_for_check.clone();
        tokio::task::spawn_blocking(move || {
            let current = load_policies_file(&paths)?;
            if current != before_for_write {
                return Err(PolicyError::InvalidParams(
                    "policies.toml changed on disk".into(),
                ));
            }
            let serialized = after_for_write
                .to_toml_string()
                .map_err(|e| PolicyError::Io(e.to_string()))?;
            crate::registry::atomic_write_file(
                paths.policies_toml().as_path(),
                serialized.as_bytes(),
            )
            .map_err(PolicyError::Io)
        })
        .await
        .map_err(|e| PolicyError::Io(format!("policies.toml write join error: {e}")))??;

        let mut st = self.state.lock().await;
        if let Some((_, _, handle)) = st.pending_display_off.remove(id) {
            handle.abort();
        }
        update_rule_generations(&mut st, &before_for_check, &after);
        st.unverified_sleep_rules.remove(id);
        st.file = after;
        Ok(rule_summary(&st, &st.file.rules[index]))
    }

    /// 处理一条来自 Win32 感知子系统的 [`SensorEvent`]。
    pub async fn on_sensor_event(&self, event: SensorEvent) {
        // 1. 严格抑制注册即回调的 initial = true 电源/合盖/网络事件（只初始化状态，绝不触发动作）。
        match event {
            SensorEvent::DisplayState {
                state,
                initial: true,
            } => {
                self.state.lock().await.last_display_state = Some(state);
                return;
            }
            SensorEvent::LidState {
                open,
                initial: true,
            } => {
                self.state.lock().await.last_lid_open = Some(open);
                return;
            }
            SensorEvent::NetworkChanged { .. } | SensorEvent::DeviceRemoval { .. } => {
                return;
            }
            _ => {}
        }

        // 亮屏/解锁只取消熄屏防抖；开盖只取消合盖防抖，二者互不误取消。
        let cancel_trigger = match &event {
            SensorEvent::DisplayState {
                state: 1 | 2,
                initial: false,
            }
            | SensorEvent::SessionUnlocked => Some(Trigger::MasterDisplayOff),
            SensorEvent::LidState {
                open: true,
                initial: false,
            } => Some(Trigger::MasterLidClosed),
            _ => None,
        };
        if let Some(trigger) = cancel_trigger {
            let mut st = self.state.lock().await;
            st.pending_display_off
                .retain(|_, (_, pending_trigger, handle)| {
                    if *pending_trigger == trigger {
                        handle.abort();
                        false
                    } else {
                        true
                    }
                });
        }

        // 2. 推导并上报主控端电源状态（`policy.report_master_state`）。
        if let Some(next_master_state) = derive_master_state(&event) {
            let should_report = {
                let mut st = self.state.lock().await;
                if st.last_master_state != Some(next_master_state) {
                    st.last_master_state = Some(next_master_state);
                    true
                } else {
                    false
                }
            };
            if should_report {
                let hosts = self.executor.active_hosts().await;
                for host_id in hosts {
                    if let Err(err) = self
                        .executor
                        .report_master_state(&host_id, next_master_state)
                        .await
                    {
                        tracing::debug!(
                            host = %host_id,
                            state = ?next_master_state,
                            error = %err,
                            "report_master_state failed"
                        );
                    }
                }
            }
        }

        // 3. 匹配规则并调度执行。
        match event {
            SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::UsbHub | DeviceInterfaceClass::UsbDevice,
                symbolic_link,
            } => {
                let matched = {
                    let st = self.state.lock().await;
                    st.file
                        .rules
                        .iter()
                        .filter_map(|r| {
                            if r.trigger == Trigger::MasterUsbArrived
                                && r.effective_enabled()
                                && usb_link_matches(&symbolic_link, r.match_vid_pid.as_deref())
                            {
                                let expected_gen =
                                    st.rule_generations.get(&r.id).copied().unwrap_or(0);
                                Some((r.clone(), expected_gen))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                };
                for (rule, expected_gen) in matched {
                    self.execute_rule(&rule, expected_gen).await;
                }
            }
            SensorEvent::DisplayState {
                state: 0,
                initial: false,
            } => {
                self.state.lock().await.last_display_state = Some(0);
                let matched = {
                    let st = self.state.lock().await;
                    st.file
                        .rules
                        .iter()
                        .filter_map(|r| {
                            if r.trigger == Trigger::MasterDisplayOff && r.effective_enabled() {
                                let expected_gen =
                                    st.rule_generations.get(&r.id).copied().unwrap_or(0);
                                Some((r.clone(), expected_gen))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                };
                for (rule, expected_gen) in matched {
                    let delay_ms = rule.coalesce_ms.unwrap_or(0);
                    if delay_ms == 0 {
                        self.execute_rule(&rule, expected_gen).await;
                    } else {
                        self.schedule_debounced_display_off(
                            rule,
                            expected_gen,
                            Duration::from_millis(delay_ms),
                        )
                        .await;
                    }
                }
            }
            SensorEvent::DisplayState {
                state,
                initial: false,
            } => {
                let mut st = self.state.lock().await;
                st.last_display_state = Some(state);
            }
            SensorEvent::SessionUnlocked => {
                let matched = {
                    let st = self.state.lock().await;
                    st.file
                        .rules
                        .iter()
                        .filter_map(|r| {
                            if r.trigger == Trigger::MasterSessionUnlocked && r.effective_enabled()
                            {
                                let expected_gen =
                                    st.rule_generations.get(&r.id).copied().unwrap_or(0);
                                Some((r.clone(), expected_gen))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                };
                for (rule, expected_gen) in matched {
                    self.execute_rule(&rule, expected_gen).await;
                }
            }
            SensorEvent::SessionLocked => {
                let matched = {
                    let st = self.state.lock().await;
                    st.file
                        .rules
                        .iter()
                        .filter_map(|r| {
                            if r.trigger == Trigger::MasterSessionLocked && r.effective_enabled() {
                                let expected_gen =
                                    st.rule_generations.get(&r.id).copied().unwrap_or(0);
                                Some((r.clone(), expected_gen))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                };
                for (rule, expected_gen) in matched {
                    self.execute_rule(&rule, expected_gen).await;
                }
            }
            SensorEvent::LidState {
                open: false,
                initial: false,
            } => {
                self.state.lock().await.last_lid_open = Some(false);
                let matched = {
                    let st = self.state.lock().await;
                    st.file
                        .rules
                        .iter()
                        .filter_map(|rule| {
                            if rule.trigger == Trigger::MasterLidClosed && rule.effective_enabled()
                            {
                                let expected_gen =
                                    st.rule_generations.get(&rule.id).copied().unwrap_or(0);
                                Some((rule.clone(), expected_gen))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                };
                for (rule, expected_gen) in matched {
                    let delay_ms = rule.coalesce_ms.unwrap_or(0);
                    if delay_ms == 0 {
                        self.execute_rule(&rule, expected_gen).await;
                    } else {
                        self.schedule_debounced_display_off(
                            rule,
                            expected_gen,
                            Duration::from_millis(delay_ms),
                        )
                        .await;
                    }
                }
            }
            SensorEvent::LidState {
                open: true,
                initial: false,
            } => {
                self.state.lock().await.last_lid_open = Some(true);
            }
            SensorEvent::Suspend { .. }
            | SensorEvent::ResumeAutomatic { .. }
            | SensorEvent::ResumeSuspend { .. }
            | SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::Monitor,
                ..
            }
            | SensorEvent::DeviceRemoval { .. }
            | SensorEvent::NetworkChanged { .. }
            | SensorEvent::DisplayState { initial: true, .. }
            | SensorEvent::LidState { initial: true, .. } => {}
        }
    }

    /// 优雅停止全部尚未触发的防抖定时器。
    pub async fn shutdown(&self) {
        let mut st = self.state.lock().await;
        for (_, (_, _, h)) in st.pending_display_off.drain() {
            h.abort();
        }
    }

    async fn schedule_debounced_display_off(&self, rule: Rule, expected_gen: u64, delay: Duration) {
        let state_ref = self.state.clone();
        let executor = self.executor.clone();
        let on_trigger = self.on_trigger.clone();
        let rule_id = rule.id.clone();

        let token = {
            let mut st = self.state.lock().await;
            if !rule_is_current_enabled(&st, &rule)
                || st.rule_generations.get(&rule.id).copied().unwrap_or(0) != expected_gen
            {
                return;
            }
            let token = st.next_pending_token;
            st.next_pending_token = st.next_pending_token.saturating_add(1);
            token
        };
        let task_rule = rule.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if prepare_rule_execution(
                &state_ref,
                executor.as_ref(),
                &task_rule,
                expected_gen,
                Some(token),
            )
            .await
            {
                if let Some(observer) = &on_trigger {
                    observer(&task_rule.id);
                }
                run_actions(&state_ref, executor.as_ref(), &task_rule, expected_gen).await;
            }
        });

        let mut st = self.state.lock().await;
        if !rule_is_current_enabled(&st, &rule)
            || st.rule_generations.get(&rule.id).copied().unwrap_or(0) != expected_gen
        {
            task.abort();
            return;
        }
        if let Some((_, _, prev)) = st
            .pending_display_off
            .insert(rule_id, (token, rule.trigger, task.abort_handle()))
        {
            prev.abort();
        }
    }

    async fn execute_rule(&self, rule: &Rule, expected_gen: u64) {
        if prepare_rule_execution(
            &self.state,
            self.executor.as_ref(),
            rule,
            expected_gen,
            None,
        )
        .await
        {
            if let Some(observer) = &self.on_trigger {
                observer(&rule.id);
            }
            run_actions(&self.state, self.executor.as_ref(), rule, expected_gen).await;
        }
    }
}

async fn prepare_rule_execution(
    state: &TokioMutex<PolicyState>,
    executor: &dyn PolicyExecutor,
    rule: &Rule,
    expected_gen: u64,
    pending_token: Option<u64>,
) -> bool {
    {
        let mut st = state.lock().await;
        if !rule_is_current_enabled(&st, rule)
            || st.rule_generations.get(&rule.id).copied().unwrap_or(0) != expected_gen
            || pending_token.is_some_and(|token| {
                st.pending_display_off
                    .get(&rule.id)
                    .map(|(current, _, _)| *current)
                    != Some(token)
            })
        {
            return false;
        }
        if !st.unverified_sleep_rules.contains(&rule.id) {
            if let Some(token) = pending_token
                && st
                    .pending_display_off
                    .get(&rule.id)
                    .is_some_and(|(current, _, _)| *current == token)
            {
                st.pending_display_off.remove(&rule.id);
            }
            st.last_triggered_at
                .insert(rule.id.clone(), now_rfc3339_utc());
            return true;
        }
    }

    if !sleep_targets_allowed(executor, rule).await {
        if let Some(token) = pending_token {
            let mut st = state.lock().await;
            if st
                .pending_display_off
                .get(&rule.id)
                .is_some_and(|(current, _, _)| *current == token)
            {
                st.pending_display_off.remove(&rule.id);
            }
        }
        return false;
    }

    let mut st = state.lock().await;
    let current = rule_is_current_enabled(&st, rule)
        && st.rule_generations.get(&rule.id).copied().unwrap_or(0) == expected_gen;
    let token_matches = pending_token.is_none_or(|token| {
        st.pending_display_off
            .get(&rule.id)
            .is_some_and(|(current, _, _)| *current == token)
    });
    if !current || !token_matches {
        if pending_token.is_some()
            && st
                .pending_display_off
                .get(&rule.id)
                .is_some_and(|(current, _, _)| Some(*current) == pending_token)
        {
            st.pending_display_off.remove(&rule.id);
        }
        return false;
    }
    if let Some(token) = pending_token
        && st
            .pending_display_off
            .get(&rule.id)
            .is_some_and(|(current, _, _)| *current == token)
    {
        st.pending_display_off.remove(&rule.id);
    }
    st.unverified_sleep_rules.remove(&rule.id);
    st.last_triggered_at
        .insert(rule.id.clone(), now_rfc3339_utc());
    true
}

async fn sleep_targets_allowed(executor: &dyn PolicyExecutor, rule: &Rule) -> bool {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut seen = HashSet::new();
        for action in &rule.actions {
            if let Action::DisplaySleep { host } = action
                && seen.insert(host.as_str())
                && !executor.display_sleep_allowed(host).await
            {
                return false;
            }
        }
        true
    })
    .await
    .unwrap_or(false)
}

fn bump_rule_generation(st: &mut PolicyState, rule_id: &str) {
    let generation = st.next_rule_generation;
    st.next_rule_generation = st.next_rule_generation.saturating_add(1);
    st.rule_generations.insert(rule_id.to_owned(), generation);
}

fn update_rule_generations(st: &mut PolicyState, old_file: &PoliciesFile, new_file: &PoliciesFile) {
    let old_by_id: HashMap<&str, &Rule> = old_file
        .rules
        .iter()
        .map(|rule| (rule.id.as_str(), rule))
        .collect();
    let new_ids: HashSet<&str> = new_file.rules.iter().map(|rule| rule.id.as_str()).collect();
    for rule in &new_file.rules {
        if old_by_id.get(rule.id.as_str()) != Some(&rule) {
            bump_rule_generation(st, &rule.id);
        }
    }
    for rule in &old_file.rules {
        if !new_ids.contains(rule.id.as_str()) {
            st.rule_generations.remove(&rule.id);
        }
    }
}

fn rule_is_current_enabled(st: &PolicyState, rule: &Rule) -> bool {
    st.file
        .rules
        .iter()
        .any(|current| current == rule && current.effective_enabled())
}

async fn run_actions(
    state: &TokioMutex<PolicyState>,
    executor: &dyn PolicyExecutor,
    rule: &Rule,
    expected_gen: u64,
) {
    for action in &rule.actions {
        let still_enabled = {
            let st = state.lock().await;
            rule_is_current_enabled(&st, rule)
                && st.rule_generations.get(&rule.id).copied().unwrap_or(0) == expected_gen
        };
        if !still_enabled {
            return;
        }
        let res = match action {
            Action::DdcSwitch {
                monitor_id,
                target_host,
            } => executor.ddc_switch(monitor_id, target_host).await,
            Action::DisplaySleep { host } => {
                executor
                    .exec_action(host, PowerAction::DisplaySleep, None, Delivery::AtLeastOnce)
                    .await
            }
            Action::DisplayWake { host } => {
                executor
                    .exec_action(host, PowerAction::DisplayWake, None, Delivery::AtLeastOnce)
                    .await
            }
            Action::CustomHook {
                host,
                name,
                delivery,
            } => {
                // 双重保险：Schema 已校验且运行时强制 `custom_hook` 走 `Delivery::AtMostOnce`。
                let wire_delivery = match delivery {
                    PolicyDelivery::AtMostOnce | PolicyDelivery::AtLeastOnce => {
                        Delivery::AtMostOnce
                    }
                };
                executor
                    .exec_action(
                        host,
                        PowerAction::CustomHook,
                        Some(name.clone()),
                        wire_delivery,
                    )
                    .await
            }
        };
        match res {
            Ok(()) => {}
            Err(PolicyExecError::NotSupported(msg)) => {
                // 例如远端 `allow_remote_display_sleep = false`：非致命，记日志继续后续动作。
                tracing::info!(
                    rule = %rule.id,
                    detail = %msg,
                    "policy action not supported by remote host (ignored)"
                );
            }
            Err(PolicyExecError::Failed(msg)) => {
                tracing::warn!(rule = %rule.id, detail = %msg, "policy action failed");
            }
        }
    }
}

fn load_policies_file(paths: &AgentPaths) -> Result<PoliciesFile, PolicyError> {
    let path = paths.policies_toml();
    match std::fs::read_to_string(&path) {
        Ok(raw) => {
            PoliciesFile::from_toml_str(&raw).map_err(|e| PolicyError::InvalidConfig(e.to_string()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(PoliciesFile { rules: Vec::new() })
        }
        Err(err) => Err(PolicyError::Io(err.to_string())),
    }
}

fn usb_link_matches(symbolic_link: &str, match_vid_pid: Option<&str>) -> bool {
    match match_vid_pid {
        None => true,
        Some(pattern) => {
            let link_upper = symbolic_link.to_ascii_uppercase();
            let pat_upper = pattern.trim().to_ascii_uppercase();
            !pat_upper.is_empty() && link_upper.contains(&pat_upper)
        }
    }
}

fn derive_master_state(event: &SensorEvent) -> Option<MasterState> {
    match event {
        SensorEvent::Suspend { .. } => Some(MasterState::Sleeping),
        SensorEvent::LidState {
            open: false,
            initial: false,
        } => Some(MasterState::LidClosed),
        SensorEvent::DisplayState {
            state: 0,
            initial: false,
        } => Some(MasterState::Idle),
        SensorEvent::SessionUnlocked
        | SensorEvent::ResumeAutomatic { .. }
        | SensorEvent::ResumeSuspend { .. }
        | SensorEvent::LidState {
            open: true,
            initial: false,
        }
        | SensorEvent::DisplayState {
            state: 1,
            initial: false,
        } => Some(MasterState::Awake),
        _ => None,
    }
}

fn valid_rule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn valid_vid_pid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 17
        && &bytes[..4] == b"VID_"
        && bytes[4..8].iter().all(u8::is_ascii_hexdigit)
        && bytes[4..8].iter().all(|byte| !byte.is_ascii_lowercase())
        && &bytes[8..13] == b"&PID_"
        && bytes[13..17].iter().all(u8::is_ascii_hexdigit)
        && bytes[13..17].iter().all(|byte| !byte.is_ascii_lowercase())
}

fn remote_lock_hook_name(name: &str) -> bool {
    let normalized = name
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>();
    ["lock", "lockscreen", "screenlock", "screensaver", "suspend"]
        .iter()
        .any(|blocked| normalized == *blocked || normalized.ends_with(blocked))
}

fn validate_rule_spec(
    params: &LocalPolicyValidateParams,
    current: &PoliciesFile,
    known_hosts: &[String],
    known_monitors: &[(String, Vec<String>)],
) -> (LocalPolicyValidateResult, Option<Rule>) {
    let spec = &params.rule;
    let match_vid_pid = spec
        .match_vid_pid
        .as_deref()
        .map(|value| value.trim().to_ascii_uppercase());
    let mut errors = Vec::new();
    if !valid_rule_id(&spec.id) {
        errors.push("id must be 1..=64 safe ASCII characters".into());
    }
    if let Some(original_id) = params.original_id.as_deref()
        && (!valid_rule_id(original_id) || !current.rules.iter().any(|rule| rule.id == original_id))
    {
        errors.push("original_id must identify an existing rule".into());
    }
    if current
        .rules
        .iter()
        .any(|rule| rule.id == spec.id && params.original_id.as_deref() != Some(rule.id.as_str()))
    {
        errors.push("id must be unique".into());
    }
    let trigger = match spec.trigger {
        LocalPolicyTrigger::MasterUsbArrived => Trigger::MasterUsbArrived,
        LocalPolicyTrigger::MasterDisplayOff => Trigger::MasterDisplayOff,
        LocalPolicyTrigger::MasterSessionUnlocked => Trigger::MasterSessionUnlocked,
        LocalPolicyTrigger::MasterSessionLocked => Trigger::MasterSessionLocked,
        LocalPolicyTrigger::MasterLidClosed => Trigger::MasterLidClosed,
        LocalPolicyTrigger::Unknown => {
            errors.push("unknown trigger".into());
            Trigger::MasterUsbArrived
        }
    };
    if trigger == Trigger::MasterUsbArrived {
        match match_vid_pid.as_deref() {
            Some(value) if valid_vid_pid(value) => {}
            _ => errors.push("master_usb_arrived requires VID_XXXX&PID_XXXX".into()),
        }
    } else if match_vid_pid.is_some() {
        errors.push("match_vid_pid is only valid for master_usb_arrived".into());
    }
    if spec.coalesce_ms.is_some_and(|value| value > 3_600_000) {
        errors.push("coalesce_ms must be in 0..=3600000".into());
    }
    if spec.actions.is_empty() || spec.actions.len() > 32 {
        errors.push("actions must contain 1..=32 entries".into());
    }
    let mut actions = Vec::with_capacity(spec.actions.len());
    for action in &spec.actions {
        match action.r#type {
            LocalPolicyActionKind::DdcSwitch => {
                if action.host.is_some() || action.name.is_some() || action.delivery.is_some() {
                    errors.push("ddc_switch contains unrelated fields".into());
                }
                let Some(monitor_id) = action.monitor_id.as_deref() else {
                    errors.push("ddc_switch requires monitor_id".into());
                    continue;
                };
                let Some(target_host) = action.target_host.as_deref() else {
                    errors.push("ddc_switch requires target_host".into());
                    continue;
                };
                let monitor = known_monitors.iter().find(|(id, _)| id == monitor_id);
                if monitor.is_none() {
                    errors.push("ddc_switch monitor does not exist".into());
                } else if !monitor
                    .is_some_and(|(_, inputs)| inputs.iter().any(|host| host == target_host))
                {
                    errors.push("ddc_switch target input does not exist".into());
                }
                if target_host != crate::display::MASTER_HOST_ID
                    && !known_hosts.iter().any(|host| host == target_host)
                {
                    errors.push("ddc_switch target host does not exist".into());
                }
                actions.push(Action::DdcSwitch {
                    monitor_id: monitor_id.to_owned(),
                    target_host: target_host.to_owned(),
                });
            }
            LocalPolicyActionKind::DisplaySleep | LocalPolicyActionKind::DisplayWake => {
                if action.monitor_id.is_some()
                    || action.target_host.is_some()
                    || action.name.is_some()
                    || action.delivery.is_some()
                {
                    errors.push("power action contains unrelated fields".into());
                }
                let Some(host) = action.host.as_deref() else {
                    errors.push("power action requires host".into());
                    continue;
                };
                if !known_hosts.iter().any(|known| known == host) {
                    errors.push("power action host does not exist".into());
                }
                if action.r#type == LocalPolicyActionKind::DisplaySleep {
                    actions.push(Action::DisplaySleep {
                        host: host.to_owned(),
                    });
                } else {
                    actions.push(Action::DisplayWake {
                        host: host.to_owned(),
                    });
                }
            }
            LocalPolicyActionKind::CustomHook => {
                if action.monitor_id.is_some() || action.target_host.is_some() {
                    errors.push("custom_hook contains unrelated fields".into());
                }
                let Some(host) = action.host.as_deref() else {
                    errors.push("custom_hook requires host".into());
                    continue;
                };
                let Some(name) = action.name.as_deref() else {
                    errors.push("custom_hook requires name".into());
                    continue;
                };
                let Some(delivery) = action.delivery else {
                    errors.push("custom_hook requires delivery".into());
                    continue;
                };
                if !known_hosts.iter().any(|known| known == host) {
                    errors.push("custom_hook host does not exist".into());
                }
                if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                    errors.push(
                        "custom_hook name must be 1..=128 bytes without control characters".into(),
                    );
                }
                if remote_lock_hook_name(name) {
                    errors
                        .push("custom_hook must not perform remote lock or suspend actions".into());
                }
                if delivery != Delivery::AtMostOnce {
                    errors.push("custom_hook requires at_most_once".into());
                }
                actions.push(Action::CustomHook {
                    host: host.to_owned(),
                    name: name.to_owned(),
                    delivery: if delivery == Delivery::AtMostOnce {
                        PolicyDelivery::AtMostOnce
                    } else {
                        PolicyDelivery::AtLeastOnce
                    },
                });
            }
            LocalPolicyActionKind::Unknown => {
                errors.push("unknown action type".into());
            }
        }
    }
    let valid = errors.is_empty();
    let rule = valid.then(|| Rule {
        id: spec.id.clone(),
        trigger,
        enabled: spec.enabled,
        match_vid_pid,
        coalesce_ms: spec.coalesce_ms,
        actions,
    });
    (
        LocalPolicyValidateResult {
            valid,
            errors,
            requires_remote_sleep_auth: false,
            remote_sleep_allowed: None,
        },
        rule,
    )
}

fn action_kind(action: &Action) -> LocalPolicyActionKind {
    match action {
        Action::DdcSwitch { .. } => LocalPolicyActionKind::DdcSwitch,
        Action::DisplaySleep { .. } => LocalPolicyActionKind::DisplaySleep,
        Action::DisplayWake { .. } => LocalPolicyActionKind::DisplayWake,
        Action::CustomHook { .. } => LocalPolicyActionKind::CustomHook,
    }
}

fn action_spec(action: &Action) -> LocalPolicyActionSpec {
    match action {
        Action::DdcSwitch {
            monitor_id,
            target_host,
        } => LocalPolicyActionSpec {
            r#type: LocalPolicyActionKind::DdcSwitch,
            monitor_id: Some(monitor_id.clone()),
            target_host: Some(target_host.clone()),
            host: None,
            name: None,
            delivery: None,
        },
        Action::DisplaySleep { host } => LocalPolicyActionSpec {
            r#type: LocalPolicyActionKind::DisplaySleep,
            monitor_id: None,
            target_host: None,
            host: Some(host.clone()),
            name: None,
            delivery: None,
        },
        Action::DisplayWake { host } => LocalPolicyActionSpec {
            r#type: LocalPolicyActionKind::DisplayWake,
            monitor_id: None,
            target_host: None,
            host: Some(host.clone()),
            name: None,
            delivery: None,
        },
        Action::CustomHook {
            host,
            name,
            delivery,
        } => LocalPolicyActionSpec {
            r#type: LocalPolicyActionKind::CustomHook,
            monitor_id: None,
            target_host: None,
            host: Some(host.clone()),
            name: Some(name.clone()),
            delivery: Some(match delivery {
                PolicyDelivery::AtMostOnce => Delivery::AtMostOnce,
                PolicyDelivery::AtLeastOnce => Delivery::AtLeastOnce,
            }),
        },
    }
}

fn rule_summary(st: &PolicyState, r: &Rule) -> LocalPolicyRuleSummary {
    LocalPolicyRuleSummary {
        id: r.id.clone(),
        trigger: trigger_name(r.trigger).to_owned(),
        actions_count: u32::try_from(r.actions.len()).unwrap_or(u32::MAX),
        match_vid_pid: r.match_vid_pid.clone(),
        coalesce_ms: r.coalesce_ms,
        last_triggered_at: st.last_triggered_at.get(&r.id).cloned(),
        enabled: Some(r.effective_enabled()),
        actions: Some(r.actions.iter().map(action_kind).collect()),
        action_specs: Some(r.actions.iter().map(action_spec).collect()),
    }
}

fn trigger_name(t: Trigger) -> &'static str {
    match t {
        Trigger::MasterUsbArrived => "master_usb_arrived",
        Trigger::MasterDisplayOff => "master_display_off",
        Trigger::MasterSessionUnlocked => "master_session_unlocked",
        Trigger::MasterSessionLocked => "master_session_locked",
        Trigger::MasterLidClosed => "master_lid_closed",
    }
}

fn now_rfc3339_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_unix_rfc3339(secs)
}

fn format_unix_rfc3339(unix_secs: u64) -> String {
    // 简洁无外部依赖的 Howard Hinnant civil-from-days 算法，输出标准 UTC RFC 3339。
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap as StdHashMap;
    use std::sync::Mutex as StdMutex;
    use ws_proto::local::{
        LocalPolicyActionKind, LocalPolicyActionSpec, LocalPolicyRuleSpec, LocalPolicyTrigger,
    };

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum RecordedCall {
        DdcSwitch {
            monitor_id: String,
            target_host: String,
        },
        ExecAction {
            host_id: String,
            action: PowerAction,
            hook_name: Option<String>,
            delivery: Delivery,
        },
        ReportMasterState {
            host_id: String,
            state: MasterState,
        },
    }

    struct MockExecutor {
        hosts: Vec<String>,
        calls: StdMutex<Vec<RecordedCall>>,
        sleep_not_supported: bool,
        sleep_allowed: StdMutex<StdHashMap<String, bool>>,
    }

    impl MockExecutor {
        fn new(hosts: Vec<String>, sleep_not_supported: bool) -> Self {
            Self {
                hosts,
                calls: StdMutex::new(Vec::new()),
                sleep_not_supported,
                sleep_allowed: StdMutex::new(StdHashMap::new()),
            }
        }

        fn allow_sleep(&self, host_id: &str, allowed: bool) {
            self.sleep_allowed
                .lock()
                .unwrap()
                .insert(host_id.to_owned(), allowed);
        }

        fn snapshot(&self) -> Vec<RecordedCall> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl PolicyExecutor for MockExecutor {
        fn ddc_switch(
            &self,
            monitor_id: &str,
            target_host: &str,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::DdcSwitch {
                monitor_id: monitor_id.to_owned(),
                target_host: target_host.to_owned(),
            });
            Box::pin(async { Ok(()) })
        }

        fn exec_action(
            &self,
            host_id: &str,
            action: PowerAction,
            hook_name: Option<String>,
            delivery: Delivery,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::ExecAction {
                host_id: host_id.to_owned(),
                action,
                hook_name,
                delivery,
            });
            let not_sup = self.sleep_not_supported && action == PowerAction::DisplaySleep;
            Box::pin(async move {
                if not_sup {
                    Err(PolicyExecError::NotSupported(
                        "allow_remote_display_sleep = false".into(),
                    ))
                } else {
                    Ok(())
                }
            })
        }

        fn report_master_state(
            &self,
            host_id: &str,
            state: MasterState,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls
                .lock()
                .unwrap()
                .push(RecordedCall::ReportMasterState {
                    host_id: host_id.to_owned(),
                    state,
                });
            Box::pin(async { Ok(()) })
        }

        fn active_hosts(&self) -> BoxFuture<'_, Vec<String>> {
            let hosts = self.hosts.clone();
            Box::pin(async move { hosts })
        }

        fn known_hosts(&self) -> BoxFuture<'_, Vec<String>> {
            let hosts = self.hosts.clone();
            Box::pin(async move { hosts })
        }

        fn display_sleep_allowed(&self, host_id: &str) -> BoxFuture<'_, bool> {
            let allowed = self
                .sleep_allowed
                .lock()
                .unwrap()
                .get(host_id)
                .copied()
                .unwrap_or(false);
            Box::pin(async move { allowed })
        }
    }

    struct BlockingExecutor {
        calls: StdMutex<Vec<RecordedCall>>,
        block_first_ddc: StdMutex<bool>,
        ddc_started: Arc<tokio::sync::Notify>,
        ddc_release: Arc<tokio::sync::Notify>,
    }

    impl PolicyExecutor for BlockingExecutor {
        fn ddc_switch(
            &self,
            monitor_id: &str,
            target_host: &str,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::DdcSwitch {
                monitor_id: monitor_id.to_owned(),
                target_host: target_host.to_owned(),
            });
            let block = {
                let mut first = self.block_first_ddc.lock().unwrap();
                let block = *first;
                *first = false;
                block
            };
            let started = self.ddc_started.clone();
            let release = self.ddc_release.clone();
            Box::pin(async move {
                if block {
                    started.notify_one();
                    release.notified().await;
                }
                Ok(())
            })
        }

        fn exec_action(
            &self,
            host_id: &str,
            action: PowerAction,
            hook_name: Option<String>,
            delivery: Delivery,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::ExecAction {
                host_id: host_id.to_owned(),
                action,
                hook_name,
                delivery,
            });
            Box::pin(async { Ok(()) })
        }

        fn report_master_state(
            &self,
            _host_id: &str,
            _state: MasterState,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            Box::pin(async { Ok(()) })
        }

        fn active_hosts(&self) -> BoxFuture<'_, Vec<String>> {
            Box::pin(async { Vec::new() })
        }
    }

    struct AuthorizationBlockingExecutor {
        calls: StdMutex<Vec<RecordedCall>>,
        authorization_started: Arc<tokio::sync::Notify>,
        authorization_release: Arc<tokio::sync::Notify>,
        report_started: Arc<tokio::sync::Notify>,
        report_release: Arc<tokio::sync::Notify>,
    }

    impl AuthorizationBlockingExecutor {
        fn new() -> Self {
            Self {
                calls: StdMutex::new(Vec::new()),
                authorization_started: Arc::new(tokio::sync::Notify::new()),
                authorization_release: Arc::new(tokio::sync::Notify::new()),
                report_started: Arc::new(tokio::sync::Notify::new()),
                report_release: Arc::new(tokio::sync::Notify::new()),
            }
        }
    }

    impl PolicyExecutor for AuthorizationBlockingExecutor {
        fn ddc_switch(
            &self,
            monitor_id: &str,
            target_host: &str,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::DdcSwitch {
                monitor_id: monitor_id.to_owned(),
                target_host: target_host.to_owned(),
            });
            Box::pin(async { Ok(()) })
        }

        fn exec_action(
            &self,
            host_id: &str,
            action: PowerAction,
            hook_name: Option<String>,
            delivery: Delivery,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            self.calls.lock().unwrap().push(RecordedCall::ExecAction {
                host_id: host_id.to_owned(),
                action,
                hook_name,
                delivery,
            });
            Box::pin(async { Ok(()) })
        }

        fn report_master_state(
            &self,
            _host_id: &str,
            state: MasterState,
        ) -> BoxFuture<'_, Result<(), PolicyExecError>> {
            if state != MasterState::Awake {
                return Box::pin(async { Ok(()) });
            }
            let started = self.report_started.clone();
            let release = self.report_release.clone();
            Box::pin(async move {
                started.notify_one();
                release.notified().await;
                Ok(())
            })
        }

        fn active_hosts(&self) -> BoxFuture<'_, Vec<String>> {
            Box::pin(async { vec!["mac-mini-m4".into()] })
        }

        fn display_sleep_allowed(&self, _host_id: &str) -> BoxFuture<'_, bool> {
            let started = self.authorization_started.clone();
            let release = self.authorization_release.clone();
            Box::pin(async move {
                started.notify_one();
                release.notified().await;
                true
            })
        }
    }

    const SAMPLE_POLICIES: &str = r#"
[[rules]]
id = "usb-hub-switch-to-master"
trigger = "master_usb_arrived"
match_vid_pid = "VID_1A86&PID_8091"
actions = [{ type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" }]

[[rules]]
id = "master-sleep-save-display"
trigger = "master_display_off"
enabled = true
coalesce_ms = 120
actions = [
  { host = "mac-mini-m4", type = "display_sleep" },
  { host = "arch-130", type = "display_sleep" },
]

[[rules]]
id = "master-unlock-wake"
trigger = "master_session_unlocked"
actions = [{ host = "mac-mini-m4", type = "display_wake" }]

[[rules]]
id = "custom-lock-hook"
trigger = "master_session_locked"
actions = [{ host = "arch-130", type = "custom_hook", name = "pause-jobs", delivery = "at_most_once" }]
"#;

    #[tokio::test]
    async fn display_off_authorization_wait_remains_cancellable_by_wake_or_unlock() {
        const POLICIES: &str = r#"
[[rules]]
id = "guarded-display-off"
trigger = "master_display_off"
enabled = true
coalesce_ms = 20
actions = [
  { type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" },
  { host = "mac-mini-m4", type = "display_sleep" },
]
"#;

        for unlock in [false, true] {
            let root = std::env::temp_dir().join(format!(
                "wsh-pol-auth-cancel-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            let exec = Arc::new(AuthorizationBlockingExecutor::new());
            let engine = Arc::new(PolicyEngine::from_file(
                AgentPaths::from_root(&root),
                PoliciesFile::from_toml_str(POLICIES).unwrap(),
                exec.clone(),
            ));
            engine
                .on_sensor_event(SensorEvent::DisplayState {
                    state: 0,
                    initial: false,
                })
                .await;
            tokio::time::timeout(
                Duration::from_secs(2),
                exec.authorization_started.notified(),
            )
            .await
            .expect("display-off task must reach authorization");

            let wake_engine = engine.clone();
            let wake = tokio::spawn(async move {
                if unlock {
                    wake_engine
                        .on_sensor_event(SensorEvent::SessionUnlocked)
                        .await;
                } else {
                    wake_engine
                        .on_sensor_event(SensorEvent::DisplayState {
                            state: 1,
                            initial: false,
                        })
                        .await;
                }
            });
            tokio::time::timeout(Duration::from_secs(2), exec.report_started.notified())
                .await
                .expect("wake/unlock must reach the blocked Awake report");
            assert!(
                engine.state.lock().await.pending_display_off.is_empty(),
                "pending display-off must be cancelled before Awake reporting completes"
            );

            exec.authorization_release.notify_one();
            tokio::time::sleep(Duration::from_millis(100)).await;

            assert!(
                !exec.calls.lock().unwrap().iter().any(|call| matches!(
                    call,
                    RecordedCall::DdcSwitch { .. }
                        | RecordedCall::ExecAction {
                            action: PowerAction::DisplaySleep,
                            ..
                        }
                )),
                "wake/unlock during authorization must cancel every display-off action"
            );
            assert!(
                engine.state.lock().await.pending_display_off.is_empty(),
                "cancelled pending display-off entry must be removed"
            );
            exec.report_release.notify_one();
            tokio::time::timeout(Duration::from_secs(2), wake)
                .await
                .expect("wake/unlock event must finish after report release")
                .unwrap();
            engine.shutdown().await;
        }
    }

    #[tokio::test]
    async fn initial_sensor_events_are_strictly_suppressed() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-init-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        let file = PoliciesFile::from_toml_str(SAMPLE_POLICIES).unwrap();
        let exec = Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false));
        let engine = PolicyEngine::from_file(paths, file, exec.clone());

        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: true,
            })
            .await;
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: false,
                initial: true,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            exec.snapshot().is_empty(),
            "initial = true callbacks must never trigger rules or master_state reports"
        );
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn m1_three_core_rules_coalesce_cancel_and_custom_hook_at_most_once() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-m1-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        let file = PoliciesFile::from_toml_str(SAMPLE_POLICIES).unwrap();
        // 模拟远端 allow_remote_display_sleep = false（返回 NotSupported 不中断后续动作）。
        let exec = Arc::new(MockExecutor::new(
            vec!["mac-mini-m4".into(), "arch-130".into()],
            true,
        ));
        exec.allow_sleep("mac-mini-m4", true);
        exec.allow_sleep("arch-130", true);
        let engine = PolicyEngine::from_file(paths, file, exec.clone());

        // 1. USB Hub 到达：不匹配的 VID/PID 忽略，匹配的触发 ddc_switch。
        engine
            .on_sensor_event(SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::UsbHub,
                symbolic_link: r"\\?\USB#VID_0000&PID_0001#other".into(),
            })
            .await;
        assert!(exec.snapshot().is_empty());

        engine
            .on_sensor_event(SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::UsbHub,
                symbolic_link: r"\\?\USB#vid_1a86&pid_8091#5&1234#{f18a0e88}".into(),
            })
            .await;
        assert_eq!(
            exec.snapshot(),
            vec![RecordedCall::DdcSwitch {
                monitor_id: "main-4k".into(),
                target_host: "master-windows".into(),
            }]
        );

        // 2. master_display_off 在 coalesce_ms (120 ms) 内亮屏取消，不发 display_sleep。
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(40)).await;
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 1,
                initial: false,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert!(
            !exec.snapshot().iter().any(|c| matches!(
                c,
                RecordedCall::ExecAction {
                    action: PowerAction::DisplaySleep,
                    ..
                }
            )),
            "cancelled display_off debounce must not fire DisplaySleep"
        );

        // 3. master_display_off 持续超过 coalesce_ms：依次向 mac 与 arch 发送 DisplaySleep（即使前者 NotSupported）。
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let sleep_targets: Vec<String> = exec
            .snapshot()
            .into_iter()
            .filter_map(|c| match c {
                RecordedCall::ExecAction {
                    host_id,
                    action: PowerAction::DisplaySleep,
                    delivery: Delivery::AtLeastOnce,
                    ..
                } => Some(host_id),
                _ => None,
            })
            .collect();
        assert_eq!(sleep_targets, vec!["mac-mini-m4", "arch-130"]);

        // 4. master_session_unlocked 触发 DisplayWake 且上报 MasterState::Awake。
        engine.on_sensor_event(SensorEvent::SessionUnlocked).await;
        assert!(exec.snapshot().iter().any(|c| {
            matches!(
                c,
                RecordedCall::ExecAction {
                    host_id,
                    action: PowerAction::DisplayWake,
                    delivery: Delivery::AtLeastOnce,
                    ..
                } if host_id == "mac-mini-m4"
            )
        }));
        assert!(exec.snapshot().iter().any(|c| {
            matches!(
                c,
                RecordedCall::ReportMasterState {
                    host_id,
                    state: MasterState::Awake,
                } if host_id == "mac-mini-m4"
            )
        }));

        // 5. master_session_locked 触发 custom_hook 且强制 Delivery::AtMostOnce。
        engine.on_sensor_event(SensorEvent::SessionLocked).await;
        assert!(exec.snapshot().iter().any(|c| {
            matches!(
                c,
                RecordedCall::ExecAction {
                    host_id,
                    action: PowerAction::CustomHook,
                    hook_name: Some(name),
                    delivery: Delivery::AtMostOnce,
                } if host_id == "arch-130" && name == "pause-jobs"
            )
        }));

        // 6. policy.list 展示已触发时间戳。
        let listed = engine.list_rules().await;
        assert_eq!(listed.rules.len(), 4);
        assert!(listed.rules[0].last_triggered_at.is_some());

        engine.shutdown().await;
    }

    #[tokio::test]
    async fn policy_reload_rejects_invalid_and_preserves_last_good() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-reload-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.policies_toml(), SAMPLE_POLICIES).unwrap();

        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec).unwrap();
        assert_eq!(engine.list_rules().await.rules.len(), 4);

        // 写入非法策略（custom_hook 试图用 at_least_once）：reload 必须失败且保留原 4 条规则。
        std::fs::write(
            paths.policies_toml(),
            r#"
[[rules]]
id = "bad"
trigger = "master_session_locked"
actions = [{ host = "arch-130", type = "custom_hook", name = "x", delivery = "at_least_once" }]
"#,
        )
        .unwrap();
        assert!(matches!(
            engine.reload_from_disk().await,
            Err(PolicyError::InvalidConfig(_))
        ));
        assert_eq!(engine.list_rules().await.rules.len(), 4);

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reload_rechecks_newly_enabled_display_sleep_rules() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-reload-sleepauth-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let disabled = r#"
[[rules]]
id = "mixed-sleep"
trigger = "master_usb_arrived"
enabled = false
actions = [
  { type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" },
  { host = "mac", type = "display_sleep" },
]
"#;
        std::fs::write(paths.policies_toml(), disabled).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec.clone()).unwrap();

        let enabled = disabled.replace("enabled = false", "enabled = true");
        std::fs::write(paths.policies_toml(), enabled.clone()).unwrap();
        assert!(matches!(
            engine.reload_from_disk().await,
            Err(PolicyError::NotSupported(_))
        ));
        assert_eq!(
            engine.list_rules().await.rules[0].enabled,
            Some(false),
            "rejected reload must preserve the old disabled rule"
        );

        exec.allow_sleep("mac", true);
        let reloaded = engine.reload_from_disk().await.unwrap();
        assert_eq!(reloaded.rules_loaded, 1);
        assert_eq!(engine.list_rules().await.rules[0].enabled, Some(true));

        let added_target = enabled.replace(
            "  { host = \"mac\", type = \"display_sleep\" },",
            "  { host = \"mac\", type = \"display_sleep\" },\n  { host = \"other\", type = \"display_sleep\" },",
        );
        std::fs::write(paths.policies_toml(), added_target).unwrap();
        assert!(matches!(
            engine.reload_from_disk().await,
            Err(PolicyError::NotSupported(_))
        ));
        assert_eq!(
            engine.list_rules().await.rules[0].actions_count,
            2,
            "a newly added unauthorized sleep target must not be applied"
        );
        exec.allow_sleep("other", true);
        engine.reload_from_disk().await.unwrap();
        assert_eq!(engine.list_rules().await.rules[0].actions_count, 3);

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn startup_unverified_mixed_sleep_rule_waits_for_live_authorization() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-startup-sleepauth-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "mixed-sleep"
trigger = "master_usb_arrived"
enabled = true
actions = [
  { type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" },
  { host = "mac", type = "display_sleep" },
]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let disk_before = std::fs::read_to_string(paths.policies_toml()).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let triggered = Arc::new(StdMutex::new(Vec::new()));
        let observer_triggered = triggered.clone();
        let engine = PolicyEngine::load(paths.clone(), exec.clone())
            .unwrap()
            .with_trigger_observer(Arc::new(move |id| {
                observer_triggered.lock().unwrap().push(id.to_owned());
            }));
        let event = SensorEvent::DeviceArrival {
            class: DeviceInterfaceClass::UsbHub,
            symbolic_link: r"\\?\USB#vid_1a86&pid_8091#test".into(),
        };

        engine.on_sensor_event(event.clone()).await;
        assert!(
            exec.snapshot().is_empty(),
            "unauthorized startup rule must not run DDC or DisplaySleep actions"
        );
        assert!(triggered.lock().unwrap().is_empty());
        assert!(
            engine.list_rules().await.rules[0]
                .last_triggered_at
                .is_none()
        );
        assert!(
            engine
                .state
                .lock()
                .await
                .unverified_sleep_rules
                .contains("mixed-sleep")
        );
        assert_eq!(
            std::fs::read_to_string(paths.policies_toml()).unwrap(),
            disk_before,
            "startup authorization checks must never rewrite policies.toml"
        );

        exec.allow_sleep("mac", true);
        engine.on_sensor_event(event).await;
        assert_eq!(
            triggered.lock().unwrap().as_slice(),
            &["mixed-sleep".to_owned()]
        );
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::DdcSwitch { monitor_id, target_host }
                if monitor_id == "main-4k" && target_host == "master-windows"
        )));
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::ExecAction {
                host_id,
                action: PowerAction::DisplaySleep,
                ..
            } if host_id == "mac"
        )));
        assert!(
            !engine
                .state
                .lock()
                .await
                .unverified_sleep_rules
                .contains("mixed-sleep")
        );
        assert_eq!(
            std::fs::read_to_string(paths.policies_toml()).unwrap(),
            disk_before
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn disable_reenable_invalidates_in_flight_rule_actions() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-generation-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "multi-action"
trigger = "master_usb_arrived"
enabled = true
actions = [
  { type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" },
  { host = "mac", type = "custom_hook", name = "after-switch", delivery = "at_most_once" },
]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let exec = Arc::new(BlockingExecutor {
            calls: StdMutex::new(Vec::new()),
            block_first_ddc: StdMutex::new(true),
            ddc_started: Arc::new(tokio::sync::Notify::new()),
            ddc_release: Arc::new(tokio::sync::Notify::new()),
        });
        let engine = Arc::new(PolicyEngine::load(paths, exec.clone()).unwrap());
        let event = SensorEvent::DeviceArrival {
            class: DeviceInterfaceClass::UsbHub,
            symbolic_link: r"\\?\USB#vid_1a86&pid_8091#test".into(),
        };

        let first = tokio::spawn({
            let engine = engine.clone();
            let event = event.clone();
            async move { engine.on_sensor_event(event).await }
        });
        tokio::time::timeout(Duration::from_secs(2), exec.ddc_started.notified())
            .await
            .expect("first action must start");
        engine.set_enabled("multi-action", false).await.unwrap();
        engine.set_enabled("multi-action", true).await.unwrap();
        exec.ddc_release.notify_one();
        first.await.unwrap();
        assert_eq!(
            exec.calls.lock().unwrap().len(),
            1,
            "old trigger must not run actions after a disable/re-enable generation change"
        );

        engine.on_sensor_event(event).await;
        {
            let calls = exec.calls.lock().unwrap();
            assert_eq!(calls.len(), 3, "a fresh trigger must run every action");
            assert!(matches!(
                calls[2],
                RecordedCall::ExecAction {
                    action: PowerAction::CustomHook,
                    ..
                }
            ));
        }
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn matched_rule_generations_are_captured_before_sequential_execution() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-matched-gen-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "first"
trigger = "master_usb_arrived"
enabled = true
actions = [{ type = "ddc_switch", monitor_id = "first-monitor", target_host = "master-windows" }]

[[rules]]
id = "second"
trigger = "master_usb_arrived"
enabled = true
actions = [{ type = "ddc_switch", monitor_id = "second-monitor", target_host = "master-windows" }]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let exec = Arc::new(BlockingExecutor {
            calls: StdMutex::new(Vec::new()),
            block_first_ddc: StdMutex::new(true),
            ddc_started: Arc::new(tokio::sync::Notify::new()),
            ddc_release: Arc::new(tokio::sync::Notify::new()),
        });
        let engine = Arc::new(PolicyEngine::load(paths, exec.clone()).unwrap());
        let event = SensorEvent::DeviceArrival {
            class: DeviceInterfaceClass::UsbHub,
            symbolic_link: r"\\?\USB#vid_1a86&pid_8091#test".into(),
        };

        let first = tokio::spawn({
            let engine = engine.clone();
            let event = event.clone();
            async move { engine.on_sensor_event(event).await }
        });
        tokio::time::timeout(Duration::from_secs(2), exec.ddc_started.notified())
            .await
            .expect("first rule must start");
        engine.set_enabled("second", false).await.unwrap();
        engine.set_enabled("second", true).await.unwrap();
        exec.ddc_release.notify_one();
        first.await.unwrap();
        {
            let calls = exec.calls.lock().unwrap();
            assert_eq!(
                calls.len(),
                1,
                "old matched trigger must not run re-enabled second rule"
            );
            assert!(matches!(
                calls[0],
                RecordedCall::DdcSwitch { ref monitor_id, .. } if monitor_id == "first-monitor"
            ));
        }

        engine.on_sensor_event(event).await;
        {
            let calls = exec.calls.lock().unwrap();
            assert_eq!(calls.len(), 3, "a fresh trigger must run both rules");
            assert!(matches!(
                calls[2],
                RecordedCall::DdcSwitch { ref monitor_id, .. } if monitor_id == "second-monitor"
            ));
        }
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn matched_debounced_rule_generation_is_captured_before_waiting() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-debounce-gen-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "immediate"
trigger = "master_display_off"
enabled = true
actions = [{ type = "ddc_switch", monitor_id = "immediate-monitor", target_host = "master-windows" }]

[[rules]]
id = "debounced"
trigger = "master_display_off"
enabled = true
coalesce_ms = 80
actions = [{ type = "ddc_switch", monitor_id = "debounced-monitor", target_host = "master-windows" }]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let exec = Arc::new(BlockingExecutor {
            calls: StdMutex::new(Vec::new()),
            block_first_ddc: StdMutex::new(true),
            ddc_started: Arc::new(tokio::sync::Notify::new()),
            ddc_release: Arc::new(tokio::sync::Notify::new()),
        });
        let engine = Arc::new(PolicyEngine::load(paths, exec.clone()).unwrap());
        let event = SensorEvent::DisplayState {
            state: 0,
            initial: false,
        };

        let first = tokio::spawn({
            let engine = engine.clone();
            let event = event.clone();
            async move { engine.on_sensor_event(event).await }
        });
        tokio::time::timeout(Duration::from_secs(2), exec.ddc_started.notified())
            .await
            .expect("immediate rule must start");
        engine.set_enabled("debounced", false).await.unwrap();
        engine.set_enabled("debounced", true).await.unwrap();
        exec.ddc_release.notify_one();
        first.await.unwrap();
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert_eq!(
            exec.calls.lock().unwrap().len(),
            1,
            "old matched trigger must not schedule a re-enabled debounced rule"
        );

        engine.on_sensor_event(event).await;
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert_eq!(
            exec.calls.lock().unwrap().len(),
            3,
            "a fresh trigger must run immediate and debounced rules"
        );
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn set_enabled_persists_and_disabled_rules_do_not_execute() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-toggle-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.policies_toml(), SAMPLE_POLICIES).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec.clone()).unwrap();

        let usb_disabled = engine
            .set_enabled("usb-hub-switch-to-master", false)
            .await
            .unwrap();
        assert_eq!(usb_disabled.enabled, Some(false));
        let wake_disabled = engine
            .set_enabled("master-unlock-wake", false)
            .await
            .unwrap();
        assert_eq!(wake_disabled.enabled, Some(false));
        assert!(
            std::fs::read_to_string(paths.policies_toml())
                .unwrap()
                .contains("enabled = false")
        );

        // 新引擎从磁盘重载后，USB 与 wake 两条既有启用规则都必须保持禁用。
        let reloaded = PolicyEngine::load(paths.clone(), exec.clone()).unwrap();
        let reload_rules = reloaded.list_rules().await.rules;
        for id in ["usb-hub-switch-to-master", "master-unlock-wake"] {
            assert_eq!(
                reload_rules.iter().find(|r| r.id == id).unwrap().enabled,
                Some(false),
                "reloaded engine must preserve disabled {id}"
            );
        }

        engine
            .on_sensor_event(SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::UsbHub,
                symbolic_link: r"\\?\USB#vid_1a86&pid_8091#5&1234#{f18a0e88}".into(),
            })
            .await;
        engine.on_sensor_event(SensorEvent::SessionUnlocked).await;
        assert!(
            exec.snapshot().is_empty(),
            "disabled USB/wake rules must not execute"
        );

        let usb_enabled = engine
            .set_enabled("usb-hub-switch-to-master", true)
            .await
            .unwrap();
        assert_eq!(usb_enabled.enabled, Some(true));
        let wake_enabled = engine
            .set_enabled("master-unlock-wake", true)
            .await
            .unwrap();
        assert_eq!(wake_enabled.enabled, Some(true));
        engine
            .on_sensor_event(SensorEvent::DeviceArrival {
                class: DeviceInterfaceClass::UsbHub,
                symbolic_link: r"\\?\USB#vid_1a86&pid_8091#5&1234#{f18a0e88}".into(),
            })
            .await;
        engine.on_sensor_event(SensorEvent::SessionUnlocked).await;
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::DdcSwitch { monitor_id, target_host }
                if monitor_id == "main-4k" && target_host == "master-windows"
        )));
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::ExecAction {
                host_id,
                action: PowerAction::DisplayWake,
                ..
            } if host_id == "mac-mini-m4"
        )));

        engine.shutdown().await;
        reloaded.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn display_sleep_enable_requires_live_authorization_and_disable_cancels_pending() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-sleepauth-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "sleep-default-off"
trigger = "master_display_off"
coalesce_ms = 100
actions = [
  { host = "mac", type = "display_sleep" },
  { host = "other", type = "display_sleep" },
  { host = "mac", type = "display_sleep" },
]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec.clone()).unwrap();
        assert_eq!(engine.list_rules().await.rules[0].enabled, Some(false));

        assert!(matches!(
            engine.check_enable("missing").await,
            Err(PolicyError::InvalidParams(_))
        ));
        assert!(
            !exec
                .snapshot()
                .iter()
                .any(|call| matches!(call, RecordedCall::ExecAction { .. }))
        );

        // 未报告授权（unknown）与显式 false 都 fail closed，且不写盘。
        let disk_before = std::fs::read_to_string(paths.policies_toml()).unwrap();
        assert!(!engine.check_enable("sleep-default-off").await.unwrap());
        assert!(matches!(
            engine.set_enabled("sleep-default-off", true).await,
            Err(PolicyError::NotSupported(_))
        ));
        exec.allow_sleep("mac", false);
        exec.allow_sleep("other", false);
        assert!(matches!(
            engine.set_enabled("sleep-default-off", true).await,
            Err(PolicyError::NotSupported(_))
        ));

        // 单个目标授权但另一个去重目标拒绝时，预检与实际启用都 fail closed。
        exec.allow_sleep("mac", true);
        assert!(!engine.check_enable("sleep-default-off").await.unwrap());
        assert!(matches!(
            engine.set_enabled("sleep-default-off", true).await,
            Err(PolicyError::NotSupported(_))
        ));

        // 两个不同目标全部授权后预检为 true；预检本身绝不写盘。
        exec.allow_sleep("other", true);
        assert!(engine.check_enable("sleep-default-off").await.unwrap());
        assert_eq!(
            std::fs::read_to_string(paths.policies_toml()).unwrap(),
            disk_before,
            "read-only preflight must leave policies.toml byte-for-byte unchanged"
        );

        // 预检不是授权凭证：撤销任一目标后，真正的启用转换必须重新核验并失败。
        exec.allow_sleep("other", false);
        assert!(matches!(
            engine.set_enabled("sleep-default-off", true).await,
            Err(PolicyError::NotSupported(_))
        ));
        assert_eq!(
            std::fs::read_to_string(paths.policies_toml()).unwrap(),
            disk_before,
            "failed authorization must leave policies.toml byte-for-byte unchanged"
        );
        assert!(!disk_before.contains("enabled = true"));
        assert_eq!(engine.list_rules().await.rules[0].enabled, Some(false));

        exec.allow_sleep("other", true);
        let summary = engine.set_enabled("sleep-default-off", true).await.unwrap();
        assert_eq!(summary.enabled, Some(true));
        assert!(
            std::fs::read_to_string(paths.policies_toml())
                .unwrap()
                .contains("enabled = true")
        );

        // 关闭授权后禁用不需要远端连接；同时取消尚未开始的防抖执行。
        exec.allow_sleep("mac", false);
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        let disabled = engine
            .set_enabled("sleep-default-off", false)
            .await
            .unwrap();
        assert_eq!(disabled.enabled, Some(false));
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert!(!exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::ExecAction {
                action: PowerAction::DisplaySleep,
                ..
            }
        )));

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn same_config_reload_does_not_cancel_pending_debounce() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-reload-same-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let toml = r#"
[[rules]]
id = "sleep-enabled"
trigger = "master_display_off"
enabled = true
coalesce_ms = 100
actions = [{ host = "mac", type = "display_sleep" }]
"#;
        std::fs::write(paths.policies_toml(), toml).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec.clone()).unwrap();
        exec.allow_sleep("mac", true);

        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        let reloaded = engine.reload_from_disk().await.unwrap();
        assert_eq!(reloaded.rules_loaded, 1);
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::ExecAction {
                host_id,
                action: PowerAction::DisplaySleep,
                ..
            } if host_id == "mac"
        )));

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rule_generations_track_only_current_rules_and_never_reuse_ids() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-rule-gen-bounded-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec).unwrap();
        let rule_toml = |id: &str| {
            format!(
                r#"
[[rules]]
id = "{id}"
trigger = "master_usb_arrived"
enabled = true
actions = [{{ type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" }}]
"#
            )
        };

        std::fs::write(paths.policies_toml(), rule_toml("reused")).unwrap();
        engine.reload_from_disk().await.unwrap();
        let first_generation = engine
            .state
            .lock()
            .await
            .rule_generations
            .get("reused")
            .copied()
            .unwrap();
        for index in 0..16 {
            std::fs::write(paths.policies_toml(), rule_toml(&format!("rule-{index}"))).unwrap();
            engine.reload_from_disk().await.unwrap();
            let st = engine.state.lock().await;
            assert_eq!(st.rule_generations.len(), st.file.rules.len());
            assert!(!st.rule_generations.contains_key("reused"));
        }
        std::fs::write(paths.policies_toml(), "").unwrap();
        engine.reload_from_disk().await.unwrap();
        assert!(engine.state.lock().await.rule_generations.is_empty());

        std::fs::write(paths.policies_toml(), rule_toml("reused")).unwrap();
        engine.reload_from_disk().await.unwrap();
        let st = engine.state.lock().await;
        assert_eq!(st.rule_generations.len(), st.file.rules.len());
        assert!(
            st.rule_generations.get("reused").copied().unwrap() > first_generation,
            "recreated rule id must receive a fresh monotonic generation"
        );
        drop(st);
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn set_enabled_rejects_missing_rule_and_disk_conflict_without_clobbering() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-conflict-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.policies_toml(), SAMPLE_POLICIES).unwrap();
        let exec = Arc::new(MockExecutor::new(vec![], false));
        let engine = PolicyEngine::load(paths.clone(), exec).unwrap();

        assert!(matches!(
            engine.set_enabled("missing", false).await,
            Err(PolicyError::InvalidParams(_))
        ));

        // 外部编辑器先落盘：set_enabled 必须失败并保留内存与外部磁盘内容，绝不回写覆盖。
        let external = SAMPLE_POLICIES.replace(
            "id = \"custom-lock-hook\"",
            "id = \"custom-lock-hook\"\nenabled = false",
        );
        std::fs::write(paths.policies_toml(), &external).unwrap();
        assert!(matches!(
            engine.set_enabled("usb-hub-switch-to-master", false).await,
            Err(PolicyError::InvalidParams(_))
        ));
        assert_eq!(
            std::fs::read_to_string(paths.policies_toml()).unwrap(),
            external
        );
        assert_eq!(
            engine
                .list_rules()
                .await
                .rules
                .iter()
                .find(|r| r.id == "usb-hub-switch-to-master")
                .unwrap()
                .enabled,
            Some(true)
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn live_policy_ddc_switch_resyncs_after_external_osd_switch() {
        use crate::check::CheckOptions;
        use crate::display::{
            DisplayCoordinatorConfig, DisplayError, LocalDdcBackend, MASTER_HOST_ID,
            RemoteDisplayBackend,
        };
        use crate::registry::RegistryConfig;
        use crate::win32::ddc::{Win32DdcError, Win32Display};
        use std::sync::atomic::{AtomicBool, Ordering};
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;
        use ws_proto::config::displays::DisplaysFile;
        use ws_proto::wire::rpc::{
            CaptureTarget, DisplayInfo, EnsureCaptureTargetResult, SetVcpParams, VcpValue,
        };

        struct SwitchableLocalDdc {
            windows_active: Arc<AtomicBool>,
        }
        impl LocalDdcBackend for SwitchableLocalDdc {
            fn enumerate(&self) -> Result<Vec<Win32Display>, Win32DdcError> {
                Ok(vec![])
            }
            fn read_vcp(&self, _edid_hash: &str, _code: u8) -> Result<(u16, u16), Win32DdcError> {
                if self.windows_active.load(Ordering::SeqCst) {
                    Ok((0x1B, 0xFF))
                } else {
                    Err(Win32DdcError::NotActiveSource)
                }
            }
            fn set_vcp(
                &self,
                _edid_hash: &str,
                _code: u8,
                _value: u16,
            ) -> Result<(), Win32DdcError> {
                Err(Win32DdcError::NotActiveSource)
            }
        }

        struct SwitchableRemoteDisplay {
            windows_active: Arc<AtomicBool>,
            mac_spki: String,
            mac_writes: Arc<StdMutex<Vec<SetVcpParams>>>,
        }
        impl RemoteDisplayBackend for SwitchableRemoteDisplay {
            fn known_hosts(&self) -> crate::display::BoxFuture<'_, Vec<String>> {
                Box::pin(async { vec!["mac-mini-m4".into()] })
            }
            fn host_spki(&self, host_id: &str) -> crate::display::BoxFuture<'_, Option<String>> {
                let spki = (host_id == "mac-mini-m4").then(|| self.mac_spki.clone());
                Box::pin(async move { spki })
            }
            fn list_displays(
                &self,
                _host_id: &str,
            ) -> crate::display::BoxFuture<'_, Result<Vec<DisplayInfo>, DisplayError>> {
                Box::pin(async { Ok(vec![]) })
            }
            fn read_vcp(
                &self,
                host_id: &str,
                _edid_hash: &str,
                _code: u8,
            ) -> crate::display::BoxFuture<'_, Result<VcpValue, DisplayError>> {
                let is_mac = host_id == "mac-mini-m4";
                let mac_active = !self.windows_active.load(Ordering::SeqCst);
                Box::pin(async move {
                    if is_mac && mac_active {
                        Ok(VcpValue {
                            value: 0x11,
                            max: 0xFF,
                        })
                    } else {
                        Err(DisplayError::NotSupported("not active".into()))
                    }
                })
            }
            fn set_vcp(
                &self,
                host_id: &str,
                params: SetVcpParams,
            ) -> crate::display::BoxFuture<'_, Result<(), DisplayError>> {
                let host_owned = host_id.to_owned();
                let is_mac = host_owned == "mac-mini-m4";
                let windows_active = self.windows_active.clone();
                let writes = self.mac_writes.clone();
                Box::pin(async move {
                    if !is_mac {
                        return Err(DisplayError::NotFound(host_owned));
                    }
                    writes.lock().expect("writes lock").push(params.clone());
                    if params.value == 0x1B {
                        windows_active.store(true, Ordering::SeqCst);
                    }
                    Ok(())
                })
            }
            fn ensure_capture_target(
                &self,
                _host_id: &str,
                _target: CaptureTarget,
            ) -> crate::display::BoxFuture<'_, Result<EnsureCaptureTargetResult, DisplayError>>
            {
                Box::pin(async { Err(DisplayError::NotSupported("unused".into())) })
            }
        }

        let displays_toml = r#"
[[monitors]]
id = "main-4k"
label = "XMI27A1"
mode = "shared_multi_input"
edid_hash = "xmi27a1-66a124b6238499cd"
switch_cooldown_s = 0

[[monitors.inputs]]
host_id = "master-windows"
port_label = "USB-C"
vcp_code = 0x60
vcp_value = 0x1B
vcp_readback = "active_only"
hpd_on_switch_away = "kept"

[[monitors.inputs]]
host_id = "mac-mini-m4"
port_label = "HDMI-1"
vcp_code = 0x60
vcp_value = 0x11
vcp_readback = "active_only"
hpd_on_switch_away = "kept"
"#;
        let displays_file = DisplaysFile::from_toml_str(displays_toml).unwrap();
        let windows_active = Arc::new(AtomicBool::new(true));
        let mac_writes = Arc::new(StdMutex::new(Vec::new()));
        let master_spki = "11".repeat(32);
        let mac_spki = "22".repeat(32);

        let mut cfg = DisplayCoordinatorConfig::new(master_spki, displays_file.clone());
        cfg.confirm_window = Duration::from_millis(200);
        cfg.confirm_poll_interval = Duration::from_millis(20);
        let display = Arc::new(DisplayCoordinator::new(
            cfg,
            Arc::new(SwitchableLocalDdc {
                windows_active: windows_active.clone(),
            }),
            Arc::new(SwitchableRemoteDisplay {
                windows_active: windows_active.clone(),
                mac_spki: mac_spki.clone(),
                mac_writes: mac_writes.clone(),
            }),
        ));

        // 1. 先推导并缓存 owner = master-windows。
        let initial_owner = display.derive_owner(&displays_file.monitors[0]).await;
        assert!(matches!(
            initial_owner,
            crate::display::DerivedOwner::Known { ref config_host_id, .. }
            if config_host_id == MASTER_HOST_ID
        ));

        // 2. 模拟用户通过显示器 OSD 切到 Mac：Windows read_vcp 报 0xC0262589，Mac 成为真实 owner。
        windows_active.store(false, Ordering::SeqCst);

        // 3. 经 LivePolicyExecutor::ddc_switch 切回 master-windows：必须强制重探测并向 Mac 发 set_vcp。
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-r1-2-{}-{:016x}",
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
        let exec = LivePolicyExecutor::new(registry.clone(), display);
        exec.ddc_switch("main-4k", MASTER_HOST_ID)
            .await
            .expect("ddc_switch should re-probe Mac owner and switch back to Windows");

        let recorded = mac_writes.lock().expect("writes lock").clone();
        assert_eq!(
            recorded.len(),
            1,
            "ddc_switch must force_resync and dispatch set_vcp to Mac instead of short-circuiting on stale cache"
        );
        assert_eq!(recorded[0].value, 0x1B);
        assert_eq!(recorded[0].expected_owner, mac_spki);

        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    fn editor_spec(
        id: &str,
        trigger: LocalPolicyTrigger,
        actions: Vec<LocalPolicyActionSpec>,
    ) -> LocalPolicyRuleSpec {
        LocalPolicyRuleSpec {
            id: id.into(),
            trigger,
            actions,
            enabled: None,
            match_vid_pid: None,
            coalesce_ms: None,
        }
    }

    fn wake_spec(id: &str) -> LocalPolicyRuleSpec {
        editor_spec(
            id,
            LocalPolicyTrigger::MasterSessionUnlocked,
            vec![LocalPolicyActionSpec {
                r#type: LocalPolicyActionKind::DisplayWake,
                monitor_id: None,
                target_host: None,
                host: Some("mac-mini-m4".into()),
                name: None,
                delivery: None,
            }],
        )
    }

    #[test]
    fn policy_editor_validates_ddc_targets_ids_and_usb_vid_pid() {
        let current = PoliciesFile { rules: vec![] };
        let hosts = vec!["mac-mini-m4".to_owned()];
        let monitors = vec![(
            "main-4k".to_owned(),
            vec!["master-windows".to_owned(), "mac-mini-m4".to_owned()],
        )];
        let mut ddc = editor_spec(
            "ddc-rule",
            LocalPolicyTrigger::MasterUsbArrived,
            vec![LocalPolicyActionSpec {
                r#type: LocalPolicyActionKind::DdcSwitch,
                monitor_id: Some("main-4k".into()),
                target_host: Some("mac-mini-m4".into()),
                host: None,
                name: None,
                delivery: None,
            }],
        );
        ddc.match_vid_pid = Some("VID_1A86&PID_8091".into());
        let (result, _) = validate_rule_spec(
            &LocalPolicyValidateParams {
                rule: ddc.clone(),
                original_id: None,
            },
            &current,
            &hosts,
            &monitors,
        );
        assert!(result.valid, "{:?}", result.errors);
        ddc.actions[0].target_host = Some("arch-130".into());
        let (result, _) = validate_rule_spec(
            &LocalPolicyValidateParams {
                rule: ddc,
                original_id: None,
            },
            &current,
            &hosts,
            &monitors,
        );
        assert!(!result.valid);
        assert!(
            result
                .errors
                .iter()
                .any(|error| error.contains("target input"))
        );
    }

    #[test]
    fn policy_vid_pid_is_trimmed_and_uppercased_before_validation_and_storage() {
        let current = PoliciesFile { rules: vec![] };
        let mut spec = editor_spec(
            "usb-rule",
            LocalPolicyTrigger::MasterUsbArrived,
            vec![LocalPolicyActionSpec {
                r#type: LocalPolicyActionKind::DisplayWake,
                monitor_id: None,
                target_host: None,
                host: Some("mac-mini-m4".into()),
                name: None,
                delivery: None,
            }],
        );
        spec.match_vid_pid = Some(" vid_1a86&pid_8091 ".into());
        let (result, rule) = validate_rule_spec(
            &LocalPolicyValidateParams {
                rule: spec,
                original_id: None,
            },
            &current,
            &["mac-mini-m4".to_owned()],
            &[],
        );
        assert!(result.valid, "{:?}", result.errors);
        assert_eq!(
            rule.unwrap().match_vid_pid.as_deref(),
            Some("VID_1A86&PID_8091")
        );
    }

    #[tokio::test]
    async fn policy_put_replaces_renamed_rule_in_place_without_reordering() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-order-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let initial = PoliciesFile {
            rules: vec![
                Rule {
                    id: "first".into(),
                    trigger: Trigger::MasterSessionUnlocked,
                    enabled: None,
                    match_vid_pid: None,
                    coalesce_ms: None,
                    actions: vec![Action::DisplayWake {
                        host: "mac-mini-m4".into(),
                    }],
                },
                Rule {
                    id: "second".into(),
                    trigger: Trigger::MasterSessionUnlocked,
                    enabled: None,
                    match_vid_pid: None,
                    coalesce_ms: None,
                    actions: vec![Action::DisplayWake {
                        host: "mac-mini-m4".into(),
                    }],
                },
            ],
        };
        std::fs::write(paths.policies_toml(), initial.to_toml_string().unwrap()).unwrap();
        let engine = PolicyEngine::load(
            paths.clone(),
            Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false)),
        )
        .unwrap();
        engine
            .put_rule(LocalPolicyPutParams {
                rule: wake_spec("renamed"),
                original_id: Some("first".into()),
            })
            .await
            .unwrap();
        let disk =
            PoliciesFile::from_toml_str(&std::fs::read_to_string(paths.policies_toml()).unwrap())
                .unwrap();
        assert_eq!(
            disk.rules
                .iter()
                .map(|rule| rule.id.as_str())
                .collect::<Vec<_>>(),
            vec!["renamed", "second"]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn policy_debounce_cancellation_is_scoped_to_its_trigger() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-debounce-scope-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let mut display = wake_spec("display-debounce");
        display.trigger = LocalPolicyTrigger::MasterDisplayOff;
        display.coalesce_ms = Some(60_000);
        let mut lid = wake_spec("lid-debounce");
        lid.trigger = LocalPolicyTrigger::MasterLidClosed;
        lid.coalesce_ms = Some(60_000);
        let file = PoliciesFile {
            rules: vec![
                Rule {
                    id: display.id.clone(),
                    trigger: Trigger::MasterDisplayOff,
                    enabled: None,
                    match_vid_pid: None,
                    coalesce_ms: display.coalesce_ms,
                    actions: vec![Action::DisplayWake {
                        host: "mac-mini-m4".into(),
                    }],
                },
                Rule {
                    id: lid.id.clone(),
                    trigger: Trigger::MasterLidClosed,
                    enabled: None,
                    match_vid_pid: None,
                    coalesce_ms: lid.coalesce_ms,
                    actions: vec![Action::DisplayWake {
                        host: "mac-mini-m4".into(),
                    }],
                },
            ],
        };
        let engine = PolicyEngine::from_file(
            paths,
            file,
            Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false)),
        );
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: false,
                initial: false,
            })
            .await;
        assert_eq!(engine.state.lock().await.pending_display_off.len(), 2);
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 1,
                initial: false,
            })
            .await;
        {
            let state = engine.state.lock().await;
            assert_eq!(state.pending_display_off.len(), 1);
            assert!(state.pending_display_off.contains_key("lid-debounce"));
        }
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: false,
                initial: false,
            })
            .await;
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: true,
                initial: false,
            })
            .await;
        assert!(engine.state.lock().await.pending_display_off.is_empty());
        engine
            .on_sensor_event(SensorEvent::DisplayState {
                state: 0,
                initial: false,
            })
            .await;
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: true,
                initial: false,
            })
            .await;
        {
            let state = engine.state.lock().await;
            assert_eq!(state.pending_display_off.len(), 1);
            assert!(state.pending_display_off.contains_key("display-debounce"));
        }
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn policy_editor_validate_put_delete_and_action_specs_are_atomic() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-editor-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let initial = PoliciesFile {
            rules: vec![Rule {
                id: "old-rule".into(),
                trigger: Trigger::MasterSessionUnlocked,
                enabled: None,
                match_vid_pid: None,
                coalesce_ms: None,
                actions: vec![Action::DisplayWake {
                    host: "mac-mini-m4".into(),
                }],
            }],
        };
        std::fs::write(paths.policies_toml(), initial.to_toml_string().unwrap()).unwrap();
        let engine = PolicyEngine::load(
            paths.clone(),
            Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false)),
        )
        .unwrap();
        let mut renamed = wake_spec("new-rule");
        renamed.coalesce_ms = Some(100);
        let validation = engine
            .validate_rule(LocalPolicyValidateParams {
                rule: renamed.clone(),
                original_id: Some("old-rule".into()),
            })
            .await
            .unwrap();
        assert!(validation.valid, "{:?}", validation.errors);
        let summary = engine
            .put_rule(LocalPolicyPutParams {
                rule: renamed,
                original_id: Some("old-rule".into()),
            })
            .await
            .unwrap();
        assert_eq!(summary.id, "new-rule");
        assert_eq!(summary.action_specs.unwrap().len(), 1);
        let disk =
            PoliciesFile::from_toml_str(&std::fs::read_to_string(paths.policies_toml()).unwrap())
                .unwrap();
        assert_eq!(disk.rules.len(), 1);
        assert_eq!(disk.rules[0].id, "new-rule");
        assert!(
            engine
                .delete_rule(LocalPolicyDeleteParams {
                    id: "new-rule".into()
                })
                .await
                .unwrap()
                .deleted
        );
        assert!(engine.list_rules().await.rules.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn policy_editor_rejects_unauthorized_enabled_sleep_but_saves_disabled_draft() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-sleep-editor-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        std::fs::write(
            paths.policies_toml(),
            PoliciesFile { rules: vec![] }.to_toml_string().unwrap(),
        )
        .unwrap();
        let engine = PolicyEngine::load(
            paths.clone(),
            Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false)),
        )
        .unwrap();
        let mut sleep = editor_spec(
            "sleep-draft",
            LocalPolicyTrigger::MasterLidClosed,
            vec![LocalPolicyActionSpec {
                r#type: LocalPolicyActionKind::DisplaySleep,
                monitor_id: None,
                target_host: None,
                host: Some("mac-mini-m4".into()),
                name: None,
                delivery: None,
            }],
        );
        sleep.enabled = Some(true);
        let validation = engine
            .validate_rule(LocalPolicyValidateParams {
                rule: sleep.clone(),
                original_id: None,
            })
            .await
            .unwrap();
        assert!(validation.valid);
        assert!(validation.requires_remote_sleep_auth);
        assert_eq!(validation.remote_sleep_allowed, Some(false));
        assert!(matches!(
            engine
                .put_rule(LocalPolicyPutParams {
                    rule: sleep.clone(),
                    original_id: None
                })
                .await,
            Err(PolicyError::NotSupported(_))
        ));
        sleep.enabled = Some(false);
        let saved = engine
            .put_rule(LocalPolicyPutParams {
                rule: sleep,
                original_id: None,
            })
            .await
            .unwrap();
        assert_eq!(saved.enabled, Some(false));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn policy_editor_rejects_at_least_once_hook_and_lid_trigger_executes() {
        let root = std::env::temp_dir().join(format!(
            "wsh-pol-lid-editor-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let exec = Arc::new(MockExecutor::new(vec!["mac-mini-m4".into()], false));
        let engine = PolicyEngine::from_file(
            paths,
            PoliciesFile {
                rules: vec![Rule {
                    id: "lid-wake".into(),
                    trigger: Trigger::MasterLidClosed,
                    enabled: None,
                    match_vid_pid: None,
                    coalesce_ms: None,
                    actions: vec![Action::DisplayWake {
                        host: "mac-mini-m4".into(),
                    }],
                }],
            },
            exec.clone(),
        );
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: false,
                initial: true,
            })
            .await;
        assert!(exec.snapshot().is_empty());
        engine
            .on_sensor_event(SensorEvent::LidState {
                open: false,
                initial: false,
            })
            .await;
        assert!(exec.snapshot().iter().any(|call| matches!(
            call,
            RecordedCall::ExecAction {
                action: PowerAction::DisplayWake,
                ..
            }
        )));

        let bad_hook = editor_spec(
            "bad-hook",
            LocalPolicyTrigger::MasterSessionLocked,
            vec![LocalPolicyActionSpec {
                r#type: LocalPolicyActionKind::CustomHook,
                monitor_id: None,
                target_host: None,
                host: Some("mac-mini-m4".into()),
                name: Some("pause-jobs".into()),
                delivery: Some(Delivery::AtLeastOnce),
            }],
        );
        let validation = engine
            .validate_rule(LocalPolicyValidateParams {
                rule: bad_hook,
                original_id: None,
            })
            .await
            .unwrap();
        assert!(!validation.valid);
        assert!(
            validation
                .errors
                .iter()
                .any(|error| error.contains("at_most_once"))
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
