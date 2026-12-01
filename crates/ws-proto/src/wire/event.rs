//! Stream 1 事件信封与事件载荷。

use crate::codec::{RawCbor, decode_single};
use crate::wire::ids::EdidHash;
use crate::wire::rpc::{ClipOffer, DisplayInfo};
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

wire_enum! {
    /// 服务端健康状态。
    pub enum HealthStatus {
        /// 健康。
        Healthy = "healthy",
        /// 降级但可用。
        Degraded = "degraded",
        /// 不可用。
        Down = "down",
    }
}

wire_enum! {
    /// 事件名目录。
    pub enum EventKind {
        /// 显示器清单或属性变化。
        DisplayChanged = "display_changed",
        /// 显示器输入 owner 推导变化。
        OwnerChanged = "owner_changed",
        /// 服务端健康状态变化。
        HealthChanged = "health_changed",
        /// 新剪贴板 offer。
        ClipOffer = "clip_offer",
    }
}

wire_struct! {
    /// `display_changed` 载荷。
    pub struct DisplayChanged {
        req {
            /// 当前显示器列表。
            displays: Vec<DisplayInfo> = "displays",
        }
        opt {}
    }
}

wire_struct! {
    /// `owner_changed` 载荷。
    pub struct OwnerChanged {
        req {
            /// 相关显示器 EDID 标识。
            edid_hash: EdidHash = "edid_hash",
        }
        opt {
            /// 新推导出的 owner host id；未知时省略。
            owner: Option<String> = "owner",
        }
    }
}

wire_struct! {
    /// `health_changed` 载荷。
    pub struct HealthChanged {
        req {
            /// 新健康状态。
            status: HealthStatus = "status",
        }
        opt {
            /// 可选说明。
            message: Option<String> = "message",
        }
    }
}

wire_struct! {
    /// Stream 1 上服务端推送的控制连接全量状态快照；`state` 内容由 R2 定义。
    pub struct ControlStateSnapshot {
        req {
            /// 快照状态序号。
            seq: u64 = "seq",
            /// 不透明状态 CBOR。
            state: RawCbor = "state",
        }
        opt {}
    }
}

/// 事件体；每个变体的 payload 编码在 `data` key 下。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventBody {
    /// 显示器清单或属性变化。
    DisplayChanged(DisplayChanged),
    /// owner 推导变化。
    OwnerChanged(OwnerChanged),
    /// 服务端健康变化。
    HealthChanged(HealthChanged),
    /// 剪贴板 offer。
    ClipOffer(ClipOffer),
    /// 未识别事件及原始 payload。
    Unknown {
        /// 原始事件名。
        event: String,
        /// 原始 data CBOR；未携带时为 `None`。
        data: Option<RawCbor>,
    },
}

impl EventBody {
    /// 返回事件枚举；未知事件返回 `EventKind::Unknown`。
    pub fn kind(&self) -> EventKind {
        match self {
            Self::DisplayChanged(_) => EventKind::DisplayChanged,
            Self::OwnerChanged(_) => EventKind::OwnerChanged,
            Self::HealthChanged(_) => EventKind::HealthChanged,
            Self::ClipOffer(_) => EventKind::ClipOffer,
            Self::Unknown { .. } => EventKind::Unknown,
        }
    }

    fn event_text(&self) -> &str {
        match self {
            Self::Unknown { event, .. } => event,
            _ => self.kind().as_str(),
        }
    }

    fn encode_data<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::DisplayChanged(v) => v.encode(e, ctx),
            Self::OwnerChanged(v) => v.encode(e, ctx),
            Self::HealthChanged(v) => v.encode(e, ctx),
            Self::ClipOffer(v) => v.encode(e, ctx),
            Self::Unknown { data, .. } => match data {
                Some(raw) => raw.encode(e, ctx),
                None => {
                    e.null()?;
                    Ok(())
                }
            },
        }
    }

    fn decode_parts(event: &str, data: Option<RawCbor>) -> Result<Self, decode::Error> {
        fn required<T: for<'b> Decode<'b, ()>>(data: Option<RawCbor>) -> Result<T, decode::Error> {
            let raw = data.ok_or_else(|| decode::Error::message("missing event data"))?;
            decode_single(raw.as_bytes())
        }

        Ok(match event {
            "display_changed" => Self::DisplayChanged(required(data)?),
            "owner_changed" => Self::OwnerChanged(required(data)?),
            "health_changed" => Self::HealthChanged(required(data)?),
            "clip_offer" => Self::ClipOffer(required(data)?),
            _ => Self::Unknown {
                event: event.to_owned(),
                data,
            },
        })
    }
}

/// Stream 1 上服务端发送的带序号事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// 会话内单调递增事件序号。
    pub seq: u64,
    /// 事件体。
    pub body: EventBody,
}

impl Event {
    pub(crate) fn wire_field_count(&self) -> u64 {
        3
    }

    pub(crate) fn encode_wire_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.str("seq")?;
        self.seq.encode(e, ctx)?;
        e.str("event")?;
        e.str(self.body.event_text())?;
        e.str("data")?;
        self.body.encode_data(e, ctx)
    }
}

impl<C> Encode<C> for Event {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.map(self.wire_field_count())?;
        self.encode_wire_fields(e, ctx)
    }
}

impl<'b, C> Decode<'b, C> for Event {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let len = d
            .map()?
            .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
        let mut seq = None;
        let mut event = None;
        let mut data = None;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "seq" => {
                    if seq.is_some() {
                        return Err(decode::Error::message("duplicate key seq"));
                    }
                    seq = Some(d.u64()?);
                }
                "event" => {
                    if event.is_some() {
                        return Err(decode::Error::message("duplicate key event"));
                    }
                    event = Some(d.str()?.to_owned());
                }
                "data" => {
                    if data.is_some() {
                        return Err(decode::Error::message("duplicate key data"));
                    }
                    data = Some(RawCbor::decode(d, ctx)?);
                }
                _ => d.skip()?,
            }
        }
        let seq = seq.ok_or_else(|| decode::Error::message("missing required key seq"))?;
        let event = event.ok_or_else(|| decode::Error::message("missing required key event"))?;
        let body = EventBody::decode_parts(&event, data)?;
        Ok(Self { seq, body })
    }
}
