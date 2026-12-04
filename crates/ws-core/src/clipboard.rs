//! R5 剪贴板正文验证、摘要去重与数据流原语；不接触平台剪贴板。

use std::io::Cursor;
use std::time::{Duration, Instant};
use ws_proto::clipboard::ClipboardTicket;
use ws_proto::clipboard::{
    MAX_CHUNK_BYTES, MAX_IMAGE_BYTES, MAX_TEXT_BYTES, PNG_MIME, TEXT_MIME, valid_image_size,
    validate_offer,
};
use ws_proto::wire::ids::OfferId;
use ws_proto::wire::rpc::{ClipImageInfo, ClipOffer, ClipboardKind, ClipboardOrigin};

pub use crate::clipboard_files::*;

/// R5 剪贴板按需数据连接类型。
pub type DataConnection = quinn::Connection;

/// 剪贴板核心错误；诊断文本固定，不携带正文、PNG 解码细节或远端输入。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ClipboardError {
    /// 元数据或内容形状不合法。
    #[error("invalid clipboard payload")]
    Invalid,
    /// 分片或端到端完整性校验失败。
    #[error("clipboard integrity check failed")]
    Integrity,
    /// 数据流 I/O 失败。
    #[error("clipboard data stream I/O failed")]
    Io,
    /// 操作超时。
    #[error("clipboard operation timed out")]
    Timeout,
}

/// 已通过验证的文本或 PNG 正文；`Debug` 不含正文。
#[derive(Clone)]
pub struct ClipPayload {
    kind: ClipboardKind,
    bytes: Vec<u8>,
    image: Option<ClipImageInfo>,
}

impl core::fmt::Debug for ClipPayload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ClipPayload")
            .field("kind", &self.kind)
            .field("len", &self.bytes.len())
            .field("image", &self.image)
            .finish()
    }
}

fn png_dimensions(bytes: &[u8], max_pixels: u64) -> Result<ClipImageInfo, ClipboardError> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || &bytes[..8] != PNG_SIGNATURE {
        return Err(ClipboardError::Invalid);
    }
    if u32::from_be_bytes(bytes[8..12].try_into().expect("length")) != 13
        || &bytes[12..16] != b"IHDR"
    {
        return Err(ClipboardError::Invalid);
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().expect("width"));
    let h = u32::from_be_bytes(bytes[20..24].try_into().expect("height"));
    if !valid_image_size(w, h, max_pixels) {
        return Err(ClipboardError::Invalid);
    }

    let decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 2 * 1024 * 1024,
        },
    );
    let mut reader = decoder.read_info().map_err(|_| ClipboardError::Invalid)?;
    let (decoded_w, decoded_h, animated) = {
        let info = reader.info();
        (info.width, info.height, info.animation_control().is_some())
    };
    if animated || decoded_w != w || decoded_h != h {
        return Err(ClipboardError::Invalid);
    }
    while reader
        .next_interlaced_row()
        .map_err(|_| ClipboardError::Invalid)?
        .is_some()
    {}
    reader.finish().map_err(|_| ClipboardError::Invalid)?;
    Ok(ClipImageInfo { w, h })
}

