//! R5 文本 / 图片剪贴板公共常量、ticket 与 offer 校验。

use crate::wire::rpc::{ClipOffer, ClipboardKind, ClipboardOrigin};

pub const MAX_TEXT_BYTES: usize = 1_048_576;
pub const MAX_IMAGE_BYTES: usize = 15_728_640;
/// macOS 平台更严格的 PNG 入向正文上限（8 MiB）：线协议上限 15 MiB 不变，
/// Mac 内存基线 ~63 MiB 下保守留出至多两份正文加余量；TIFF 转换输出同样 8 MiB。
pub const MAX_MAC_PNG_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
pub const MAX_IMAGE_EDGE: u32 = 16_384;
pub const MAX_CHUNK_BYTES: usize = 256 * 1024;
pub const TICKET_TTL_S: u32 = 60;
pub const TEXT_MIME: &str = "text/plain;charset=utf-8";
pub const PNG_MIME: &str = "image/png";
pub const ORIGIN_MARKER: &str = "dev.workstationhub.clipboard.origin";
pub const FILES_MIME: &str = "application/x-wsh-files";
pub const MAX_FILE_ENTRIES: usize = 64;
pub const MAX_FILE_TOTAL_BYTES: u64 = 2_147_483_648;
pub const MAX_AUTO_FETCH_FILES_BYTES: u64 = 8_388_608;

/// 一次性剪贴板数据 ticket；`Debug` 永远打码。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ClipboardTicket([u8; 32]);

impl ClipboardTicket {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl core::fmt::Debug for ClipboardTicket {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ClipboardTicket(***)")
    }
}

fn ticket_decode_error() -> minicbor::decode::Error {
    minicbor::decode::Error::message("invalid clipboard ticket")
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

impl<C> minicbor::Encode<C> for ClipboardTicket {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut text = [0u8; 64];
        for (i, byte) in self.0.iter().enumerate() {
            text[i * 2] = HEX[usize::from(byte >> 4)];
            text[i * 2 + 1] = HEX[usize::from(byte & 0x0f)];
        }
        let text = core::str::from_utf8(&text).expect("hex is valid utf-8");
        e.str(text)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for ClipboardTicket {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let text = d.str()?;
        if text.len() != 64
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ticket_decode_error());
        }
        let mut bytes = [0u8; 32];
        for (i, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let hi = hex_nibble(pair[0]).ok_or_else(ticket_decode_error)?;
            let lo = hex_nibble(pair[1]).ok_or_else(ticket_decode_error)?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid clipboard metadata")]
pub struct InvalidClipboardMetadata;

pub fn valid_image_size(w: u32, h: u32, max_pixels: u64) -> bool {
    (1..=MAX_IMAGE_EDGE).contains(&w)
        && (1..=MAX_IMAGE_EDGE).contains(&h)
        && u64::from(w) * u64::from(h) <= max_pixels.min(MAX_IMAGE_PIXELS)
}

pub fn validate_offer(
    offer: &ClipOffer,
    origin: ClipboardOrigin,
    max_pixels: u64,
) -> Result<(), InvalidClipboardMetadata> {
    if offer.origin != origin || offer.seq == 0 {
        return Err(InvalidClipboardMetadata);
    }
    match offer.kind {
        ClipboardKind::Text | ClipboardKind::Image => {
            if !offer.entries.is_empty() {
                return Err(InvalidClipboardMetadata);
            }
            let (mime, limit) = match (&offer.kind, &offer.image) {
                (ClipboardKind::Text, None) => (TEXT_MIME, MAX_TEXT_BYTES),
                (ClipboardKind::Image, Some(i)) if valid_image_size(i.w, i.h, max_pixels) => {
                    (PNG_MIME, MAX_IMAGE_BYTES)
                }
                _ => return Err(InvalidClipboardMetadata),
            };
            if offer.mimes.as_slice() != [mime]
                || offer.total_bytes == 0
                || offer.total_bytes > limit as u64
            {
                return Err(InvalidClipboardMetadata);
            }
        }
        ClipboardKind::File => {
            if offer.image.is_some()
                || offer.mimes.as_slice() != [FILES_MIME]
                || offer.entries.is_empty()
                || offer.entries.len() > MAX_FILE_ENTRIES
            {
                return Err(InvalidClipboardMetadata);
            }
            let mut total = 0u64;
            for entry in &offer.entries {
                total = total
                    .checked_add(entry.size)
                    .filter(|value| *value <= MAX_FILE_TOTAL_BYTES)
                    .ok_or(InvalidClipboardMetadata)?;
            }
            if total != offer.total_bytes || total > MAX_FILE_TOTAL_BYTES {
                return Err(InvalidClipboardMetadata);
            }
        }
        ClipboardKind::Unknown => return Err(InvalidClipboardMetadata),
    }
    Ok(())
}
