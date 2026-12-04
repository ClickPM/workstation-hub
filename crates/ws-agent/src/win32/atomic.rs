//! Windows 原子写与 `.bak` 回滚（04 § 三、规则 9）。
//!
//! 顺序：写入同目录 `*.tmp` → `FlushFileBuffers` → 备份当前文件为 `.bak` →
//! `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`；
//! 遇 `ERROR_SHARING_VIOLATION` / `ERROR_LOCK_VIOLATION` 重试 5×100ms，失败清理临时文件并保持原文件不变。

use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

/// 共享冲突重试次数（04 § 三）。
pub const SHARING_RETRY_COUNT: usize = 5;
/// 共享冲突重试间隔（04 § 三）。
pub const SHARING_RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// 原子写或回滚错误。
#[derive(Debug, Error)]
pub enum AtomicError {
    /// 目标路径没有父目录或文件名。
    #[error("invalid target path: {0}")]
    InvalidPath(PathBuf),
    /// 底层文件 I/O 或 Win32 错误。
    #[error("atomic file operation failed: {0}")]
    Io(#[from] std::io::Error),
    /// 非 Windows 平台不可用。
    #[error("Win32 atomic write is only available on Windows")]
    UnsupportedPlatform,
}

/// 返回目标文件对应的 `.bak` 备份路径（例如 `hosts.toml` → `hosts.toml.bak`）。
pub fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, HANDLE,
    };
    use windows::Win32::Storage::FileSystem::{
        FlushFileBuffers, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn unique_tmp_path(path: &Path, tag: &str) -> Result<PathBuf, AtomicError> {
        let file_name = path
            .file_name()
            .ok_or_else(|| AtomicError::InvalidPath(path.to_path_buf()))?;
        let mut name = file_name.to_os_string();
        name.push(format!(
            ".{tag}.{}.{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        Ok(path.with_file_name(name))
    }

    fn flush_file(file: &std::fs::File) -> std::io::Result<()> {
        let handle = HANDLE(file.as_raw_handle());
        // SAFETY: `handle` 来自有效的已打开 `std::fs::File`，调用期间保持打开。
        unsafe { FlushFileBuffers(handle) }
            .map_err(|e| std::io::Error::from_raw_os_error(e.code().0))
    }

    fn is_retryable_sharing_error(err: &std::io::Error) -> bool {
        // NTFS 上 MoveFileExW(MOVEFILE_REPLACE_EXISTING) 遇到目标文件被其他进程（如杀毒/编辑器）
        // 以不含 FILE_SHARE_DELETE 方式打开时，可能返回 ERROR_ACCESS_DENIED (5) 或
        // ERROR_SHARING_VIOLATION (32) / ERROR_LOCK_VIOLATION (33)。
        matches!(
            err.raw_os_error().map(|c| c as u32),
            Some(c)
                if c == ERROR_SHARING_VIOLATION.0
                    || c == ERROR_LOCK_VIOLATION.0
                    || c == ERROR_ACCESS_DENIED.0
        )
    }

    fn move_replace_with_retry(src: &Path, dst: &Path) -> std::io::Result<()> {
        let src_w = wide_null(src.as_os_str());
        let dst_w = wide_null(dst.as_os_str());
        let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
        for attempt in 0..=SHARING_RETRY_COUNT {
            // SAFETY: `src_w` 与 `dst_w` 为以 NUL 结尾的有效 UTF-16 路径缓冲。
            let res = unsafe {
                MoveFileExW(
                    PCWSTR::from_raw(src_w.as_ptr()),
                    PCWSTR::from_raw(dst_w.as_ptr()),
                    flags,
                )
            };
            match res {
                Ok(()) => return Ok(()),
                Err(_) => {
                    let err = std::io::Error::last_os_error();
                    if is_retryable_sharing_error(&err) && attempt < SHARING_RETRY_COUNT {
                        std::thread::sleep(SHARING_RETRY_INTERVAL);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        unreachable!("loop returns on final attempt")
    }

    fn write_and_flush_tmp(tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)?;
        let res = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            flush_file(&file)?;
            Ok(())
        })();
        drop(file);
        if res.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        res
    }

    fn snapshot_existing_to_backup(path: &Path) -> Result<bool, AtomicError> {
        let existing = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        };
        let bak = backup_path_for(path);
        let bak_tmp = unique_tmp_path(&bak, "tmp")?;
        write_and_flush_tmp(&bak_tmp, &existing)?;
        if let Err(err) = move_replace_with_retry(&bak_tmp, &bak) {
            let _ = std::fs::remove_file(&bak_tmp);
            return Err(err.into());
        }
        Ok(true)
    }

    fn atomic_write(path: &Path, bytes: &[u8], backup: bool) -> Result<(), AtomicError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| AtomicError::InvalidPath(path.to_path_buf()))?;
        std::fs::create_dir_all(parent)?;

        let tmp = unique_tmp_path(path, "tmp")?;
        write_and_flush_tmp(&tmp, bytes)?;

        if backup && let Err(err) = snapshot_existing_to_backup(path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }

        if let Err(err) = move_replace_with_retry(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn atomic_write_with_backup(path: &Path, bytes: &[u8]) -> Result<(), AtomicError> {
        atomic_write(path, bytes, true)
    }

    pub fn atomic_write_without_backup(path: &Path, bytes: &[u8]) -> Result<(), AtomicError> {
        atomic_write(path, bytes, false)
    }

    pub fn rollback_from_backup(path: &Path) -> Result<bool, AtomicError> {
        let bak = backup_path_for(path);
        let bytes = match std::fs::read(&bak) {
            Ok(b) => b,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        };
        let tmp = unique_tmp_path(path, "rollback")?;
        write_and_flush_tmp(&tmp, &bytes)?;
        if let Err(err) = move_replace_with_retry(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(true)
    }
}

/// 将 Windows 目录 DACL 限制为当前用户，并阻止继承。
#[cfg(windows)]
pub fn restrict_directory_to_current_user(path: &Path) -> Result<(), AtomicError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        SetFileSecurityW,
    };
    use windows::core::PCWSTR;

    let sid = crate::win32::ipc::current_user_sid_string()
        .map_err(|error| AtomicError::Io(std::io::Error::other(error.to_string())))?;
    let sddl: Vec<u16> = OsStr::new(&format!("D:P(A;;FA;;;{sid})"))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` 在调用期间为有效 NUL 结尾 UTF-16；Windows 分配描述符并返回其指针。
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR::from_raw(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|error| AtomicError::Io(std::io::Error::from_raw_os_error(error.code().0)))?;
    let result = {
        // SAFETY: `descriptor` 是刚分配的有效安全描述符，`wide_path` 指向已存在目录。
        let result = unsafe {
            SetFileSecurityW(
                PCWSTR::from_raw(wide_path.as_ptr()),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            )
        };
        // SAFETY: 描述符由上述 Convert API 通过 LocalAlloc 分配，只释放一次。
        unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
        result
    };
    result
        .ok()
        .map_err(|error| AtomicError::Io(std::io::Error::from_raw_os_error(error.code().0)))
}

/// 非 Windows 平台无需 DACL；Unix 权限由缓存模块设置为 `0700`。
#[cfg(not(windows))]
pub fn restrict_directory_to_current_user(_path: &Path) -> Result<(), AtomicError> {
    Ok(())
}

/// 原子写入目标文件，写入前自动将既有版本备份到 `.bak`，遇共享冲突重试 5×100ms。
pub fn atomic_write_with_backup(path: &Path, bytes: &[u8]) -> Result<(), AtomicError> {
    #[cfg(windows)]
    {
        imp::atomic_write_with_backup(path, bytes)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, bytes);
        Err(AtomicError::UnsupportedPlatform)
    }
}

/// 原子写入目标文件但不生成 `.bak`（仅用于不得落明文备份的托管临时配置）。
pub fn atomic_write_without_backup(path: &Path, bytes: &[u8]) -> Result<(), AtomicError> {
    #[cfg(windows)]
    {
        imp::atomic_write_without_backup(path, bytes)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, bytes);
        Err(AtomicError::UnsupportedPlatform)
    }
}

/// 若同目录 `.bak` 存在，将其原子恢复回 `path`；返回是否执行了恢复。
pub fn rollback_from_backup(path: &Path) -> Result<bool, AtomicError> {
    #[cfg(windows)]
    {
        imp::rollback_from_backup(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(AtomicError::UnsupportedPlatform)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "wsh-atomic-{tag}-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp_entries(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp.") || name.contains(".rollback."))
            .collect()
    }

    #[test]
    fn atomic_write_creates_backup_and_rolls_back() {
        let dir = TempDir::new("basic");
        let target = dir.0.join("hosts.toml");
        atomic_write_with_backup(&target, b"v1").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v1");
        assert!(!backup_path_for(&target).exists());
        assert!(tmp_entries(&dir.0).is_empty());

        atomic_write_with_backup(&target, b"v2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v2");
        assert_eq!(std::fs::read(backup_path_for(&target)).unwrap(), b"v1");
        assert!(tmp_entries(&dir.0).is_empty());

        assert!(rollback_from_backup(&target).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"v1");
        assert!(tmp_entries(&dir.0).is_empty());
    }

    #[test]
    fn atomic_write_succeeds_after_transient_sharing_violation() {
        let dir = TempDir::new("retry-ok");
        let target = dir.0.join("hosts.toml");
        atomic_write_with_backup(&target, b"initial").unwrap();

        // 以读共享 + 禁止写/删共享占用目标文件：备份可读，但 MoveFileExW 会命中 ERROR_SHARING_VIOLATION。
        let lock_file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ only (blocks rename/replace)
            .open(&target)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(180));
            drop(lock_file);
        });

        atomic_write_with_backup(&target, b"after-retry").expect("must succeed within retries");
        releaser.join().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"after-retry");
        assert_eq!(std::fs::read(backup_path_for(&target)).unwrap(), b"initial");
        assert!(tmp_entries(&dir.0).is_empty());
    }

    #[test]
    fn atomic_write_failure_preserves_original_and_cleans_temp() {
        let dir = TempDir::new("retry-fail");
        let target = dir.0.join("hosts.toml");
        atomic_write_with_backup(&target, b"keep-me").unwrap();

        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // blocks MoveFileExW for entire retry window
            .open(&target)
            .unwrap();

        let err = atomic_write_with_backup(&target, b"should-fail").unwrap_err();
        assert!(matches!(err, AtomicError::Io(_)), "unexpected {err:?}");
        drop(_lock);

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"keep-me",
            "original file must remain unchanged"
        );
        assert!(
            tmp_entries(&dir.0).is_empty(),
            "no temporary files may remain: {:?}",
            tmp_entries(&dir.0)
        );
    }

    #[test]
    fn atomic_write_without_backup_overwrites_without_creating_bak() {
        let dir = TempDir::new("no-backup");
        let target = dir.0.join("Moonlight.ini");
        atomic_write_without_backup(&target, b"v1").unwrap();
        atomic_write_without_backup(&target, b"v2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v2");
        assert!(!backup_path_for(&target).exists());
        assert!(tmp_entries(&dir.0).is_empty());
    }
}
