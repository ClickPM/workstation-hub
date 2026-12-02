//! Sunshine 日志的纯文本解析器。

use std::io;
use std::path::Path;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackend {
    Sck,
    AvFoundation,
    Kms,
    NvFbc,
    Wayland,
    X11,
    Portal,
    KWin,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmError {
    NotStarted,
    NoSelection,
    OtherSelected(u32),
    NotEnumerated,
    CaptureFailed,
}

/// 最后一次启动以来的日志切片。
pub fn current_run(log: &str) -> &str {
    if let Some(pos) = log
        .rmatch_indices("Sunshine version:")
        .next()
        .map(|(p, _)| p)
    {
        let start = log[..pos].rfind('\n').map(|p| p + 1).unwrap_or(0);
        &log[start..]
    } else {
        log
    }
}

/// 单次日志读取的字节上限。
pub const LOG_READ_CAP: u64 = 1 << 20;

/// 读取日志文件末尾一段并截取当前一次启动；被截断且末尾看不到启动标记时为 None。
pub fn read_current_run(path: &Path) -> io::Result<Option<String>> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let truncated = len > LOG_READ_CAP;
    let start = len.saturating_sub(LOG_READ_CAP);
    file.seek(SeekFrom::Start(start))?;
    read_tail_capped(file, truncated, LOG_READ_CAP)
}

fn read_tail_capped<R: io::Read>(
    reader: R,
    truncated: bool,
    cap: u64,
) -> io::Result<Option<String>> {
    use std::io::Read as _;
    let mut buf = Vec::new();
    reader.take(cap).read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        // 窗口从半个字节序列开始：丢掉第一行残段。
        if let Some(pos) = text.find('\n') {
            text = text.split_off(pos + 1);
        } else {
            text.clear();
        }
    }
    let run = current_run(&text);
    if !run.contains("Sunshine version:") {
        return Ok(None);
    }
    Ok(Some(run.to_owned()))
}

/// 当前运行日志里的 Sunshine version 字段。
pub fn version(run: &str) -> Option<&str> {
    let line = run.lines().find(|l| l.contains("Sunshine version:"))?;
    line.split("Sunshine version:")
        .nth(1)?
        .split_whitespace()
        .next()
}

/// 是否已经出现 `Starting main loop`。
pub fn startup_complete(run: &str) -> bool {
    run.lines().any(|l| l.contains("Starting main loop"))
}

/// 当前运行中 `config: 'key' = value` 的值。
pub fn configured_value<'a>(run: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("config: '{key}' = ");
    for line in run.lines() {
        if let Some(pos) = line.find(&needle) {
            return Some(line[pos + needle.len()..].trim());
        }
    }
    None
}

/// 已发现的编码器，格式如 `HEVC: hevc_vt [videotoolbox]`。
pub fn found_encoders(run: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in run.lines() {
        if let Some(pos) = line.find("Found H.264 encoder: ") {
            out.push(format!(
                "H.264: {}",
                line[pos + "Found H.264 encoder: ".len()..].trim()
            ));
        } else if let Some(pos) = line.find("Found HEVC encoder: ") {
            out.push(format!(
                "HEVC: {}",
                line[pos + "Found HEVC encoder: ".len()..].trim()
            ));
        }
    }
    out
}

/// 捕获后端。macOS 的 AVFoundation 回退行优先；无回退时钉版 Sunshine 默认 SCK。
pub fn capture_backend(run: &str) -> CaptureBackend {
    if run.contains("Screencasting with KMS") {
        return CaptureBackend::Kms;
    }
    if run.contains("Screencasting with NvFBC") {
        return CaptureBackend::NvFbc;
    }
    if run.contains("Screencasting with Wayland's protocol") {
        return CaptureBackend::Wayland;
    }
    if run.contains("Screencasting with X11") {
        return CaptureBackend::X11;
    }
    if run.contains("Screencasting with XDG portal") {
        return CaptureBackend::Portal;
    }
    if run.contains("Screencasting with KWin ScreenCast") {
        return CaptureBackend::KWin;
    }
    if run.contains("SCCapture stream failed to start; using AVFoundation for this display")
        || run.contains("reinitializing capture on AVFoundation")
    {
        return CaptureBackend::AvFoundation;
    }
    if cfg!(target_os = "macos") {
        CaptureBackend::Sck
    } else {
        CaptureBackend::Unknown
    }
}

