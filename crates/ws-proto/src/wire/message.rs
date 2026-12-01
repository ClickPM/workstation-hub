//! 控制连接顶层消息类型判别。

use crate::wire::event::{ControlStateSnapshot, Event};
use crate::wire::hello::{ClientHello, HelloReject, ServerHello};
use crate::wire::presence::PresenceLease;
use crate::wire::rpc::{Request, Response};
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

pub(crate) trait EnvelopePayload {
    fn type_text(&self) -> &'static str;
    fn field_count(&self) -> u64;
    fn encode_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>>;
}

macro_rules! impl_envelope {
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

impl_envelope!(ClientHello, "client_hello");
impl_envelope!(ServerHello, "server_hello");
impl_envelope!(HelloReject, "hello_reject");
impl_envelope!(Request, "request");
impl_envelope!(Response, "response");
impl_envelope!(Event, "event");
impl_envelope!(ControlStateSnapshot, "state_snapshot");
impl_envelope!(PresenceLease, "presence_lease");

/// 控制连接每个帧的顶层消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlMessage {
    /// 客户端 Hello。
    ClientHello(ClientHello),
    /// 服务端 Hello。
    ServerHello(ServerHello),
    /// 版本不兼容时的 Hello 拒绝。
    HelloReject(HelloReject),
    /// RPC 请求（Stream 0）。
    Request(Request),
    /// RPC 响应（Stream 0）。
    Response(Response),
    /// 服务端事件（Stream 1）。
    Event(Event),
    /// 服务端全量状态快照（Stream 1）。
    StateSnapshot(ControlStateSnapshot),
    /// 客户端存在租约（Stream 2）。
    PresenceLease(PresenceLease),
    /// 未识别的 `type`。
    Unknown,
}

#[cfg(test)]
thread_local! {
    pub(crate) static SCAN_TYPE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn scan_type(input: &[u8]) -> Result<String, decode::Error> {
    #[cfg(test)]
    SCAN_TYPE_CALLS.with(|c| c.set(c.get() + 1));
    let mut d = Decoder::new(input);
    let len = d
        .map()?
        .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
    let mut found = None;
    for _ in 0..len {
        let key = d.str()?;
        if key == "type" {
            if found.is_some() {
                return Err(decode::Error::message("duplicate key type"));
            }
            found = Some(d.str()?.to_owned());
        } else {
            d.skip()?;
        }
    }
    found.ok_or_else(|| decode::Error::message("missing required key type"))
}

pub(crate) fn encode_envelope<P, W, C>(
    payload: &P,
    e: &mut Encoder<W>,
    ctx: &mut C,
) -> Result<(), encode::Error<W::Error>>
where
    P: EnvelopePayload + ?Sized,
    W: encode::Write,
{
    e.map(payload.field_count() + 1)?;
    e.str("type")?;
    e.str(payload.type_text())?;
    payload.encode_fields(e, ctx)
}

impl<C> Encode<C> for ControlMessage {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::ClientHello(v) => encode_envelope(v, e, ctx),
            Self::ServerHello(v) => encode_envelope(v, e, ctx),
            Self::HelloReject(v) => encode_envelope(v, e, ctx),
            Self::Request(v) => encode_envelope(v, e, ctx),
            Self::Response(v) => encode_envelope(v, e, ctx),
            Self::Event(v) => encode_envelope(v, e, ctx),
            Self::StateSnapshot(v) => encode_envelope(v, e, ctx),
            Self::PresenceLease(v) => encode_envelope(v, e, ctx),
            Self::Unknown => Err(encode::Error::message(
                "cannot encode unknown control message",
            )),
        }
    }
}

impl<'b, C> Decode<'b, C> for ControlMessage {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let type_text = scan_type(d.input())?;
        Ok(match type_text.as_str() {
            "client_hello" => Self::ClientHello(ClientHello::decode(d, ctx)?),
            "server_hello" => Self::ServerHello(ServerHello::decode(d, ctx)?),
            "hello_reject" => Self::HelloReject(HelloReject::decode(d, ctx)?),
            "request" => Self::Request(Request::decode(d, ctx)?),
            "response" => Self::Response(Response::decode(d, ctx)?),
            "event" => Self::Event(Event::decode(d, ctx)?),
            "state_snapshot" => Self::StateSnapshot(ControlStateSnapshot::decode(d, ctx)?),
            "presence_lease" => Self::PresenceLease(PresenceLease::decode(d, ctx)?),
            _ => {
                d.skip()?;
                Self::Unknown
            }
        })
    }
}
