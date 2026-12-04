//! `ws-local` 本地 IPC 协议类型。

use crate::codec::{RawCbor, decode_single};
use crate::error_code::ErrorCode;
use crate::wire::event::HealthStatus;
use crate::wire::ids::{EdidHash, OfferId, RequestId};
use crate::wire::message::{EnvelopePayload, encode_envelope, scan_type};
use crate::wire::rpc::{
    CaptureBackend, CaptureTarget, ClipboardKind, Delivery, HostPrivacyStatusResult, WireError,
};
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

/// 将任意 `ws-local` 载荷类型编码为 `RawCbor`。
pub fn encode_raw<T: Encode<()>>(
    value: &T,
) -> Result<RawCbor, encode::Error<std::convert::Infallible>> {
    let mut buf = Vec::new();
    let mut enc = Encoder::new(&mut buf);
    value.encode(&mut enc, &mut ())?;
    Ok(RawCbor::from_bytes(buf).expect("encoded single CBOR item"))
}

/// 将 `RawCbor` 解码为指定的 `ws-local` 载荷类型。
pub fn decode_raw<T: for<'b> Decode<'b, ()>>(raw: &RawCbor) -> Result<T, decode::Error> {
    decode_single(raw.as_bytes())
}

/// 每个状态订阅者的有界队列长度。
pub const SUBSCRIBER_QUEUE_LEN: usize = 256;

wire_enum! {
    /// ws-local 客户端类型。
    pub enum ClientKind {
        /// Odin 图形界面。
        Ui = "ui",
        /// 命令行客户端。
        Cli = "cli",
    }
}

wire_enum! {
    /// ws-local 方法目录。
    pub enum LocalMethod {
        /// 列出主机。
        HostsList = "hosts.list",
        /// 按需扫描局域网发现缓存。
        DiscoverScan = "discover.scan",
        /// 读取最近一次局域网发现缓存。
        DiscoverList = "discover.list",
        /// 写入或更新主机。
        HostsPut = "hosts.put",
        /// 按打开表单时的基线更新已启用主机的端点表。
        HostsPutEndpoints = "hosts.put_endpoints",
        /// 通过 CPace 配对并原子写入主机锚点。
        HostsPairCpace = "hosts.pair_cpace",
        /// 删除主机。
        HostsRemove = "hosts.remove",
        /// 检查主机连通性。
        HostsCheck = "hosts.check",
        /// 查询主机隐私与权限状态。
        HostPrivacyStatus = "host.privacy_status",
        /// SSH 引导主机。
        HostsBootstrap = "hosts.bootstrap",
        /// 取消 SSH 引导。
        HostsCancelBootstrap = "hosts.cancel_bootstrap",
        /// 强制切换信道。
        ChannelForce = "channel.force",
        /// 列出显示器。
        DisplayList = "display.list",
        /// 读取 VCP。
        DisplayReadVcp = "display.read_vcp",
        /// 设置 VCP。
        DisplaySetVcp = "display.set_vcp",
        /// 确保采集目标。
        DisplayEnsureCaptureTarget = "display.ensure_capture_target",
        /// 配对流媒体。
        StreamPair = "stream.pair",
        /// 启动串流。
        StreamStart = "stream.start",
        /// 停止串流。
        StreamStop = "stream.stop",
        /// 查询剪贴板状态。
        ClipboardStatus = "clipboard.status",
        /// 拉取剪贴板。
        ClipboardPull = "clipboard.pull",
        /// 取消剪贴板传输。
        ClipboardCancel = "clipboard.cancel",
        /// 修改剪贴板设置。
        ClipboardSettings = "clipboard.settings",
        /// 列出策略。
        PolicyList = "policy.list",
        /// 重载策略。
        PolicyReload = "policy.reload",
        /// 启用或禁用策略规则。
        PolicySetEnabled = "policy.set_enabled",
        /// 只读预检策略启用授权。
        PolicyCheckEnable = "policy.check_enable",
        /// 只读校验策略规则。
        PolicyValidate = "policy.validate",
        /// 新增或更新策略规则并热生效。
        PolicyPut = "policy.put",
        /// 删除策略规则并热生效。
        PolicyDelete = "policy.delete",
        /// 列出信任库。
        TrustList = "trust.list",
        /// 添加受信客户端。
        TrustAddClient = "trust.add_client",
        /// 删除信任项。
        TrustRemove = "trust.remove",
        /// 打开本地配对窗口。
        TrustPairOpen = "trust.pair_open",
        /// 关闭本地配对窗口与全部在途尝试。
        TrustPairClose = "trust.pair_close",
        /// 订阅状态。
        StateSubscribe = "state.subscribe",
    }
}

wire_enum! {
    /// 可订阅状态主题。
    pub enum Topic {
        /// 主机表。
        Hosts = "hosts",
        /// 信道状态。
        Channels = "channels",
        /// 显示器状态。
        Displays = "displays",
        /// 传输状态。
        Transfers = "transfers",
        /// 剪贴板状态。
        Clipboard = "clipboard",
        /// 健康状态。
        Health = "health",
        /// 策略规则状态。
        Policies = "policies",
        /// 脱敏事件流。
        Events = "events",
    }
}

wire_struct! {
    /// 客户端连接 ws-local 后发送的第一个消息。
    pub struct LocalHello {
        req {
            /// 客户端实现的 ws-local API revision。
            api_revision: u32 = "api_revision",
            /// 客户端类型。
            client_kind: ClientKind = "client_kind",
            /// 客户端进程号。
            pid: u32 = "pid",
        }
        opt {}
    }
}

wire_struct! {
    /// `state.subscribe` 的参数。
    pub struct Subscribe {
        req {
            /// 订阅主题。
            topics: Vec<Topic> = "topics",
        }
        opt {}
    }
}

wire_struct! {
    /// 状态快照；各节内容是 R3 定义前的不透明 CBOR。
    pub struct StateSnapshot {
        req {
            /// 状态序号。
            seq: u64 = "seq",
            /// hosts 节。
            hosts: RawCbor = "hosts",
            /// channels 节。
            channels: RawCbor = "channels",
            /// displays 节。
            displays: RawCbor = "displays",
            /// transfers 节。
            transfers: RawCbor = "transfers",
            /// health 节。
            health: RawCbor = "health",
        }
        opt {
            /// clipboard 可选节；旧快照可省略。
            clipboard: Option<RawCbor> = "clipboard",
            /// policies 可选节；旧快照可省略。
            policies: Option<RawCbor> = "policies",
            /// events 可选节；旧快照可省略。
            events: Option<RawCbor> = "events",
        }
    }
}

wire_enum! {
    /// 状态增量操作。
    pub enum DeltaOpKind {
        /// 插入或更新 key。
        Upsert = "upsert",
        /// 删除 key。
        Remove = "remove",
    }
}

wire_struct! {
    /// 一条状态增量操作。
    pub struct DeltaOp {
        req {
            /// 所属主题。
            topic: Topic = "topic",
            /// 操作类型。
            op: DeltaOpKind = "op",
            /// 条目 key。
            key: String = "key",
        }
        opt {
            /// upsert 的不透明 value；remove 时省略。
            value: Option<RawCbor> = "value",
        }
    }
}

wire_struct! {
    /// 状态增量。
    pub struct StateDelta {
        req {
            /// 状态序号。
            seq: u64 = "seq",
            /// 增量操作列表。
            ops: Vec<DeltaOp> = "ops",
        }
        opt {}
    }
}

wire_struct! {
    /// 订阅队列溢出后要求重新同步的通知。
    pub struct ResyncRequired {
        req {}
        opt {}
    }
}

/// ws-local 请求信封；params 对 agent/daemon 为不透明 CBOR。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRequest {
    /// 请求标识。
    pub request_id: RequestId,
    /// 投递语义；缺省为 `at_least_once`。
    pub delivery: Delivery,
    /// 本地方法。
    pub method: LocalMethod,
    /// 不透明参数对象。
    pub params: Option<RawCbor>,
}

impl LocalRequest {
    pub(crate) fn wire_field_count(&self) -> u64 {
        if self.params.is_some() { 4 } else { 3 }
    }

    pub(crate) fn encode_wire_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.str("request_id")?;
        self.request_id.encode(e, ctx)?;
        e.str("delivery")?;
        self.delivery.encode(e, ctx)?;
        e.str("method")?;
        self.method.encode(e, ctx)?;
        if let Some(params) = &self.params {
            e.str("params")?;
            params.encode(e, ctx)?;
        }
        Ok(())
    }
}

impl<C> Encode<C> for LocalRequest {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.map(self.wire_field_count())?;
        self.encode_wire_fields(e, ctx)
    }
}

