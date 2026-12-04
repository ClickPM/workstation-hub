//! R6 `wsh-pair/1` 配对消息。

use crate::error_code::ErrorCode;
use crate::wire::message::scan_type;
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::ops::Deref;

wire_enum! {
    /// `pair_finish` 中的服务端操作系统。
    pub enum PairOs {
        /// macOS。
        Macos = "macos",
        /// Linux。
        Linux = "linux",
    }
}

/// 最多 32 个 socket 地址；解码不按声明长度预分配。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairListenAddrs(Vec<String>);

impl PairListenAddrs {
    /// 构造地址列表。
    pub fn new(addrs: Vec<String>) -> Self {
        Self(addrs)
    }

    /// 返回切片。
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// 校验数量与 socket 地址语法。
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.0.len() > 32 {
            return Err("listen_addrs must contain at most 32 entries");
        }
        if self
            .0
            .iter()
            .any(|addr| addr.parse::<SocketAddr>().is_err())
        {
            return Err("listen_addrs contains an invalid socket address");
        }
        Ok(())
    }
}

impl Deref for PairListenAddrs {
    type Target = [String];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<C> Encode<C> for PairListenAddrs {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.array(self.0.len() as u64)?;
        for addr in &self.0 {
            addr.encode(e, ctx)?;
        }
        Ok(())
    }
}

impl<'b, C> Decode<'b, C> for PairListenAddrs {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let len = d
            .array()?
            .ok_or_else(|| decode::Error::message("indefinite arrays are not supported"))?;
        if len > 32 {
            return Err(decode::Error::message(
                "listen_addrs must contain at most 32 entries",
            ));
        }
        let mut addrs = Vec::new();
        for _ in 0..len {
            addrs.push(String::decode(d, ctx)?);
        }
        Ok(Self(addrs))
    }
}

wire_struct! {
    /// `pair_start`：客户端新 nonce。
    pub struct PairStart {
        req {
            /// 16 字节密码学随机 nonce。
            client_nonce: [u8; 16] = "client_nonce",
        }
        opt {}
    }
}

wire_struct! {
    /// `pair_challenge`：服务端 nonce、CPace 公共消息与窗口状态。
    pub struct PairChallenge {
        req {
            /// 16 字节密码学随机 nonce。
            server_nonce: [u8; 16] = "server_nonce",
            /// 32 字节 Ristretto255 压缩公共消息。
            server_msg: [u8; 32] = "server_msg",
            /// 当前剩余尝试次数。
            remaining_attempts: u8 = "remaining_attempts",
            /// 窗口剩余整秒，向上取整。
            expires_in_s: u32 = "expires_in_s",
        }
        opt {}
    }
}

wire_struct! {
    /// `pair_reject`：本次尝试的终止拒绝。
    pub struct PairReject {
        req {
            /// 固定错误码。
            code: ErrorCode = "code",
            /// 不含配对码或密钥的说明。
            message: String = "message",
        }
        opt {
            /// 当前剩余尝试次数。
            remaining_attempts: Option<u8> = "remaining_attempts",
        }
    }
}

wire_struct! {
    /// `pair_response`：客户端 CPace 公共消息、确认 MAC 与展示名。
    pub struct PairResponse {
        req {
            /// 32 字节 Ristretto255 压缩公共消息。
            client_msg: [u8; 32] = "client_msg",
            /// 32 字节客户端确认 MAC。
            client_mac: [u8; 32] = "client_mac",
            /// 1..=128 字节、无控制字符的展示名。
            client_label: String = "client_label",
        }
        opt {}
    }
}

wire_struct! {
    /// `pair_finish`：服务端确认与只读展示信息。
    pub struct PairFinish {
        req {
            /// 32 字节服务端确认 MAC。
            server_mac: [u8; 32] = "server_mac",
            /// 服务端操作系统。
            os: PairOs = "os",
            /// 无控制字符且不超过 255 字节的展示名。
            hostname: String = "hostname",
            /// 0..=32 个合法 socket 地址。
            listen_addrs: PairListenAddrs = "listen_addrs",
        }
        opt {}
    }
}

/// 配对连接顶层消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairMessage {
    /// 客户端开始。
    Start(PairStart),
    /// 服务端挑战。
    Challenge(PairChallenge),
    /// 服务端拒绝。
    Reject(PairReject),
    /// 客户端响应。
    Response(PairResponse),
    /// 服务端完成。
    Finish(PairFinish),
    /// 未识别的 `type`。
    Unknown,
}

/// 顶层 key 数上限（含 `type`）。
pub const MAX_PAIR_ENVELOPE_KEYS: u64 = 8;

fn validate_unique_top_level_keys(input: &[u8]) -> Result<(), decode::Error> {
    let mut d = Decoder::new(input);
    let len = d
        .map()?
        .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
    if len > MAX_PAIR_ENVELOPE_KEYS {
        return Err(decode::Error::message(
            "pair envelope has too many top-level keys",
        ));
    }
    let mut seen = HashSet::new();
    for _ in 0..len {
        let key = d.str()?;
        if !seen.insert(key) {
            return Err(decode::Error::message(format!("duplicate key {key}")));
        }
        d.skip()?;
    }
    if d.position() != input.len() {
        return Err(decode::Error::message("trailing bytes after pair message"));
    }
    Ok(())
}

fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 128 && !label.chars().any(char::is_control)
}

fn valid_hostname(hostname: &str) -> bool {
    !hostname.is_empty() && hostname.len() <= 255 && !hostname.chars().any(char::is_control)
}

impl PairMessage {
    /// 校验消息语义；未知消息与未知枚举不可发送。
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Start(_) => Ok(()),
            Self::Challenge(challenge) => {
                if challenge.remaining_attempts > 3 {
                    return Err("remaining_attempts must be in 0..=3");
                }
                Ok(())
            }
            Self::Reject(reject) => {
                if !matches!(
                    reject.code,
                    ErrorCode::InvalidParams
                        | ErrorCode::PinRejected
                        | ErrorCode::PairLocked
                        | ErrorCode::PairWindowClosed
                ) {
                    return Err("invalid pair_reject code");
                }
                if reject
                    .remaining_attempts
                    .is_some_and(|attempts| attempts > 3)
                {
                    return Err("remaining_attempts must be in 0..=3");
                }
                Ok(())
            }
            Self::Response(response) => {
                if valid_label(&response.client_label) {
                    Ok(())
                } else {
                    Err("invalid client_label")
                }
            }
            Self::Finish(finish) => {
                if finish.os == PairOs::Unknown {
                    return Err("unknown pair_finish os");
                }
                if !valid_hostname(&finish.hostname) {
                    return Err("invalid pair_finish hostname");
                }
                finish.listen_addrs.validate()
            }
            Self::Unknown => Err("cannot encode unknown pair message"),
        }
    }

    fn type_text(&self) -> &'static str {
        match self {
            Self::Start(_) => "pair_start",
            Self::Challenge(_) => "pair_challenge",
            Self::Reject(_) => "pair_reject",
            Self::Response(_) => "pair_response",
            Self::Finish(_) => "pair_finish",
            Self::Unknown => "unknown",
        }
    }

    fn field_count(&self) -> u64 {
        match self {
            Self::Start(value) => value.wire_field_count(),
            Self::Challenge(value) => value.wire_field_count(),
            Self::Reject(value) => value.wire_field_count(),
            Self::Response(value) => value.wire_field_count(),
            Self::Finish(value) => value.wire_field_count(),
            Self::Unknown => 0,
        }
    }

    fn encode_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::Start(value) => value.encode_wire_fields(e, ctx),
            Self::Challenge(value) => value.encode_wire_fields(e, ctx),
            Self::Reject(value) => value.encode_wire_fields(e, ctx),
            Self::Response(value) => value.encode_wire_fields(e, ctx),
            Self::Finish(value) => value.encode_wire_fields(e, ctx),
            Self::Unknown => Err(encode::Error::message("cannot encode unknown pair message")),
        }
    }
}

impl<C> Encode<C> for PairMessage {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        self.validate().map_err(encode::Error::message)?;
        e.map(self.field_count() + 1)?;
        e.str("type")?;
        e.str(self.type_text())?;
        self.encode_fields(e, ctx)
    }
}

impl<'b, C> Decode<'b, C> for PairMessage {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        validate_unique_top_level_keys(d.input())?;
        let type_text = scan_type(d.input())?;
        let message = match type_text.as_str() {
            "pair_start" => Self::Start(PairStart::decode(d, ctx)?),
            "pair_challenge" => Self::Challenge(PairChallenge::decode(d, ctx)?),
            "pair_reject" => Self::Reject(PairReject::decode(d, ctx)?),
            "pair_response" => Self::Response(PairResponse::decode(d, ctx)?),
            "pair_finish" => Self::Finish(PairFinish::decode(d, ctx)?),
            _ => {
                d.skip()?;
                Self::Unknown
            }
        };
        if !matches!(message, Self::Unknown) {
            message.validate().map_err(decode::Error::message)?;
        }
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{decode_payload, encode_frame};

    #[test]
    fn pair_message_roundtrip_and_unknown_key() {
        let message = PairMessage::Start(PairStart {
            client_nonce: [7; 16],
        });
        let frame = encode_frame(&message).unwrap();
        let decoded: PairMessage = decode_payload(&frame[4..]).unwrap();
        assert_eq!(decoded, message);
    }

    #[test]
    fn duplicate_unknown_key_is_rejected() {
        let mut payload = Vec::new();
        let mut e = Encoder::new(&mut payload);
        e.map(3).unwrap();
        e.str("type").unwrap().str("pair_start").unwrap();
        e.str("client_nonce").unwrap().bytes(&[1; 16]).unwrap();
        e.str("future").unwrap().u8(1).unwrap();
        e.str("future").unwrap().u8(2).unwrap();
        assert!(decode_payload::<PairMessage>(&payload).is_err());
    }

    #[test]
    fn listen_addrs_rejects_oversized_declared_length_without_allocation() {
        let mut payload = Vec::new();
        let mut e = Encoder::new(&mut payload);
        e.map(5).unwrap();
        e.str("type").unwrap().str("pair_finish").unwrap();
        e.str("server_mac").unwrap().bytes(&[0; 32]).unwrap();
        e.str("os").unwrap().str("macos").unwrap();
        e.str("hostname").unwrap().str("mac").unwrap();
        e.str("listen_addrs").unwrap().array(33).unwrap();
        assert!(decode_payload::<PairMessage>(&payload).is_err());
    }
}
