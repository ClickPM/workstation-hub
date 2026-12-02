//! Windows 崩溃诊断：panic hook + `SetUnhandledExceptionFilter` → `MiniDumpWriteDump`（规则 8 脱敏）。

use std::io;
use std::path::{Path, PathBuf};

/// 崩溃日志与 minidump 输出配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashConfig {
    /// minidump 输出目录。
    pub dump_dir: PathBuf,
    /// 脱敏后的 panic 日志文件路径。
    pub log_path: PathBuf,
}

/// 生成本次崩溃的 minidump 目标路径。
pub fn dump_file_path(dump_dir: &Path, pid: u32) -> PathBuf {
    dump_dir.join(format!("ws-agent-crash-{pid}.dmp"))
}

/// 对崩溃日志文本做隐私与密钥脱敏（规则 8）：
/// 擦除 PEM 私钥块、长十六进制串（≥32 位）、PIN / `pairing_id` / `password` / `token` 字段值。
pub fn sanitize_crash_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_pem_key = false;
    for line in text.lines() {
        if line.contains("BEGIN") && line.contains("PRIVATE KEY") {
            in_pem_key = true;
            out.push_str("[REDACTED_PEM_KEY]\n");
            continue;
        }
        if in_pem_key {
            if line.contains("END") && line.contains("PRIVATE KEY") {
                in_pem_key = false;
            }
            continue;
        }
        out.push_str(&sanitize_line(line));
        out.push('\n');
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

fn sanitize_line(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(after_key) = match_sensitive_kv(line, i) {
            result.push_str(&line[i..after_key]);
            result.push_str("[REDACTED]");
            i = skip_value(bytes, after_key);
            continue;
        }
        if bytes[i].is_ascii_hexdigit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i - start >= 32 {
                result.push_str("[REDACTED_HEX]");
            } else {
                result.push_str(&line[start..i]);
            }
            continue;
        }
        let ch = line[i..].chars().next().expect("valid utf8 boundary");
        result.push(ch);
        i += ch.len_utf8();
    }
    result
}

fn match_sensitive_kv(line: &str, start: usize) -> Option<usize> {
    const KEYS: &[&str] = &[
        "pairing_id",
        "password",
        "private_key",
        "secret",
        "token",
        "pin",
    ];
    let rest = &line[start..];
    for key in KEYS {
        if rest.len() > key.len() && rest[..key.len()].eq_ignore_ascii_case(key) {
            // 避免把普通单词中间的子串（如 "spinning"）误匹配为 "pin"。
            if start > 0 {
                let prev = line.as_bytes()[start - 1];
                if prev.is_ascii_alphanumeric() || prev == b'_' {
                    continue;
                }
            }
            let mut pos = start + key.len();
            let bytes = line.as_bytes();
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'"' | b'\'') {
                pos += 1;
            }
            if pos < bytes.len() && matches!(bytes[pos], b'=' | b':') {
                pos += 1;
                while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                    pos += 1;
                }
                return Some(pos);
            }
        }
    }
    None
}