impl<'b, C> Decode<'b, C> for LocalRequest {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let len = d
            .map()?
            .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
        let mut request_id = None;
        let mut delivery = None;
        let mut method = None;
        let mut params = None;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "request_id" => {
                    if request_id.is_some() {
                        return Err(decode::Error::message("duplicate key request_id"));
                    }
                    request_id = Some(RequestId::decode(d, ctx)?);
                }
                "delivery" => {
                    if delivery.is_some() {
                        return Err(decode::Error::message("duplicate key delivery"));
                    }
                    delivery = Some(Delivery::decode(d, ctx)?);
                }
                "method" => {
                    if method.is_some() {
                        return Err(decode::Error::message("duplicate key method"));
                    }
                    method = Some(LocalMethod::decode(d, ctx)?);
                }
                "params" => {
                    if params.is_some() {
                        return Err(decode::Error::message("duplicate key params"));
                    }
                    params = Some(RawCbor::decode(d, ctx)?);
                }
                _ => d.skip()?,
            }
        }
        Ok(Self {
            request_id: request_id
                .ok_or_else(|| decode::Error::message("missing required key request_id"))?,
            delivery: delivery.unwrap_or_default(),
            method: method.ok_or_else(|| decode::Error::message("missing required key method"))?,
            params,
        })
    }
}

/// ws-local 响应信封；`result` 与 `error` 二选一。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalResponse {
    /// 对应请求标识。
    pub request_id: RequestId,
    /// 对应方法。
    pub method: LocalMethod,
    /// 不透明结果或错误。
    pub outcome: Result<RawCbor, WireError>,
}

impl LocalResponse {
    pub(crate) fn wire_field_count(&self) -> u64 {
        3
    }

    pub(crate) fn encode_wire_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.str("request_id")?;
        self.request_id.encode(e, ctx)?;
        e.str("method")?;
        if self.method == LocalMethod::Unknown {
            e.str("unknown")?;
        } else {
            self.method.encode(e, ctx)?;
        }
        match &self.outcome {
            Ok(result) => {
                e.str("result")?;
                result.encode(e, ctx)?;
            }
            Err(error) => {
                e.str("error")?;
                error.encode(e, ctx)?;
            }
        }
        Ok(())
    }
}

impl<C> Encode<C> for LocalResponse {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.map(self.wire_field_count())?;
        self.encode_wire_fields(e, ctx)
    }
}

impl<'b, C> Decode<'b, C> for LocalResponse {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let len = d
            .map()?
            .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
        let mut request_id = None;
        let mut method = None;
        let mut result = None;
        let mut error = None;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "request_id" => {
                    if request_id.is_some() {
                        return Err(decode::Error::message("duplicate key request_id"));
                    }
                    request_id = Some(RequestId::decode(d, ctx)?);
                }
                "method" => {
                    if method.is_some() {
                        return Err(decode::Error::message("duplicate key method"));
                    }
                    method = Some(LocalMethod::decode(d, ctx)?);
                }
                "result" => {
                    if result.is_some() {
                        return Err(decode::Error::message("duplicate key result"));
                    }
                    result = Some(RawCbor::decode(d, ctx)?);
                }
                "error" => {
                    if error.is_some() {
                        return Err(decode::Error::message("duplicate key error"));
                    }
                    error = Some(WireError::decode(d, ctx)?);
                }
                _ => d.skip()?,
            }
        }
        if result.is_some() == error.is_some() {
            return Err(decode::Error::message(
                "response must contain exactly one of result or error",
            ));
        }
        Ok(Self {
            request_id: request_id
                .ok_or_else(|| decode::Error::message("missing required key request_id"))?,
            method: method.ok_or_else(|| decode::Error::message("missing required key method"))?,
            outcome: if let Some(error) = error {
                Err(error)
            } else {
                Ok(result.expect("result checked above"))
            },
        })
    }
}

macro_rules! impl_local_envelope {
    ($ty:ty, $type_text:literal) => {
        impl EnvelopePayload for $ty {
            fn type_text(&self) -> &'static str {
                $type_text
            }

            fn field_count(&self) -> u64 {
                self.wire_field_count()
            }

            fn encode_fields<W: encode::Write, C>(
                &self,
                e: &mut Encoder<W>,
                ctx: &mut C,
            ) -> Result<(), encode::Error<W::Error>> {
                self.encode_wire_fields(e, ctx)
            }
        }
    };
}

impl_local_envelope!(LocalHello, "local_hello");
impl_local_envelope!(LocalRequest, "request");
impl_local_envelope!(LocalResponse, "response");
impl_local_envelope!(StateSnapshot, "state_snapshot");
impl_local_envelope!(StateDelta, "state_delta");
impl_local_envelope!(ResyncRequired, "resync_required");
impl_local_envelope!(LocalBootstrapProgress, "bootstrap_progress");

/// ws-local 顶层消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalMessage {
    /// 客户端 Hello。
    LocalHello(LocalHello),
    /// 本地方法请求。
    Request(LocalRequest),
    /// 本地方法响应。
    Response(LocalResponse),
    /// 状态快照。
    StateSnapshot(StateSnapshot),
    /// 状态增量。
    StateDelta(StateDelta),
    /// 需要重新同步。
    ResyncRequired(ResyncRequired),
    /// SSH bootstrap opt-in 进度。
    BootstrapProgress(LocalBootstrapProgress),
    /// 未识别的 `type`。
    Unknown,
}

impl<C> Encode<C> for LocalMessage {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::LocalHello(v) => encode_envelope(v, e, ctx),
            Self::Request(v) => encode_envelope(v, e, ctx),
            Self::Response(v) => encode_envelope(v, e, ctx),
            Self::StateSnapshot(v) => encode_envelope(v, e, ctx),
            Self::StateDelta(v) => encode_envelope(v, e, ctx),
            Self::ResyncRequired(v) => encode_envelope(v, e, ctx),
            Self::BootstrapProgress(v) => encode_envelope(v, e, ctx),
            Self::Unknown => Err(encode::Error::message(
                "cannot encode unknown local message",
            )),
        }
    }
}

impl<'b, C> Decode<'b, C> for LocalMessage {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let type_text = scan_type(d.input())?;
        Ok(match type_text.as_str() {
            "local_hello" => Self::LocalHello(LocalHello::decode(d, ctx)?),
            "request" => Self::Request(LocalRequest::decode(d, ctx)?),
            "response" => Self::Response(LocalResponse::decode(d, ctx)?),
            "state_snapshot" => Self::StateSnapshot(StateSnapshot::decode(d, ctx)?),
            "state_delta" => Self::StateDelta(StateDelta::decode(d, ctx)?),
            "resync_required" => Self::ResyncRequired(ResyncRequired::decode(d, ctx)?),
            "bootstrap_progress" => {
                Self::BootstrapProgress(LocalBootstrapProgress::decode(d, ctx)?)
            }
            _ => {
                d.skip()?;
                Self::Unknown
            }
        })
    }
}

// ---- R3 ws-local 方法与订阅快照载荷类型（02 § 4.1）----

wire_enum! {
    /// `ws-local` 中的主机操作系统。
    pub enum LocalOs {
        /// macOS。
        Macos = "macos",
        /// Linux。
        Linux = "linux",
        /// Windows。
        Windows = "windows",
    }
}

impl From<crate::config::hosts::Os> for LocalOs {
    fn from(value: crate::config::hosts::Os) -> Self {
        match value {
            crate::config::hosts::Os::Macos => Self::Macos,
            crate::config::hosts::Os::Linux => Self::Linux,
            crate::config::hosts::Os::Windows => Self::Windows,
        }
    }
}

wire_enum! {
    /// `ws-local` 中的端点链路类型。
    pub enum LocalLinkKind {
        /// USB4 / Thunderbolt。
        Usb4Tb = "usb4_tb",
        /// 有线网络。
        Wired = "wired",
        /// Wi-Fi。
        Wifi = "wifi",
        /// 其他。
        Other = "other",
    }
}

impl From<crate::config::hosts::LinkKind> for LocalLinkKind {
    fn from(value: crate::config::hosts::LinkKind) -> Self {
        match value {
            crate::config::hosts::LinkKind::Usb4Tb => Self::Usb4Tb,
            crate::config::hosts::LinkKind::Wired => Self::Wired,
            crate::config::hosts::LinkKind::Wifi => Self::Wifi,
            crate::config::hosts::LinkKind::Other => Self::Other,
        }
    }
}