impl ClipPayload {
    /// 验证并构造正文；空正文、文件、多 MIME 或越界尺寸一律拒绝。
    pub fn new(
        kind: ClipboardKind,
        bytes: Vec<u8>,
        max_pixels: u64,
    ) -> Result<Self, ClipboardError> {
        match kind {
            ClipboardKind::Text => {
                if bytes.is_empty() || bytes.len() > MAX_TEXT_BYTES {
                    return Err(ClipboardError::Invalid);
                }
                let text = std::str::from_utf8(&bytes).map_err(|_| ClipboardError::Invalid)?;
                if text.as_bytes().contains(&0) {
                    return Err(ClipboardError::Invalid);
                }
                Ok(Self {
                    kind,
                    bytes,
                    image: None,
                })
            }
            ClipboardKind::Image => {
                if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
                    return Err(ClipboardError::Invalid);
                }
                let image = png_dimensions(&bytes, max_pixels)?;
                Ok(Self {
                    kind,
                    bytes,
                    image: Some(image),
                })
            }
            _ => Err(ClipboardError::Invalid),
        }
    }

    pub fn kind(&self) -> ClipboardKind {
        self.kind
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// 消费载荷取出底层字节缓冲（零拷贝移交，供平台层 retained buffer 使用）。
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// 生成只含元数据的 canonical offer。
    pub fn offer(&self, origin: ClipboardOrigin, seq: u64) -> ClipOffer {
        ClipOffer {
            offer_id: OfferId::from(rand::random::<[u8; 16]>()),
            origin,
            seq,
            kind: self.kind,
            mimes: vec![match self.kind {
                ClipboardKind::Text => TEXT_MIME.to_owned(),
                ClipboardKind::Image => PNG_MIME.to_owned(),
                _ => unreachable!("files are rejected by ClipPayload::new"),
            }],
            total_bytes: self.bytes.len() as u64,
            entries: Vec::new(),
            image: self.image.clone(),
        }
    }

    /// 比较实际正文的类别、长度与图片实际尺寸。
    pub fn matches_offer(&self, offer: &ClipOffer) -> bool {
        if self.kind != offer.kind || self.bytes.len() as u64 != offer.total_bytes {
            return false;
        }
        match (&self.image, &offer.image) {
            (None, None) => true,
            (Some(actual), Some(claimed)) => actual.w == claimed.w && actual.h == claimed.h,
            _ => false,
        }
    }

    /// 图片 canonical 尺寸元数据（`ClipPayload::new` 已验证）；文本为 None。
    pub fn image(&self) -> Option<&ClipImageInfo> {
        self.image.as_ref()
    }

    pub fn fingerprint(&self) -> ClipFingerprint {
        ClipFingerprint::of(self.kind, &self.bytes)
    }
}

/// 实际剪贴板表示的 `(kind, len, BLAKE3)` 指纹；不是像素哈希。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ClipFingerprint {
    kind: ClipboardKind,
    len: usize,
    hash: blake3::Hash,
}

impl core::fmt::Debug for ClipFingerprint {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ClipFingerprint")
            .field("kind", &self.kind)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl ClipFingerprint {
    pub fn of(kind: ClipboardKind, bytes: &[u8]) -> Self {
        Self {
            kind,
            len: bytes.len(),
            hash: blake3::hash(bytes),
        }
    }

    pub fn prefix(self) -> String {
        self.hash.to_hex()[..8].to_owned()
    }
}

/// 有界近期写入去重窗口：最多 16 条、3 秒。
#[derive(Default)]
pub struct RecentWrites(std::collections::VecDeque<(Instant, ClipFingerprint)>);

impl RecentWrites {
    fn prune(&mut self, now: Instant) {
        while let Some((at, _)) = self.0.front()
            && now.saturating_duration_since(*at) > Duration::from_secs(3)
        {
            self.0.pop_front();
        }
    }

    pub fn record(&mut self, digest: ClipFingerprint, now: Instant) {
        self.prune(now);
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back((now, digest));
    }

