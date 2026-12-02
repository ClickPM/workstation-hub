//! Windows 零轮询配置目录监视器（`ReadDirectoryChangesW` + `OVERLAPPED` + 显式停止事件，规则 6 / 12）。
//!
//! 关键不变量：
//! 1. 空闲时调用 `WaitForMultipleObjects(..., INFINITE)` 在内核态休眠，零定时轮询唤醒（规则 12）。
//! 2. 约 150 ms 尾沿防抖合并同一文件的连续写/重命名突发事件。
//! 3. 自写抑制（`SelfWriteSuppressor`）：`ws-agent` 自身原子写回 `hosts.toml` 等文件时抑制重入重载，
//!    但若窗口期内外部写入了不同字节内容，仍会放行真实外部编辑事件。
//! 4. 关闭时先 `SetEvent(stop_event)`，在工作线程内 `CancelIoEx` + `GetOverlappedResult(..., true)`
//!    确保内核彻底释放缓冲区引用后再退出并 join，无悬挂指针或线程泄漏。

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::mpsc;

/// 默认事件防抖窗口（150 ms）。
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(150);
/// 默认自写抑制时间窗口（600 ms，需长于防抖窗口与 NTFS 通知投递延迟）。
pub const DEFAULT_SELF_WRITE_WINDOW: Duration = Duration::from_millis(600);
/// 监视事件有界通道默认容量（规则 12）。
pub const WATCH_CHANNEL_CAPACITY: usize = 64;

/// 目录监视错误。
#[derive(Debug, Error)]
pub enum WatchError {
    /// 目标目录无效或无法打开。
    #[error("invalid watch directory: {0}")]
    InvalidDir(PathBuf),
    /// 底层操作系统 I/O 错误。
    #[error("watch OS error: {0}")]
    Io(#[from] io::Error),
    /// Win32 API 错误。
    #[error("Win32 watch error: {0}")]
    Win32(String),
    /// 非 Windows 平台不可用。
    #[error("Win32 directory watcher is only available on Windows")]
    UnsupportedPlatform,
}

/// 经防抖与自写抑制过滤后的外部文件变更事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchEvent {
    /// 触发变更的文件名（按注册表规范名返回）。
    pub file_name: String,
    /// 完整文件路径。
    pub path: PathBuf,
}

#[derive(Default)]
struct SuppressEntry {
    active_writers: usize,
    suppress_until: Option<Instant>,
    expected_bytes: Option<Vec<u8>>,
}

/// 跨线程共享的自写抑制器；与 `ConfigDirWatcher` 配合区分 agent 自身原子写与外部编辑器修改。
#[derive(Clone)]
pub struct SelfWriteSuppressor {
    window: Duration,
    inner: Arc<StdMutex<HashMap<String, SuppressEntry>>>,
}

impl Default for SelfWriteSuppressor {
    fn default() -> Self {
        Self::new(DEFAULT_SELF_WRITE_WINDOW)
    }
}

impl SelfWriteSuppressor {
    /// 创建自写抑制器。
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            inner: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    /// 开始一次自写操作；返回的守卫在释放后继续保持 `window` 抑制期。
    ///
    /// 若传入 `written_bytes`，抑制期内监视器会比对磁盘实际字节：
    /// 相同则确认是自写并抑制，不同则视为真实外部修改并放行。
    pub fn begin(&self, file_name: &str, written_bytes: Option<Vec<u8>>) -> SelfWriteGuard {
        let key = file_name.to_ascii_lowercase();
        let mut map = self.inner.lock().expect("self write suppressor");
        let entry = map.entry(key.clone()).or_default();
        entry.active_writers += 1;
        entry.expected_bytes = written_bytes;
        SelfWriteGuard {
            suppressor: self.clone(),
            key,
        }
    }

    /// 一次性登记某文件刚刚完成自写。
    pub fn mark_written(&self, file_name: &str, written_bytes: Option<Vec<u8>>) {
        let key = file_name.to_ascii_lowercase();
        let mut map = self.inner.lock().expect("self write suppressor");
        let entry = map.entry(key).or_default();
        entry.suppress_until = Some(Instant::now() + self.window);
        entry.expected_bytes = written_bytes;
    }

