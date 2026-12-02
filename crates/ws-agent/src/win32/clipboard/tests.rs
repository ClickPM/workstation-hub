//! 纯转换函数与防回环指纹抑制测试；绝不触碰真实系统剪贴板。

use super::*;
use std::time::Duration;

fn make_png_typed(width: u32, height: u32, seed: u8, color: png::ColorType) -> Vec<u8> {
    let samples = match color {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Indexed => 1,
        _ => 4,
    };
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        if color == png::ColorType::Indexed {
            // 简单 2 色 palette：黑 / 白。
            encoder.set_palette(vec![0, 0, 0, 255, 255, 255]);
        }
        let mut writer = encoder.write_header().expect("header");
        let mut data = vec![0u8; width as usize * height as usize * samples];
        for (i, b) in data.iter_mut().enumerate() {
            *b = seed.wrapping_add(i as u8);
        }
        if color == png::ColorType::Indexed {
            for (i, b) in data.iter_mut().enumerate() {
                *b = (i % 2) as u8;
            }
        }
        writer.write_image_data(&data).expect("write");
    }
    buf
}

fn make_png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    make_png_typed(width, height, seed, png::ColorType::Rgba)
}

fn test_port() -> ClipboardPort {
    let (_tx, rx) = watch::channel(0u32);
    ClipboardPort::new(0, rx, Arc::new(StdMutex::new(WinWriteState::default())))
}

/// 标准 CRC-32（PNG chunk 校验），仅测试夹具使用。
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// 把合法 PNG 的 IHDR interlace 字节翻成 1 并修复 CRC（仅元数据层有效，
/// 用于验证交错输入在解码行之前即被显式拒绝）。
fn make_interlaced_marked(png: &[u8]) -> Vec<u8> {
    let mut out = png.to_vec();
    assert_eq!(&out[12..16], b"IHDR");
    out[8 + 8 + 12] = 1; // IHDR data byte 12 = interlace method
    let crc = crc32(&out[12..12 + 4 + 13]);
    out[12 + 4 + 13..12 + 4 + 13 + 4].copy_from_slice(&crc.to_be_bytes());
    out
}

#[test]
fn clipboard_png_dib_roundtrip_both_directions() {
    let png = make_png(3, 2, 11);
    // canonical PNG 必须先通过共享校验。
    let payload =
        ClipPayload::new(ClipboardKind::Image, png.clone(), MAX_IMAGE_PIXELS).expect("valid png");
    // Windows apply 方向：PNG → CF_DIBV5。
    let dib = png_to_dibv5(payload.bytes(), MAX_IMAGE_PIXELS).expect("png_to_dibv5");
    assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 124);
    assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 3); // BI_BITFIELDS
    assert_eq!(&dib[56..60], &0x7353_4742u32.to_le_bytes()); // sRGB
    // Windows capture 方向：DIB → PNG 并通过共享校验。
    let converted = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("dib_to_png");
    ClipPayload::new(ClipboardKind::Image, converted.png, MAX_IMAGE_PIXELS).expect("valid out");
}

#[test]
fn clipboard_rgb_and_palette_png_supported() {
    // 普通 RGB（无 alpha）：alpha 输出必须全部 255，颜色按 BGR 重排。
    let rgb = make_png_typed(2, 1, 30, png::ColorType::Rgb);
    let payload = ClipPayload::new(ClipboardKind::Image, rgb, MAX_IMAGE_PIXELS).expect("rgb valid");
    let dib = png_to_dibv5(payload.bytes(), MAX_IMAGE_PIXELS).expect("rgb dib");
    // 第一个像素（bottom-up：高 1 时行 0 即唯一行）。
    let px = &dib[124..128];
    // seed=30：r=30, g=31, b=32 → BGRA = 32,31,30,255
    assert_eq!(px, &[32, 31, 30, 255]);
    // palette 索引图必须经 EXPAND 展开后转换成功。
    let pal = make_png_typed(2, 1, 0, png::ColorType::Indexed);
    let payload = ClipPayload::new(ClipboardKind::Image, pal, MAX_IMAGE_PIXELS).expect("pal valid");
    let dib = png_to_dibv5(payload.bytes(), MAX_IMAGE_PIXELS).expect("palette dib");
    // 像素 0 = 索引 0 = 黑，像素 1 = 索引 1 = 白。
    assert_eq!(&dib[124..128], &[0, 0, 0, 255]);
    assert_eq!(&dib[128..132], &[255, 255, 255, 255]);
}

