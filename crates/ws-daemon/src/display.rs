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
    fn short_or_bad_header_is_none() {
        assert_eq!(edid_hash(&[]), None);
        assert_eq!(edid_hash(&[0u8; 127]), None);
        assert_eq!(edid_hash(&[0u8; 128]), None);
    }
}
