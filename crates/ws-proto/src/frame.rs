//! `[u32 BE 长度][CBOR map]` 帧读写。

use minicbor::{Decode, Encoder};
use std::io::{Read, Write};
use thiserror::Error;

/// 控制连接与 ws-local 的单帧 payload 上限（1 MiB）。
pub const MAX_CONTROL_FRAME_LEN: usize = 1 << 20;

/// 帧编码、解码或读写失败。
#[derive(Debug, Error)]
pub enum FrameError {
    /// payload 长度超过上限。
    #[error("frame length {len} exceeds maximum {max}")]
    TooLarge {
        /// 实际或声明的 payload 长度。
        len: usize,
        /// 允许的最大长度。
        max: usize,
    },
    /// 不允许零长度 payload。
    #[error("frame payload is empty")]
    Empty,
    /// 底层 I/O 错误。
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// CBOR 解码错误。
    #[error("CBOR decode error: {0}")]
    Decode(#[from] minicbor::decode::Error),
    /// CBOR 编码错误。
    #[error("CBOR encode error: {0}")]
    Encode(String),
}

/// 把值编码为带 4 字节大端长度头的完整帧。
pub fn encode_frame<T: minicbor::Encode<()>>(value: &T) -> Result<Vec<u8>, FrameError> {
    let mut payload = Vec::new();
    let mut encoder = Encoder::new(&mut payload);
    value
        .encode(&mut encoder, &mut ())
        .map_err(|err| FrameError::Encode(err.to_string()))?;
    if payload.is_empty() {
        return Err(FrameError::Empty);
    }
    if payload.len() > MAX_CONTROL_FRAME_LEN {
        return Err(FrameError::TooLarge {
            len: payload.len(),
            max: MAX_CONTROL_FRAME_LEN,
        });
    }
    let len = u32::try_from(payload.len()).expect("frame length fits u32");
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// 解析帧头并返回 payload 长度；零长度与超限在读完 4 字节头后立即拒绝。
pub fn parse_frame_header(header: [u8; 4], max: usize) -> Result<usize, FrameError> {
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > max {
        return Err(FrameError::TooLarge { len, max });
    }
    Ok(len)
}

/// 从 reader 读取一个完整帧 payload；头部非法时不会读取 body。
pub fn read_frame<R: Read>(reader: &mut R, max: usize) -> Result<Vec<u8>, FrameError> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header)?;
    let len = parse_frame_header(header, max)?;
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// 把值编码并写入 writer。
pub fn write_frame<W: Write, T: minicbor::Encode<()>>(
    writer: &mut W,
    value: &T,
) -> Result<(), FrameError> {
    writer.write_all(&encode_frame(value)?)?;
    Ok(())
}

/// 解码完整 payload，要求恰好只有一个顶层 CBOR map 数据项。
pub fn decode_payload<T>(payload: &[u8]) -> Result<T, FrameError>
where
    T: for<'b> Decode<'b, ()>,
{
    if payload.first().is_none_or(|first| first & 0xe0 != 0xa0) {
        return Err(FrameError::Decode(minicbor::decode::Error::message(
            "top-level payload must be a CBOR map",
        )));
    }
    let mut decoder = minicbor::Decoder::new(payload);
    let value = T::decode(&mut decoder, &mut ())?;
    if decoder.position() != payload.len() {
        return Err(FrameError::Decode(minicbor::decode::Error::message(
            "trailing bytes after frame payload",
        )));
    }
    Ok(value)
}