    pub fn contains(&mut self, digest: ClipFingerprint, now: Instant) -> bool {
        self.prune(now);
        self.0.iter().any(|(_, item)| *item == digest)
    }
}

fn io_result<T>(result: Result<T, impl core::fmt::Debug>) -> Result<T, ClipboardError> {
    result.map_err(|_| ClipboardError::Io)
}

/// 写固定 `offer_id[16] || ticket[32]` 原始票据头；不在此处 finish，正文随后写同一流。
pub async fn write_header(
    send: &mut quinn::SendStream,
    offer_id: OfferId,
    ticket: &ClipboardTicket,
) -> Result<(), ClipboardError> {
    let mut header = [0u8; 48];
    header[..16].copy_from_slice(offer_id.as_bytes());
    header[16..].copy_from_slice(ticket.as_bytes());
    io_result(send.write_all(&header).await)
}

/// 读固定票据头。
pub async fn read_header(
    recv: &mut quinn::RecvStream,
) -> Result<(OfferId, ClipboardTicket), ClipboardError> {
    let mut header = [0u8; 48];
    io_result(recv.read_exact(&mut header).await)?;
    let mut offer = [0u8; 16];
    let mut ticket = [0u8; 32];
    offer.copy_from_slice(&header[..16]);
    ticket.copy_from_slice(&header[16..]);
    Ok((OfferId::from(offer), ClipboardTicket::from_bytes(ticket)))
}

/// 按 `len:u32be || blake3[32] || raw[len]` 写完全部分片并 FIN。
pub async fn send_payload(
    send: &mut quinn::SendStream,
    payload: &ClipPayload,
) -> Result<(), ClipboardError> {
    for chunk in payload.bytes().chunks(MAX_CHUNK_BYTES) {
        let digest = blake3::hash(chunk);
        let mut head = [0u8; 36];
        head[..4].copy_from_slice(&(chunk.len() as u32).to_be_bytes());
        head[4..].copy_from_slice(digest.as_bytes());
        io_result(send.write_all(&head).await)?;
        io_result(send.write_all(chunk).await)?;
    }
    io_result(send.finish())
}

/// 接收并完整验证一个 offer 对应的正文；不允许截断或额外字节。
pub async fn receive_payload(
    recv: &mut quinn::RecvStream,
    offer: &ClipOffer,
    max_pixels: u64,
) -> Result<ClipPayload, ClipboardError> {
    validate_offer(offer, offer.origin, max_pixels).map_err(|_| ClipboardError::Invalid)?;
    let total = usize::try_from(offer.total_bytes).map_err(|_| ClipboardError::Invalid)?;
    if total == 0 || total > MAX_IMAGE_BYTES {
        return Err(ClipboardError::Invalid);
    }
    let mut body: Option<Vec<u8>> = None;
    while body.as_ref().map_or(0, Vec::len) < total {
        let mut head = [0u8; 36];
        io_result(recv.read_exact(&mut head).await)?;
        let len = u32::from_be_bytes(head[..4].try_into().expect("chunk len")) as usize;
        let remaining = total - body.as_ref().map_or(0, Vec::len);
        if len == 0 || len > MAX_CHUNK_BYTES || len > remaining {
            return Err(ClipboardError::Invalid);
        }
        let buf = body.get_or_insert_with(|| Vec::with_capacity(total));
        let start = buf.len();
        buf.resize(start + len, 0);
        io_result(recv.read_exact(&mut buf[start..]).await)?;
        if blake3::hash(&buf[start..]).as_bytes() != &head[4..] {
            return Err(ClipboardError::Integrity);
        }
    }
    let mut extra = [0u8; 1];
    if io_result(recv.read(&mut extra).await)?.is_some() {
        return Err(ClipboardError::Integrity);
    }
    let payload = ClipPayload::new(
        offer.kind,
        body.expect("nonempty payload has at least one chunk"),
        max_pixels,
    )?;
    if !payload.matches_offer(offer) {
        return Err(ClipboardError::Integrity);
    }
    Ok(payload)
}

/// 写入成功应用确认 `0x00` 并 FIN。
pub async fn send_applied(send: &mut quinn::SendStream) -> Result<(), ClipboardError> {
    io_result(send.write_all(&[0]).await)?;
    io_result(send.finish())
}

/// 等待本端已 FIN 的发送流得到传输层确认；调用方必须给整体操作加截止时间。
pub async fn confirm_sent(send: &mut quinn::SendStream) -> Result<(), ClipboardError> {
    match io_result(send.stopped().await)? {
        None => Ok(()),
        Some(_) => Err(ClipboardError::Io),
    }
}

/// 等待恰好一个 `0x00` 成功应用确认，随后必须是 EOF。
pub async fn wait_applied(recv: &mut quinn::RecvStream) -> Result<(), ClipboardError> {
    let mut ack = [1u8; 1];
    io_result(recv.read_exact(&mut ack).await)?;
    if ack != [0] {
        return Err(ClipboardError::Integrity);
    }
    let mut extra = [0u8; 1];
    if io_result(recv.read(&mut extra).await)?.is_some() {
        Err(ClipboardError::Integrity)
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn test_png_rgb8(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let mut raw = Vec::with_capacity(width as usize * height as usize * 3);
        for i in 0..width as usize * height as usize * 3 {
            raw.push(seed.wrapping_add(i as u8));
        }
        writer.write_image_data(&raw).expect("png body");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::clipboard::{MAX_IMAGE_PIXELS, PNG_MIME};
    use ws_proto::wire::rpc::ClipboardOrigin;

    #[test]
    fn tiny_png_validates_actual_resolution() {
        let bytes = test_png_rgb8(2, 1, 7);
        let payload = ClipPayload::new(ClipboardKind::Image, bytes, MAX_IMAGE_PIXELS).unwrap();
        assert_eq!(payload.image.as_ref().map(|i| (i.w, i.h)), Some((2, 1)));
        let offer = payload.offer(ClipboardOrigin::Macos, 1);
        assert!(payload.matches_offer(&offer));
        assert_eq!(offer.mimes, vec![PNG_MIME]);
    }

    #[test]
    fn png_rejects_damage_and_offer_dimension_mismatch() {
        let bytes = test_png_rgb8(2, 1, 7);
        let mut damaged = bytes.clone();
        let last = damaged.len() - 5;
        damaged[last] ^= 1;
        assert!(ClipPayload::new(ClipboardKind::Image, damaged, MAX_IMAGE_PIXELS).is_err());

        let payload = ClipPayload::new(ClipboardKind::Image, bytes, MAX_IMAGE_PIXELS).unwrap();
        let mut offer = payload.offer(ClipboardOrigin::Macos, 1);
        offer.image = Some(ClipImageInfo { w: 1, h: 1 });
        assert!(!payload.matches_offer(&offer));
    }

    #[test]
    fn text_requires_utf8_and_rejects_nul_or_empty() {
        assert!(ClipPayload::new(ClipboardKind::Text, b"hello".to_vec(), 1).is_ok());
        assert!(ClipPayload::new(ClipboardKind::Text, vec![0xff], 1).is_err());
        assert!(ClipPayload::new(ClipboardKind::Text, b"a\0b".to_vec(), 1).is_err());
        assert!(ClipPayload::new(ClipboardKind::Text, Vec::new(), 1).is_err());
    }

    #[test]
    fn recent_writes_suppress_same_bytes_and_expire() {
        let png = test_png_rgb8(2, 1, 7);
        let other = test_png_rgb8(2, 1, 8);
        let digest = ClipFingerprint::of(ClipboardKind::Image, &png);
        let other_digest = ClipFingerprint::of(ClipboardKind::Image, &other);
        assert_ne!(digest, other_digest);
        let start = Instant::now();
        let mut recent = RecentWrites::default();
        recent.record(digest, start);
        assert!(recent.contains(digest, start + Duration::from_millis(500)));
        assert!(!recent.contains(other_digest, start + Duration::from_millis(500)));
        assert!(!recent.contains(digest, start + Duration::from_millis(3100)));
    }

    #[test]
    fn payload_debug_never_contains_bytes() {
        let payload = ClipPayload::new(ClipboardKind::Text, b"secret-text".to_vec(), 1).unwrap();
        let debug = format!("{payload:?}");
        assert!(debug.contains("len: 11"));
        assert!(!debug.contains("secret-text"));
    }
}