wire_enum! {
    /// `ws-local` 中的主机信道状态。
    pub enum LocalChannelState {
        /// 建连中。
        Connecting = "connecting",
        /// 存在健康 Active 连接。
        Active = "active",
        /// 全部端点断开或不可达。
        Disconnected = "disconnected",
        /// 主机已禁用。
        Disabled = "disabled",
    }
}

wire_enum! {
    /// `ws-local` 中的端点角色。
    pub enum LocalEndpointRole {
        /// 当前活动端点。
        Active = "active",
        /// 当前热备端点。
        Standby = "standby",
        /// 空闲 / 未选中。
        Idle = "idle",
    }
}

wire_enum! {
    /// `hosts.check` 端点诊断状态（04 § 二）。
    pub enum LocalCheckStatus {
        /// 握手、SPKI 与 ping 全通过。
        Reachable = "reachable",
        /// 对端 SPKI 与锚定值不符（高危）。
        PinnedKeyMismatch = "pinned_key_mismatch",
        /// 本机无直达出口网卡。
        NotReachableFromHere = "not_reachable_from_here",
        /// 依赖的 `via_host` 不可达。
        BlockedByDependency = "blocked_by_dependency",
        /// 对端不可达或连接被拒。
        Down = "down",
        /// 探测超时。
        Timeout = "timeout",
        /// API revision 区间不兼容。
        VersionIncompatible = "version_incompatible",
    }
}

wire_enum! {
    /// `hosts.bootstrap` 结果状态。
    pub enum LocalBootstrapStatus {
        /// 引导全流程完成。
        Completed = "completed",
        /// `--dry-run` 预检通过。
        DryRunOk = "dry_run_ok",
        /// 首次遇到未知主机密钥，需人类核对指纹后带 `confirm_host_key` 再次调用。
        HostKeyConfirmationRequired = "host_key_confirmation_required",
        /// 被 `hosts.cancel_bootstrap` 取消。
        Cancelled = "cancelled",
    }
}

wire_enum! {
    /// 视频源 owner 推导置信度（owner 未知时省略字段）。
    pub enum LocalOwnerConfidence {
        /// `active_only` 读回直接确认。
        High = "high",
        /// 由排除法或 HPD / USB 信号推导。
        Medium = "medium",
        /// 低置信度推断。
        Low = "low",
    }
}

wire_enum! {
    /// VCP 读回可靠性标注（02 § 3.2）。
    pub enum LocalVcpReadback {
        /// 本机为当前源时可靠。
        ActiveOnly = "active_only",
        /// 读回不可靠。
        Unreliable = "unreliable",
    }
}

wire_enum! {
    /// 主控存在租约状态。
    pub enum LocalLeaseState {
        /// 从未续租。
        None = "none",
        /// 租约有效。
        Active = "active",
        /// 租约过期。
        Expired = "expired",
    }
}

wire_struct! {
    /// `hosts.list` 空参数。
    pub struct LocalHostsListParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `ws-local` 端点配置输入项（用于 `hosts.put` 与引导建议）。
    pub struct LocalEndpointSpec {
        req {
            /// 端点 id。
            id: String = "id",
            /// 优先级，数值越小越优。
            priority: u32 = "priority",
            /// 地址（`IP:port` 或裸 IP）。
            addr: String = "addr",
            /// 链路类型提示。
            kind_hint: LocalLinkKind = "kind_hint",
        }
        opt {
            /// 可选依赖中转主机 id。
            via_host: Option<String> = "via_host",
            /// 可选本机绑定 IP。
            bind_local_ip: Option<String> = "bind_local_ip",
        }
    }
}

wire_struct! {
    /// `ws-local` 端点运行时摘要。
    pub struct LocalEndpointSummary {
        req {
            /// 端点 id。
            id: String = "id",
            /// 优先级。
            priority: u32 = "priority",
            /// 地址。
            addr: String = "addr",
            /// 配置中的类型提示。
            kind_hint: LocalLinkKind = "kind_hint",
        }
        opt {
            /// 运行时按出口网卡判定的类型。
            runtime_kind: Option<LocalLinkKind> = "runtime_kind",
            /// 运行时出口网卡名。
            egress_interface: Option<String> = "egress_interface",
            /// 依赖中转主机 id。
            via_host: Option<String> = "via_host",
            /// 本机绑定 IP。
            bind_local_ip: Option<String> = "bind_local_ip",
            /// 当前角色。
            role: Option<LocalEndpointRole> = "role",
            /// 最近 RTT（毫秒）。
            rtt_ms: Option<u32> = "rtt_ms",
        }
    }
}

wire_enum! {
    /// `ws-local` 串流窗口显示模式（对应 moonlight-qt `--display-mode`）。
    pub enum LocalStreamDisplayMode {
        /// 独立窗口模式。
        Windowed = "windowed",
        /// 目标屏无边框全屏模式。
        Borderless = "borderless",
    }
}

wire_enum! {
    /// `ws-local` 串流会话状态。
    pub enum LocalStreamState {
        /// 未串流。
        Idle = "idle",
        /// 正在执行自动配对。
        Pairing = "pairing",
        /// 正在启动本地 moonlight-qt。
        Starting = "starting",
        /// 正在串流。
        Streaming = "streaming",
        /// 信道切换导致正在切流恢复（`/resume`）。
        Failover = "failover",
        /// 正在停止串流。
        Stopping = "stopping",
        /// 最近一次配对 / 启动 / 切流失败。
        Error = "error",
    }
}

wire_struct! {
    /// `ws-local` 远端主机的 Sunshine 摘要（嵌于 `LocalHostSummary.sunshine`）。
    pub struct LocalSunshineSummary {
        req {
            /// Sunshine 管理 API 是否可达。
            running: bool = "running",
            /// 本机托管的 moonlight 身份是否已与该主机 Sunshine 完成配对。
            paired: bool = "paired",
        }
        opt {
            /// Sunshine 版本文本。
            version: Option<String> = "version",
            /// 探测到的编码器（多个以 `", "` 连接）。
            encoder: Option<String> = "encoder",
            /// 采集后端。
            capture_backend: Option<CaptureBackend> = "capture_backend",
        }
    }
}

wire_struct! {
    /// `ws-local` 远端主机的串流会话摘要（嵌于 `LocalHostSummary.stream`）。
    pub struct LocalStreamSummary {
        req {
            /// 当前串流状态。
            state: LocalStreamState = "state",
        }
        opt {
            /// 当前或上次使用的窗口模式。
            display_mode: Option<LocalStreamDisplayMode> = "display_mode",
            /// 当前或默认分辨率（如 `"2880x1800"`）。
            resolution: Option<String> = "resolution",
            /// 当前或默认帧率（如 `120`）。
            fps: Option<u32> = "fps",
            /// 当前串流绑定的端点 id。
            endpoint_id: Option<String> = "endpoint_id",
            /// 当前串流实际锁定的端点地址。
            addr: Option<String> = "addr",
            /// 本地 moonlight-qt 版本文本（如 `"6.2.0"`）。
            moonlight_version: Option<String> = "moonlight_version",
            /// 最近一次错误信息（`state == error` 时填充）。
            error: Option<String> = "error",
        }
    }
}

wire_struct! {
    /// `ws-local` 主机运行时摘要。
    pub struct LocalHostSummary {
        req {
            /// 主机 id。
            id: String = "id",
            /// 显示名。
            label: String = "label",
            /// 操作系统。
            os: LocalOs = "os",
            /// 是否启用。
            enabled: bool = "enabled",
            /// 锚定 SPKI SHA-256（64 位小写 hex）。
            pinned_spki_sha256: String = "pinned_spki_sha256",
            /// SSH 引导目标。
            ssh_bootstrap_target: String = "ssh_bootstrap_target",
            /// 当前信道状态。
            state: LocalChannelState = "state",
            /// 端点摘要列表。
            endpoints: Vec<LocalEndpointSummary> = "endpoints",
        }
        opt {
            /// 当前 Active 端点 id。
            active_endpoint_id: Option<String> = "active_endpoint_id",
            /// 当前 Standby 端点 id。
            standby_endpoint_id: Option<String> = "standby_endpoint_id",
            /// 当前 Active 端点 RTT（毫秒）。
            rtt_ms: Option<u32> = "rtt_ms",
            /// 远端操作系统版本描述（来自 `host.info`，如 `"macOS 27.2.1"`）。
            os_version: Option<String> = "os_version",
            /// 远端 Sunshine 状态与配对摘要。
            sunshine: Option<LocalSunshineSummary> = "sunshine",
            /// 当前串流会话摘要。
            stream: Option<LocalStreamSummary> = "stream",
        }
    }
}

