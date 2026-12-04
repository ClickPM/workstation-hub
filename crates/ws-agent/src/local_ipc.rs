//! `ws-local` 命名管道本地 IPC 服务端与有界状态订阅扇出（02 § 4.1、规则 7 / 12）。
//!
//! 关键安全与资源不变量：
//! 1. **Windows 命名管道加固**：复用 `win32::ipc::create_pipe_instance`（单用户 SID DACL +
//!    `PIPE_REJECT_REMOTE_CLIENTS` + 首实例 `FILE_FLAG_FIRST_PIPE_INSTANCE`防抢占）。
//! 2. **有界并发与超时**：最多 [`MAX_LOCAL_CLIENTS`]（16）个并发客户端，超出即拒绝；
//!    握手、帧体读取与写出均受超时保护，慢速或挂死客户端不会拖垮服务端。
//! 3. **256 有界订阅队列与溢出重同步**：每订阅者维护长度上限为 [`SUBSCRIBER_QUEUE_LEN`]（256）的
//!    增量队列；溢出时清空积压增量，按顺序下发 [`ResyncRequired`] 与最新全量 [`StateSnapshot`]，
//!    慢速 UI 客户端绝不反压阻塞 `ws-agent`。
//! 4. **R4–R6 方法路由边界**：`stream.*`、`clipboard.*`、`discover.*`、`hosts.pair_cpace` 与
//!    策略编辑方法均接入 `LocalService`；daemon 专属 `trust.add_client` / `trust.pair_*` 返回 `not_supported`。

use crate::bootstrap::BootstrapObserver;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex as TokioMutex, Notify, Semaphore, mpsc, watch};
use ws_proto::RawCbor;
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::local::{
    LocalBootstrapProgress, LocalCancelBootstrapParams, LocalCancelBootstrapResult,
    LocalChannelForceParams, LocalChannelForceResult, LocalClipboardCancelParams,
    LocalClipboardCancelResult, LocalClipboardPullParams, LocalClipboardPullResult,
    LocalClipboardSettingsParams, LocalClipboardState, LocalClipboardStatusParams,
    LocalClipboardStatusResult, LocalDiscoverResult, LocalDiscoverScanParams,
    LocalDisplayEnsureCaptureTargetParams, LocalDisplayListParams, LocalDisplayListResult,
    LocalDisplayReadVcpParams, LocalDisplaySetVcpParams, LocalDisplaySetVcpResult, LocalHello,
    LocalHostPrivacyStatusParams, LocalHostPrivacyStatusResult, LocalHostsBootstrapParams,
    LocalHostsBootstrapResult, LocalHostsCheckParams, LocalHostsCheckResult, LocalHostsListResult,
    LocalHostsPairCpaceParams, LocalHostsPairCpaceResult, LocalHostsPutEndpointsParams,
    LocalHostsPutParams, LocalHostsPutResult, LocalHostsRemoveParams, LocalHostsRemoveResult,
    LocalMessage, LocalMethod, LocalPolicyCheckEnableParams, LocalPolicyCheckEnableResult,
    LocalPolicyDeleteParams, LocalPolicyDeleteResult, LocalPolicyListResult, LocalPolicyPutParams,
    LocalPolicyReloadResult, LocalPolicyRuleSummary, LocalPolicySetEnabledParams,
    LocalPolicyValidateParams, LocalPolicyValidateResult, LocalRequest, LocalResponse,
    LocalStreamPairParams, LocalStreamPairResult, LocalStreamStartParams, LocalStreamStartResult,
    LocalStreamStopParams, LocalStreamStopResult, LocalSubscribeResult, LocalTrustListResult,
    LocalTrustRemoveParams, LocalTrustRemoveResult, ResyncRequired, SUBSCRIBER_QUEUE_LEN,
    StateDelta, StateSnapshot, Subscribe, Topic, decode_raw, encode_raw,
};
use ws_proto::version::API_REVISION;
use ws_proto::wire::rpc::{EnsureCaptureTargetResult, VcpValue, WireError};

/// `ws-local` 允许的最大并发客户端连接数（规则 12）。
pub const MAX_LOCAL_CLIENTS: usize = 16;
/// `LocalHello` 握手默认超时。
pub const DEFAULT_HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// 单帧读体（收到 4 字节头后）与写出的默认超时。
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// 异步 Future 别名。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// `ws-local` 服务端配置。
#[derive(Clone, Debug)]
pub struct LocalIpcConfig {
    /// 并发客户端上限（默认 16）。
    pub max_clients: usize,
    /// 握手超时（默认 5 s）。
    pub hello_timeout: Duration,
    /// 帧体读取超时（默认 5 s）。
    pub frame_read_timeout: Duration,
    /// 帧写出超时（默认 5 s）。
    pub write_timeout: Duration,
}

impl Default for LocalIpcConfig {
    fn default() -> Self {
        Self {
            max_clients: MAX_LOCAL_CLIENTS,
            hello_timeout: DEFAULT_HELLO_TIMEOUT,
            frame_read_timeout: DEFAULT_IO_TIMEOUT,
            write_timeout: DEFAULT_IO_TIMEOUT,
        }
    }
}

/// 本地 IPC 服务端启动错误。
#[derive(Debug, Error)]
pub enum LocalIpcError {
    /// 底层命名管道或平台错误。
    #[error("local IPC error: {0}")]
    Transport(String),
    /// 非 Windows 平台不可启动命名管道服务。
    #[error("Windows named pipe IPC server is only available on Windows")]
    UnsupportedPlatform,
}

/// 全量状态快照提供者（供 `state.subscribe` 首次下发与溢出重同步调用）。
pub trait SnapshotProvider: Send + Sync {
    /// 构建最新全量 [`StateSnapshot`]。
    fn snapshot(&self) -> BoxFuture<'_, StateSnapshot>;
}

