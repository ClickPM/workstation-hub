//! 小文件系统工具：私有目录与原子写入。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

/// 创建我们自己的私有目录，并把叶子目录设为 0700。
#[cfg(unix)]
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o700);
    fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}-{}", std::process::id(), unique_counter()));
    path.with_file_name(name)
}

fn unique_counter() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// 原子写入失败阶段：rename 前（未生效）与 rename 后目录 fsync（已生效但未持久化）。
#[derive(Debug)]
pub enum AtomicWriteError {
    NotReplaced(io::Error),
    NotDurable(io::Error),
}

/// 同目录临时文件 + fsync + rename 的原子写入，区分失败阶段。
pub fn atomic_replace(path: &Path, bytes: &[u8], mode: u32) -> Result<(), AtomicWriteError> {
    let tmp = temp_path_for(path);
    atomic_replace_with_tmp(path, &tmp, bytes, mode)
}

fn atomic_replace_with_tmp(
    path: &Path,
    tmp: &Path,
    bytes: &[u8],
    mode: u32,
) -> Result<(), AtomicWriteError> {
    let parent = path.parent().ok_or_else(|| {
        AtomicWriteError::NotReplaced(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has no parent",
        ))
    })?;
    let mut created = false;
    let replaced = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(mode);
        #[cfg(not(unix))]
        let _ = mode;
        let mut f = opts.open(tmp)?;
        created = true;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, path)?;
        Ok::<(), io::Error>(())
    })();
    if let Err(e) = replaced {
        if created {
            let _ = fs::remove_file(tmp);
        }
        return Err(AtomicWriteError::NotReplaced(e));
    }
    let durable = (|| {
        let dir = fs::File::open(parent)?;
        dir.sync_all()
    })();
    if let Err(e) = durable {
        return Err(AtomicWriteError::NotDurable(e));
    }
    Ok(())
}

/// 同目录临时文件 + fsync + rename 的原子写入；临时文件使用 O_EXCL 与指定 mode。
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    atomic_replace(path, bytes, mode).map_err(|e| match e {
        AtomicWriteError::NotReplaced(e) | AtomicWriteError::NotDurable(e) => e,
    })
}

/// 文件 unix mode。
#[cfg(unix)]
pub fn file_mode(path: &Path) -> io::Result<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
pub fn file_mode(_path: &Path) -> io::Result<u32> {
    Ok(0o600)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_sets_mode_and_replaces() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x");
        atomic_write(&p, b"a", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"a");
        assert_eq!(file_mode(&p).unwrap() & 0o777, 0o600);
        atomic_write(&p, b"b", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"b");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }

    // (review-2 #7) create_new 因临时文件已存在而失败时，不得删除原本存在的文件。
    #[test]
    fn atomic_replace_preserves_preexisting_temp_file() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("target");
        let tmp = d.path().join("target.tmp-existing");
        fs::write(&tmp, b"preexisting").unwrap();
        let err = atomic_replace_with_tmp(&target, &tmp, b"new", 0o600).unwrap_err();
        assert!(
            matches!(err, AtomicWriteError::NotReplaced(ref e) if e.kind() == io::ErrorKind::AlreadyExists),
            "expected AlreadyExists, got {err:?}"
        );
        assert!(tmp.exists(), "pre-existing temp file must not be removed");
        assert_eq!(fs::read(&tmp).unwrap(), b"preexisting");
        assert!(!target.exists());
    }
}