wire_struct! {
    /// `hosts.list` 结果。
    pub struct LocalHostsListResult {
        req {
            /// 主机列表。
            hosts: Vec<LocalHostSummary> = "hosts",
        }
        opt {}
    }
}

wire_struct! {
    /// 发现结果中的单个 socket 地址。
    pub struct LocalDiscoveredAddr {
        req {
            /// 合法 `IP:port` 地址。
            addr: String = "addr",
            /// 运行时出口链路类型。
            runtime_kind: LocalLinkKind = "runtime_kind",
        }
        opt {
            /// 本机出口网卡名。
            egress_interface: Option<String> = "egress_interface",
        }
    }
}

wire_struct! {
    /// 按 SPKI 前缀聚合的局域网发现设备。
    pub struct LocalDiscoveredDevice {
        req {
            /// 16 位小写十六进制 SPKI 前缀。
            spki_prefix: String = "spki_prefix",
            /// 去重后的地址列表。
            addrs: Vec<LocalDiscoveredAddr> = "addrs",
            /// 尚未存在于已绑定主机端点表的地址。
            new_addrs: Vec<LocalDiscoveredAddr> = "new_addrs",
        }
        opt {
            /// 前缀唯一匹配的已绑定主机 id。
            bound_host_id: Option<String> = "bound_host_id",
            /// 已绑定主机展示名。
            bound_host_label: Option<String> = "bound_host_label",
        }
    }
}

wire_struct! {
    /// `discover.scan` 参数。
    pub struct LocalDiscoverScanParams {
        req {}
        opt {
            /// 扫描超时毫秒数；缺省 1500，合法范围 250..=5000。
            timeout_ms: Option<u32> = "timeout_ms",
        }
    }
}

wire_struct! {
    /// `discover.scan` 与 `discover.list` 结果。
    pub struct LocalDiscoverResult {
        req {
            /// 按 SPKI 前缀聚合的发现设备。
            items: Vec<LocalDiscoveredDevice> = "items",
            /// 允许的出口链路类型。
            allowed_kinds: Vec<LocalLinkKind> = "allowed_kinds",
            /// 最近扫描完成时间（Unix 毫秒）；从未扫描时为 0。
            scanned_at_ms: u64 = "scanned_at_ms",
        }
        opt {}
    }
}

wire_enum! {
    /// CPace 配对结果状态。
    pub enum LocalPairCpaceStatus {
        /// 已完成认证并写入主机。
        Paired = "paired",
        /// 服务端业务拒绝。
        Rejected = "rejected",
    }
}

wire_struct! {
    /// `hosts.pair_cpace` 参数。
    pub struct LocalHostsPairCpaceParams {
        req {
            /// 发现得到的 16 位小写十六进制 SPKI 前缀。
            spki_prefix: String = "spki_prefix",
            /// 1..=32 个候选 socket 地址。
            addrs: Vec<String> = "addrs",
            /// 8 字符无歧义 base32 配对码。
            code: String = "code",
        }
        opt {
            /// 远端主机展示名。
            label: Option<String> = "label",
            /// 新主机 id；缺省由完整 SPKI 前缀生成。
            host_id: Option<String> = "host_id",
        }
    }
}

wire_struct! {
    /// `hosts.pair_cpace` 结果。
    pub struct LocalHostsPairCpaceResult {
        req {
            /// 配对状态。
            status: LocalPairCpaceStatus = "status",
        }
        opt {
            /// 配对成功后的主机摘要。
            host: Option<LocalHostSummary> = "host",
            /// 服务端拒绝时剩余尝试次数。
            remaining_attempts: Option<u8> = "remaining_attempts",
            /// 服务端拒绝时的错误码。
            code: Option<ErrorCode> = "code",
            /// 不含配对码或密钥的拒绝说明。
            message: Option<String> = "message",
        }
    }
}

wire_struct! {
    /// 单个端点的并发诊断结果。
    pub struct LocalEndpointCheck {
        req {
            /// 端点 id。
            endpoint_id: String = "endpoint_id",
            /// 探测地址。
            addr: String = "addr",
            /// 诊断状态。
            status: LocalCheckStatus = "status",
        }
        opt {
            /// RTT（毫秒）。
            rtt_ms: Option<u32> = "rtt_ms",
            /// 运行时出口类型。
            runtime_kind: Option<LocalLinkKind> = "runtime_kind",
            /// 运行时出口网卡名。
            egress_interface: Option<String> = "egress_interface",
            /// 对端协商 API revision。
            peer_api_revision: Option<u32> = "peer_api_revision",
            /// 依赖主机 id。
            via_host: Option<String> = "via_host",
            /// 诊断说明。
            message: Option<String> = "message",
        }
    }
}