/// R3 `ws-local` 业务方法处理器接口。
pub trait LocalService: SnapshotProvider {
    /// `hosts.list`。
    fn hosts_list(&self) -> BoxFuture<'_, Result<LocalHostsListResult, WireError>>;
    /// `discover.scan`（R6，默认未接线）。
    fn discover_scan(
        &self,
        _params: LocalDiscoverScanParams,
    ) -> BoxFuture<'_, Result<LocalDiscoverResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "discover.scan not wired")) })
    }
    /// `discover.list`（R6，默认未接线）。
    fn discover_list(&self) -> BoxFuture<'_, Result<LocalDiscoverResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "discover.list not wired")) })
    }
    /// `hosts.pair_cpace`（R6，默认未接线）。
    fn hosts_pair_cpace(
        &self,
        _params: LocalHostsPairCpaceParams,
    ) -> BoxFuture<'_, Result<LocalHostsPairCpaceResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "hosts.pair_cpace not wired",
            ))
        })
    }
    /// `hosts.put`。
    fn hosts_put(
        &self,
        params: LocalHostsPutParams,
    ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>>;
    /// `hosts.put_endpoints`。
    fn hosts_put_endpoints(
        &self,
        params: LocalHostsPutEndpointsParams,
    ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>>;
    /// `hosts.remove`。
    fn hosts_remove(
        &self,
        params: LocalHostsRemoveParams,
    ) -> BoxFuture<'_, Result<LocalHostsRemoveResult, WireError>>;
    /// `hosts.check`。
    fn hosts_check(
        &self,
        params: LocalHostsCheckParams,
    ) -> BoxFuture<'_, Result<LocalHostsCheckResult, WireError>>;
    /// `hosts.bootstrap`（Batch 3B 实现，默认返回 `not_supported`）。
    fn hosts_bootstrap(
        &self,
        _params: LocalHostsBootstrapParams,
    ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "hosts.bootstrap not wired",
            ))
        })
    }
    /// 带同连接进度观察者的 `hosts.bootstrap`；默认回退普通同步实现。
    fn hosts_bootstrap_observed(
        &self,
        params: LocalHostsBootstrapParams,
        _observer: BootstrapObserver,
    ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
        self.hosts_bootstrap(params)
    }
    /// `hosts.cancel_bootstrap`（Batch 3B 实现，默认返回 `not_supported`）。
    fn hosts_cancel_bootstrap(
        &self,
        _params: LocalCancelBootstrapParams,
    ) -> BoxFuture<'_, Result<LocalCancelBootstrapResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "hosts.cancel_bootstrap not wired",
            ))
        })
    }
    /// `channel.force`。
    fn channel_force(
        &self,
        params: LocalChannelForceParams,
    ) -> BoxFuture<'_, Result<LocalChannelForceResult, WireError>>;
    /// `display.list`。
    fn display_list(
        &self,
        params: LocalDisplayListParams,
    ) -> BoxFuture<'_, Result<LocalDisplayListResult, WireError>>;
    /// `display.read_vcp`。
    fn display_read_vcp(
        &self,
        params: LocalDisplayReadVcpParams,
    ) -> BoxFuture<'_, Result<VcpValue, WireError>>;
    /// `display.set_vcp`。
    fn display_set_vcp(
        &self,
        params: LocalDisplaySetVcpParams,
    ) -> BoxFuture<'_, Result<LocalDisplaySetVcpResult, WireError>>;
    /// `display.ensure_capture_target`。
    fn display_ensure_capture_target(
        &self,
        params: LocalDisplayEnsureCaptureTargetParams,
    ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, WireError>>;
    /// `policy.list`。
    fn policy_list(&self) -> BoxFuture<'_, Result<LocalPolicyListResult, WireError>>;
    /// `policy.reload`。
    fn policy_reload(&self) -> BoxFuture<'_, Result<LocalPolicyReloadResult, WireError>>;
    /// `host.privacy_status`（默认未接线）。
    fn host_privacy_status(
        &self,
        _params: LocalHostPrivacyStatusParams,
    ) -> BoxFuture<'_, Result<LocalHostPrivacyStatusResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "host.privacy_status not wired",
            ))
        })
    }
    /// `policy.set_enabled`（默认未接线）。
    fn policy_set_enabled(
        &self,
        _params: LocalPolicySetEnabledParams,
    ) -> BoxFuture<'_, Result<LocalPolicyRuleSummary, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "policy.set_enabled not wired",
            ))
        })
    }
    /// `policy.check_enable`（默认未接线）。
    fn policy_check_enable(
        &self,
        _params: LocalPolicyCheckEnableParams,
    ) -> BoxFuture<'_, Result<LocalPolicyCheckEnableResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "policy.check_enable not wired",
            ))
        })
    }
    /// `policy.validate`（R6，默认未接线）。
    fn policy_validate(
        &self,
        _params: LocalPolicyValidateParams,
    ) -> BoxFuture<'_, Result<LocalPolicyValidateResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "policy.validate not wired",
            ))
        })
    }
    /// `policy.put`（R6，默认未接线）。
    fn policy_put(
        &self,
        _params: LocalPolicyPutParams,
    ) -> BoxFuture<'_, Result<LocalPolicyRuleSummary, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "policy.put not wired")) })
    }
    /// `policy.delete`（R6，默认未接线）。
    fn policy_delete(
        &self,
        _params: LocalPolicyDeleteParams,
    ) -> BoxFuture<'_, Result<LocalPolicyDeleteResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "policy.delete not wired")) })
    }
    /// `trust.list`。
    fn trust_list(&self) -> BoxFuture<'_, Result<LocalTrustListResult, WireError>>;
    /// `trust.remove`。
    fn trust_remove(
        &self,
        params: LocalTrustRemoveParams,
    ) -> BoxFuture<'_, Result<LocalTrustRemoveResult, WireError>>;
    /// `clipboard.status`（R5 实现，默认返回 `not_supported` 供旧 mock 复用）。
    fn clipboard_status(
        &self,
        _params: LocalClipboardStatusParams,
    ) -> BoxFuture<'_, Result<LocalClipboardStatusResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "clipboard.status not wired",
            ))
        })
    }
    /// `clipboard.settings`（R5 实现，默认返回 `not_supported`）。
    fn clipboard_settings(
        &self,
        _params: LocalClipboardSettingsParams,
    ) -> BoxFuture<'_, Result<LocalClipboardState, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "clipboard.settings not wired",
            ))
        })
    }
    /// `clipboard.cancel`（R5 实现，默认返回 `not_supported`）。
    fn clipboard_cancel(
        &self,
        _params: LocalClipboardCancelParams,
    ) -> BoxFuture<'_, Result<LocalClipboardCancelResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "clipboard.cancel not wired",
            ))
        })
    }
    /// `clipboard.pull`（R6，默认返回 `not_supported`）。
    fn clipboard_pull(
        &self,
        _params: LocalClipboardPullParams,
    ) -> BoxFuture<'_, Result<LocalClipboardPullResult, WireError>> {
        Box::pin(async {
            Err(wire_err(
                ErrorCode::NotSupported,
                "clipboard.pull not wired",
            ))
        })
    }
    /// `stream.pair`（R4）。
    fn stream_pair(
        &self,
        _params: LocalStreamPairParams,
    ) -> BoxFuture<'_, Result<LocalStreamPairResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "stream.pair not wired")) })
    }
    /// `stream.start`（R4）。
    fn stream_start(
        &self,
        _params: LocalStreamStartParams,
    ) -> BoxFuture<'_, Result<LocalStreamStartResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "stream.start not wired")) })
    }
    /// `stream.stop`（R4）。
    fn stream_stop(
        &self,
        _params: LocalStreamStopParams,
    ) -> BoxFuture<'_, Result<LocalStreamStopResult, WireError>> {
        Box::pin(async { Err(wire_err(ErrorCode::NotSupported, "stream.stop not wired")) })
    }
}

fn wire_err(code: ErrorCode, msg: impl Into<String>) -> WireError {
    WireError {
        code,
        message: msg.into(),
    }
}

fn decode_required_params<T: for<'b> minicbor::Decode<'b, ()>>(
    params: Option<&RawCbor>,
) -> Result<T, WireError> {
    let raw = params.ok_or_else(|| wire_err(ErrorCode::InvalidParams, "missing params"))?;
    decode_raw(raw).map_err(|e| wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}")))
}

fn encode_result<T: minicbor::Encode<()>>(value: &T) -> Result<RawCbor, WireError> {
    encode_raw(value).map_err(|e| wire_err(ErrorCode::Internal, format!("encode result: {e}")))
}

