//! `ws-local` 本地 IPC 协议类型。

use crate::codec::RawCbor;
use crate::wire::ids::RequestId;
use crate::wire::message::{EnvelopePayload, encode_envelope, scan_type};
use crate::wire::rpc::{Delivery, WireError};
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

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
        /// 写入或更新主机。
        HostsPut = "hosts.put",
        /// 删除主机。
        HostsRemove = "hosts.remove",
        /// 检查主机连通性。
        HostsCheck = "hosts.check",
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
        /// 列出信任库。
        TrustList = "trust.list",
        /// 添加受信客户端。
        TrustAddClient = "trust.add_client",
        /// 删除信任项。
        TrustRemove = "trust.remove",
        /// 打开本地配对窗口。
        TrustPairOpen = "trust.pair_open",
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
        /// 健康状态。
        Health = "health",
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
        opt {}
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
            _ => {
                d.skip()?;
                Self::Unknown
            }
        })
    }
}