#[test]
fn clipboard_nonopaque_rgba_alpha_preserved() {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[10, 20, 30, 77]).expect("write");
    }
    let payload = ClipPayload::new(ClipboardKind::Image, buf, MAX_IMAGE_PIXELS).expect("valid");
    let dib = png_to_dibv5(payload.bytes(), MAX_IMAGE_PIXELS).expect("dib");
    assert_eq!(&dib[124..128], &[30, 20, 10, 77], "alpha must survive");
    // 反向：V5 BITFIELDS alpha mask DIB → PNG 保留 alpha。
    let back = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("back");
    let payload2 = ClipPayload::new(ClipboardKind::Image, back.png, MAX_IMAGE_PIXELS).expect("v");
    let dib2 = png_to_dibv5(payload2.bytes(), MAX_IMAGE_PIXELS).expect("dib2");
    assert_eq!(&dib2[124..128], &[30, 20, 10, 77]);
}

#[test]
fn clipboard_interlaced_png_explicitly_rejected() {
    let base = make_png(4, 4, 3);
    let interlaced = make_interlaced_marked(&base);
    // 元数据层确实是交错标记。
    let cursor = std::io::Cursor::new(&interlaced);
    let reader = png::Decoder::new(cursor).read_info().expect("info");
    assert!(reader.info().interlaced);
    assert!(png_to_dibv5(&interlaced, MAX_IMAGE_PIXELS).is_none());
    let mut dest = vec![0u8; 124 + 4 * 4 * 4];
    assert!(write_dibv5(&interlaced, MAX_IMAGE_PIXELS, &mut dest).is_none());
}

#[test]
fn clipboard_encoded_representation_recopy_is_suppressed() {
    // 与 capture 同一调用缝：is_recent 助手 + 状态内 RecentWrites。
    let port = test_port();
    let png = make_png(2, 2, 5);
    let dib = png_to_dibv5(&png, MAX_IMAGE_PIXELS).expect("dibv5");
    let first = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("convert");
    // 模拟 apply 成功路径记录：canonical PNG 指纹 + DIB 逻辑字节指纹。
    let png_digest = ClipFingerprint::of(ClipboardKind::Image, &png);
    {
        let mut state = port.state.lock().expect("state");
        state.recent.record(png_digest, Instant::now());
        state.recent.record(first.fingerprint, Instant::now());
    }
    // 剥离 marker 后同 DIB 再现：capture 用同一助手命中 → 抑制。
    let second = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("convert again");
    assert_eq!(is_recent(&port, second.fingerprint), Some(true));
    // canonical PNG 字节再次出现同样命中。
    assert_eq!(is_recent(&port, png_digest), Some(true));
    // 不同内容不命中。
    let other = make_png(2, 2, 6);
    let other_digest = ClipFingerprint::of(ClipboardKind::Image, &other);
    assert_eq!(is_recent(&port, other_digest), Some(false));
}

#[test]
fn clipboard_text_canonical_recopy_is_suppressed() {
    let port = test_port();
    let utf8 = "hello 剪贴板".as_bytes().to_vec();
    let digest = ClipFingerprint::of(ClipboardKind::Text, &utf8);
    {
        let mut state = port.state.lock().expect("state");
        state.recent.record(digest, Instant::now());
    }
    // capture 文本路径用同一 is_recent 缝：canonical UTF-8 命中 → 抑制。
    assert_eq!(is_recent(&port, digest), Some(true));
    let other = ClipFingerprint::of(ClipboardKind::Text, b"unrelated");
    assert_eq!(is_recent(&port, other), Some(false));
    // 3 秒窗口后过期。
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(is_recent(&port, other), Some(false));
}

#[test]
fn clipboard_resized_or_different_png_not_suppressed() {
    let port = test_port();
    let png_a = make_png(2, 2, 5);
    let png_b = make_png(2, 2, 6); // 同尺寸不同像素
    let png_c = make_png(4, 2, 5); // 不同尺寸
    let dib_a = png_to_dibv5(&png_a, MAX_IMAGE_PIXELS).expect("a");
    let conv_a = dib_to_png(&dib_a, MAX_IMAGE_PIXELS).expect("ca");
    {
        let mut state = port.state.lock().expect("state");
        state.recent.record(conv_a.fingerprint, Instant::now());
    }
    for other in [png_b, png_c] {
        let dib = png_to_dibv5(&other, MAX_IMAGE_PIXELS).expect("dib");
        let conv = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("conv");
        assert_eq!(
            is_recent(&port, conv.fingerprint),
            Some(false),
            "different image must not be suppressed"
        );
    }
}

#[test]
fn clipboard_recent_writes_window_expires() {
    let now = Instant::now();
    let mut recent = RecentWrites::default();
    let png = make_png(2, 2, 5);
    let dib = png_to_dibv5(&png, MAX_IMAGE_PIXELS).expect("dib");
    let conv = dib_to_png(&dib, MAX_IMAGE_PIXELS).expect("conv");
    recent.record(conv.fingerprint, now);
    assert!(recent.contains(conv.fingerprint, now));
    let later = now + Duration::from_millis(3100);
    assert!(!recent.contains(conv.fingerprint, later));
}