    /// 判断某文件的变更通知是否应作为自写事件被抑制。
    pub fn should_suppress(&self, file_name: &str, path: &Path, now: Instant) -> bool {
        let key = file_name.to_ascii_lowercase();
        let snapshot = {
            let map = self.inner.lock().expect("self write suppressor");
            let Some(entry) = map.get(&key) else {
                return false;
            };
            if entry.active_writers > 0 {
                return true;
            }
            match entry.suppress_until {
                Some(until) if now <= until => entry.expected_bytes.clone(),
                _ => return false,
            }
        };
        match snapshot {
            Some(expected) => match std::fs::read(path) {
                Ok(actual) => actual == expected,
                // 原子重命名瞬间若目标短暂不可读，保守按自写中处理；若外部删除，随后还会收到独立事件。
                Err(_) => true,
            },
            None => true,
        }
    }
}

/// 自写抑制 RAII 守卫；在写盘完成并 drop 时开启抑制余韵窗口。
pub struct SelfWriteGuard {
    suppressor: SelfWriteSuppressor,
    key: String,
}

impl Drop for SelfWriteGuard {
    fn drop(&mut self) {
        let mut map = self.suppressor.inner.lock().expect("self write suppressor");
        if let Some(entry) = map.get_mut(&self.key) {
            entry.active_writers = entry.active_writers.saturating_sub(1);
            entry.suppress_until = Some(Instant::now() + self.suppressor.window);
        }
    }
}

/// 目录监视器配置。
#[derive(Clone)]
pub struct WatchConfig {
    /// 被监视的目录（必须存在；若不存在则在启动时尝试创建）。
    pub dir: PathBuf,
    /// 需要关注的文件名列表（大小写不敏感匹配）；空列表表示关注所有非临时文件。
    pub file_names: Vec<String>,
    /// 防抖窗口（默认 150 ms）。
    pub debounce: Duration,
    /// 有界事件通道容量（默认 64）。
    pub channel_capacity: usize,
    /// 自写抑制器。
    pub suppressor: SelfWriteSuppressor,
}

impl WatchConfig {
    /// 构造默认防抖与容量的监视配置。
    pub fn new(dir: PathBuf, file_names: Vec<String>) -> Self {
        Self {
            dir,
            file_names,
            debounce: DEFAULT_DEBOUNCE,
            channel_capacity: WATCH_CHANNEL_CAPACITY,
            suppressor: SelfWriteSuppressor::default(),
        }
    }
}

