//! 跨平台显示器 EDID 身份散列与格式校验（02 § 3.2）。

use sha2::{Digest, Sha256};

const EDID_HEADER: &[u8; 8] = b"\x00\xff\xff\xff\xff\xff\xff\x00";
const SERIAL_DESCRIPTOR_TAG: &[u8; 5] = b"\x00\x00\x00\xff\x00";
const DESCRIPTOR_OFFSETS: [usize; 4] = [54, 72, 90, 108];

fn ascii_serial_descriptor(edid: &[u8]) -> Option<&[u8]> {
    for start in DESCRIPTOR_OFFSETS {
        let block = &edid[start..start + 18];
        if &block[..5] != SERIAL_DESCRIPTOR_TAG {
            continue;
        }
        let payload = &block[5..18];
        let truncated = match payload.iter().position(|&b| b == b'\n' || b == 0) {
            Some(pos) => &payload[..pos],
            None => payload,
        };
        let trimmed = truncated.trim_ascii();
        if !trimmed.is_empty() && trimmed.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
            return Some(trimmed);
        }
    }
    None
}

/// 按 02 § 3.2 计算 EDID 身份散列（24 字符小写 ASCII：`^[a-z]{3}[0-9a-f]{4}-[0-9a-f]{16}$`）。
///
/// 身份摘要输入为 `edid[8..12]`（厂商 + 产品）+ `edid[16..18]`（周 + 年）+
/// 优先 `b"ascii:" + trimmed_serial`（首个合法 `0xFF` 显示器序列号描述符），
/// 无合法 ASCII 序列号描述符时回退 `b"bin:" + edid[12..16]`。
pub fn edid_hash(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 || &edid[..8] != EDID_HEADER {
        return None;
    }
    let manufacturer = u16::from_be_bytes([edid[8], edid[9]]);
    let mut pnp = String::with_capacity(3);
    for shift in [10, 5, 0] {
        let v = ((manufacturer >> shift) & 0x1f) as u8;
        if !(1..=26).contains(&v) {
            return None;
        }
        pnp.push((b'a' + v - 1) as char);
    }
    let product = u16::from_le_bytes([edid[10], edid[11]]);

    let mut hasher = Sha256::new();
    hasher.update(&edid[8..12]);
    hasher.update(&edid[16..18]);
    if let Some(serial) = ascii_serial_descriptor(edid) {
        hasher.update(b"ascii:");
        hasher.update(serial);
    } else {
        hasher.update(b"bin:");
        hasher.update(&edid[12..16]);
    }
    let digest = hasher.finalize();
    let suffix = digest[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Some(format!("{pnp}{product:04x}-{suffix}"))
}

/// 校验 02 § 3.2 的 `edid_hash` 格式：`^[a-z]{3}[0-9a-f]{4}-[0-9a-f]{16}$`（无 regex 依赖）。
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

#[cfg(test)]
mod tests {
    use super::*;

    fn xmi27a1_base(serial_le: [u8; 4], ascii_serial: Option<&[u8]>) -> [u8; 128] {
        let mut edid = [0u8; 128];
        edid[..8].copy_from_slice(EDID_HEADER);
        // XMI (0x61a9 BE), product 0x27a1 (LE: a1 27)
        edid[8..10].copy_from_slice(&0x61a9u16.to_be_bytes());
        edid[10..12].copy_from_slice(&0x27a1u16.to_le_bytes());
        edid[12..16].copy_from_slice(&serial_le);
        // week 12, year 2025 (35 = 0x23)
        edid[16..18].copy_from_slice(&[0x0c, 0x23]);
        if let Some(serial) = ascii_serial {
            edid[108..113].copy_from_slice(SERIAL_DESCRIPTOR_TAG);
            let n = serial.len().min(13);
            edid[113..113 + n].copy_from_slice(&serial[..n]);
        }
        edid
    }

    #[test]
    fn xmi27a1_rog_usbc_and_mac_hdmi_produce_identical_hash() {
        let rog = xmi27a1_base([0x13, 0x00, 0x00, 0x00], Some(b"5877500079568"));
        let mac = xmi27a1_base([0x12, 0x01, 0x00, 0x00], Some(b"5877500079568"));
        let rog_hash = edid_hash(&rog).expect("rog hash");
        let mac_hash = edid_hash(&mac).expect("mac hash");
        assert_eq!(rog_hash, "xmi27a1-66a124b6238499cd");
        assert_eq!(rog_hash, mac_hash);
        assert!(is_valid_edid_hash(&rog_hash));
    }

    #[test]
    fn ascii_serial_trims_newline_nul_and_whitespace() {
        let a = xmi27a1_base([0x01, 0, 0, 0], Some(b"ABC123\n      "));
        let b = xmi27a1_base([0x02, 0, 0, 0], Some(b"  ABC123\0junk"));
        let c = xmi27a1_base([0x03, 0, 0, 0], Some(b" ABC123      "));
        assert_eq!(edid_hash(&a), edid_hash(&b));
        assert_eq!(edid_hash(&b), edid_hash(&c));
    }

    #[test]
    fn missing_or_invalid_ascii_descriptor_falls_back_to_bin_serial() {
        let no_desc_a = xmi27a1_base([0x13, 0x00, 0x00, 0x00], None);
        let no_desc_b = xmi27a1_base([0x12, 0x01, 0x00, 0x00], None);
        let blank_desc = xmi27a1_base([0x13, 0x00, 0x00, 0x00], Some(b"   \n         "));
        let non_ascii_desc = xmi27a1_base([0x13, 0x00, 0x00, 0x00], Some(b"\x7fbad\n       "));

        let hash_a = edid_hash(&no_desc_a).unwrap();
        let hash_b = edid_hash(&no_desc_b).unwrap();
        assert!(is_valid_edid_hash(&hash_a));
        assert_ne!(hash_a, hash_b, "different bin serials must differ");
        assert_eq!(
            edid_hash(&blank_desc).unwrap(),
            hash_a,
            "blank 0xFF descriptor must fall back to bin:"
        );
        assert_eq!(
            edid_hash(&non_ascii_desc).unwrap(),
            hash_a,
            "non-printable 0xFF descriptor must fall back to bin:"
        );
        // 即使二进制序列号相同，无描述符的 bin: 路径也必须与 ascii: 路径区分开。
        let with_ascii = xmi27a1_base([0x13, 0x00, 0x00, 0x00], Some(b"5877500079568"));
        assert_ne!(edid_hash(&with_ascii).unwrap(), hash_a);
    }

    #[test]
    fn invalid_header_length_or_pnp_returns_none() {
        assert_eq!(edid_hash(&[]), None);
        assert_eq!(edid_hash(&[0u8; 127]), None);
        assert_eq!(edid_hash(&[0u8; 128]), None);
        let mut bad_pnp = [0u8; 128];
        bad_pnp[..8].copy_from_slice(EDID_HEADER);
        // letter 0 is invalid (valid range 1..=26)
        bad_pnp[8..10].copy_from_slice(&0x0000u16.to_be_bytes());
        assert_eq!(edid_hash(&bad_pnp), None);
        // letter 27 (0x1b) is invalid
        bad_pnp[8..10].copy_from_slice(&((27u16 << 10) | (1u16 << 5) | 1u16).to_be_bytes());
        assert_eq!(edid_hash(&bad_pnp), None);
    }

    #[test]
    fn format_validation_checks_exact_pattern() {
        assert!(is_valid_edid_hash("xmi27a1-66a124b6238499cd"));
        assert!(!is_valid_edid_hash("XMI27a1-66a124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a1-66A124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a1-66a124b6238499c"));
        assert!(!is_valid_edid_hash("xmi27a1-66a124b6238499cdd"));
        assert!(!is_valid_edid_hash("xmi27a1_66a124b6238499cd"));
        assert!(!is_valid_edid_hash("xmi27a-66a124b6238499cd0"));
        assert!(!is_valid_edid_hash(""));
    }
}