fn skip_value(bytes: &[u8], mut pos: usize) -> usize {
    if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
        let quote = bytes[pos];
        pos += 1;
        while pos < bytes.len() && bytes[pos] != quote {
            pos += 1;
        }
        if pos < bytes.len() {
            pos += 1;
        }
        return pos;
    }
    while pos < bytes.len()
        && !bytes[pos].is_ascii_whitespace()
        && !matches!(bytes[pos], b',' | b';' | b')' | b'}' | b']')
    {
        pos += 1;
    }
    pos
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
    };
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION,
        MiniDumpNormal, MiniDumpWriteDump, SetUnhandledExceptionFilter,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows::core::PCWSTR;

    static DUMP_PATH_WIDE: OnceLock<Vec<u16>> = OnceLock::new();
    static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
    static CLIPBOARD_CONTENT_EXPOSED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    pub fn suppress_memory_dumps_for_clipboard() {
        CLIPBOARD_CONTENT_EXPOSED.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn clipboard_exposed() -> bool {
        CLIPBOARD_CONTENT_EXPOSED.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn unhandled_exception_filter(
        exception_pointers: *const EXCEPTION_POINTERS,
    ) -> i32 {
        if clipboard_exposed() {
            // 剪贴板正文曾进入进程内存：绝不写 minidump，避免正文随转储备持久化。
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if let Some(path_w) = DUMP_PATH_WIDE.get() {
            // SAFETY: `path_w` 是进程生命周期内有效的 NUL 结尾 UTF-16 路径。
            if let Ok(file_handle) = unsafe {
                CreateFileW(
                    PCWSTR::from_raw(path_w.as_ptr()),
                    GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    CREATE_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            } {
                // SAFETY: `GetCurrentThreadId` / `GetCurrentProcess` / `GetCurrentProcessId` 均无前置不变量。
                let tid = unsafe { GetCurrentThreadId() };
                // SAFETY: 同上，获取伪句柄与 PID。
                let proc_handle = unsafe { GetCurrentProcess() };
                // SAFETY: 同上。
                let pid = unsafe { GetCurrentProcessId() };
                let info = MINIDUMP_EXCEPTION_INFORMATION {
                    ThreadId: tid,
                    ExceptionPointers: exception_pointers.cast_mut(),
                    ClientPointers: false.into(),
                };
                // SAFETY: `file_handle` 为有效可写句柄，`info` 在调用期间有效。
                let _ = unsafe {
                    MiniDumpWriteDump(
                        proc_handle,
                        pid,
                        file_handle,
                        MiniDumpNormal,
                        Some(&info),
                        None,
                        None,
                    )
                };
                // SAFETY: `file_handle` 由上述 `CreateFileW` 返回且仅关闭一次。
                let _ = unsafe { CloseHandle(file_handle) };
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    pub fn install_crash_handlers(config: CrashConfig) -> io::Result<()> {
        std::fs::create_dir_all(&config.dump_dir)?;
        if let Some(parent) = config.log_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let dmp = dump_file_path(&config.dump_dir, std::process::id());
        let _ = DUMP_PATH_WIDE.set(wide_null(dmp.as_os_str()));
        let _ = LOG_PATH.set(config.log_path);

        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".into());
            if clipboard_exposed() {
                // 剪贴板正文曾进入进程：panic payload 可能携正文片段，
                // 只写静态消息与位置，绝不调用可能未脱敏的上游 hook，也不持久化 payload。
                let record =
                    format!("panic at {loc}: <payload suppressed after clipboard access>\n");
                if let Some(log_path) = LOG_PATH.get()
                    && let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log_path)
                {
                    let _ = f.write_all(record.as_bytes());
                    let _ = f.flush();
                }
                return;
            }
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".into()
            };
            let record = format!("panic at {loc}: {}\n", sanitize_crash_text(&payload));
            if let Some(log_path) = LOG_PATH.get()
                && let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log_path)
            {
                let _ = f.write_all(record.as_bytes());
                let _ = f.flush();
            }
            prev(info);
        }));

        // SAFETY: `unhandled_exception_filter` 符合 `LPTOP_LEVEL_EXCEPTION_FILTER` ABI 且只使用静态只读数据。
        unsafe {
            SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
        }
        Ok(())
    }
}

/// 剪贴板正文首次访问后调用：进程剩余生命周期内单调抑制 minidump 与未脱敏 panic payload。
///
/// 不改动任何 OS 级转储设置；仅影响本进程自身的 `MiniDumpWriteDump` 与 panic hook 行为。
pub fn suppress_memory_dumps_for_clipboard() {
    #[cfg(windows)]
    imp::suppress_memory_dumps_for_clipboard();
}

/// 安装脱敏 panic hook 与 Win32 未处理异常 minidump 过滤器。
pub fn install_crash_handlers(config: CrashConfig) -> io::Result<()> {
    #[cfg(windows)]
    {
        imp::install_crash_handlers(config)
    }
    #[cfg(not(windows))]
    {
        std::fs::create_dir_all(&config.dump_dir)?;
        if let Some(parent) = config.log_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_path_uses_pid_filename() {
        let p = dump_file_path(Path::new("C:/dumps"), 4242);
        assert_eq!(p, PathBuf::from("C:/dumps/ws-agent-crash-4242.dmp"));
    }

    #[test]
    fn sanitize_scrubs_secrets_and_preserves_location() {
        let raw = "panic at src/main.rs:42: pin=1234 pairing_id=\"deadbeef\" password: secret123 \
                   key=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n\
                   -----BEGIN PRIVATE KEY-----\n\
                   MC4CAQAwBQYDK2VwBCIEINotARealSecretKeyValue1234567890\n\
                   -----END PRIVATE KEY-----\n\
                   spinning ok";
        let clean = sanitize_crash_text(raw);
        assert!(clean.contains("src/main.rs:42"), "{clean}");
        assert!(clean.contains("spinning ok"), "{clean}");
        assert!(!clean.contains("1234"), "{clean}");
        assert!(!clean.contains("deadbeef"), "{clean}");
        assert!(!clean.contains("secret123"), "{clean}");
        assert!(
            !clean.contains("0123456789abcdef0123456789abcdef"),
            "{clean}"
        );
        assert!(!clean.contains("NotARealSecretKeyValue"), "{clean}");
        assert!(clean.contains("[REDACTED]"), "{clean}");
        assert!(clean.contains("[REDACTED_HEX]"), "{clean}");
        assert!(clean.contains("[REDACTED_PEM_KEY]"), "{clean}");
    }
}
