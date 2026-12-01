//! 线协议中的固定长度标识符。

wire_bytes_newtype! {
    /// RPC 请求的 128 位幂等标识。
    pub struct RequestId([u8; 16]);
}

wire_bytes_newtype! {
    /// 服务端分配的 128 位会话标识。
    pub struct SessionId([u8; 16]);
}

wire_bytes_newtype! {
    /// daemon/agent 进程实例的 128 位标识。
    pub struct InstanceId([u8; 16]);
}

wire_bytes_newtype! {
    /// 剪贴板 offer 的 128 位标识。
    pub struct OfferId([u8; 16]);
}

/// 显示器 EDID 文本标识；与 `displays.toml` 中的 `edid_hash` 同值。
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(transparent)]
pub struct EdidHash(String);

impl EdidHash {
    /// 从文本标识创建。
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 返回文本标识。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for EdidHash {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for EdidHash {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl core::fmt::Display for EdidHash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<C> minicbor::Encode<C> for EdidHash {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(&self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for EdidHash {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        Ok(Self(d.str()?.to_owned()))
    }
}
