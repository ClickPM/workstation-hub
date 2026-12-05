//! `[u32 BE 长度][CBOR map]` 帧读写。

use minicbor::{Decode, Encoder};
use std::io::{Read, Write};
use thiserror::Error;

/// 控制连接与 ws-local 的单帧 payload 上限（1 MiB）。
pub const MAX_CONTROL_FRAME_LEN: usize = 1 << 20;

/// CBOR 容器嵌套深度上限；超过即拒绝，防止递归解码器耗尽栈。
pub const MAX_NESTING_DEPTH: usize = 32;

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

fn cbor_err(message: &'static str) -> FrameError {
    FrameError::Decode(minicbor::decode::Error::message(message))
}

fn read_cbor_argument(input: &[u8], pos: &mut usize, additional: u8) -> Result<u64, FrameError> {
    match additional {
        0..=23 => Ok(u64::from(additional)),
        24..=27 => {
            let width = 1usize << (additional - 24);
            if input.len().saturating_sub(*pos) < width {
                return Err(cbor_err("truncated CBOR argument"));
            }
            let mut value = 0u64;
            for byte in &input[*pos..*pos + width] {
                value = (value << 8) | u64::from(*byte);
            }
            *pos += width;
            Ok(value)
        }
        _ => Err(cbor_err(
            "indefinite or reserved CBOR items are not supported",
        )),
    }
}

/// 迭代式检查 payload 恰好包含一个格式良好、定长、深度受限的 CBOR 数据项。
fn validate_cbor_wellformed(input: &[u8]) -> Result<(), FrameError> {
    if input.is_empty() {
        return Err(FrameError::Empty);
    }

    let mut pos = 0usize;
    let mut open_items: Vec<u64> = Vec::new();
    let mut root_complete = false;

    while !root_complete {
        if pos >= input.len() {
            return Err(cbor_err("truncated CBOR item"));
        }
        let initial = input[pos];
        pos += 1;
        let major = initial >> 5;
        let additional = initial & 0x1f;
        let argument = read_cbor_argument(input, &mut pos, additional)?;

        let mut completed = false;
        match major {
            0 | 1 | 7 => completed = true,
            2 | 3 => {
                let len =
                    usize::try_from(argument).map_err(|_| cbor_err("CBOR length exceeds usize"))?;
                if input.len().saturating_sub(pos) < len {
                    return Err(cbor_err("truncated CBOR byte or text string"));
                }
                pos += len;
                completed = true;
            }
            4..=6 => {
                let depth = open_items.len() + 1;
                if depth > MAX_NESTING_DEPTH {
                    return Err(cbor_err("CBOR nesting depth exceeds 32"));
                }
                let children = match major {
                    4 => argument,
                    5 => argument
                        .checked_mul(2)
                        .ok_or_else(|| cbor_err("CBOR map length overflows"))?,
                    _ => 1,
                };
                if children == 0 {
                    completed = true;
                } else {
                    open_items.push(children);
                }
            }
            _ => unreachable!("major type is three bits"),
        }

        if completed {
            if open_items.is_empty() {
                root_complete = true;
            } else {
                loop {
                    let remaining = open_items.last_mut().expect("open item");
                    *remaining -= 1;
                    if *remaining != 0 {
                        break;
                    }
                    open_items.pop();
                    if open_items.is_empty() {
                        root_complete = true;
                        break;
                    }
                }
            }
        }
    }

    if pos != input.len() {
        return Err(cbor_err("trailing bytes after CBOR item"));
    }
    Ok(())
}

/// 零分配计算值的 CBOR 编码字节数（不含 4 字节帧头），溢出时返回编码错误。
/// 下游缓存按线字节计费时应复用本函数，避免手工累加字段导致 schema 漂移或重复引入 `minicbor`。
pub fn encoded_cbor_len<T: minicbor::Encode<()>>(value: &T) -> Result<usize, FrameError> {
    struct CountingWrite {
        len: usize,
    }

    impl minicbor::encode::Write for CountingWrite {
        type Error = &'static str;

        fn write_all(&mut self, buf: &[u8]) -> Result<(), Self::Error> {
            self.len = self
                .len
                .checked_add(buf.len())
                .ok_or("encoded CBOR length overflow")?;
            Ok(())
        }
    }

    let mut sink = CountingWrite { len: 0 };
    let mut encoder = Encoder::new(&mut sink);
    value
        .encode(&mut encoder, &mut ())
        .map_err(|err| FrameError::Encode(err.to_string()))?;
    Ok(sink.len)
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
    // 出站帧与入站同一边界：定长、深度受限、顶层为 map，
    // 本端解码器必然拒绝的 CBOR 不允许出帧。
    validate_cbor_wellformed(&payload).map_err(|err| FrameError::Encode(err.to_string()))?;
    if payload.first().is_none_or(|first| first & 0xe0 != 0xa0) {
        return Err(FrameError::Encode(
            "top-level payload must be a CBOR map".into(),
        ));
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
    validate_cbor_wellformed(payload)?;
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