/// 从 `ReadDirectoryChangesW` 返回的原始字节流中安全解析变更文件名列表。
///
/// 按 4 字节对齐与边界检查逐步扫描，避免任何未对齐引用或越界读。
pub fn parse_notify_buffer(buf: &[u8]) -> Vec<String> {
    // FILE_NOTIFY_INFORMATION 布局：
    //   0..4:  NextEntryOffset: u32
    //   4..8:  Action: u32
    //   8..12: FileNameLength: u32（字节数）
    //   12.. : FileName: [u16]
    const HEADER_LEN: usize = 12;
    let mut names = Vec::new();
    let mut offset = 0usize;
    while offset + HEADER_LEN <= buf.len() {
        let next_offset = u32::from_le_bytes(
            buf[offset..offset + 4]
                .try_into()
                .expect("4-byte NextEntryOffset"),
        ) as usize;
        let name_len_bytes = u32::from_le_bytes(
            buf[offset + 8..offset + 12]
                .try_into()
                .expect("4-byte FileNameLength"),
        ) as usize;
        let name_start = offset + HEADER_LEN;
        let Some(name_end) = name_start.checked_add(name_len_bytes) else {
            break;
        };
        if name_end <= buf.len() && name_len_bytes.is_multiple_of(2) {
            let mut units = Vec::with_capacity(name_len_bytes / 2);
            let (chunks, _) = buf[name_start..name_end].as_chunks::<2>();
            for chunk in chunks {
                units.push(u16::from_le_bytes(*chunk));
            }
            let raw = String::from_utf16_lossy(&units);
            if !raw.is_empty() {
                names.push(raw);
            }
        }
        if next_offset == 0 {
            break;
        }
        let Some(next) = offset.checked_add(next_offset) else {
            break;
        };
        if next <= offset || next > buf.len() {
            break;
        }
        offset = next;
    }
    names
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    fn is_temp_or_backup(lower_name: &str) -> bool {
        lower_name.contains(".tmp.")
            || lower_name.contains(".rollback.")
            || lower_name.ends_with(".bak")
    }
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
    };
    use windows::core::PCWSTR;

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    struct OwnedWinHandle(HANDLE);

    // SAFETY: Win32 事件/目录句柄为内核对象句柄，可在线程间安全转移与关闭。
    unsafe impl Send for OwnedWinHandle {}

    impl OwnedWinHandle {
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` 由本模块创建/打开，只关闭一次。
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct SendHandle(HANDLE);
    // SAFETY: Win32 手动重置事件句柄支持跨线程调用 `SetEvent`。
    unsafe impl Send for SendHandle {}
    // SAFETY: Win32 事件句柄的 `SetEvent` 是线程安全内核调用。
    unsafe impl Sync for SendHandle {}

    fn issue_read(
        dir_handle: HANDLE,
        buf: &mut [u8],
        overlapped: &mut OVERLAPPED,
    ) -> Result<(), io::Error> {
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_CREATION;
        // SAFETY: `dir_handle` 已用 `FILE_FLAG_OVERLAPPED` 打开；`buf` 与 `overlapped`
        // 在本次异步 I/O 完成或 `CancelIoEx` + `GetOverlappedResult(..., true)` 结束前一直有效且不移动。
        let res = unsafe {
            ReadDirectoryChangesW(
                dir_handle,
                buf.as_mut_ptr().cast(),
                u32::try_from(buf.len()).expect("buffer length fits u32"),
                false,
                filter,
                None,
                Some(overlapped),
                None,
            )
        };
        match res {
            Ok(()) => Ok(()),
            Err(_) => {
                let err = io::Error::last_os_error();
                if err.raw_os_error().map(|c| c as u32) == Some(ERROR_IO_PENDING.0) {
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    fn cancel_and_drain_io(dir_handle: HANDLE, overlapped: &mut OVERLAPPED) {
        // SAFETY: `dir_handle` 与 `overlapped` 仍有效；先取消异步读再同步等待内核结束对缓冲区的写入。
        let _ = unsafe { CancelIoEx(dir_handle, Some(overlapped)) };
        let mut transferred = 0u32;
        // SAFETY: `overlapped` 为同一异步请求的结构体，等待其彻底完成以保证 `buf` 安全释放。
        let _ = unsafe { GetOverlappedResult(dir_handle, overlapped, &mut transferred, true) };
    }

    pub struct ConfigDirWatcher {
        stop_event: Option<OwnedWinHandle>,
        suppressor: SelfWriteSuppressor,
        thread: Option<JoinHandle<()>>,
    }

    impl ConfigDirWatcher {
        pub fn start(cfg: WatchConfig) -> Result<(Self, mpsc::Receiver<WatchEvent>), WatchError> {
            std::fs::create_dir_all(&cfg.dir)?;
            let dir_w = wide_null(cfg.dir.as_os_str());
            // SAFETY: `dir_w` 为合法 NUL 结尾 UTF-16 路径；打开目录句柄由 `OwnedWinHandle` 持有。
            let dir_handle = unsafe {
                CreateFileW(
                    PCWSTR::from_raw(dir_w.as_ptr()),
                    FILE_LIST_DIRECTORY.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                    None,
                )
            }
            .map_err(|_| WatchError::Io(io::Error::last_os_error()))?;
            if dir_handle == INVALID_HANDLE_VALUE {
                return Err(WatchError::InvalidDir(cfg.dir));
            }
            let dir_guard = OwnedWinHandle(dir_handle);

            // SAFETY: 创建匿名手动重置事件用于优雅关闭通知。
            let stop_raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                .map_err(|e| WatchError::Win32(format!("CreateEventW(stop) failed: {e}")))?;
            let stop_guard = OwnedWinHandle(stop_raw);

            // SAFETY: 创建匿名手动重置事件用于 `OVERLAPPED.hEvent`。
            let io_raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                .map_err(|e| WatchError::Win32(format!("CreateEventW(io) failed: {e}")))?;
            let io_guard = OwnedWinHandle(io_raw);

            let (tx, rx) = mpsc::channel(cfg.channel_capacity.max(1));
            let suppressor = cfg.suppressor.clone();
            let stop_for_thread = SendHandle(stop_guard.raw());

            // 构造大小写不敏感 → 规范名映射。
            let canonical: HashMap<String, String> = cfg
                .file_names
                .iter()
                .map(|n| (n.to_ascii_lowercase(), n.clone()))
                .collect();
            let watched_all: HashSet<String> = canonical.values().cloned().collect();

            let thread = std::thread::Builder::new()
                .name("ws-agent-config-watch".into())
                .spawn(move || {
                    let _dir_guard = dir_guard;
                    let _io_guard = io_guard;
                    let stop_for_thread = stop_for_thread;
                    let dir_h = _dir_guard.raw();
                    let io_h = _io_guard.raw();
                    let stop_h = stop_for_thread.0;

                    // 4 字节对齐的 16 KiB 通知缓冲区（堆上固定地址，异步期间绝不重分配）。
                    let mut buf_words = vec![0u32; 4096];
                    let mut overlapped = OVERLAPPED {
                        hEvent: io_h,
                        ..Default::default()
                    };
                    let mut pending: HashMap<String, Instant> = HashMap::new();

                    // SAFETY: `buf_words` 为 4 字节对齐的连续内存，转为同生命周期字节切片供内核写入。
                    let buf_slice = unsafe {
                        std::slice::from_raw_parts_mut(
                            buf_words.as_mut_ptr().cast::<u8>(),
                            buf_words.len() * std::mem::size_of::<u32>(),
                        )
                    };
                    if issue_read(dir_h, buf_slice, &mut overlapped).is_err() {
                        return;
                    }

                    loop {
                        let timeout_ms = if let Some(earliest) = pending.values().copied().min() {
                            let rem = earliest.saturating_duration_since(Instant::now());
                            u32::try_from(rem.as_millis()).unwrap_or(u32::MAX)
                        } else {
                            INFINITE
                        };

                        let handles = [stop_h, io_h];
                        // SAFETY: `handles` 中的两个事件句柄在本循环结束并 join 之前均保持有效。
                        let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };

                        if wait == WAIT_OBJECT_0 {
                            cancel_and_drain_io(dir_h, &mut overlapped);
                            break;
                        } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
                            let mut transferred = 0u32;
                            // SAFETY: `io_h` 已置位，立即读取本次异步操作的结果字节数。
                            let res = unsafe {
                                GetOverlappedResult(dir_h, &overlapped, &mut transferred, false)
                            };
                            // SAFETY: 复位手动事件以备下一次 `ReadDirectoryChangesW`。
                            let _ = unsafe { ResetEvent(io_h) };

                            match res {
                                Ok(()) => {
                                    let now = Instant::now();
                                    let deadline = now + cfg.debounce;
                                    if transferred == 0 {
                                        // 内核缓冲区溢出：保守对全部关注文件排入一次防抖重载。
                                        for name in &watched_all {
                                            pending.insert(name.clone(), deadline);
                                        }
                                    } else {
                                        let len = (transferred as usize).min(buf_slice.len());
                                        for raw_name in parse_notify_buffer(&buf_slice[..len]) {
                                            let base = Path::new(&raw_name)
                                                .file_name()
                                                .map(|s| s.to_string_lossy().into_owned())
                                                .unwrap_or(raw_name);
                                            let lower = base.to_ascii_lowercase();
                                            if is_temp_or_backup(&lower) {
                                                continue;
                                            }
                                            if canonical.is_empty() {
                                                pending.insert(base, deadline);
                                            } else if let Some(canon) = canonical.get(&lower) {
                                                pending.insert(canon.clone(), deadline);
                                            }
                                        }
                                    }
                                }
                                Err(_) => {
                                    let err = io::Error::last_os_error();
                                    if err.raw_os_error().map(|c| c as u32)
                                        == Some(ERROR_OPERATION_ABORTED.0)
                                    {
                                        break;
                                    }
                                    break;
                                }
                            }

                            overlapped = OVERLAPPED {
                                hEvent: io_h,
                                ..Default::default()
                            };
                            if issue_read(dir_h, buf_slice, &mut overlapped).is_err() {
                                break;
                            }
                        } else if wait == WAIT_TIMEOUT {
                            let now = Instant::now();
                            let ready: Vec<String> = pending
                                .iter()
                                .filter(|(_, due)| **due <= now)
                                .map(|(name, _)| name.clone())
                                .collect();
                            for file_name in ready {
                                pending.remove(&file_name);
                                let path = cfg.dir.join(&file_name);
                                if !cfg.suppressor.should_suppress(&file_name, &path, now) {
                                    let _ = tx.try_send(WatchEvent { file_name, path });
                                }
                            }
                        } else {
                            cancel_and_drain_io(dir_h, &mut overlapped);
                            break;
                        }
                    }
                })?;

            Ok((
                Self {
                    stop_event: Some(stop_guard),
                    suppressor,
                    thread: Some(thread),
                },
                rx,
            ))
        }

        pub fn suppressor(&self) -> SelfWriteSuppressor {
            self.suppressor.clone()
        }

        pub fn shutdown(mut self) {
            self.stop_inner();
        }

        fn stop_inner(&mut self) {
            if let Some(ref ev) = self.stop_event {
                // SAFETY: `ev` 为有效的手动重置事件句柄，通知监视线程退出。
                let _ = unsafe { SetEvent(ev.raw()) };
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            // 线程已彻底退出后再关闭 `stop_event`，保证线程内绝不访问已关闭句柄。
            self.stop_event = None;
        }
    }

    impl Drop for ConfigDirWatcher {
        fn drop(&mut self) {
            self.stop_inner();
        }
    }
}

/// 零轮询 Windows 配置目录监视器。
#[cfg(windows)]
pub struct ConfigDirWatcher(imp::ConfigDirWatcher);

#[cfg(windows)]
impl ConfigDirWatcher {
    /// 启动目录监视器并返回有界事件接收端。
    pub fn start(cfg: WatchConfig) -> Result<(Self, mpsc::Receiver<WatchEvent>), WatchError> {
        let (inner, rx) = imp::ConfigDirWatcher::start(cfg)?;
        Ok((Self(inner), rx))
    }

    /// 返回关联的自写抑制器句柄。
    pub fn suppressor(&self) -> SelfWriteSuppressor {
        self.0.suppressor()
    }

    /// 优雅停止监视线程并等待退出（绝不挂起）。
    pub fn shutdown(self) {
        self.0.shutdown();
    }
}

/// 非 Windows 平台占位监视器。
#[cfg(not(windows))]
pub struct ConfigDirWatcher {
    suppressor: SelfWriteSuppressor,
}

#[cfg(not(windows))]
impl ConfigDirWatcher {
    /// 非 Windows 平台返回 `UnsupportedPlatform`。
    pub fn start(_cfg: WatchConfig) -> Result<(Self, mpsc::Receiver<WatchEvent>), WatchError> {
        Err(WatchError::UnsupportedPlatform)
    }

    /// 返回关联的自写抑制器句柄。
    pub fn suppressor(&self) -> SelfWriteSuppressor {
        self.suppressor.clone()
    }

    /// 占位关闭。
    pub fn shutdown(self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_notify_record(next_offset: u32, action: u32, name: &str) -> Vec<u8> {
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let name_len = (utf16.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&next_offset.to_le_bytes());
        out.extend_from_slice(&action.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        for u in utf16 {
            out.extend_from_slice(&u.to_le_bytes());
        }
        if next_offset as usize > out.len() {
            out.resize(next_offset as usize, 0);
        }
        out
    }

    #[test]
    fn parse_notify_buffer_handles_multiple_records() {
        let mut buf = encode_notify_record(40, 3, "hosts.toml");
        buf.extend_from_slice(&encode_notify_record(0, 3, "policies.toml"));
        assert_eq!(
            parse_notify_buffer(&buf),
            vec!["hosts.toml".to_owned(), "policies.toml".to_owned()]
        );
    }

    #[test]
    fn self_write_suppressor_matches_exact_bytes_and_allows_external_edit() {
        let dir = std::env::temp_dir().join(format!(
            "wsh-suppress-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.toml");

        let sup = SelfWriteSuppressor::new(Duration::from_secs(2));
        let mine = b"hosts = []\n".to_vec();
        {
            let _g = sup.begin("hosts.toml", Some(mine.clone()));
            std::fs::write(&path, &mine).unwrap();
            assert!(sup.should_suppress("HOSTS.TOML", &path, Instant::now()));
        }
        // 守卫释放后仍在窗口内，字节一致继续抑制。
        assert!(sup.should_suppress("hosts.toml", &path, Instant::now()));
        // 若外部写入了不同内容，必须立即放行，不误吞外部编辑。
        std::fs::write(&path, b"# external edit\nhosts = []\n").unwrap();
        assert!(!sup.should_suppress("hosts.toml", &path, Instant::now()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rog_live_watcher_coalesces_external_edits_suppresses_self_write_and_shuts_down() {
        use crate::win32::atomic::atomic_write_with_backup;

        let dir = std::env::temp_dir().join(format!(
            "wsh-watch-live-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let hosts_path = dir.join("hosts.toml");

        let mut cfg = WatchConfig::new(
            dir.clone(),
            vec!["hosts.toml".into(), "policies.toml".into()],
        );
        cfg.debounce = Duration::from_millis(120);
        cfg.suppressor = SelfWriteSuppressor::new(Duration::from_millis(500));

        let (watcher, mut rx) = ConfigDirWatcher::start(cfg).expect("start ConfigDirWatcher");
        let suppressor = watcher.suppressor();

        // 1. 空闲无事件。
        assert!(
            tokio::time::timeout(Duration::from_millis(200), rx.recv())
                .await
                .is_err(),
            "idle watcher must emit no events"
        );

        // 2. 自写抑制：原子写回 hosts.toml 不得触发任何重载事件。
        let self_bytes = b"# self-write v1\nhosts = []\n".to_vec();
        {
            let _guard = suppressor.begin("hosts.toml", Some(self_bytes.clone()));
            atomic_write_with_backup(&hosts_path, &self_bytes).expect("atomic self write");
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(350), rx.recv())
                .await
                .is_err(),
            "suppressed self-write must not emit WatchEvent"
        );

        // 3. 写入无关文件不触发事件。
        std::fs::write(dir.join("unrelated.txt"), b"ignore me").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(250), rx.recv())
                .await
                .is_err(),
            "unrelated file must not emit WatchEvent"
        );

        // 4. 外部连续 5 次突发修改，必须防抖合并为单个 hosts.toml 事件。
        for i in 0..5u32 {
            std::fs::write(&hosts_path, format!("# external edit {i}\nhosts = []\n")).unwrap();
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("expected coalesced external edit event")
            .expect("watcher channel open");
        assert_eq!(ev.file_name, "hosts.toml");
        assert_eq!(ev.path, hosts_path);

        // 突发已合并，不应紧接着再吐出多次重复事件。
        assert!(
            tokio::time::timeout(Duration::from_millis(250), rx.recv())
                .await
                .is_err(),
            "burst edits should coalesce into a single event"
        );

        // 5. 显式停止事件优雅退出，不得挂起。
        let t0 = Instant::now();
        let shut = tokio::task::spawn_blocking(move || watcher.shutdown());
        tokio::time::timeout(Duration::from_secs(2), shut)
            .await
            .expect("ConfigDirWatcher::shutdown timed out")
            .expect("shutdown join panicked");
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "shutdown took too long: {:?}",
            t0.elapsed()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