fn active_sessions_from_line(line: &str) -> Option<u32> {
    let pos = line.find("active sessions: ")?;
    let rest = &line[pos + "active sessions: ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// 最近一次 `active sessions: N` 减去其后 CLIENT DISCONNECTED 数量，下限 0。
pub fn active_sessions(run: &str) -> u32 {
    let mut current = 0u32;
    let mut disconnects = 0u32;
    for line in run.lines() {
        if let Some(n) = active_sessions_from_line(line) {
            current = n;
            disconnects = 0;
        } else if line.contains("CLIENT DISCONNECTED") {
            disconnects = disconnects.saturating_add(1);
        }
    }
    current.saturating_sub(disconnects)
}

/// `Currently available display devices:` 后 JSON 数组中的 display_name 列表（取最后一次枚举）。
pub fn available_display_names(run: &str) -> Vec<String> {
    let mut lines = run.lines();
    let mut latest = Vec::new();
    while let Some(line) = lines.next() {
        if !line.contains("Currently available display devices:") {
            continue;
        }
        let mut json = String::new();
        let mut started = false;
        for line in lines.by_ref() {
            let trimmed = line.trim();
            if !started {
                if trimmed == "[" {
                    started = true;
                    json.push_str(trimmed);
                }
                continue;
            }
            json.push_str(trimmed);
            if trimmed == "]" {
                break;
            }
        }
        if !started {
            continue;
        }
        let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&json) else {
            continue;
        };
        latest = items
            .iter()
            .filter_map(|item| {
                item.get("display_name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
    }
    latest
}

fn parse_selected_display_line(line: &str) -> Option<u32> {
    const NEEDLE: &str = "Configuring selected display (";
    let pos = line.find(NEEDLE)?;
    let rest = &line[pos + NEEDLE.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// 所有 `Configuring selected display (N) to stream` 选择。
pub fn selected_displays(run: &str) -> Vec<u32> {
    run.lines()
        .filter_map(parse_selected_display_line)
        .collect()
}

struct LastSelection<'a> {
    id: u32,
    after: &'a str,
    prev: Option<(u32, &'a str)>,
}

/// 最近一次 `Configuring selected display (N) to stream` 选择及其之后的日志切片，
/// 以及（若存在）前一次选择的编号与两次选择之间的日志切片。
fn last_selected_display(run: &str) -> Option<LastSelection<'_>> {
    let mut offset = 0usize;
    let mut prev: Option<(u32, usize)> = None;
    let mut latest: Option<(u32, usize, usize)> = None;
    for chunk in run.split_inclusive('\n') {
        let line_start = offset;
        let line = chunk.trim_end_matches(['\r', '\n']);
        offset += chunk.len();
        if let Some(id) = parse_selected_display_line(line) {
            if let Some((prev_id, _, prev_end)) = latest {
                prev = Some((prev_id, prev_end));
            }
            latest = Some((id, line_start, offset));
        }
    }
    let (id, last_start, last_end) = latest?;
    let prev = prev.map(|(prev_id, prev_end)| (prev_id, &run[prev_end..last_start]));
    Some(LastSelection {
        id,
        after: &run[last_end..],
        prev,
    })
}

fn has_capture_failure(run: &str) -> bool {
    run.contains("SCCapture setup failed, trying AVFoundation...")
        || run.contains("Video setup failed.")
        || run.contains("is not a valid macOS capture display id")
}

/// 按最近一次有效选择确认指定 display id：已枚举且该次选择之后无捕获失败。
pub fn confirm_selected_display(run: &str, id: u32) -> Result<(), ConfirmError> {
    if !startup_complete(run) {
        return Err(ConfirmError::NotStarted);
    }
    let Some(last) = last_selected_display(run) else {
        return Err(ConfirmError::NoSelection);
    };
    if last.id != id {
        return Err(ConfirmError::OtherSelected(last.id));
    }
    if !available_display_names(run)
        .iter()
        .any(|name| name == &id.to_string())
    {
        return Err(ConfirmError::NotEnumerated);
    }
    if has_capture_failure(last.after) {
        return Err(ConfirmError::CaptureFailed);
    }
    if last.after.trim().is_empty()
        && let Some((prev_id, between)) = last.prev
        && prev_id == id
        && has_capture_failure(between)
    {
        return Err(ConfirmError::CaptureFailed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "[2026-12-01 01:31:38.461]: Info: Sunshine version: 2026.1128.53041 commit: abc\n[2026-12-01 01:31:38.462]: Info: config: 'lan_encryption_mode' = 2\n[2026-12-01 01:31:38.463]: Info: config: 'wan_encryption_mode' = 2\n[2026-12-01 01:31:38.464]: Info: Currently available display devices:\n[\n  {\n    \"display_name\": \"3\"\n  },\n  {\n    \"display_name\": \"7\"\n  }\n]\n[2026-12-01 01:31:38.465]: Info: Found H.264 encoder: h264_vt [videotoolbox]\n[2026-12-01 01:31:38.466]: Info: Found HEVC encoder: hevc_vt [videotoolbox]\n[2026-12-01 01:31:38.467]: Info: Configuring selected display (3) to stream\n[2026-12-01 01:31:38.468]: Info: Starting main loop\n";

    #[test]
    fn current_run_uses_last_version_line() {
        let text = format!("old junk\n{RUN}{RUN}");
        let current = current_run(&text);
        assert_eq!(current.matches("Sunshine version:").count(), 1);
        assert_eq!(version(current), Some("2026.1128.53041"));
    }

    #[test]
    fn parses_config_encoders_and_startup() {
        assert!(startup_complete(RUN));
        assert_eq!(configured_value(RUN, "lan_encryption_mode"), Some("2"));
        assert_eq!(
            found_encoders(RUN),
            vec![
                "H.264: h264_vt [videotoolbox]",
                "HEVC: hevc_vt [videotoolbox]"
            ]
        );
    }

    #[test]
    fn parses_displays_and_confirms_selected() {
        assert_eq!(available_display_names(RUN), vec!["3", "7"]);
        assert_eq!(selected_displays(RUN), vec![3]);
        assert_eq!(confirm_selected_display(RUN, 3), Ok(()));
    }

    #[test]
    fn confirm_rejects_stale_not_enumerated_and_capture_failure() {
        let other = RUN.replace("display (3)", "display (7)");
        assert_eq!(
            confirm_selected_display(&other, 3),
            Err(ConfirmError::OtherSelected(7))
        );
        assert_eq!(
            confirm_selected_display(RUN, 9),
            Err(ConfirmError::OtherSelected(3))
        );
        let missing = RUN.replace("\"display_name\": \"3\"", "\"display_name\": \"8\"");
        assert_eq!(
            confirm_selected_display(&missing, 3),
            Err(ConfirmError::NotEnumerated)
        );
        let failed = format!("{RUN}[x]: Error: SCCapture setup failed, trying AVFoundation...\n");
        assert_eq!(
            confirm_selected_display(&failed, 3),
            Err(ConfirmError::CaptureFailed)
        );
        let invalid = format!("{RUN}[x]: Error: 3 is not a valid macOS capture display id\n");
        assert_eq!(
            confirm_selected_display(&invalid, 3),
            Err(ConfirmError::CaptureFailed)
        );
    }

    // (review-4 #3) 物理屏确认只按最近一次有效选择判断（E2 样式：先试 11、随后成功切回 3）。
    #[test]
    fn confirm_selected_display_uses_latest_selection() {
        let e2_fallback = "[2026-12-01 00:47:10.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
            [2026-12-01 00:47:10.001]: Info: Currently available display devices:\n\
            [\n  {\n    \"display_name\": \"3\"\n  }\n]\n\
            [2026-12-01 00:47:10.002]: Info: Starting main loop\n\
            [2026-12-01 00:47:16.100]: Info: Configuring selected display (11) to stream\n\
            [2026-12-01 00:47:17.100]: Info: Configuring selected display (11) to stream\n\
            [2026-12-01 00:47:23.753]: Info: Configuring selected display (3) to stream\n\
            [2026-12-01 00:47:23.800]: Info: SCCapture stream configured: 3840x2160 @ 60 fps\n";
        assert_eq!(
            confirm_selected_display(e2_fallback, 3),
            Ok(()),
            "latest selection is physical display 3 and must confirm without restart"
        );

        let moved_to_other = format!(
            "{e2_fallback}[2026-12-01 00:48:00.000]: Info: Configuring selected display (7) to stream\n"
        );
        assert_eq!(
            confirm_selected_display(&moved_to_other, 3),
            Err(ConfirmError::OtherSelected(7))
        );

        let latest_failed = format!(
            "{e2_fallback}[2026-12-01 00:48:05.000]: Error: SCCapture setup failed, trying AVFoundation...\n"
        );
        assert_eq!(
            confirm_selected_display(&latest_failed, 3),
            Err(ConfirmError::CaptureFailed)
        );
    }

    // (review-5 #2) 同屏「选择 → 捕获失败 → 再次选择」且重试尚无结果时必须返回未确认；
    // 再次选择后出现成功标记时仍应确认。
    #[test]
    fn same_display_retry_after_failure_stays_unconfirmed_until_result() {
        let retry_pending = "[2026-12-01 00:47:10.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
            [2026-12-01 00:47:10.001]: Info: Currently available display devices:\n\
            [\n  {\n    \"display_name\": \"3\"\n  }\n]\n\
            [2026-12-01 00:47:10.002]: Info: Starting main loop\n\
            [2026-12-01 00:47:16.100]: Info: Configuring selected display (3) to stream\n\
            [2026-12-01 00:47:16.200]: Error: Video setup failed.\n\
            [2026-12-01 00:47:17.100]: Info: Configuring selected display (3) to stream\n";
        assert_eq!(
            confirm_selected_display(retry_pending, 3),
            Err(ConfirmError::CaptureFailed),
            "same-display retry with empty tail after prior failure must stay unconfirmed"
        );

        let retry_succeeded = format!(
            "{retry_pending}[2026-12-01 00:47:17.200]: Info: SCCapture stream configured: 3840x2160 @ 60 fps\n"
        );
        assert_eq!(
            confirm_selected_display(&retry_succeeded, 3),
            Ok(()),
            "same-display retry with success marker after selection must confirm"
        );
    }

    #[test]
    fn confirm_not_started_and_no_selection() {
        assert_eq!(
            confirm_selected_display("", 3),
            Err(ConfirmError::NotStarted)
        );
        let no_selection = RUN.replace(
            "[2026-12-01 01:31:38.467]: Info: Configuring selected display (3) to stream\n",
            "",
        );
        assert_eq!(
            confirm_selected_display(&no_selection, 3),
            Err(ConfirmError::NoSelection)
        );
    }

    #[test]
    fn active_sessions_floor_and_disconnects_after_last_count() {
        let run = "[x] New streaming session started [active sessions: 2]\n[x] CLIENT DISCONNECTED\n[x] CLIENT DISCONNECTED\n[x] CLIENT DISCONNECTED\n";
        assert_eq!(active_sessions(run), 0);
        let run = "[x] CLIENT DISCONNECTED\n[x] New streaming session started [active sessions: 2]\n[x] CLIENT DISCONNECTED\n";
        assert_eq!(active_sessions(run), 1);
    }

    fn write_log(dir: &tempfile::TempDir, text: &str) -> std::path::PathBuf {
        let path = dir.path().join("sunshine.log");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn read_current_run_truncated_without_marker_is_none() {
        let dir = tempfile::tempdir().unwrap();
        // 标记只在文件开头，末尾 1 MiB 窗口内看不到 → 运行未知。
        let mut text =
            String::from("[a]: Info: Sunshine version: 1.0\n[a]: Info: Starting main loop\n");
        while text.len() < (LOG_READ_CAP as usize) + 4096 {
            text.push_str("[x]: Info: noise noise noise noise noise noise noise noise\n");
        }
        let path = write_log(&dir, &text);
        assert_eq!(read_current_run(&path).unwrap(), None);
    }

    #[test]
    fn read_current_run_marker_in_tail_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut text = String::new();
        while text.len() < (LOG_READ_CAP as usize) + 2048 {
            text.push_str("[x]: Info: noise noise noise noise noise noise noise noise\n");
        }
        text.push_str(
            "[b]: Info: Sunshine version: 2.0\n[b]: Info: Starting main loop\n[b]: Info: tail\n",
        );
        let path = write_log(&dir, &text);
        let run = read_current_run(&path).unwrap().expect("run must be known");
        assert!(run.starts_with("[b]: Info: Sunshine version: 2.0"));
        assert_eq!(version(&run), Some("2.0"));
        assert!(
            run.len() <= LOG_READ_CAP as usize,
            "len {} > cap",
            run.len()
        );
    }

    #[test]
    fn read_current_run_small_file_reads_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(&dir, RUN);
        let run = read_current_run(&path).unwrap().expect("run");
        assert_eq!(version(&run), Some("2026.1128.53041"));
    }

    #[test]
    fn read_current_run_missing_file_is_err() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_current_run(&dir.path().join("nope.log")).is_err());
    }

    // (review-2 #12) 定位后继续追加超过 cap 的字节时，单次读取仍受 cap 上限约束。
    #[test]
    fn read_tail_capped_bounds_bytes_appended_after_seek() {
        let cap: u64 = 1024;
        let mut growing = String::from("[b]: Info: Sunshine version: 2.0\n");
        while growing.len() < (cap as usize) + 2048 {
            growing.push_str("[b]: Info: appended after metadata len\n");
        }
        let cursor = io::Cursor::new(growing.into_bytes());
        let run = read_tail_capped(cursor, false, cap)
            .unwrap()
            .expect("marker is at start");
        assert!(
            run.len() <= cap as usize,
            "read must not exceed cap {cap}, got {}",
            run.len()
        );
    }

    // (自查 Cat-5) 小于 1 MiB 但缺少启动标记的日志也必须返回 None（无法确认），不得当成确认不符。
    #[test]
    fn read_current_run_small_file_without_marker_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(&dir, "[x]: Info: runtime line without startup header\n");
        assert_eq!(read_current_run(&path).unwrap(), None);
        let empty = write_log(&dir, "");
        assert_eq!(read_current_run(&empty).unwrap(), None);
    }

    #[test]
    fn capture_backends() {
        assert_eq!(
            capture_backend("[x] Screencasting with KMS\n"),
            CaptureBackend::Kms
        );
        assert_eq!(
            capture_backend("[x] Screencasting with NvFBC\n"),
            CaptureBackend::NvFbc
        );
        assert_eq!(
            capture_backend("[x] Screencasting with Wayland's protocol\n"),
            CaptureBackend::Wayland
        );
        assert_eq!(
            capture_backend("[x] Screencasting with X11\n"),
            CaptureBackend::X11
        );
        assert_eq!(
            capture_backend("[x] Screencasting with XDG portal\n"),
            CaptureBackend::Portal
        );
        assert_eq!(
            capture_backend("[x] Screencasting with KWin ScreenCast\n"),
            CaptureBackend::KWin
        );
        assert_eq!(
            capture_backend(
                "[x] SCCapture stream failed to start; using AVFoundation for this display\n"
            ),
            CaptureBackend::AvFoundation
        );
    }
}