wire_struct! {
    /// 单台主机的并发诊断结果。
    pub struct LocalHostCheckResult {
        req {
            /// 主机 id。
            host_id: String = "host_id",
            /// 各端点诊断结果。
            endpoints: Vec<LocalEndpointCheck> = "endpoints",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.put` 参数（仅限已建立信任的主机）。
    pub struct LocalHostsPutParams {
        req {
            /// 目标主机 id。
            id: String = "id",
            /// 新的端点列表。
            endpoints: Vec<LocalEndpointSpec> = "endpoints",
        }
        opt {
            /// 可选更新显示名。
            label: Option<String> = "label",
            /// 可选启停状态。
            enabled: Option<bool> = "enabled",
        }
    }
}

wire_struct! {
    /// `hosts.put_endpoints` 参数；`expected_*` 仅用于并发基线校验，不是新的信任锚。
    pub struct LocalHostsPutEndpointsParams {
        req {
            /// 目标主机 id。
            id: String = "id",
            /// 打开表单时观察到的 SPKI SHA-256，必须为 64 位小写十六进制。
            expected_spki_sha256: String = "expected_spki_sha256",
            /// 打开表单时观察到的完整端点表，允许为空。
            expected_endpoints: Vec<LocalEndpointSpec> = "expected_endpoints",
            /// 新的完整端点表，至少一条。
            endpoints: Vec<LocalEndpointSpec> = "endpoints",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.put` 结果。
    pub struct LocalHostsPutResult {
        req {
            /// 更新后的主机摘要。
            host: LocalHostSummary = "host",
            /// 保存前探测结果。
            checks: Vec<LocalEndpointCheck> = "checks",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.remove` 参数。
    pub struct LocalHostsRemoveParams {
        req {
            /// 主机 id。
            id: String = "id",
        }
        opt {
            /// 主机正在串流时是否已由用户确认移除。
            confirm_streaming: Option<bool> = "confirm_streaming",
        }
    }
}

wire_struct! {
    /// `hosts.remove` 结果。
    pub struct LocalHostsRemoveResult {
        req {
            /// 是否成功移除。
            removed: bool = "removed",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.check` 参数。
    pub struct LocalHostsCheckParams {
        req {}
        opt {
            /// 指定主机 id；省略则检查全部主机。
            host_id: Option<String> = "host_id",
            /// 未保存候选端点；存在时执行只读候选探测。
            candidate_endpoints: Option<Vec<LocalEndpointSpec>> = "candidate_endpoints",
        }
    }
}

wire_struct! {
    /// `hosts.check` 结果。
    pub struct LocalHostsCheckResult {
        req {
            /// 各主机诊断结果。
            results: Vec<LocalHostCheckResult> = "results",
        }
        opt {
            /// 本次结果是否对应未保存候选端点探测。
            candidate_checked: Option<bool> = "candidate_checked",
        }
    }
}

wire_struct! {
    /// 人工核对后的 SSH 主机密钥确认载荷（非阻塞两段式引导第二段）。
    pub struct LocalHostKeyConfirmation {
        req {
            /// 主机名或 IP。
            host: String = "host",
            /// SSH 端口。
            port: u16 = "port",
            /// 密钥类型（如 `ssh-ed25519`）。
            key_type: String = "key_type",
            /// `SHA256:...` 指纹文本。
            sha256_fingerprint: String = "sha256_fingerprint",
            /// 待写入 `known_hosts` 的完整记录行。
            known_hosts_line: String = "known_hosts_line",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.bootstrap` 参数。
    pub struct LocalHostsBootstrapParams {
        req {
            /// `ssh://[user@]host[:port]` 或 `~/.ssh/config` 别名（拒绝 `-` 开头）。
            ssh_target: String = "ssh_target",
        }
        opt {
            /// 可选指定主机 id。
            host_id: Option<String> = "host_id",
            /// 可选指定显示名。
            label: Option<String> = "label",
            /// 仅解析与探测，不投递安装。
            dry_run: Option<bool> = "dry_run",
            /// 跳过 Sunshine 配对建议。
            no_sunshine_pair: Option<bool> = "no_sunshine_pair",
            /// 本地待投递构件路径。
            artifact_path: Option<String> = "artifact_path",
            /// 第二段调用时携带的人工核对主机密钥确认。
            confirm_host_key: Option<LocalHostKeyConfirmation> = "confirm_host_key",
            /// 是否在同一连接上接收 `bootstrap_progress` 进度帧（缺省 false）。
            progress: Option<bool> = "progress",
        }
    }
}

wire_struct! {
    /// `hosts.bootstrap` 结果。
    ///
    /// 当 `status == HostKeyConfirmationRequired` 时，仅填充 `host` / `port` /
    /// `key_type` / `sha256_fingerprint` / `known_hosts_line` 并中止不落盘。
    pub struct LocalHostsBootstrapResult {
        req {
            /// 引导结果状态。
            status: LocalBootstrapStatus = "status",
        }
        opt {
            /// 引导任务标识。
            bootstrap_id: Option<String> = "bootstrap_id",
            /// 未知主机密钥确认：主机名。
            host: Option<String> = "host",
            /// 未知主机密钥确认：端口。
            port: Option<u16> = "port",
            /// 未知主机密钥确认：密钥类型。
            key_type: Option<String> = "key_type",
            /// 未知主机密钥确认：SHA256 指纹。
            sha256_fingerprint: Option<String> = "sha256_fingerprint",
            /// 未知主机密钥确认：`known_hosts` 记录行。
            known_hosts_line: Option<String> = "known_hosts_line",
            /// 完成后的主机 id。
            host_id: Option<String> = "host_id",
            /// 锚定到的服务端 SPKI SHA-256。
            pinned_spki_sha256: Option<String> = "pinned_spki_sha256",
            /// 远端操作系统。
            os: Option<LocalOs> = "os",
            /// 建议端点列表。
            suggested_endpoints: Option<Vec<LocalEndpointSpec>> = "suggested_endpoints",
            /// 建议服务端 `daemon.toml` `listen` 列表。
            suggested_listen: Option<Vec<String>> = "suggested_listen",
            /// 收尾 `hosts check` 结果。
            checks: Option<Vec<LocalEndpointCheck>> = "checks",
            /// 现场一次性清单。
            onsite_checklist: Option<Vec<String>> = "onsite_checklist",
            /// 已执行步骤摘要。
            steps: Option<Vec<String>> = "steps",
        }
    }
}

wire_struct! {
    /// `hosts.bootstrap` opt-in 进度帧；仅发往发起请求的同一条连接。
    pub struct LocalBootstrapProgress {
        req {
            /// 与原始 `hosts.bootstrap` 请求完全相同的 request id。
            request_id: RequestId = "request_id",
            /// agent 分配的 bootstrap id。
            bootstrap_id: String = "bootstrap_id",
            /// 进入的真实阶段（0–7）。
            step: u8 = "step",
        }
        opt {}
    }
}

wire_struct! {
    /// `hosts.cancel_bootstrap` 参数。
    pub struct LocalCancelBootstrapParams {
        req {}
        opt {
            /// 可选指定要取消的引导任务 id；省略则取消当前在途引导。
            bootstrap_id: Option<String> = "bootstrap_id",
        }
    }
}

wire_struct! {
    /// `hosts.cancel_bootstrap` 结果。
    pub struct LocalCancelBootstrapResult {
        req {
            /// 是否有在途引导被取消。
            cancelled: bool = "cancelled",
        }
        opt {}
    }
}

wire_struct! {
    /// `channel.force` 参数。
    pub struct LocalChannelForceParams {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 强制锁定的端点 id；省略则解除锁定恢复自动选路。
            endpoint_id: Option<String> = "endpoint_id",
        }
    }
}

wire_struct! {
    /// `channel.force` 结果。
    pub struct LocalChannelForceResult {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 当前强制锁定的端点 id。
            forced_endpoint_id: Option<String> = "forced_endpoint_id",
            /// 当前 Active 端点 id。
            active_endpoint_id: Option<String> = "active_endpoint_id",
        }
    }
}

wire_struct! {
    /// `display.list` 参数。
    pub struct LocalDisplayListParams {
        req {}
        opt {
            /// 指定主机 id；省略返回本机与所有远端显示器。
            host_id: Option<String> = "host_id",
        }
    }
}

wire_struct! {
    /// 已配置显示器的单个输入口描述（供 `ws-ui` 显示器卡渲染与 `display.set_vcp` 切换）。
    pub struct LocalDisplayInput {
        req {
            /// 对应主机 id（主控端为 `"master-windows"`）。
            host_id: String = "host_id",
            /// 端口展示名（如 `"USB-C"` / `"HDMI-1"`）。
            port_label: String = "port_label",
            /// 切换输入源用的 VCP 码（通常为 `0x60`）。
            vcp_code: u8 = "vcp_code",
            /// 该输入口对应的 VCP 值（如 `16` / `17`）。
            vcp_value: u16 = "vcp_value",
            /// 当前是否被推导为激活输入源。
            selected: bool = "selected",
        }
        opt {}
    }
}

wire_struct! {
    /// `ws-local` 显示器状态条目（同时用于 `display.list` 与 `displays` 快照/增量）。
    pub struct LocalDisplayState {
        req {
            /// 所属主机 id（主控端为 `"master-windows"`）。
            host_id: String = "host_id",
            /// 是否检测到 HPD。
            hpd: bool = "hpd",
            /// 是否支持 DDC/CI。
            ddc_capable: bool = "ddc_capable",
            /// 是否为本项目创建的虚拟屏。
            is_virtual: bool = "is_virtual",
        }
        opt {
            /// `displays.toml` 中匹配的 monitor id。
            monitor_id: Option<String> = "monitor_id",
            /// 跨端 EDID 标识。
            edid_hash: Option<EdidHash> = "edid_hash",
            /// 平台显示器 UUID。
            uuid: Option<String> = "uuid",
            /// 物理连接器名。
            connector: Option<String> = "connector",
            /// 推导出的当前视频源主机 `host_id`（64 位小写 hex）；未知时省略。
            active_video_owner: Option<String> = "active_video_owner",
            /// owner 推导置信度；未知时省略。
            owner_confidence: Option<LocalOwnerConfidence> = "owner_confidence",
            /// 该输入的 `0x60` 读回可靠性标注。
            vcp_readback: Option<LocalVcpReadback> = "vcp_readback",
            /// `displays.toml` 中配置的显示器展示名（如 `"工位主屏 4K"`）。
            label: Option<String> = "label",
            /// `displays.toml` 中配置的输入源列表及当前选中状态。
            inputs: Option<Vec<LocalDisplayInput>> = "inputs",
        }
    }
}

wire_struct! {
    /// `display.list` 结果。
    pub struct LocalDisplayListResult {
        req {
            /// 显示器列表。
            displays: Vec<LocalDisplayState> = "displays",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.read_vcp` 参数。
    pub struct LocalDisplayReadVcpParams {
        req {
            /// 目标主机 id（`"master-windows"` 表示主控端本机）。
            host_id: String = "host_id",
            /// 显示器 EDID 标识。
            edid_hash: EdidHash = "edid_hash",
            /// VCP feature code。
            code: u8 = "code",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.set_vcp` 参数。
    pub struct LocalDisplaySetVcpParams {
        req {
            /// 显示器 EDID 标识。
            edid_hash: EdidHash = "edid_hash",
            /// VCP feature code。
            code: u8 = "code",
            /// 目标值。
            value: u16 = "value",
        }
        opt {
            /// 指定写入主机 id；省略则由 agent 按当前视频源路由。
            host_id: Option<String> = "host_id",
            /// 切换冷却秒数；省略用 `displays.toml` 或默认 4 s。
            switch_cooldown_s: Option<u32> = "switch_cooldown_s",
            /// 是否先强制重探测各端状态再执行切换。
            force_resync: Option<bool> = "force_resync",
        }
    }
}

wire_struct! {
    /// `display.set_vcp` 结果。
    pub struct LocalDisplaySetVcpResult {
        req {
            /// 3 s 内是否经 `active_only` 读回确认生效。
            confirmed: bool = "confirmed",
        }
        opt {
            /// 切换后推导的当前视频源主机 `host_id`。
            active_video_owner: Option<String> = "active_video_owner",
            /// 确认读回到的 VCP 值。
            readback_value: Option<u16> = "readback_value",
        }
    }
}

wire_struct! {
    /// `display.ensure_capture_target` 参数。
    pub struct LocalDisplayEnsureCaptureTargetParams {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
            /// 采集目标类型。
            target: CaptureTarget = "target",
        }
        opt {}
    }
}

wire_struct! {
    /// `host.privacy_status` 参数。
    pub struct LocalHostPrivacyStatusParams {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
        }
        opt {}
    }
}

wire_struct! {
    /// `host.privacy_status` 本地查询结果；`privacy=None` 表示未知而非已授权。
    pub struct LocalHostPrivacyStatusResult {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
            /// 按当前检测结果生成的现场待处理项。
            onsite_checklist: Vec<String> = "onsite_checklist",
        }
        opt {
            /// 远端经已认证 Active 信道报告的隐私状态。
            privacy: Option<HostPrivacyStatusResult> = "privacy",
        }
    }
}

wire_struct! {
    /// `policy.list` 空参数。
    pub struct LocalPolicyListParams {
        req {}
        opt {}
    }
}

wire_enum! {
    /// 策略动作类别摘要（不泄露 hook 名或命令细节）。
    pub enum LocalPolicyActionKind {
        /// DDC 输入切换。
        DdcSwitch = "ddc_switch",
        /// 远端熄屏。
        DisplaySleep = "display_sleep",
        /// 远端唤醒。
        DisplayWake = "display_wake",
        /// 自定义 hook。
        CustomHook = "custom_hook",
    }
}

wire_enum! {
    /// 策略编辑器支持的 5 种触发器。
    pub enum LocalPolicyTrigger {
        /// 主控 USB Hub 到达。
        MasterUsbArrived = "master_usb_arrived",
        /// 主控显示器关闭。
        MasterDisplayOff = "master_display_off",
        /// 主控会话解锁。
        MasterSessionUnlocked = "master_session_unlocked",
        /// 主控会话锁定。
        MasterSessionLocked = "master_session_locked",
        /// 主控合盖。
        MasterLidClosed = "master_lid_closed",
    }
}

wire_struct! {
    /// 策略编辑器中的完整动作规格。
    pub struct LocalPolicyActionSpec {
        req {
            /// 动作类别。
            r#type: LocalPolicyActionKind = "type",
        }
        opt {
            /// DDC 切换的显示器 id。
            monitor_id: Option<String> = "monitor_id",
            /// DDC 切换的目标主机 id。
            target_host: Option<String> = "target_host",
            /// 电源或 hook 动作的目标主机 id。
            host: Option<String> = "host",
            /// 自定义 hook 名。
            name: Option<String> = "name",
            /// 自定义 hook 投递语义。
            delivery: Option<Delivery> = "delivery",
        }
    }
}

wire_struct! {
    /// 策略编辑器规则规格。
    pub struct LocalPolicyRuleSpec {
        req {
            /// 1..=64 字节安全 ASCII 规则 id。
            id: String = "id",
            /// 触发器。
            trigger: LocalPolicyTrigger = "trigger",
            /// 1..=32 个动作。
            actions: Vec<LocalPolicyActionSpec> = "actions",
        }
        opt {
            /// 启用状态；省略沿用配置缺省规则。
            enabled: Option<bool> = "enabled",
            /// USB 触发器 VID/PID 匹配文本。
            match_vid_pid: Option<String> = "match_vid_pid",
            /// 防抖毫秒数；缺省 0，合法范围 0..=3600000。
            coalesce_ms: Option<u64> = "coalesce_ms",
        }
    }
}

wire_struct! {
    /// 单条策略规则摘要。
    pub struct LocalPolicyRuleSummary {
        req {
            /// 规则 id。
            id: String = "id",
            /// 触发器名。
            trigger: String = "trigger",
            /// 动作条数。
            actions_count: u32 = "actions_count",
        }
        opt {
            /// USB 匹配 VID/PID。
            match_vid_pid: Option<String> = "match_vid_pid",
            /// 防抖毫秒数。
            coalesce_ms: Option<u64> = "coalesce_ms",
            /// 最近触发时间（RFC 3339）。
            last_triggered_at: Option<String> = "last_triggered_at",
            /// 当前有效启用状态。
            enabled: Option<bool> = "enabled",
            /// 动作类别列表。
            actions: Option<Vec<LocalPolicyActionKind>> = "actions",
            /// R6 完整动作规格。
            action_specs: Option<Vec<LocalPolicyActionSpec>> = "action_specs",
        }
    }
}

wire_struct! {
    /// `policy.list` 结果。
    pub struct LocalPolicyListResult {
        req {
            /// 规则列表。
            rules: Vec<LocalPolicyRuleSummary> = "rules",
        }
        opt {}
    }
}

wire_struct! {
    /// 状态快照的 policies 节。
    pub struct SnapshotPolicies {
        req {
            /// 策略规则列表。
            items: Vec<LocalPolicyRuleSummary> = "items",
        }
        opt {}
    }
}

wire_enum! {
    /// 脱敏事件类别。
    pub enum LocalEventKind {
        /// 主机信道上线。
        ChannelOnline = "channel_online",
        /// 主机信道离线。
        ChannelOffline = "channel_offline",
        /// 主机 Active 端点切换。
        ChannelSwitched = "channel_switched",
        /// 显示器状态变化。
        DisplayChanged = "display_changed",
        /// 完成接收剪贴板内容。
        ClipboardReceived = "clipboard_received",
        /// 完成发送剪贴板内容。
        ClipboardSent = "clipboard_sent",
        /// 策略规则被触发。
        PolicyTriggered = "policy_triggered",
        /// 主机被添加。
        HostAdded = "host_added",
        /// 配置被拒绝或回滚。
        ConfigRejected = "config_rejected",
    }
}

wire_struct! {
    /// 一条有界、脱敏的本地事件；绝不包含正文、错误文本、票据或哈希。
    pub struct LocalEventEntry {
        req {
            /// agent 分配的递增非零事件 id。
            id: u64 = "id",
            /// Unix 毫秒时间戳。
            timestamp_ms: u64 = "timestamp_ms",
            /// 事件类别。
            kind: LocalEventKind = "kind",
        }
        opt {
            /// 相关已配置主机 id（经安全字符校验）。
            host_id: Option<String> = "host_id",
            /// 相关已配置策略规则 id（经安全字符校验）。
            rule_id: Option<String> = "rule_id",
            /// 已完成剪贴板传输的内容类别。
            clipboard_kind: Option<LocalClipboardEntryKind> = "clipboard_kind",
            /// 已完成剪贴板传输字节数。
            total_bytes: Option<u64> = "total_bytes",
        }
    }
}

wire_struct! {
    /// 状态快照的 events 节；按新到旧排序，最多 64 条。
    pub struct SnapshotEvents {
        req {
            /// 脱敏事件列表。
            items: Vec<LocalEventEntry> = "items",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.set_enabled` 参数。
    pub struct LocalPolicySetEnabledParams {
        req {
            /// 规则 id。
            id: String = "id",
            /// 目标启用状态。
            enabled: bool = "enabled",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.check_enable` 参数。
    pub struct LocalPolicyCheckEnableParams {
        req {
            /// 规则 id。
            id: String = "id",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.check_enable` 结果。
    pub struct LocalPolicyCheckEnableResult {
        req {
            /// 规则 id。
            id: String = "id",
            /// 当前是否允许从禁用切换为启用。
            allowed: bool = "allowed",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.validate` 参数。
    pub struct LocalPolicyValidateParams {
        req {
            /// 待校验规则。
            rule: LocalPolicyRuleSpec = "rule",
        }
        opt {
            /// 更新既有规则时的原 id；省略表示新建。
            original_id: Option<String> = "original_id",
        }
    }
}

wire_struct! {
    /// `policy.validate` 结果。
    pub struct LocalPolicyValidateResult {
        req {
            /// 本地校验是否通过。
            valid: bool = "valid",
            /// 固定安全错误文本。
            errors: Vec<String> = "errors",
            /// 是否需要进行远端熄屏授权核验。
            requires_remote_sleep_auth: bool = "requires_remote_sleep_auth",
        }
        opt {
            /// 实时授权核验结果；无需授权或本地校验失败时省略。
            remote_sleep_allowed: Option<bool> = "remote_sleep_allowed",
        }
    }
}

wire_struct! {
    /// `policy.put` 参数。
    pub struct LocalPolicyPutParams {
        req {
            /// 待新增或更新的规则。
            rule: LocalPolicyRuleSpec = "rule",
        }
        opt {
            /// 更新既有规则时的原 id；省略表示新建。
            original_id: Option<String> = "original_id",
        }
    }
}

wire_struct! {
    /// `policy.delete` 参数。
    pub struct LocalPolicyDeleteParams {
        req {
            /// 要删除的规则 id。
            id: String = "id",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.delete` 结果。
    pub struct LocalPolicyDeleteResult {
        req {
            /// 是否删除了既有规则。
            deleted: bool = "deleted",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.reload` 空参数。
    pub struct LocalPolicyReloadParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `policy.reload` 结果。
    pub struct LocalPolicyReloadResult {
        req {
            /// 成功加载的规则数。
            rules_loaded: u32 = "rules_loaded",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.list` 空参数。
    pub struct LocalTrustListParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// 单条受信客户端 / 锚定主机条目。
    pub struct LocalTrustClient {
        req {
            /// 64 位小写 hex SPKI SHA-256。
            spki_sha256: String = "spki_sha256",
            /// 展示标签。
            label: String = "label",
            /// 添加时间（RFC 3339）。
            added_at: String = "added_at",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.list` 结果（agent 侧与 daemon 侧同形）。
    pub struct LocalTrustListResult {
        req {
            /// 受信条目列表。
            clients: Vec<LocalTrustClient> = "clients",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.add_client` 参数（daemon 侧）。
    pub struct LocalTrustAddClientParams {
        req {
            /// 64 位十六进制 SPKI SHA-256。
            spki_sha256: String = "spki_sha256",
            /// 展示标签。
            label: String = "label",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.add_client` 结果。
    pub struct LocalTrustAddClientResult {
        req {
            /// 是否新建条目（更新已有标签时为 false）。
            created: bool = "created",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.remove` 参数（agent 侧与 daemon 侧同形）。
    pub struct LocalTrustRemoveParams {
        req {
            /// 64 位十六进制 SPKI SHA-256。
            spki_sha256: String = "spki_sha256",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.remove` 结果。
    pub struct LocalTrustRemoveResult {
        req {
            /// 是否移除了对应条目。
            removed: bool = "removed",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.pair_open` 参数。
    pub struct LocalTrustPairOpenParams {
        req {}
        opt {
            /// 配对窗口 TTL 秒数；缺省 120，合法范围 10..=300。
            ttl_s: Option<u32> = "ttl_s",
        }
    }
}

wire_struct! {
    /// `trust.pair_open` 结果；code 只供本机显示，严禁日志或诊断。
    pub struct LocalTrustPairOpenResult {
        req {
            /// 8 字符规范配对码。
            code: String = "code",
            /// 窗口 TTL 秒数。
            ttl_s: u32 = "ttl_s",
            /// 过期时间（Unix 毫秒）。
            expires_at_ms: u64 = "expires_at_ms",
            /// 最大失败尝试次数。
            max_attempts: u8 = "max_attempts",
        }
        opt {}
    }
}

wire_struct! {
    /// `trust.pair_close` 空参数。
    pub struct LocalTrustPairCloseParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `trust.pair_close` 结果。
    pub struct LocalTrustPairCloseResult {
        req {
            /// 是否关闭了当前窗口。
            closed: bool = "closed",
        }
        opt {}
    }
}

// ---- R4 `stream.*` 方法载荷类型（02 § 4.1）----

/// `stream.pair` 默认配对超时（秒），与 `sunshine.pair_begin` 上限一致。
pub const DEFAULT_STREAM_PAIR_TIMEOUT_S: u32 = 30;

wire_struct! {
    /// `stream.pair` 参数。
    pub struct LocalStreamPairParams {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 配对超时秒数；省略为 30，须满足 `1 <= timeout_s <= 30`。
            timeout_s: Option<u32> = "timeout_s",
        }
    }
}

impl LocalStreamPairParams {
    /// 返回生效的超时秒数（缺省 30）。
    pub fn effective_timeout_s(&self) -> u32 {
        self.timeout_s.unwrap_or(DEFAULT_STREAM_PAIR_TIMEOUT_S)
    }

    /// 校验参数语义。
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.host_id.trim().is_empty() {
            return Err("host_id must not be empty");
        }
        if let Some(t) = self.timeout_s
            && (t == 0 || t > DEFAULT_STREAM_PAIR_TIMEOUT_S)
        {
            return Err("timeout_s must be in 1..=30");
        }
        Ok(())
    }
}

wire_struct! {
    /// `stream.pair` 结果。
    pub struct LocalStreamPairResult {
        req {
            /// 是否配对成功。
            paired: bool = "paired",
            /// 目标远端主机 id。
            host_id: String = "host_id",
            /// 执行配对所使用的端点 id。
            endpoint_id: String = "endpoint_id",
            /// 注册到 Sunshine 的客户端名称。
            client_name: String = "client_name",
        }
        opt {}
    }
}

wire_struct! {
    /// `stream.start` 参数。
    pub struct LocalStreamStartParams {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 窗口模式；省略缺省为 `windowed`。
            display_mode: Option<LocalStreamDisplayMode> = "display_mode",
            /// 目标分辨率（如 `"2880x1800"` / `"3840x2160"`）。
            resolution: Option<String> = "resolution",
            /// 目标帧率（如 `60` / `120`）。
            fps: Option<u32> = "fps",
            /// 目标码率（Kbps）。
            bitrate_kbps: Option<u32> = "bitrate_kbps",
            /// 是否启用 `--absolute-mouse`（缺省 `false`）。
            absolute_mouse: Option<bool> = "absolute_mouse",
            /// 可选目标显示器 id（用于 E6 一次性 `SetWindowPos` 定位）。
            monitor_id: Option<String> = "monitor_id",
        }
    }
}

wire_struct! {
    /// `stream.start` 结果。
    pub struct LocalStreamStartResult {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
            /// 当前串流状态。
            state: LocalStreamState = "state",
            /// 实际锁定的端点 id。
            endpoint_id: String = "endpoint_id",
            /// 实际锁定的端点地址。
            addr: String = "addr",
            /// 生效的窗口模式。
            display_mode: LocalStreamDisplayMode = "display_mode",
        }
        opt {
            /// 本地 moonlight-qt 进程 PID。
            pid: Option<u32> = "pid",
        }
    }
}

wire_struct! {
    /// `stream.stop` 参数。
    pub struct LocalStreamStopParams {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 是否显式结束远端 Sunshine 会话（缺省 `false`，仅停止本地 moonlight-qt；切流严禁传 `true`）。
            end_remote_session: Option<bool> = "end_remote_session",
        }
    }
}

wire_struct! {
    /// `stream.stop` 结果。
    pub struct LocalStreamStopResult {
        req {
            /// 目标远端主机 id。
            host_id: String = "host_id",
            /// 本地 moonlight-qt 进程是否已停止。
            stopped: bool = "stopped",
            /// 远端 Sunshine 会话是否已显式结束。
            remote_ended: bool = "remote_ended",
        }
        opt {}
    }
}

wire_struct! {
    /// `state.subscribe` 结果。
    pub struct LocalSubscribeResult {
        req {
            /// 已订阅的主题列表。
            subscribed: Vec<Topic> = "subscribed",
        }
        opt {}
    }
}

wire_enum! {
    /// 剪贴板传输方向。
    pub enum ClipboardDirection {
        /// 远端写入本机。
        Incoming = "incoming",
        /// 本机写入远端。
        Outgoing = "outgoing",
    }
}

wire_struct! {
    /// `clipboard.status` 参数。
    pub struct LocalClipboardStatusParams {
        req {}
        opt {
            /// 指定主机 id；省略查询全部。
            host_id: Option<String> = "host_id",
        }
    }
}

wire_struct! {
    /// `clipboard.settings` 参数。
    pub struct LocalClipboardSettingsParams {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
        }
        opt {
            /// 同步总开关。
            enabled: Option<bool> = "enabled",
            /// 文本开关。
            text: Option<bool> = "text",
            /// 图片开关。
            image: Option<bool> = "image",
            /// 小文件自动拉取开关；仅 macOS 主机可启用。
            auto_fetch_files: Option<bool> = "auto_fetch_files",
        }
    }
}

wire_struct! {
    /// `clipboard.cancel` 参数。
    pub struct LocalClipboardCancelParams {
        req {
            /// 目标主机 id。
            host_id: String = "host_id",
        }
        opt {}
    }
}

wire_struct! {
    /// `clipboard.cancel` 结果。
    pub struct LocalClipboardCancelResult {
        req {
            /// 是否取消了在途传输。
            cancelled: bool = "cancelled",
        }
        opt {}
    }
}

wire_enum! {
    /// 本地剪贴板条目类别。
    pub enum LocalClipboardEntryKind {
        /// 文本。
        Text = "text",
        /// 图片。
        Image = "image",
        /// 普通文件列表。
        File = "file",
    }
}

impl From<ClipboardKind> for LocalClipboardEntryKind {
    fn from(value: ClipboardKind) -> Self {
        match value {
            ClipboardKind::Text => Self::Text,
            ClipboardKind::Image => Self::Image,
            ClipboardKind::File => Self::File,
            ClipboardKind::Unknown => Self::Unknown,
        }
    }
}

wire_struct! {
    /// 文件 offer 的净化展示元数据。
    pub struct LocalClipboardFileEntry {
        req {
            /// 净化后的单文件名。
            name: String = "name",
            /// 文件大小。
            size: u64 = "size",
        }
        opt {}
    }
}

wire_enum! {
    /// 文件 offer 本地状态。
    pub enum LocalClipboardFileState {
        /// 待拉取。
        Pending = "pending",
        /// 正在拉取。
        Pulling = "pulling",
        /// 已完成。
        Completed = "completed",
        /// 失败。
        Failed = "failed",
        /// 已过期。
        Expired = "expired",
    }
}

wire_struct! {
    /// 待拉取或传输中的文件 offer 元数据。
    pub struct LocalClipboardFileOffer {
        req {
            /// 16 字节 offer 标识。
            offer_id: OfferId = "offer_id",
            /// 传输方向。
            direction: ClipboardDirection = "direction",
            /// 公告时间（Unix 毫秒）。
            timestamp_ms: u64 = "timestamp_ms",
            /// 文件总字节数。
            total_bytes: u64 = "total_bytes",
            /// 文件数量，必须等于 entries.len()。
            file_count: u32 = "file_count",
            /// 净化后的展示名。
            display_name: String = "display_name",
            /// 净化后的文件元数据。
            entries: Vec<LocalClipboardFileEntry> = "entries",
            /// 当前状态。
            state: LocalClipboardFileState = "state",
        }
        opt {
            /// 已校验的连续前缀字节数。
            bytes_done: Option<u64> = "bytes_done",
        }
    }
}

wire_struct! {
    /// 最近成功剪贴板传输元数据。
    pub struct LocalClipboardEntry {
        req {
            /// 内容类别。
            kind: LocalClipboardEntryKind = "kind",
            /// 传输方向。
            direction: ClipboardDirection = "direction",
            /// 完成时间（Unix 毫秒）。
            timestamp_ms: u64 = "timestamp_ms",
            /// 正文总字节数。
            total_bytes: u64 = "total_bytes",
        }
        opt {
            /// 内容摘要前 8 位小写十六进制。
            hash_prefix: Option<String> = "hash_prefix",
        }
    }
}

wire_struct! {
    /// 单台主机的剪贴板本地状态。
    pub struct LocalClipboardState {
        req {
            /// 主机 id。
            host_id: String = "host_id",
            /// 同步总开关。
            enabled: bool = "enabled",
            /// 文本开关。
            text: bool = "text",
            /// 图片开关。
            image: bool = "image",
            /// 对端是否支持剪贴板。
            supported: bool = "supported",
            /// 最近成功传输元数据，新到旧最多 8 条。
            recent: Vec<LocalClipboardEntry> = "recent",
        }
        opt {
            /// R6 小文件自动拉取有效设置。
            auto_fetch_files: Option<bool> = "auto_fetch_files",
            /// R6 待拉取 / 在途文件 offer，新到旧最多 64 条。
            pending_files: Option<Vec<LocalClipboardFileOffer>> = "pending_files",
        }
    }
}

wire_struct! {
    /// `state_snapshot.clipboard` 节与 `clipboard.status` 结果。
    pub struct SnapshotClipboard {
        req {
            /// 剪贴板状态列表。
            items: Vec<LocalClipboardState> = "items",
        }
        opt {}
    }
}

/// `clipboard.status` 结果与快照节同形。
pub type LocalClipboardStatusResult = SnapshotClipboard;

wire_struct! {
    /// `clipboard.pull` 参数。
    pub struct LocalClipboardPullParams {
        req {
            /// 目标 macOS 主机 id。
            host_id: String = "host_id",
            /// 待拉取文件 offer id。
            offer_id: OfferId = "offer_id",
        }
        opt {}
    }
}

wire_enum! {
    /// 本地文件拉取状态。
    pub enum LocalClipboardPullStatus {
        /// 已开始拉取。
        Pulling = "pulling",
        /// 已完成拉取。
        Completed = "completed",
    }
}

wire_struct! {
    /// `clipboard.pull` 结果。
    pub struct LocalClipboardPullResult {
        req {
            /// 对应 offer id。
            offer_id: OfferId = "offer_id",
            /// 拉取状态。
            status: LocalClipboardPullStatus = "status",
        }
        opt {}
    }
}

// ---- state_snapshot 五节与 state_delta 载荷类型 ----

wire_struct! {
    /// `state_snapshot.hosts` 节。
    pub struct SnapshotHosts {
        req {
            /// 主机摘要列表。
            items: Vec<LocalHostSummary> = "items",
        }
        opt {}
    }
}

wire_struct! {
    /// 单台主机的信道快照条目。
    pub struct LocalChannelSnapshot {
        req {
            /// 主机 id。
            host_id: String = "host_id",
            /// 当前信道状态。
            state: LocalChannelState = "state",
        }
        opt {
            /// Active 端点 id。
            active_endpoint_id: Option<String> = "active_endpoint_id",
            /// Standby 端点 id。
            standby_endpoint_id: Option<String> = "standby_endpoint_id",
            /// 强制锁定端点 id。
            forced_endpoint_id: Option<String> = "forced_endpoint_id",
            /// 当前 Active 出口链路类型。
            active_kind: Option<LocalLinkKind> = "active_kind",
            /// 当前 Active RTT（毫秒）。
            rtt_ms: Option<u32> = "rtt_ms",
        }
    }
}

wire_struct! {
    /// `state_snapshot.channels` 节。
    pub struct SnapshotChannels {
        req {
            /// 信道快照列表。
            items: Vec<LocalChannelSnapshot> = "items",
        }
        opt {}
    }
}

wire_struct! {
    /// `state_snapshot.displays` 节。
    pub struct SnapshotDisplays {
        req {
            /// 显示器状态列表。
            items: Vec<LocalDisplayState> = "items",
        }
        opt {}
    }
}

wire_struct! {
    /// 剪贴板传输进度条目（R3 为空，R5 启用）。
    pub struct LocalTransferSummary {
        req {
            /// 传输 id。
            transfer_id: String = "transfer_id",
            /// 所属主机 id。
            host_id: String = "host_id",
            /// 方向（`pull` / `push`）。
            direction: String = "direction",
            /// 已传输字节数。
            bytes_done: u64 = "bytes_done",
            /// 总字节数。
            total_bytes: u64 = "total_bytes",
            /// 状态文本。
            status: String = "status",
        }
        opt {}
    }
}

wire_struct! {
    /// `state_snapshot.transfers` 节。
    pub struct SnapshotTransfers {
        req {
            /// 传输列表（R3 恒为空）。
            items: Vec<LocalTransferSummary> = "items",
        }
        opt {}
    }
}

wire_struct! {
    /// 本机出口网卡在线状态（供 `ws-ui` 底部状态栏展示雷电 / 有线 / Wi-Fi 出口图标）。
    pub struct LocalOutlets {
        req {
            /// USB4 / Thunderbolt 出口是否在线。
            tb: bool = "tb",
            /// 有线以太网出口是否在线。
            wired: bool = "wired",
            /// Wi-Fi 出口是否在线。
            wifi: bool = "wifi",
        }
        opt {}
    }
}

wire_struct! {
    /// 单条健康状态条目（`id` 为 `"agent"` 或主机 id）。
    pub struct LocalHealthEntry {
        req {
            /// 组件或主机 id。
            id: String = "id",
            /// 健康状态。
            status: HealthStatus = "status",
        }
        opt {
            /// 可选说明。
            message: Option<String> = "message",
            /// 主控存在租约状态。
            lease: Option<LocalLeaseState> = "lease",
            /// 本机主机名（仅 `id == "agent"` 时填充）。
            hostname: Option<String> = "hostname",
            /// 本机操作系统版本描述（仅 `id == "agent"` 时填充，如 `"Windows 11"`）。
            os_version: Option<String> = "os_version",
            /// 本机出口网卡在线状态（仅 `id == "agent"` 时填充）。
            outlets: Option<LocalOutlets> = "outlets",
        }
    }
}

wire_struct! {
    /// `state_snapshot.health` 节。
    pub struct SnapshotHealth {
        req {
            /// 健康状态列表。
            items: Vec<LocalHealthEntry> = "items",
        }
        opt {}
    }
}
