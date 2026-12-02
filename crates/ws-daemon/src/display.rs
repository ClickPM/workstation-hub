//! 跨平台显示器信息、EDID 身份散列与 DDC/CI 后端接口。

use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub platform_id: String,
    pub edid_hash: Option<String>,
    pub uuid: Option<String>,
    pub name: Option<String>,
    pub connector: Option<String>,
    pub hpd: Option<bool>,
    pub is_main: Option<bool>,
    pub is_virtual: bool,
    pub ours: bool,
    pub ddc_capable: bool,
    pub ddc_note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VcpValue {
    pub value: u16,
    pub max: u16,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DdcError {
    #[error("display not found")]
    NotFound,
    #[error("edid_hash matches multiple displays")]
    Ambiguous,
    #[error("display is not DDC capable: {0}")]
    NotCapable(String),
    #[error("monitor does not support this VCP code")]
    UnsupportedVcp,
    #[error("invalid DDC reply")]
    InvalidReply,
    #[error("I/O error: {0}")]
    Io(String),
    #[error("DDC unavailable: {0}")]
    Unavailable(String),
}

pub trait DdcBackend: Send + Sync {
    fn list(&self) -> Result<Vec<DisplayInfo>, DdcError>;
    fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<VcpValue, DdcError>;
    fn write_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), DdcError>;
}

/// EDID 身份散列：PNP 三字母 + 产品码 + 身份字段 SHA-256 前 16 个 hex。
///
/// 故意不散列完整 EDID：已观察到 XMI27A1 不同输入口的完整 EDID 不同；这里假设
/// bytes 8..18（manufacturer / product / serial / week / year）跨主机与输入稳定。
/// 该假设目前只在 Mac/HDMI 侧验证过，Windows/USB-C 身份字段尚未对比。
pub fn edid_hash(edid: &[u8]) -> Option<String> {
    const HEADER: &[u8; 8] = b"\x00\xff\xff\xff\xff\xff\xff\x00";
    if edid.len() < 128 || &edid[..8] != HEADER {
        return None;
    }
    let manufacturer = u16::from_be_bytes([edid[8], edid[9]]);
    let mut pnp = String::new();
    for shift in [10, 5, 0] {
        let v = ((manufacturer >> shift) & 0x1f) as u8;
        if !(1..=26).contains(&v) {
            return None;
        }
        pnp.push((b'a' + v - 1) as char);
    }
    let product = u16::from_le_bytes([edid[10], edid[11]]);
    let digest = Sha256::digest(&edid[8..18]);
    let suffix = digest[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Some(format!("{pnp}{product:04x}-{suffix}"))
}

/// 02 §3.2 的 edid_hash 格式：`^[a-z]{3}[0-9a-f]{4}-[0-9a-f]{16}$`（手写，避免 regex 依赖）。
pub fn is_valid_edid_hash(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 24 {
        return false;
    }
    let lower_hex = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    bytes[0..3].iter().all(|b| b.is_ascii_lowercase())
        && bytes[3..7].iter().all(lower_hex)
        && bytes[7] == b'-'
        && bytes[8..24].iter().all(lower_hex)
}

/// 输入源切换码（0x60）的读回可靠性标注（02 § 1.3 / § 3.2）。
/// Mac HDMI 经 2026-12-01 现场实测为 `active_only`（非当前源报 `invalid DDC reply`）；
/// Linux 未现场实测，保持保守标注 `unreliable`。
pub fn vcp_readback_annotation(code: u8) -> Option<&'static str> {
    if code != 0x60 {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        Some("active_only")
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some("unreliable")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pnp_manufacturer_decoding() {
        let mut edid = vec![0u8; 128];
        edid[..8].copy_from_slice(b"\x00\xff\xff\xff\xff\xff\xff\x00");
        edid[8..10].copy_from_slice(&0x61a9u16.to_be_bytes());
        edid[10..12].copy_from_slice(&0x27a1u16.to_le_bytes());
        assert!(edid_hash(&edid).unwrap().starts_with("xmi27a1-"));
    }

    #[test]
    fn xmi_real_header_vector() {
        let head = [
            0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x61, 0xa9, 0xa1, 0x27, 0x12, 0x01,
            0x00, 0x00, 0x0c, 0x23,
        ];
        let mut edid = vec![0u8; 128];
        edid[..18].copy_from_slice(&head);
        let hash = edid_hash(&edid).unwrap();
        assert!(hash.starts_with("xmi27a1-"));
        assert_eq!(hash.len(), "xmi27a1-".len() + 16);
    }

    #[test]
    fn edid_hash_format_validation() {
        assert!(is_valid_edid_hash("xmi27a1-9a5e19b758511d6b"));
        assert!(!is_valid_edid_hash("XMI27a1-9a5e19b758511d6b"));
        assert!(!is_valid_edid_hash("xmi27a1-9A5e19b758511d6b"));
        assert!(!is_valid_edid_hash("xmi27a1-9a5e19b758511d6"));
        assert!(!is_valid_edid_hash("xmi27a1-9a5e19b758511d6bc"));
        assert!(!is_valid_edid_hash("xmi27a1_9a5e19b758511d6b"));
        assert!(!is_valid_edid_hash("xmi27a-9a5e19b758511d6b0"));
        assert!(!is_valid_edid_hash(""));
    }

    #[test]
    fn short_or_bad_header_is_none() {
        assert_eq!(edid_hash(&[]), None);
        assert_eq!(edid_hash(&[0u8; 127]), None);
        assert_eq!(edid_hash(&[0u8; 128]), None);
    }

    #[test]
    fn vcp_readback_annotation_by_platform() {
        #[cfg(target_os = "macos")]
        assert_eq!(vcp_readback_annotation(0x60), Some("active_only"));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(vcp_readback_annotation(0x60), Some("unreliable"));
        assert_eq!(vcp_readback_annotation(0x10), None);
    }
}
