//! 文件剪贴板缓存卫生：当前用户 ACL、LRU/6 小时淘汰与锁屏清空。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ws_core::clipboard_files::{ensure_cache_directory, validate_directory_path};
use ws_proto::wire::ids::OfferId;

/// 缓存总字节上限（2 GiB）。
pub const MAX_CACHE_BYTES: u64 = 2_147_483_648;
/// 文件最长保留时间（6 小时）。
pub const MAX_CACHE_AGE: Duration = Duration::from_secs(6 * 60 * 60);

/// 创建并加固缓存根目录。
pub fn ensure_root(root: &Path) -> Result<(), String> {
    ensure_cache_directory(root).map_err(|error| error.to_string())?;
    crate::win32::atomic::restrict_directory_to_current_user(root)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// 返回指定 offer 的隔离目录。
pub fn offer_dir(root: &Path, offer_id: OfferId) -> PathBuf {
    root.join(offer_id_hex(offer_id))
}

fn offer_id_hex(offer_id: OfferId) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(32);
    for byte in offer_id.as_bytes() {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    text
}

#[derive(Debug)]
struct CacheEntry {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
    active: bool,
}

fn directory_metrics(path: &Path) -> Option<(u64, SystemTime)> {
    let mut total = 0u64;
    let mut modified = UNIX_EPOCH;
    for entry in std::fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        let metadata = std::fs::symlink_metadata(entry.path()).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
        if let Ok(value) = metadata.modified() {
            modified = modified.max(value);
        }
        if metadata.is_dir() {
            if validate_directory_path(&entry.path()).is_err() {
                return None;
            }
            let (bytes, child_modified) = directory_metrics(&entry.path())?;
            total = total.checked_add(bytes)?;
            modified = modified.max(child_modified);
        } else if metadata.is_file() {
            total = total.checked_add(metadata.len())?;
        }
    }
    Some((total, modified))
}

/// 按 LRU 清理超 2 GiB 或超过 6 小时的目录；活跃 offer 目录永不被动淘汰。
pub fn cleanup(root: &Path, active: &HashSet<OfferId>, now: SystemTime) -> Result<(), String> {
    cleanup_with_limits(root, active, now, MAX_CACHE_BYTES, MAX_CACHE_AGE)
}

fn cleanup_with_limits(
    root: &Path,
    active: &HashSet<OfferId>,
    now: SystemTime,
    max_bytes: u64,
    max_age: Duration,
) -> Result<(), String> {
    validate_directory_path(root).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for item in std::fs::read_dir(root).map_err(|error| error.to_string())? {
        let item = item.map_err(|error| error.to_string())?;
        let path = item.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        if validate_directory_path(&path).is_err() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let id = OfferId::from(parse_offer_name(name).unwrap_or([0u8; 16]));
        let active = active.contains(&id);
        let Some((bytes, modified)) = directory_metrics(&path) else {
            continue;
        };
        entries.push(CacheEntry {
            path,
            bytes,
            modified,
            active,
        });
    }
    entries.sort_by_key(|entry| entry.modified);
    let total = entries
        .iter()
        .try_fold(0u64, |sum, entry| sum.checked_add(entry.bytes));
    let Some(mut total) = total else {
        return Err("clipboard cache size overflow".into());
    };
    for entry in entries {
        let expired = now
            .duration_since(entry.modified)
            .is_ok_and(|age| age > max_age);
        if entry.active || (!expired && total <= max_bytes) {
            continue;
        }
        match std::fs::remove_dir_all(&entry.path) {
            Ok(()) => total = total.saturating_sub(entry.bytes),
            Err(_) => {
                // 清理失败不得破坏正在使用的缓存；下次写入/启动再试。
            }
        }
    }
    Ok(())
}

/// 锁屏或进程关停时清空整个缓存根目录内容。
pub fn clear(root: &Path) -> Result<(), String> {
    validate_directory_path(root).map_err(|error| error.to_string())?;
    for item in std::fs::read_dir(root).map_err(|error| error.to_string())? {
        let item = item.map_err(|error| error.to_string())?;
        let path = item.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            validate_directory_path(&path).map_err(|error| error.to_string())?;
            std::fs::remove_dir_all(&path).map_err(|error| error.to_string())?;
        } else {
            std::fs::remove_file(&path).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn parse_offer_name(name: &str) -> Option<[u8; 16]> {
    if name.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&name[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "wsh-clip-cache-{label}-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let path = std::fs::canonicalize(&path).unwrap();
        #[cfg(windows)]
        let path = path
            .to_string_lossy()
            .strip_prefix("\\\\?\\")
            .map(PathBuf::from)
            .unwrap_or_else(|| path.clone());
        path
    }

    #[test]
    fn cleanup_removes_oldest_but_skips_active_offer() {
        let root = root("cleanup");
        let old = OfferId::from([1u8; 16]);
        let active = OfferId::from([2u8; 16]);
        let old_dir = offer_dir(&root, old);
        let active_dir = offer_dir(&root, active);
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::write(old_dir.join("a.part"), b"old").unwrap();
        std::fs::write(active_dir.join("b.part"), b"active").unwrap();
        cleanup_with_limits(
            &root,
            &HashSet::from([active]),
            SystemTime::now(),
            0,
            Duration::from_secs(6 * 3600),
        )
        .unwrap();
        assert!(!old_dir.exists());
        assert!(active_dir.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cleanup_removes_six_hour_old_parts_but_keeps_active_and_fresh_parts() {
        let root = root("age-cleanup");
        let stale = offer_dir(&root, OfferId::from([4u8; 16]));
        let fresh = offer_dir(&root, OfferId::from([5u8; 16]));
        let active = offer_dir(&root, OfferId::from([6u8; 16]));
        for dir in [&stale, &fresh, &active] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("file.part"), b"partial").unwrap();
        }
        let old = SystemTime::now() - MAX_CACHE_AGE - Duration::from_secs(1);
        let times = std::fs::FileTimes::new().set_modified(old);
        std::fs::File::options()
            .write(true)
            .open(stale.join("file.part"))
            .unwrap()
            .set_times(times)
            .unwrap();
        cleanup(
            &root,
            &HashSet::from([OfferId::from([6u8; 16])]),
            SystemTime::now(),
        )
        .unwrap();
        assert!(!stale.exists());
        assert!(fresh.exists());
        assert!(active.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn clear_removes_all_offer_directories() {
        let root = root("clear");
        let dir = offer_dir(&root, OfferId::from([3u8; 16]));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.part"), b"x").unwrap();
        clear(&root).unwrap();
        assert!(std::fs::read_dir(&root).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
