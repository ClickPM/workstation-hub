//! 跨平台显示器信息、EDID 身份散列与 DDC/CI 后端接口。

use thiserror::Error;
pub use ws_proto::edid::{edid_hash, is_valid_edid_hash};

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
        let fallback = edid_hash(&edid).unwrap();
        assert!(fallback.starts_with("xmi27a1-"));
        assert_eq!(fallback.len(), "xmi27a1-".len() + 16);

        edid[108..113].copy_from_slice(b"\x00\x00\x00\xff\x00");
        edid[113..126].copy_from_slice(b"5877500079568");
        assert_eq!(
            edid_hash(&edid).as_deref(),
            Some("xmi27a1-66a124b6238499cd")
        );
    }

    #[test]
    fn edid_hash_format_validation() {
        assert!(is_valid_edid_hash("xmi27a1-66a124b6238499cd"));
        assert!(!is_valid_edid_hash("XMI27a1-66a124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a1-66A124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a1-66a124b6238499c"));
        assert!(!is_valid_edid_hash("xmi27a1-66a124b6238499cdd"));
        assert!(!is_valid_edid_hash("xmi27a1_66a124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a-66a124b6238499cd0"));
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