/// 分发一条非订阅类 `LocalRequest` 到 [`LocalService`]。
pub async fn dispatch_request<S: LocalService + ?Sized>(
    service: &S,
    req: LocalRequest,
) -> LocalResponse {
    let request_id = req.request_id;
    let method = req.method;
    let outcome: Result<RawCbor, WireError> = match method {
        LocalMethod::HostsList => service.hosts_list().await.and_then(|r| encode_result(&r)),
        LocalMethod::DiscoverScan => {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<LocalDiscoverScanParams>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(LocalDiscoverScanParams { timeout_ms: None }),
            };
            match parsed {
                Ok(p) => service
                    .discover_scan(p)
                    .await
                    .and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::DiscoverList => service
            .discover_list()
            .await
            .and_then(|r| encode_result(&r)),
        LocalMethod::HostsPairCpace => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .hosts_pair_cpace(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsPut => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service.hosts_put(p).await.and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsPutEndpoints => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .hosts_put_endpoints(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsRemove => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .hosts_remove(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsCheck => {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<LocalHostsCheckParams>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(LocalHostsCheckParams {
                    host_id: None,
                    candidate_endpoints: None,
                }),
            };
            match parsed {
                Ok(p) => service.hosts_check(p).await.and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::HostPrivacyStatus => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .host_privacy_status(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsBootstrap => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .hosts_bootstrap(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::HostsCancelBootstrap => {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<LocalCancelBootstrapParams>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(LocalCancelBootstrapParams { bootstrap_id: None }),
            };
            match parsed {
                Ok(p) if p.bootstrap_id.is_none() => {
                    encode_result(&LocalCancelBootstrapResult { cancelled: false })
                }
                Ok(p) => service
                    .hosts_cancel_bootstrap(p)
                    .await
                    .and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::ChannelForce => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .channel_force(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::DisplayList => {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<LocalDisplayListParams>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(LocalDisplayListParams { host_id: None }),
            };
            match parsed {
                Ok(p) => service
                    .display_list(p)
                    .await
                    .and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::DisplayReadVcp => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .display_read_vcp(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::DisplaySetVcp => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .display_set_vcp(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::DisplayEnsureCaptureTarget => {
            match decode_required_params(req.params.as_ref()) {
                Ok(p) => service
                    .display_ensure_capture_target(p)
                    .await
                    .and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::PolicyList => service.policy_list().await.and_then(|r| encode_result(&r)),
        LocalMethod::PolicyReload => service
            .policy_reload()
            .await
            .and_then(|r| encode_result(&r)),
        LocalMethod::PolicySetEnabled => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .policy_set_enabled(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::PolicyCheckEnable => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .policy_check_enable(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::PolicyValidate => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .policy_validate(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::PolicyPut => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service.policy_put(p).await.and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::PolicyDelete => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .policy_delete(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::TrustList => service.trust_list().await.and_then(|r| encode_result(&r)),
        LocalMethod::TrustRemove => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .trust_remove(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::ClipboardStatus => {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<LocalClipboardStatusParams>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(LocalClipboardStatusParams { host_id: None }),
            };
            match parsed {
                Ok(p) => service
                    .clipboard_status(p)
                    .await
                    .and_then(|r| encode_result(&r)),
                Err(e) => Err(e),
            }
        }
        LocalMethod::ClipboardSettings => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .clipboard_settings(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::ClipboardCancel => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .clipboard_cancel(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::ClipboardPull => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .clipboard_pull(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::StreamPair => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service.stream_pair(p).await.and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::StreamStart => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service
                .stream_start(p)
                .await
                .and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        LocalMethod::StreamStop => match decode_required_params(req.params.as_ref()) {
            Ok(p) => service.stream_stop(p).await.and_then(|r| encode_result(&r)),
            Err(e) => Err(e),
        },
        // daemon 专属信任管理与未知方法；R6 agent 方法已在上方接线。
        LocalMethod::TrustPairOpen | LocalMethod::TrustPairClose | LocalMethod::TrustAddClient => {
            Err(wire_err(
                ErrorCode::NotSupported,
                "method is only supported by the daemon local IPC",
            ))
        }
        LocalMethod::StateSubscribe => Err(wire_err(
            ErrorCode::Internal,
            "state.subscribe must be handled by connection loop",
        )),
        LocalMethod::Unknown => Err(wire_err(ErrorCode::UnknownMethod, "unknown local method")),
    };
    LocalResponse {
        request_id,
        method,
        outcome,
    }
}

// ---- 256 有界订阅队列与溢出重同步（ResyncRequired + StateSnapshot）----

struct SubscriberQueueState {
    topics: HashSet<Topic>,
    queue: VecDeque<StateDelta>,
    resync_pending: bool,
    paused: bool,
    closed: bool,
}

struct SubscriberEntry {
    state: Arc<StdMutex<SubscriberQueueState>>,
    notify: Arc<Notify>,
}

/// 状态订阅广播中心；每个订阅者拥有独立 256 条有界增量队列，溢出自动触发重同步。
#[derive(Clone)]
pub struct StateBroadcaster {
    next_id: Arc<AtomicU64>,
    subscribers: Arc<StdMutex<HashMap<u64, SubscriberEntry>>>,
}

impl Default for StateBroadcaster {
    fn default() -> Self {
        Self::new()
    }
}

impl StateBroadcaster {
    /// 创建状态广播中心。
    pub fn new() -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            subscribers: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    /// 注册一个新订阅者（初始为暂停推送态，待首份基线快照下发完成后再恢复推送）。
    fn register(
        &self,
        topics: HashSet<Topic>,
    ) -> (u64, Arc<StdMutex<SubscriberQueueState>>, Arc<Notify>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(StdMutex::new(SubscriberQueueState {
            topics,
            queue: VecDeque::with_capacity(16),
            resync_pending: false,
            paused: true,
            closed: false,
        }));
        let notify = Arc::new(Notify::new());
        self.subscribers.lock().expect("subscribers").insert(
            id,
            SubscriberEntry {
                state: state.clone(),
                notify: notify.clone(),
            },
        );
        (id, state, notify)
    }

    /// 更新已有订阅者的主题集合并暂停推送，待新基线快照发出后再恢复。
    fn update_topics(&self, id: u64, topics: HashSet<Topic>) {
        if let Some(entry) = self.subscribers.lock().expect("subscribers").get(&id) {
            let mut q = entry.state.lock().expect("subscriber queue");
            q.topics = topics;
            q.resync_pending = false;
            q.paused = true;
            q.queue.clear();
        }
    }

    /// 恢复订阅者增量推送并唤醒推送任务。
    fn resume(&self, id: u64) {
        if let Some(entry) = self.subscribers.lock().expect("subscribers").get(&id) {
            entry.state.lock().expect("subscriber queue").paused = false;
            entry.notify.notify_one();
        }
    }

    /// 注销订阅者并唤醒其写任务退出。
    fn unregister(&self, id: u64) {
        if let Some(entry) = self.subscribers.lock().expect("subscribers").remove(&id) {
            entry.state.lock().expect("subscriber queue").closed = true;
            entry.notify.notify_waiters();
        }
    }

    /// 向所有订阅了对应主题的客户端非阻塞广播一条增量。
    ///
    /// 若某订阅者积压已达到 [`SUBSCRIBER_QUEUE_LEN`]（256），则丢弃其积压增量、
    /// 置位 `resync_pending`，由其推送任务发出 [`ResyncRequired`] + 最新 [`StateSnapshot`]。
    pub fn broadcast_delta(&self, delta: StateDelta) {
        let subs: Vec<(Arc<StdMutex<SubscriberQueueState>>, Arc<Notify>)> = self
            .subscribers
            .lock()
            .expect("subscribers")
            .values()
            .map(|e| (e.state.clone(), e.notify.clone()))
            .collect();

        for (state_arc, notify) in subs {
            let mut q = state_arc.lock().expect("subscriber queue");
            if q.closed {
                continue;
            }
            let filtered_ops: Vec<_> = delta
                .ops
                .iter()
                .filter(|op| q.topics.contains(&op.topic))
                .cloned()
                .collect();
            if filtered_ops.is_empty() {
                continue;
            }
            if q.resync_pending {
                // 已排定重同步，丢弃中间增量。
                continue;
            }
            if q.queue.len() >= SUBSCRIBER_QUEUE_LEN {
                q.queue.clear();
                q.resync_pending = true;
                notify.notify_one();
            } else {
                q.queue.push_back(StateDelta {
                    seq: delta.seq,
                    ops: filtered_ops,
                });
                notify.notify_one();
            }
        }
    }

    /// 当前活跃订阅者数量。
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.lock().expect("subscribers").len()
    }
}

struct BootstrapRun<'a> {
    response: BoxFuture<'a, LocalResponse>,
    progress: mpsc::Receiver<LocalBootstrapProgress>,
    cancel: watch::Sender<bool>,
}

enum BootstrapTick {
    Progress(LocalBootstrapProgress),
    Finished(LocalResponse),
}

async fn advance_bootstrap(run: &mut Option<BootstrapRun<'_>>) -> BootstrapTick {
    let Some(run) = run.as_mut() else {
        return std::future::pending::<BootstrapTick>().await;
    };
    tokio::select! {
        biased;
        Some(step) = run.progress.recv() => BootstrapTick::Progress(step),
        response = &mut run.response => BootstrapTick::Finished(response),
    }
}

enum NextPush {
    Resync,
    Delta(StateDelta),
    Closed,
}

async fn write_local_frame<W: AsyncWrite + Unpin>(
    writer: &TokioMutex<W>,
    msg: &LocalMessage,
    timeout: Duration,
) -> Result<(), ()> {
    let bytes = encode_frame(msg).map_err(|_| ())?;
    let mut w = writer.lock().await;
    tokio::time::timeout(timeout, async {
        w.write_all(&bytes).await?;
        w.flush().await
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}

async fn read_local_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    first_byte_timeout: Option<Duration>,
    body_timeout: Duration,
) -> Result<Option<LocalMessage>, ()> {
    let mut hdr = [0u8; 4];
    let head_res = match first_byte_timeout {
        Some(t) => tokio::time::timeout(t, reader.read_exact(&mut hdr))
            .await
            .map_err(|_| ())?,
        None => reader.read_exact(&mut hdr).await,
    };
    match head_res {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(_) => return Err(()),
    }
    let len = parse_frame_header(hdr, MAX_CONTROL_FRAME_LEN).map_err(|_| ())?;
    let mut body = vec![0u8; len];
    tokio::time::timeout(body_timeout, reader.read_exact(&mut body))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let msg: LocalMessage = decode_payload(&body).map_err(|_| ())?;
    Ok(Some(msg))
}

/// 跨平台连接服务入口：在任意异步双工流（命名管道或测试 `DuplexStream`）上运行 `ws-local` 协议。
pub async fn serve_connection<S, H>(
    stream: S,
    service: Arc<H>,
    broadcaster: StateBroadcaster,
    cfg: LocalIpcConfig,
    mut shutdown: watch::Receiver<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    H: LocalService + 'static,
{
    let (mut reader, writer) = tokio::io::split(stream);
    let writer = Arc::new(TokioMutex::new(writer));

    // 1. 首帧必须是 LocalHello，带超时保护。
    let hello_msg = tokio::select! {
        res = read_local_frame(&mut reader, Some(cfg.hello_timeout), cfg.frame_read_timeout) => res,
        _ = shutdown.wait_for(|v| *v) => return,
    };
    let Ok(Some(LocalMessage::LocalHello(LocalHello { api_revision, .. }))) = hello_msg else {
        return;
    };
    if api_revision != API_REVISION {
        // 版本号不匹配直接断开。
        return;
    }

    let mut sub_id: Option<u64> = None;
    let mut push_task: Option<tokio::task::JoinHandle<()>> = None;
    let baseline_seq = Arc::new(AtomicU64::new(0));
    let mut running: Option<BootstrapRun<'_>> = None;

    // 2. 请求循环。opt-in bootstrap 的 Response future 与同一条帧读取 future 并列轮询：
    // 进度写出既不重启部分读取的帧，也不创建额外 reader/writer 任务。
    'connection: loop {
        let next_msg = {
            let pending_read = read_local_frame(&mut reader, None, cfg.frame_read_timeout);
            tokio::pin!(pending_read);
            if *shutdown.borrow() {
                break 'connection;
            }
            loop {
                tokio::select! {
                    res = &mut pending_read => break res,
                    _ = async {
                        let _ = shutdown.wait_for(|v| *v).await;
                    } => break Ok(None),
                    tick = advance_bootstrap(&mut running) => {
                        match tick {
                            BootstrapTick::Progress(progress) => {
                                if write_local_frame(
                                    &writer,
                                    &LocalMessage::BootstrapProgress(progress),
                                    cfg.write_timeout,
                                )
                                .await
                                .is_err()
                                {
                                    break 'connection;
                                }
                            }
                            BootstrapTick::Finished(response) => {
                                let Some(mut run) = running.take() else {
                                    unreachable!()
                                };
                                while let Ok(progress) = run.progress.try_recv() {
                                    if write_local_frame(
                                        &writer,
                                        &LocalMessage::BootstrapProgress(progress),
                                        cfg.write_timeout,
                                    )
                                    .await
                                    .is_err()
                                    {
                                        break 'connection;
                                    }
                                }
                                if write_local_frame(
                                    &writer,
                                    &LocalMessage::Response(response),
                                    cfg.write_timeout,
                                )
                                .await
                                .is_err()
                                {
                                    break 'connection;
                                }
                            }
                        }
                    }
                }
            }
        };
        let msg = match next_msg {
            Ok(Some(m)) => m,
            Ok(None) | Err(()) => break,
        };

        let LocalMessage::Request(req) = msg else {
            break;
        };

        if let Some(run) = running.as_ref() {
            let request_id = req.request_id;
            let method = req.method;
            let outcome = if method == LocalMethod::HostsCancelBootstrap {
                let parsed = match req.params.as_ref() {
                    Some(raw) => decode_raw::<LocalCancelBootstrapParams>(raw).map_err(|e| {
                        wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                    }),
                    None => Ok(LocalCancelBootstrapParams { bootstrap_id: None }),
                };
                match parsed {
                    Ok(p) if p.bootstrap_id.is_none() => {
                        run.cancel.send_replace(true);
                        encode_result(&LocalCancelBootstrapResult { cancelled: true })
                    }
                    Ok(_) => {
                        let forward = LocalRequest {
                            request_id,
                            delivery: req.delivery,
                            method,
                            params: req.params.clone(),
                        };
                        dispatch_request(service.as_ref(), forward).await.outcome
                    }
                    Err(e) => Err(e),
                }
            } else {
                Err(wire_err(
                    ErrorCode::InvalidParams,
                    "bootstrap request in progress",
                ))
            };
            let resp = LocalMessage::Response(LocalResponse {
                request_id,
                method,
                outcome,
            });
            if write_local_frame(&writer, &resp, cfg.write_timeout)
                .await
                .is_err()
            {
                break 'connection;
            }
            continue 'connection;
        }

        if req.method == LocalMethod::HostsBootstrap
            && let Ok(params) =
                decode_required_params::<LocalHostsBootstrapParams>(req.params.as_ref())
            && params.progress == Some(true)
        {
            let request_id = req.request_id;
            let (progress_tx, progress) = mpsc::channel(8);
            let (cancel, _) = watch::channel(false);
            let observer = BootstrapObserver {
                request_id,
                steps: progress_tx,
                cancel: cancel.clone(),
            };
            let svc = service.clone();
            let response = Box::pin(async move {
                let outcome = svc
                    .hosts_bootstrap_observed(params, observer)
                    .await
                    .and_then(|r| encode_result(&r));
                LocalResponse {
                    request_id,
                    method: LocalMethod::HostsBootstrap,
                    outcome,
                }
            });
            running = Some(BootstrapRun {
                response,
                progress,
                cancel,
            });
            continue 'connection;
        }

        if req.method == LocalMethod::StateSubscribe {
            let parsed = match req.params.as_ref() {
                Some(raw) => decode_raw::<Subscribe>(raw).map_err(|e| {
                    wire_err(ErrorCode::InvalidParams, format!("invalid params: {e}"))
                }),
                None => Ok(Subscribe { topics: Vec::new() }),
            };
            let parsed = match parsed {
                Ok(s) => s,
                Err(e) => {
                    let resp = LocalMessage::Response(LocalResponse {
                        request_id: req.request_id,
                        method: req.method,
                        outcome: Err(e),
                    });
                    if write_local_frame(&writer, &resp, cfg.write_timeout)
                        .await
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
            };
            let topics_set: HashSet<Topic> = parsed
                .topics
                .iter()
                .copied()
                .filter(|t| *t != Topic::Unknown)
                .collect();
            let resp_payload = LocalSubscribeResult {
                subscribed: parsed.topics.clone(),
            };
            let resp = LocalMessage::Response(LocalResponse {
                request_id: req.request_id,
                method: req.method,
                outcome: encode_result(&resp_payload),
            });
            if write_local_frame(&writer, &resp, cfg.write_timeout)
                .await
                .is_err()
            {
                break;
            }
            // 先于 snapshot() 注册或更新广播器，捕获快照生成期间产生的全部增量。
            let newly_registered = if let Some(existing_id) = sub_id {
                broadcaster.update_topics(existing_id, topics_set);
                None
            } else {
                let (id, q_state, notify) = broadcaster.register(topics_set);
                sub_id = Some(id);
                Some((id, q_state, notify))
            };

            // 拉取基线 StateSnapshot 并记录其 seq，供推送任务过滤 <= baseline_seq 的重复增量。
            let snap = service.snapshot().await;
            baseline_seq.store(snap.seq, Ordering::Release);
            if write_local_frame(
                &writer,
                &LocalMessage::StateSnapshot(snap),
                cfg.write_timeout,
            )
            .await
            .is_err()
            {
                break;
            }

            if let Some((id, q_state, notify)) = newly_registered {
                let w_clone = writer.clone();
                let svc_clone = service.clone();
                let baseline_clone = baseline_seq.clone();
                let write_timeout = cfg.write_timeout;
                let mut shut_rx = shutdown.clone();
                push_task = Some(tokio::spawn(async move {
                    loop {
                        let next = {
                            let mut q = q_state.lock().expect("subscriber queue");
                            if q.closed {
                                Some(NextPush::Closed)
                            } else if q.paused {
                                None
                            } else if q.resync_pending {
                                q.resync_pending = false;
                                q.queue.clear();
                                Some(NextPush::Resync)
                            } else {
                                let base = baseline_clone.load(Ordering::Acquire);
                                let mut picked = None;
                                while let Some(delta) = q.queue.pop_front() {
                                    if delta.seq > base {
                                        picked = Some(NextPush::Delta(delta));
                                        break;
                                    }
                                }
                                picked
                            }
                        };
                        match next {
                            Some(NextPush::Closed) => break,
                            Some(NextPush::Resync) => {
                                if write_local_frame(
                                    &w_clone,
                                    &LocalMessage::ResyncRequired(ResyncRequired {}),
                                    write_timeout,
                                )
                                .await
                                .is_err()
                                {
                                    break;
                                }
                                let fresh = svc_clone.snapshot().await;
                                baseline_clone.store(fresh.seq, Ordering::Release);
                                if write_local_frame(
                                    &w_clone,
                                    &LocalMessage::StateSnapshot(fresh),
                                    write_timeout,
                                )
                                .await
                                .is_err()
                                {
                                    break;
                                }
                            }
                            Some(NextPush::Delta(delta)) => {
                                if write_local_frame(
                                    &w_clone,
                                    &LocalMessage::StateDelta(delta),
                                    write_timeout,
                                )
                                .await
                                .is_err()
                                {
                                    break;
                                }
                            }
                            None => {
                                tokio::select! {
                                    _ = notify.notified() => {}
                                    _ = shut_rx.wait_for(|v| *v) => break,
                                }
                            }
                        }
                    }
                }));
                broadcaster.resume(id);
            } else if let Some(existing_id) = sub_id {
                broadcaster.resume(existing_id);
            }
            continue;
        }

        let resp = dispatch_request(service.as_ref(), req).await;
        if write_local_frame(&writer, &LocalMessage::Response(resp), cfg.write_timeout)
            .await
            .is_err()
        {
            break;
        }
    }

    if let Some(id) = sub_id {
        broadcaster.unregister(id);
    }
    if let Some(t) = push_task {
        t.abort();
    }
    if let Some(run) = running {
        run.cancel.send_replace(true);
        let _ = run.response.await;
    }
}

/// 带最大并发数（16）限制的连接接纳包装器（Windows 管道与测试通用）。
pub struct ConnectionLimiter {
    permits: Arc<Semaphore>,
}

impl ConnectionLimiter {
    /// 创建并发上限守卫。
    pub fn new(max_clients: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(max_clients.max(1))),
        }
    }

    /// 非阻塞尝试占用一个客户端并发槽位；已满时返回 `None`。
    pub fn try_acquire(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.permits.clone().try_acquire_owned().ok()
    }
}

/// Windows 命名管道 `ws-local` 服务端句柄。
pub struct LocalIpcServer {
    pipe_name: String,
    broadcaster: StateBroadcaster,
    shutdown_tx: watch::Sender<bool>,
    accept_task: Option<tokio::task::JoinHandle<()>>,
}

impl LocalIpcServer {
    /// 在指定命名管道上启动 `ws-local` 服务端：
    /// 首个实例使用 `FILE_FLAG_FIRST_PIPE_INSTANCE` 防止重复实例或路径抢占，
    /// 所有实例强制当前用户独占 SID DACL 与 `PIPE_REJECT_REMOTE_CLIENTS`。
    #[cfg(windows)]
    pub fn start<H: LocalService + 'static>(
        pipe_name: String,
        service: Arc<H>,
        broadcaster: StateBroadcaster,
        cfg: LocalIpcConfig,
    ) -> Result<Self, LocalIpcError> {
        use crate::win32::ipc::{create_pipe_instance, current_user_sid_string};

        let user_sid =
            current_user_sid_string().map_err(|e| LocalIpcError::Transport(e.to_string()))?;
        let first_instance = create_pipe_instance(&pipe_name, &user_sid, true)
            .map_err(|e| LocalIpcError::Transport(e.to_string()))?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let limiter = Arc::new(ConnectionLimiter::new(cfg.max_clients));
        let pipe_for_loop = pipe_name.clone();
        let broadcaster_for_loop = broadcaster.clone();

        let accept_task = tokio::spawn(async move {
            let mut shut = shutdown_rx.clone();
            let mut clients = tokio::task::JoinSet::new();
            {
                let mut current = first_instance;
                loop {
                    let connected = tokio::select! {
                        res = current.connect() => res,
                        _ = shut.wait_for(|v| *v) => break,
                        _ = clients.join_next(), if !clients.is_empty() => continue,
                    };
                    if connected.is_err() {
                        break;
                    }
                    let next_instance = match create_pipe_instance(&pipe_for_loop, &user_sid, false)
                    {
                        Ok(inst) => inst,
                        Err(_) => {
                            // 无法创建新监听实例：仍然处理已连接客户端后退出循环。
                            if let Some(permit) = limiter.try_acquire() {
                                let svc = service.clone();
                                let bc = broadcaster_for_loop.clone();
                                let c = cfg.clone();
                                let s = shutdown_rx.clone();
                                clients.spawn(async move {
                                    let _permit = permit;
                                    serve_connection(current, svc, bc, c, s).await;
                                });
                            }
                            break;
                        }
                    };
                    let client_pipe = std::mem::replace(&mut current, next_instance);
                    if let Some(permit) = limiter.try_acquire() {
                        let svc = service.clone();
                        let bc = broadcaster_for_loop.clone();
                        let c = cfg.clone();
                        let s = shutdown_rx.clone();
                        clients.spawn(async move {
                            let _permit = permit;
                            serve_connection(client_pipe, svc, bc, c, s).await;
                        });
                    } else {
                        // 超出 MAX_LOCAL_CLIENTS（16）：立即释放管道实例拒绝连接。
                        drop(client_pipe);
                    }
                }
            }
            if !clients.is_empty() {
                let _ = shut.wait_for(|v| *v).await;
            }
            let _ = tokio::time::timeout(Duration::from_secs(30), async {
                while clients.join_next().await.is_some() {}
            })
            .await;
        });

        Ok(Self {
            pipe_name,
            broadcaster,
            shutdown_tx,
            accept_task: Some(accept_task),
        })
    }

    /// 非 Windows 平台占位启动入口。
    #[cfg(not(windows))]
    pub fn start<H: LocalService + 'static>(
        _pipe_name: String,
        _service: Arc<H>,
        _broadcaster: StateBroadcaster,
        _cfg: LocalIpcConfig,
    ) -> Result<Self, LocalIpcError> {
        Err(LocalIpcError::UnsupportedPlatform)
    }

    /// 返回监听的命名管道路径。
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// 返回关联的状态广播中心句柄。
    pub fn broadcaster(&self) -> StateBroadcaster {
        self.broadcaster.clone()
    }

    /// 优雅停止接受循环并断开现有订阅连接。
    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.accept_task.take() {
            let _ = task.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::local::{
        ClientKind, DeltaOp, DeltaOpKind, LocalBootstrapStatus, LocalEndpointSpec, LocalLinkKind,
        SnapshotChannels, SnapshotDisplays, SnapshotHealth, SnapshotHosts, SnapshotTransfers,
    };
    use ws_proto::wire::ids::RequestId;
    use ws_proto::wire::rpc::Delivery;

    struct FakeLocalService {
        seq: AtomicU64,
        cancel_notify: Option<Arc<Notify>>,
        cleanup_release: Option<Arc<Notify>>,
        next_progress: Option<Arc<Notify>>,
        last_put_endpoints: StdMutex<Option<LocalHostsPutEndpointsParams>>,
    }

    impl FakeLocalService {
        fn new() -> Self {
            Self {
                seq: AtomicU64::new(1),
                cancel_notify: None,
                cleanup_release: None,
                next_progress: None,
                last_put_endpoints: StdMutex::new(None),
            }
        }

        fn with_cancel_notify(cancel_notify: Arc<Notify>) -> Self {
            Self {
                cancel_notify: Some(cancel_notify),
                ..Self::new()
            }
        }

        #[cfg(windows)]
        fn with_cleanup(cancel_notify: Arc<Notify>, cleanup_release: Arc<Notify>) -> Self {
            Self {
                cancel_notify: Some(cancel_notify),
                cleanup_release: Some(cleanup_release),
                ..Self::new()
            }
        }

        fn with_next_progress(next_progress: Arc<Notify>) -> Self {
            Self {
                next_progress: Some(next_progress),
                ..Self::new()
            }
        }
    }

    impl SnapshotProvider for FakeLocalService {
        fn snapshot(&self) -> BoxFuture<'_, StateSnapshot> {
            let seq = self.seq.load(Ordering::Relaxed);
            Box::pin(async move {
                StateSnapshot {
                    seq,
                    hosts: encode_raw(&SnapshotHosts { items: vec![] }).unwrap(),
                    channels: encode_raw(&SnapshotChannels { items: vec![] }).unwrap(),
                    displays: encode_raw(&SnapshotDisplays { items: vec![] }).unwrap(),
                    transfers: encode_raw(&SnapshotTransfers { items: vec![] }).unwrap(),
                    health: encode_raw(&SnapshotHealth { items: vec![] }).unwrap(),
                    clipboard: None,
                    policies: None,
                    events: None,
                }
            })
        }
    }

    impl LocalService for FakeLocalService {
        fn hosts_list(&self) -> BoxFuture<'_, Result<LocalHostsListResult, WireError>> {
            Box::pin(async { Ok(LocalHostsListResult { hosts: vec![] }) })
        }
        fn hosts_put(
            &self,
            _params: LocalHostsPutParams,
        ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
            Box::pin(async { Err(wire_err(ErrorCode::InvalidParams, "mock")) })
        }
        fn hosts_put_endpoints(
            &self,
            params: LocalHostsPutEndpointsParams,
        ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
            *self
                .last_put_endpoints
                .lock()
                .expect("put endpoints params") = Some(params);
            Box::pin(async { Err(wire_err(ErrorCode::InvalidParams, "mock endpoints")) })
        }
        fn hosts_remove(
            &self,
            _params: LocalHostsRemoveParams,
        ) -> BoxFuture<'_, Result<LocalHostsRemoveResult, WireError>> {
            Box::pin(async { Ok(LocalHostsRemoveResult { removed: true }) })
        }
        fn hosts_check(
            &self,
            _params: LocalHostsCheckParams,
        ) -> BoxFuture<'_, Result<LocalHostsCheckResult, WireError>> {
            Box::pin(async {
                Ok(LocalHostsCheckResult {
                    results: vec![],
                    candidate_checked: None,
                })
            })
        }
        fn hosts_bootstrap_observed(
            &self,
            _params: LocalHostsBootstrapParams,
            observer: BootstrapObserver,
        ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
            let cancel_notify = self.cancel_notify.clone();
            let cleanup_release = self.cleanup_release.clone();
            let next_progress = self.next_progress.clone();
            Box::pin(async move {
                let _ = observer.steps.try_send(LocalBootstrapProgress {
                    request_id: observer.request_id,
                    bootstrap_id: "bs-fake".into(),
                    step: 0,
                });
                if let Some(notify) = next_progress {
                    notify.notified().await;
                    let _ = observer.steps.try_send(LocalBootstrapProgress {
                        request_id: observer.request_id,
                        bootstrap_id: "bs-fake".into(),
                        step: 1,
                    });
                }
                let mut cancel_rx = observer.cancel.subscribe();
                let _ = cancel_rx.wait_for(|v| *v).await;
                if let Some(notify) = cancel_notify {
                    notify.notify_one();
                }
                if let Some(release) = cleanup_release {
                    release.notified().await;
                }
                Ok(LocalHostsBootstrapResult {
                    status: LocalBootstrapStatus::Cancelled,
                    bootstrap_id: Some("bs-fake".into()),
                    host: None,
                    port: None,
                    key_type: None,
                    sha256_fingerprint: None,
                    known_hosts_line: None,
                    host_id: None,
                    pinned_spki_sha256: None,
                    os: None,
                    suggested_endpoints: None,
                    suggested_listen: None,
                    checks: None,
                    onsite_checklist: None,
                    steps: None,
                })
            })
        }
        fn channel_force(
            &self,
            params: LocalChannelForceParams,
        ) -> BoxFuture<'_, Result<LocalChannelForceResult, WireError>> {
            Box::pin(async move {
                Ok(LocalChannelForceResult {
                    host_id: params.host_id,
                    forced_endpoint_id: params.endpoint_id,
                    active_endpoint_id: None,
                })
            })
        }
        fn display_list(
            &self,
            _params: LocalDisplayListParams,
        ) -> BoxFuture<'_, Result<LocalDisplayListResult, WireError>> {
            Box::pin(async { Ok(LocalDisplayListResult { displays: vec![] }) })
        }
        fn display_read_vcp(
            &self,
            _params: LocalDisplayReadVcpParams,
        ) -> BoxFuture<'_, Result<VcpValue, WireError>> {
            Box::pin(async { Ok(VcpValue { value: 16, max: 22 }) })
        }
        fn display_set_vcp(
            &self,
            _params: LocalDisplaySetVcpParams,
        ) -> BoxFuture<'_, Result<LocalDisplaySetVcpResult, WireError>> {
            Box::pin(async {
                Ok(LocalDisplaySetVcpResult {
                    confirmed: true,
                    active_video_owner: None,
                    readback_value: Some(16),
                })
            })
        }
        fn display_ensure_capture_target(
            &self,
            params: LocalDisplayEnsureCaptureTargetParams,
        ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, WireError>> {
            Box::pin(async move {
                Ok(EnsureCaptureTargetResult {
                    target: params.target,
                    display_id: "1".into(),
                })
            })
        }
        fn policy_list(&self) -> BoxFuture<'_, Result<LocalPolicyListResult, WireError>> {
            Box::pin(async { Ok(LocalPolicyListResult { rules: vec![] }) })
        }
        fn policy_reload(&self) -> BoxFuture<'_, Result<LocalPolicyReloadResult, WireError>> {
            Box::pin(async { Ok(LocalPolicyReloadResult { rules_loaded: 0 }) })
        }
        fn trust_list(&self) -> BoxFuture<'_, Result<LocalTrustListResult, WireError>> {
            Box::pin(async { Ok(LocalTrustListResult { clients: vec![] }) })
        }
        fn trust_remove(
            &self,
            _params: LocalTrustRemoveParams,
        ) -> BoxFuture<'_, Result<LocalTrustRemoveResult, WireError>> {
            Box::pin(async { Ok(LocalTrustRemoveResult { removed: false }) })
        }
    }

    async fn send_msg<W: AsyncWrite + Unpin>(w: &mut W, msg: &LocalMessage) {
        let frame = encode_frame(msg).unwrap();
        w.write_all(&frame).await.unwrap();
        w.flush().await.unwrap();
    }

    async fn recv_msg<R: AsyncRead + Unpin>(r: &mut R) -> LocalMessage {
        let mut hdr = [0u8; 4];
        r.read_exact(&mut hdr).await.unwrap();
        let len = parse_frame_header(hdr, MAX_CONTROL_FRAME_LEN).unwrap();
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).await.unwrap();
        decode_payload(&body).unwrap()
    }

    #[tokio::test]
    async fn dispatch_r3_methods_not_supported_and_unknown_method() {
        let svc = Arc::new(FakeLocalService::new());
        let bc = StateBroadcaster::new();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (shut_tx, shut_rx) = watch::channel(false);

        let srv_task = tokio::spawn(serve_connection(
            server,
            svc,
            bc,
            LocalIpcConfig::default(),
            shut_rx,
        ));

        send_msg(
            &mut client,
            &LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Cli,
                pid: std::process::id(),
            }),
        )
        .await;

        // 1. R3 方法（hosts.list）正常返回 Ok。
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([1u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsList,
                params: None,
            }),
        )
        .await;
        let LocalMessage::Response(resp) = recv_msg(&mut client).await else {
            panic!("expected response");
        };
        assert!(resp.outcome.is_ok());

        // 2. daemon 专属方法在 agent 侧返回 NotSupported。
        for (idx, method) in [LocalMethod::TrustPairOpen, LocalMethod::TrustAddClient]
            .into_iter()
            .enumerate()
        {
            send_msg(
                &mut client,
                &LocalMessage::Request(LocalRequest {
                    request_id: RequestId::from([(idx as u8) + 2; 16]),
                    delivery: Delivery::AtLeastOnce,
                    method,
                    params: None,
                }),
            )
            .await;
            let LocalMessage::Response(resp) = recv_msg(&mut client).await else {
                panic!("expected response");
            };
            assert_eq!(resp.outcome.unwrap_err().code, ErrorCode::NotSupported);
        }

        // 2b. R4 / R6 方法缺参返回 InvalidParams。
        for (idx, method) in [
            LocalMethod::StreamPair,
            LocalMethod::StreamStart,
            LocalMethod::StreamStop,
            LocalMethod::ClipboardPull,
        ]
        .into_iter()
        .enumerate()
        {
            send_msg(
                &mut client,
                &LocalMessage::Request(LocalRequest {
                    request_id: RequestId::from([(idx as u8) + 20; 16]),
                    delivery: Delivery::AtLeastOnce,
                    method,
                    params: None,
                }),
            )
            .await;
            let LocalMessage::Response(resp) = recv_msg(&mut client).await else {
                panic!("expected response");
            };
            assert_eq!(resp.outcome.unwrap_err().code, ErrorCode::InvalidParams);
        }

        // 3. Unknown 方法返回 UnknownMethod（直接经 dispatch_request 验证）。
        let svc2 = FakeLocalService::new();
        let unknown_resp = dispatch_request(
            &svc2,
            LocalRequest {
                request_id: RequestId::from([9u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::Unknown,
                params: None,
            },
        )
        .await;
        assert_eq!(
            unknown_resp.outcome.unwrap_err().code,
            ErrorCode::UnknownMethod
        );

        let _ = shut_tx.send(true);
        drop(client);
        let _ = srv_task.await;
    }

    #[tokio::test]
    async fn hosts_put_endpoints_dispatch_decodes_baseline_and_requires_params() {
        let svc = FakeLocalService::new();
        let baseline = LocalEndpointSpec {
            id: "lan".into(),
            priority: 4,
            addr: "192.0.2.10:7443".into(),
            kind_hint: LocalLinkKind::Wired,
            via_host: None,
            bind_local_ip: Some("192.0.2.2".into()),
        };
        let mut replacement = baseline.clone();
        replacement.id = "tb".into();
        replacement.priority = 0;
        replacement.kind_hint = LocalLinkKind::Usb4Tb;
        let params = LocalHostsPutEndpointsParams {
            id: "mac-1".into(),
            expected_spki_sha256: "ab".repeat(32),
            expected_endpoints: vec![baseline],
            endpoints: vec![replacement],
        };
        let resp = dispatch_request(
            &svc,
            LocalRequest {
                request_id: RequestId::from([44u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsPutEndpoints,
                params: Some(encode_raw(&params).unwrap()),
            },
        )
        .await;
        assert_eq!(resp.method, LocalMethod::HostsPutEndpoints);
        assert_eq!(resp.outcome.unwrap_err().code, ErrorCode::InvalidParams);
        {
            let captured = svc.last_put_endpoints.lock().expect("captured params");
            let captured = captured.as_ref().expect("handler called");
            assert_eq!(captured.id, "mac-1");
            assert_eq!(captured.expected_spki_sha256, "ab".repeat(32));
            assert_eq!(captured.expected_endpoints.len(), 1);
            assert_eq!(
                captured.expected_endpoints[0].bind_local_ip.as_deref(),
                Some("192.0.2.2")
            );
            assert_eq!(captured.endpoints[0].id, "tb");
            assert_eq!(captured.endpoints[0].priority, 0);
        }

        let missing = dispatch_request(
            &svc,
            LocalRequest {
                request_id: RequestId::from([45u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsPutEndpoints,
                params: None,
            },
        )
        .await;
        assert_eq!(missing.method, LocalMethod::HostsPutEndpoints);
        assert_eq!(missing.outcome.unwrap_err().code, ErrorCode::InvalidParams);
    }

    #[tokio::test]
    async fn subscriber_overflow_at_256_drops_deltas_sends_resync_required_and_fresh_snapshot() {
        let svc = Arc::new(FakeLocalService::new());
        let bc = StateBroadcaster::new();
        // 使用较小缓冲区模拟慢消费客户端，并在同步推送 300 条增量期间暂不读客户端。
        let (mut client, server) = tokio::io::duplex(4096);
        let (shut_tx, shut_rx) = watch::channel(false);

        let srv_task = tokio::spawn(serve_connection(
            server,
            svc.clone(),
            bc.clone(),
            LocalIpcConfig::default(),
            shut_rx,
        ));

        send_msg(
            &mut client,
            &LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }),
        )
        .await;

        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([10u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![Topic::Hosts, Topic::Channels],
                    })
                    .unwrap(),
                ),
            }),
        )
        .await;

        // 读取 subscribe 响应与首份全量 StateSnapshot（seq = 1）。
        assert!(matches!(
            recv_msg(&mut client).await,
            LocalMessage::Response(_)
        ));
        let LocalMessage::StateSnapshot(init_snap) = recv_msg(&mut client).await else {
            panic!("expected initial StateSnapshot");
        };
        assert_eq!(init_snap.seq, 1);

        // 等待订阅者注册就绪后，同步连推 300 条增量（超过 SUBSCRIBER_QUEUE_LEN = 256）并把最新快照序号推进到 301。
        assert_eq!(bc.subscriber_count(), 1);
        for seq in 2..=301u64 {
            svc.seq.store(seq, Ordering::Relaxed);
            bc.broadcast_delta(StateDelta {
                seq,
                ops: vec![DeltaOp {
                    topic: Topic::Channels,
                    op: DeltaOpKind::Upsert,
                    key: format!("host-{seq}"),
                    value: Some(RawCbor::from_bytes(vec![0xf6]).unwrap()),
                }],
            });
        }

        // 恢复读取：必然收到 ResyncRequired，紧接着收到最新全量 StateSnapshot(seq = 301)！
        let mut saw_resync = false;
        let mut resync_snapshot_seq = None;
        for _ in 0..320 {
            let msg = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
                .await
                .expect("timed out reading resync frames");
            match msg {
                LocalMessage::StateDelta(_) => {
                    assert!(
                        !saw_resync,
                        "no stale delta should arrive between ResyncRequired and StateSnapshot"
                    );
                }
                LocalMessage::ResyncRequired(_) => {
                    saw_resync = true;
                }
                LocalMessage::StateSnapshot(snap) if saw_resync => {
                    resync_snapshot_seq = Some(snap.seq);
                    break;
                }
                other => panic!("unexpected message: {other:?}"),
            }
        }
        assert!(saw_resync, "expected ResyncRequired after >256 overflow");
        assert_eq!(
            resync_snapshot_seq,
            Some(301),
            "fresh StateSnapshot after ResyncRequired must reflect latest seq"
        );

        let _ = shut_tx.send(true);
        drop(client);
        let _ = srv_task.await;
    }

    #[tokio::test]
    async fn subscribe_registers_before_snapshot_and_deduplicates_by_seq() {
        struct RaceSnapshotService {
            inner: FakeLocalService,
            bc: StateBroadcaster,
        }

        impl SnapshotProvider for RaceSnapshotService {
            fn snapshot(&self) -> BoxFuture<'_, StateSnapshot> {
                let bc = self.bc.clone();
                Box::pin(async move {
                    // 模拟在 snapshot() 期间并发产生已包含增量（seq=10）与新增量（seq=11）。
                    for seq in [10u64, 11u64] {
                        bc.broadcast_delta(StateDelta {
                            seq,
                            ops: vec![DeltaOp {
                                topic: Topic::Channels,
                                op: DeltaOpKind::Upsert,
                                key: format!("host-{seq}"),
                                value: Some(RawCbor::from_bytes(vec![0xf6]).unwrap()),
                            }],
                        });
                    }
                    tokio::task::yield_now().await;
                    let empty = RawCbor::from_bytes(vec![0xa0]).unwrap();
                    StateSnapshot {
                        seq: 10,
                        hosts: empty.clone(),
                        channels: empty.clone(),
                        displays: empty.clone(),
                        transfers: empty.clone(),
                        health: empty,
                        clipboard: None,
                        policies: None,
                        events: None,
                    }
                })
            }
        }

        impl LocalService for RaceSnapshotService {
            fn hosts_list(&self) -> BoxFuture<'_, Result<LocalHostsListResult, WireError>> {
                self.inner.hosts_list()
            }
            fn hosts_put(
                &self,
                p: LocalHostsPutParams,
            ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
                self.inner.hosts_put(p)
            }
            fn hosts_put_endpoints(
                &self,
                p: LocalHostsPutEndpointsParams,
            ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
                self.inner.hosts_put_endpoints(p)
            }
            fn hosts_remove(
                &self,
                p: LocalHostsRemoveParams,
            ) -> BoxFuture<'_, Result<LocalHostsRemoveResult, WireError>> {
                self.inner.hosts_remove(p)
            }
            fn hosts_check(
                &self,
                p: LocalHostsCheckParams,
            ) -> BoxFuture<'_, Result<LocalHostsCheckResult, WireError>> {
                self.inner.hosts_check(p)
            }
            fn hosts_bootstrap(
                &self,
                p: LocalHostsBootstrapParams,
            ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
                self.inner.hosts_bootstrap(p)
            }
            fn hosts_cancel_bootstrap(
                &self,
                p: LocalCancelBootstrapParams,
            ) -> BoxFuture<'_, Result<LocalCancelBootstrapResult, WireError>> {
                self.inner.hosts_cancel_bootstrap(p)
            }
            fn channel_force(
                &self,
                p: LocalChannelForceParams,
            ) -> BoxFuture<'_, Result<LocalChannelForceResult, WireError>> {
                self.inner.channel_force(p)
            }
            fn display_list(
                &self,
                p: LocalDisplayListParams,
            ) -> BoxFuture<'_, Result<LocalDisplayListResult, WireError>> {
                self.inner.display_list(p)
            }
            fn display_read_vcp(
                &self,
                p: LocalDisplayReadVcpParams,
            ) -> BoxFuture<'_, Result<VcpValue, WireError>> {
                self.inner.display_read_vcp(p)
            }
            fn display_set_vcp(
                &self,
                p: LocalDisplaySetVcpParams,
            ) -> BoxFuture<'_, Result<LocalDisplaySetVcpResult, WireError>> {
                self.inner.display_set_vcp(p)
            }
            fn display_ensure_capture_target(
                &self,
                p: LocalDisplayEnsureCaptureTargetParams,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, WireError>> {
                self.inner.display_ensure_capture_target(p)
            }
            fn policy_list(&self) -> BoxFuture<'_, Result<LocalPolicyListResult, WireError>> {
                self.inner.policy_list()
            }
            fn policy_reload(&self) -> BoxFuture<'_, Result<LocalPolicyReloadResult, WireError>> {
                self.inner.policy_reload()
            }
            fn trust_list(&self) -> BoxFuture<'_, Result<LocalTrustListResult, WireError>> {
                self.inner.trust_list()
            }
            fn trust_remove(
                &self,
                p: LocalTrustRemoveParams,
            ) -> BoxFuture<'_, Result<LocalTrustRemoveResult, WireError>> {
                self.inner.trust_remove(p)
            }
        }

        let bc = StateBroadcaster::new();
        let svc = Arc::new(RaceSnapshotService {
            inner: FakeLocalService::new(),
            bc: bc.clone(),
        });
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (shut_tx, shut_rx) = watch::channel(false);
        let srv_task = tokio::spawn(serve_connection(
            server,
            svc,
            bc,
            LocalIpcConfig::default(),
            shut_rx,
        ));

        send_msg(
            &mut client,
            &LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Ui,
                pid: std::process::id(),
            }),
        )
        .await;
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([21u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::StateSubscribe,
                params: Some(
                    encode_raw(&Subscribe {
                        topics: vec![Topic::Channels],
                    })
                    .unwrap(),
                ),
            }),
        )
        .await;

        assert!(matches!(
            recv_msg(&mut client).await,
            LocalMessage::Response(_)
        ));
        let LocalMessage::StateSnapshot(snap) = recv_msg(&mut client).await else {
            panic!("expected StateSnapshot(10) before deltas");
        };
        assert_eq!(snap.seq, 10);

        let next = tokio::time::timeout(Duration::from_millis(400), recv_msg(&mut client))
            .await
            .expect("concurrent Delta(11) emitted during snapshot() must not be lost");
        let LocalMessage::StateDelta(delta) = next else {
            panic!("expected StateDelta(11), got {next:?}");
        };
        assert_eq!(
            delta.seq, 11,
            "Delta(10) <= baseline_seq must be deduplicated, leaving only Delta(11)"
        );

        let _ = shut_tx.send(true);
        drop(client);
        let _ = srv_task.await;
    }

    fn progress_bootstrap_params(progress: Option<bool>) -> LocalHostsBootstrapParams {
        LocalHostsBootstrapParams {
            ssh_target: "ssh://invalid".into(),
            host_id: None,
            label: None,
            dry_run: Some(true),
            no_sunshine_pair: None,
            artifact_path: None,
            confirm_host_key: None,
            progress,
        }
    }

    async fn hello_cli<W: AsyncWrite + Unpin>(client: &mut W) {
        send_msg(
            client,
            &LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Cli,
                pid: std::process::id(),
            }),
        )
        .await;
    }

    #[tokio::test]
    async fn bootstrap_progress_cancel_midframe_and_same_connection_recovers() {
        let next_progress = Arc::new(Notify::new());
        let svc = Arc::new(FakeLocalService::with_next_progress(next_progress.clone()));
        let bc = StateBroadcaster::new();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (shut_tx, shut_rx) = watch::channel(false);
        let srv_task = tokio::spawn(serve_connection(
            server,
            svc,
            bc,
            LocalIpcConfig::default(),
            shut_rx,
        ));
        hello_cli(&mut client).await;

        let bootstrap_id = RequestId::from([31u8; 16]);
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: bootstrap_id,
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsBootstrap,
                params: Some(encode_raw(&progress_bootstrap_params(Some(true))).unwrap()),
            }),
        )
        .await;
        let first = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("expected bootstrap progress before terminal response");
        let LocalMessage::BootstrapProgress(progress) = first else {
            panic!("expected BootstrapProgress, got {first:?}");
        };
        assert_eq!(progress.request_id, bootstrap_id);
        assert_eq!(progress.step, 0);

        // 取消帧拆成两次写入：进度/响应交错不得重启或破坏已部分读取的帧。
        let cancel_id = RequestId::from([32u8; 16]);
        let cancel_frame = encode_frame(&LocalMessage::Request(LocalRequest {
            request_id: cancel_id,
            delivery: Delivery::AtLeastOnce,
            method: LocalMethod::HostsCancelBootstrap,
            params: None,
        }))
        .unwrap();
        client.write_all(&cancel_frame[..2]).await.unwrap();
        next_progress.notify_one();
        let interleaved = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("progress must interleave while cancel frame is incomplete");
        assert!(
            matches!(interleaved, LocalMessage::BootstrapProgress(ref p) if p.step == 1),
            "expected step 1 progress before frame remainder, got {interleaved:?}"
        );
        client.write_all(&cancel_frame[2..]).await.unwrap();

        let cancel_msg = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("expected own cancel response");
        let LocalMessage::Response(cancel_resp) = cancel_msg else {
            panic!("expected cancel Response, got {cancel_msg:?}");
        };
        assert_eq!(cancel_resp.request_id, cancel_id);
        let cancel_result: LocalCancelBootstrapResult =
            decode_raw(&cancel_resp.outcome.expect("cancel outcome")).unwrap();
        assert!(cancel_result.cancelled);

        let final_msg = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("expected terminal bootstrap response");
        let LocalMessage::Response(final_resp) = final_msg else {
            panic!("expected final bootstrap Response, got {final_msg:?}");
        };
        assert_eq!(final_resp.request_id, bootstrap_id);
        assert_eq!(final_resp.method, LocalMethod::HostsBootstrap);
        let terminal: LocalHostsBootstrapResult =
            decode_raw(&final_resp.outcome.expect("typed cancelled outcome")).unwrap();
        assert_eq!(terminal.status, LocalBootstrapStatus::Cancelled);
        assert_eq!(terminal.bootstrap_id.as_deref(), Some("bs-fake"));

        let late_cancel_id = RequestId::from([34u8; 16]);
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: late_cancel_id,
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsCancelBootstrap,
                params: None,
            }),
        )
        .await;
        let late_msg = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("late no-id cancel must receive a response");
        let LocalMessage::Response(late_resp) = late_msg else {
            panic!("expected late cancel Response, got {late_msg:?}");
        };
        assert_eq!(late_resp.request_id, late_cancel_id);
        let late_cancel: LocalCancelBootstrapResult =
            decode_raw(&late_resp.outcome.expect("late cancel outcome")).unwrap();
        assert!(!late_cancel.cancelled);

        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([33u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsList,
                params: None,
            }),
        )
        .await;
        let normal = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("same connection must recover after terminal response");
        assert!(matches!(normal, LocalMessage::Response(r) if r.outcome.is_ok()));

        let _ = shut_tx.send(true);
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(2), srv_task).await;
    }

    #[tokio::test]
    async fn bootstrap_progress_disconnect_cancels_and_waits_for_cleanup() {
        let cancel_seen = Arc::new(Notify::new());
        let svc = Arc::new(FakeLocalService::with_cancel_notify(cancel_seen.clone()));
        let bc = StateBroadcaster::new();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (shut_tx, shut_rx) = watch::channel(false);
        let srv_task = tokio::spawn(serve_connection(
            server,
            svc,
            bc,
            LocalIpcConfig::default(),
            shut_rx,
        ));
        hello_cli(&mut client).await;
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([41u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsBootstrap,
                params: Some(encode_raw(&progress_bootstrap_params(Some(true))).unwrap()),
            }),
        )
        .await;
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
                .await
                .expect("expected initial progress"),
            LocalMessage::BootstrapProgress(_)
        ));

        drop(client);
        tokio::time::timeout(Duration::from_secs(2), cancel_seen.notified())
            .await
            .expect("disconnect must signal cancellation to the bootstrap handler");
        tokio::time::timeout(Duration::from_secs(2), srv_task)
            .await
            .expect("connection task must exit after bounded cleanup")
            .expect("connection task must not panic");
        let _ = shut_tx.send(true);
    }

    #[tokio::test]
    async fn bootstrap_without_progress_opt_in_uses_legacy_response_only() {
        let svc = Arc::new(FakeLocalService::new());
        let bc = StateBroadcaster::new();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (shut_tx, shut_rx) = watch::channel(false);
        let srv_task = tokio::spawn(serve_connection(
            server,
            svc,
            bc,
            LocalIpcConfig::default(),
            shut_rx,
        ));
        hello_cli(&mut client).await;
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([51u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsBootstrap,
                params: Some(encode_raw(&progress_bootstrap_params(None)).unwrap()),
            }),
        )
        .await;
        let msg = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("legacy bootstrap must receive direct response");
        let LocalMessage::Response(resp) = msg else {
            panic!("legacy request must not emit progress first: {msg:?}");
        };
        assert_eq!(resp.method, LocalMethod::HostsBootstrap);
        assert_eq!(
            resp.outcome
                .expect_err("fake legacy bootstrap is not wired")
                .code,
            ErrorCode::NotSupported
        );
        let _ = shut_tx.send(true);
        drop(client);
        let _ = srv_task.await;
    }

    #[test]
    fn max_16_concurrent_clients_limiter_enforces_cap() {
        let limiter = ConnectionLimiter::new(MAX_LOCAL_CLIENTS);
        let mut held = Vec::new();
        for _ in 0..MAX_LOCAL_CLIENTS {
            held.push(limiter.try_acquire().expect("permit within 16 cap"));
        }
        assert!(
            limiter.try_acquire().is_none(),
            "17th concurrent local client must be rejected"
        );
        held.pop();
        assert!(
            limiter.try_acquire().is_some(),
            "releasing one client must allow next connection"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rog_live_named_pipe_ipc_server_roundtrip_and_first_instance_exclusivity() {
        use crate::win32::ipc::{
            connect_verified, current_user_sid_string, test_pipe_name_for_sid,
        };

        let sid = current_user_sid_string().expect("current SID");
        let pipe_name = test_pipe_name_for_sid(
            &sid,
            &format!("srv-{}-{:016x}", std::process::id(), rand::random::<u64>()),
        );
        let svc = Arc::new(FakeLocalService::new());
        let bc = StateBroadcaster::new();

        let server = LocalIpcServer::start(
            pipe_name.clone(),
            svc.clone(),
            bc.clone(),
            LocalIpcConfig::default(),
        )
        .expect("start LocalIpcServer");

        // 同名管道禁止第二个首实例抢占（FILE_FLAG_FIRST_PIPE_INSTANCE）。
        let dup = LocalIpcServer::start(
            pipe_name.clone(),
            svc.clone(),
            bc.clone(),
            LocalIpcConfig::default(),
        );
        assert!(dup.is_err(), "second LocalIpcServer on same pipe must fail");

        let current_exe = std::env::current_exe().unwrap();
        let pipe_for_client = pipe_name.clone();
        let roundtrip = tokio::task::spawn_blocking(move || {
            let mut client =
                connect_verified(&pipe_for_client, &current_exe).expect("verified connect");
            client
                .write_local_message(&LocalMessage::LocalHello(LocalHello {
                    api_revision: API_REVISION,
                    client_kind: ClientKind::Cli,
                    pid: std::process::id(),
                }))
                .unwrap();
            client
                .write_local_message(&LocalMessage::Request(LocalRequest {
                    request_id: RequestId::from([77u8; 16]),
                    delivery: Delivery::AtLeastOnce,
                    method: LocalMethod::HostsList,
                    params: None,
                }))
                .unwrap();
            let resp1 = client.read_local_message().unwrap();

            client
                .write_local_message(&LocalMessage::Request(LocalRequest {
                    request_id: RequestId::from([78u8; 16]),
                    delivery: Delivery::AtLeastOnce,
                    method: LocalMethod::TrustPairOpen,
                    params: None,
                }))
                .unwrap();
            let resp2 = client.read_local_message().unwrap();
            (resp1, resp2)
        })
        .await
        .unwrap();

        match roundtrip.0 {
            LocalMessage::Response(r) => assert!(r.outcome.is_ok()),
            other => panic!("expected Response, got {other:?}"),
        }
        match roundtrip.1 {
            LocalMessage::Response(r) => {
                assert_eq!(r.outcome.unwrap_err().code, ErrorCode::NotSupported);
            }
            other => panic!("expected NotSupported Response, got {other:?}"),
        }

        server.shutdown().await;
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn rog_live_named_pipe_shutdown_waits_for_bootstrap_cleanup() {
        use crate::win32::ipc::{current_user_sid_string, test_pipe_name_for_sid};
        use tokio::net::windows::named_pipe::ClientOptions;

        let sid = current_user_sid_string().expect("current SID");
        let pipe_name = test_pipe_name_for_sid(
            &sid,
            &format!("shut-{}-{:016x}", std::process::id(), rand::random::<u64>()),
        );
        let cancel_seen = Arc::new(Notify::new());
        let cleanup_release = Arc::new(Notify::new());
        let svc = Arc::new(FakeLocalService::with_cleanup(
            cancel_seen.clone(),
            cleanup_release.clone(),
        ));
        let server = LocalIpcServer::start(
            pipe_name.clone(),
            svc,
            StateBroadcaster::new(),
            LocalIpcConfig::default(),
        )
        .expect("start shutdown-test pipe server");
        let mut client = ClientOptions::new()
            .open(&pipe_name)
            .expect("open ephemeral named pipe");
        hello_cli(&mut client).await;
        send_msg(
            &mut client,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([91u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::HostsBootstrap,
                params: Some(encode_raw(&progress_bootstrap_params(Some(true))).unwrap()),
            }),
        )
        .await;
        let first = tokio::time::timeout(Duration::from_secs(2), recv_msg(&mut client))
            .await
            .expect("expected pipe bootstrap progress");
        assert!(matches!(first, LocalMessage::BootstrapProgress(_)));

        let mut shutdown = tokio::spawn(server.shutdown());
        tokio::time::timeout(Duration::from_secs(2), cancel_seen.notified())
            .await
            .expect("shutdown must cancel active bootstrap");
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut shutdown)
                .await
                .is_err(),
            "shutdown must wait for fake cleanup release"
        );
        cleanup_release.notify_one();
        tokio::time::timeout(Duration::from_secs(3), &mut shutdown)
            .await
            .expect("shutdown must finish after cleanup release")
            .expect("shutdown task must not panic");
        drop(client);
    }
}