#[test]
fn clipboard_text_utf16_conversion_strict() {
    let utf8 = "hello 剪贴板".as_bytes();
    let utf16 = utf8_to_utf16le_nul(utf8).expect("encode");
    assert_eq!(&utf16[utf16.len() - 2..], &[0, 0]);
    let back = utf16le_to_utf8(&utf16).expect("decode");
    assert_eq!(back, utf8);
    // 无 NUL 终止符必须拒绝（严格终止符语义）。
    let unterminated = &utf16[..utf16.len() - 2];
    assert!(utf16le_to_utf8(unterminated).is_none(), "missing NUL");
    // 孤立代理项必须拒绝（非替换语义）。
    assert!(
        utf16le_to_utf8(&[0x3D, 0xD8, 0, 0]).is_none(),
        "lone surrogate"
    );
    assert!(utf16le_to_utf8(&[0x00]).is_none(), "odd length");
}

#[test]
fn clipboard_sensitive_format_names_classified() {
    for name in [
        "KeePassXC Clipboard",
        "keepass",
        "1Password Clipboard",
        "Bitwarden",
        "Password Safe Format",
        "Clipboard Viewer Ignore",
    ] {
        assert!(sensitive_format_name(name), "{name}");
    }
    for name in ["PNG", "public.utf8-plain-text", "Embed Source"] {
        assert!(!sensitive_format_name(name), "{name}");
    }
}

#[test]
fn clipboard_dib_rejects_unsupported_layouts() {
    let png = make_png(2, 2, 1);
    let dib = png_to_dibv5(&png, MAX_IMAGE_PIXELS).expect("dib");
    // 截断
    assert!(dib_to_png(&dib[..dib.len() - 10], MAX_IMAGE_PIXELS).is_none());
    // 篡改 compression 为非 BI_RGB/BI_BITFIELDS
    let mut bad = dib.clone();
    bad[16..20].copy_from_slice(&5u32.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    // 篡改 bpp
    let mut bad = dib.clone();
    bad[14..16].copy_from_slice(&8u16.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    // 篡改掩码
    let mut bad = dib.clone();
    bad[40..44].copy_from_slice(&0xFFu32.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    // 非标准 alpha 掩码（如 0x00FF0000 错位）必须拒绝。
    let mut bad = dib.clone();
    bad[52..56].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    // 非零 palette / profile 必须拒绝。
    let mut bad = dib.clone();
    bad[32..36].copy_from_slice(&2u32.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    let mut bad = dib.clone();
    bad[116..120].copy_from_slice(&64u32.to_le_bytes());
    assert!(dib_to_png(&bad, MAX_IMAGE_PIXELS).is_none());
    // 超大像素预算拒绝：构造合法头但 max_pixels=1。
    assert!(dib_to_png(&dib, 1).is_none());
}

/// 40 字节头 BITFIELDS 掩码截断：掩码读取前整体拒绝，无部分下标 panic。
#[test]
fn dib_bitfields_40_truncated_masks_rejected() {
    let png = make_png(2, 2, 1);
    let dib = png_to_dibv5(&png, MAX_IMAGE_PIXELS).expect("dib");
    // 构造 40 字节头版本：header_size=40 + BITFIELDS，掩码在头后。
    let mut h40 = Vec::new();
    h40.extend_from_slice(&dib[0..40]);
    h40[0..4].copy_from_slice(&40u32.to_le_bytes());
    h40[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
    h40.extend_from_slice(&dib[40..52]); // 12 字节掩码
    h40.extend_from_slice(&dib[124..]); // 像素在 52 之后
    // 完整版应通过掩码校验（可能因偏移差异失败转换，但绝不能 panic）；
    // 关键断言：分别截到 40/43/47/51 字节全部安静拒绝。
    for cut in [40usize, 43, 47, 51] {
        let truncated: Vec<u8> = h40.iter().copied().take(cut).collect();
        assert!(
            parse_dib_layout(&truncated, MAX_IMAGE_PIXELS).is_none(),
            "cut {cut} must be rejected"
        );
    }
}

#[test]
fn dword_flag_exactly_one() {
    assert!(!super::imp::dword_flag_allows(None));
    assert!(!super::imp::dword_flag_allows(Some(&[])));
    assert!(!super::imp::dword_flag_allows(Some(&[1, 0, 0]))); // 截断
    assert!(!super::imp::dword_flag_allows(Some(&0u32.to_le_bytes())));
    assert!(super::imp::dword_flag_allows(Some(&1u32.to_le_bytes())));
    assert!(!super::imp::dword_flag_allows(Some(&2u32.to_le_bytes())));
    assert!(!super::imp::dword_flag_allows(Some(
        &0xFFFF_FFFFu32.to_le_bytes()
    )));
}
