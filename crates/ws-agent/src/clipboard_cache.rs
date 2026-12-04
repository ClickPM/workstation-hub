//! 文件剪贴板缓存卫生：当前用户 ACL、认证来源隔离、LRU/6 小时淘汰与锁屏清空。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ws_core::HostId;
use ws_core::clipboard_files::{
    ensure_cache_directory, validate_directory_path, validate_regular_file, validated_resume_offset,
};
use ws_proto::wire::ids::OfferId;
use ws_proto::wire::rpc::{ClipEntry, ClipOffer};

/// 缓存总字节上限（2 GiB）。
pub const MAX_CACHE_BYTES: u64 = 2_147_483_648;
/// 文件最长保留时间（6 小时）。
pub const MAX_CACHE_AGE: Duration = Duration::from_secs(6 * 60 * 60);
/// offer 元数据标记文件名。
const OFFER_META: &str = ".offer-meta";
/// 元数据临时文件名。
const OFFER_META_TMP: &str = ".offer-meta.tmp";

/// 用户文件与 `.part` 暂存文件所在的 offer 子目录；内部标记留在 offer 根目录。
pub fn files_dir(offer_dir: &Path) -> PathBuf {
    offer_dir.join("files")
}

/// 创建并加固缓存根目录。
pub fn ensure_root(root: &Path) -> Result<(), String> {
    ensure_cache_directory(root).map_err(|error| error.to_string())?;
    crate::win32::atomic::restrict_directory_to_current_user(root)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// 返回指定认证主机与 offer 的隔离目录：`clip-cache/<host_spki>/<offer_id>/`。
pub fn offer_dir(root: &Path, host_spki: &HostId, offer_id: OfferId) -> PathBuf {
    root.join(host_spki_hex(host_spki))
        .join(offer_id_hex(offer_id))
}

fn host_spki_hex(host_spki: &HostId) -> String {
    hex(host_spki.as_bytes())
}

fn offer_id_hex(offer_id: OfferId) -> String {
    hex(offer_id.as_bytes())
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    text
}

fn parse_hex_name<const N: usize>(name: &str) -> Option<[u8; N]> {
    if name.len() != N * 2
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    let mut out = [0u8; N];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&name[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// 按顺序绑定净化名、大小与 mtime；不读取文件内容。
pub fn entries_hash(entries: &[ClipEntry]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for entry in entries {
        hasher.update(&(entry.name.len() as u64).to_le_bytes());
        hasher.update(entry.name.as_bytes());
        hasher.update(&entry.size.to_le_bytes());
        hasher.update(&entry.mtime.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn metadata_text(host_spki: &HostId, offer: &ClipOffer) -> String {
    let mut text = String::new();
    text.push_str(&host_spki_hex(host_spki));
    text.push('\n');
    text.push_str(&offer_id_hex(offer.offer_id));
    text.push('\n');
    text.push_str(&offer.seq.to_string());
    text.push('\n');
    text.push_str(&offer.total_bytes.to_string());
    text.push('\n');
    text.push_str(&offer.entries.len().to_string());
    text.push('\n');
    for entry in &offer.entries {
        text.push_str(&entry.name.len().to_string());
        text.push('\n');
        text.push_str(&entry.name);
        text.push('\n');
        text.push_str(&entry.size.to_string());
        text.push('\n');
        text.push_str(&entry.mtime.to_string());
        text.push('\n');
    }
    text
}

fn metadata_matches(path: &Path, host_spki: &HostId, offer: &ClipOffer) -> bool {
    if validate_regular_file(path).is_err() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    text == metadata_text(host_spki, offer)
}

fn write_metadata(path: &Path, host_spki: &HostId, offer: &ClipOffer) -> Result<(), String> {
    let temp = path.with_file_name(OFFER_META_TMP);
    std::fs::write(&temp, metadata_text(host_spki, offer)).map_err(|error| error.to_string())?;
    std::fs::rename(&temp, path).map_err(|error| error.to_string())?;
    Ok(())
}

/// 准备 offer 目录并核对认证来源 / offer 元数据；无法证明匹配时清空旧前缀。
/// 返回 `(offer_dir, resume_offset)`，元数据变化时 offset 重置为 0。
pub fn prepare_offer(
    root: &Path,
    host_spki: &HostId,
    offer: &ClipOffer,
) -> Result<(PathBuf, u64), String> {
    ensure_root(root)?;
    let dir = offer_dir(root, host_spki, offer.offer_id);
    validate_directory_path(&dir).map_err(|error| error.to_string())?;
    let marker = dir.join(OFFER_META);
    let matches = dir.is_dir() && metadata_matches(&marker, host_spki, offer);
    if dir.exists() && !matches {
        std::fs::remove_dir_all(&dir).map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    validate_directory_path(&dir).map_err(|error| error.to_string())?;
    let files = files_dir(&dir);
    std::fs::create_dir_all(&files).map_err(|error| error.to_string())?;
    validate_directory_path(&files).map_err(|error| error.to_string())?;
    if !matches {
        write_metadata(&marker, host_spki, offer)?;
    }
    let offset =
        validated_resume_offset(&offer.entries, &files).map_err(|error| error.to_string())?;
    Ok((dir, offset))
}

/// 兼容旧调用：只准备目录；新代码应使用 [`prepare_offer`] 同时核对元数据。
pub fn resume_offset(
    root: &Path,
    host_spki: &HostId,
    offer: &ClipOffer,
) -> Result<(PathBuf, u64), String> {
    prepare_offer(root, host_spki, offer)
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
    let mut saw_file = false;
    for entry in std::fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        let metadata = std::fs::symlink_metadata(entry.path()).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
        if metadata.is_dir() {
            if validate_directory_path(&entry.path()).is_err() {
                return None;
            }
            let (bytes, child_modified) = directory_metrics(&entry.path())?;
            total = total.checked_add(bytes)?;
            modified = modified.max(child_modified);
        } else if metadata.is_file() {
            saw_file = true;
            total = total.checked_add(metadata.len())?;
            if let Ok(value) = metadata.modified() {
                modified = modified.max(value);
            }
        }
    }
    if !saw_file && modified == UNIX_EPOCH {
        modified = std::fs::symlink_metadata(path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .unwrap_or(UNIX_EPOCH);
    }
    Some((total, modified))
}

/// 按 LRU 清理超 2 GiB 或超过 6 小时的目录；活跃 offer 目录永不被动淘汰。
pub fn cleanup(
    root: &Path,
    active: &HashSet<(HostId, OfferId)>,
    now: SystemTime,
) -> Result<(), String> {
    cleanup_with_limits(root, active, now, MAX_CACHE_BYTES, MAX_CACHE_AGE)
}

pub(crate) fn cleanup_with_limits(
    root: &Path,
    active: &HashSet<(HostId, OfferId)>,
    now: SystemTime,
    max_bytes: u64,
    max_age: Duration,
) -> Result<(), String> {
    validate_directory_path(root).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for host_item in std::fs::read_dir(root).map_err(|error| error.to_string())? {
        let host_item = host_item.map_err(|error| error.to_string())?;
        let host_path = host_item.path();
        let host_metadata = match std::fs::symlink_metadata(&host_path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !host_metadata.is_dir() || host_metadata.file_type().is_symlink() {
            continue;
        }
        let Some(host_name) = host_path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(host_bytes) = parse_hex_name::<32>(host_name) else {
            // 旧布局遗留在根目录下的 32 hex offer 目录只含缓存，可安全清理。
            if parse_hex_name::<16>(host_name).is_some() {
                let _ = std::fs::remove_dir_all(&host_path);
            }
            continue;
        };
        let host_spki = HostId::from_bytes(host_bytes);
        if validate_directory_path(&host_path).is_err() {
            continue;
        }
        for offer_item in std::fs::read_dir(&host_path).map_err(|error| error.to_string())? {
            let offer_item = offer_item.map_err(|error| error.to_string())?;
            let path = offer_item.path();
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(offer_bytes) = parse_hex_name::<16>(name) else {
                continue;
            };
            let offer_id = OfferId::from(offer_bytes);
            let active = active.contains(&(host_spki, offer_id));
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
        if let Ok(()) = std::fs::remove_dir_all(&entry.path) {
            total = total.saturating_sub(entry.bytes);
        }
    }
    // 清理空主机目录；不影响仍包含 offer 的目录。
    for host_item in std::fs::read_dir(root).map_err(|error| error.to_string())? {
        let host_path = host_item.map_err(|error| error.to_string())?.path();
        if parse_hex_name::<32>(
            host_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
        )
        .is_some()
            && std::fs::read_dir(&host_path).is_ok_and(|mut entries| entries.next().is_none())
        {
            let _ = std::fs::remove_dir(&host_path);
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

    fn offer(id: u8, name: &str, size: u64) -> ClipOffer {
        ClipOffer {
            offer_id: OfferId::from([id; 16]),
            origin: ws_proto::wire::rpc::ClipboardOrigin::Windows,
            seq: 1,
            kind: ws_proto::wire::rpc::ClipboardKind::File,
            mimes: vec![ws_proto::clipboard::FILES_MIME.to_owned()],
            total_bytes: size,
            entries: vec![ClipEntry {
                name: name.to_owned(),
                size,
                mtime: 0,
            }],
            image: None,
        }
    }

    #[test]
    fn cleanup_removes_oldest_but_skips_active_offer() {
        let root = root("cleanup");
        let host = HostId::from_bytes([1; 32]);
        let old = OfferId::from([1u8; 16]);
        let active = OfferId::from([2u8; 16]);
        let old_dir = offer_dir(&root, &host, old);
        let active_dir = offer_dir(&root, &host, active);
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::create_dir_all(files_dir(&old_dir)).unwrap();
        std::fs::create_dir_all(files_dir(&active_dir)).unwrap();
        std::fs::write(files_dir(&old_dir).join("a.part"), b"old").unwrap();
        std::fs::write(files_dir(&active_dir).join("b.part"), b"active").unwrap();
        cleanup_with_limits(
            &root,
            &HashSet::from([(host, active)]),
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
        let host = HostId::from_bytes([1; 32]);
        let stale = offer_dir(&root, &host, OfferId::from([4u8; 16]));
        let fresh = offer_dir(&root, &host, OfferId::from([5u8; 16]));
        let active = offer_dir(&root, &host, OfferId::from([6u8; 16]));
        for dir in [&stale, &fresh, &active] {
            std::fs::create_dir_all(files_dir(dir)).unwrap();
            std::fs::write(files_dir(dir).join("file.part"), b"partial").unwrap();
        }
        let old = SystemTime::now() - MAX_CACHE_AGE - Duration::from_secs(1);
        let times = std::fs::FileTimes::new().set_modified(old);
        std::fs::File::options()
            .write(true)
            .open(files_dir(&stale).join("file.part"))
            .unwrap()
            .set_times(times)
            .unwrap();
        cleanup(
            &root,
            &HashSet::from([(host, OfferId::from([6u8; 16]))]),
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
        let host = HostId::from_bytes([1; 32]);
        let dir = offer_dir(&root, &host, OfferId::from([3u8; 16]));
        std::fs::create_dir_all(files_dir(&dir)).unwrap();
        std::fs::write(files_dir(&dir).join("a.part"), b"x").unwrap();
        clear(&root).unwrap();
        assert!(std::fs::read_dir(&root).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn internal_marker_names_are_isolated_from_received_file_names() {
        let root = root("marker-name-collision");
        let host = HostId::from_bytes([0x5a; 32]);
        for (index, name) in [".offer-meta", ".published"].into_iter().enumerate() {
            let offer = offer(index as u8 + 20, name, 5);
            let (dir, offset) = prepare_offer(&root, &host, &offer).unwrap();
            assert_eq!(offset, 0);
            assert!(dir.join(OFFER_META).is_file());
            let files = files_dir(&dir);
            std::fs::write(files.join(format!("{name}.part")), b"bytes").unwrap();
            ws_core::clipboard_files::finalize_files(&offer.entries, &files).unwrap();
            assert_eq!(std::fs::read(files.join(name)).unwrap(), b"bytes");
            assert!(dir.join(OFFER_META).is_file());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn same_offer_id_is_isolated_by_authenticated_host_and_metadata_change_resets_offset() {
        let root = root("identity");
        let host_a = HostId::from_bytes([0xa1; 32]);
        let host_b = HostId::from_bytes([0xb2; 32]);
        let first = offer(9, "a.bin", 4);
        let (dir_a, offset_a) = prepare_offer(&root, &host_a, &first).unwrap();
        let (dir_b, offset_b) = prepare_offer(&root, &host_b, &first).unwrap();
        assert_ne!(dir_a, dir_b);
        assert_eq!(offset_a, 0);
        assert_eq!(offset_b, 0);
        std::fs::create_dir_all(files_dir(&dir_a)).unwrap();
        std::fs::create_dir_all(files_dir(&dir_b)).unwrap();
        std::fs::write(files_dir(&dir_a).join("a.bin.part"), b"abcd").unwrap();
        std::fs::write(files_dir(&dir_b).join("a.bin.part"), b"wxyz").unwrap();
        assert_eq!(prepare_offer(&root, &host_a, &first).unwrap().1, 4);
        assert_eq!(prepare_offer(&root, &host_b, &first).unwrap().1, 4);

        let mut changed = first.clone();
        changed.entries[0].size = 8;
        changed.total_bytes = 8;
        let (changed_dir, changed_offset) = prepare_offer(&root, &host_a, &changed).unwrap();
        assert_eq!(changed_dir, dir_a);
        assert_eq!(changed_offset, 0);
        assert!(!files_dir(&dir_a).join("a.bin.part").exists());
        // 另一认证主机的同 offer_id 前缀不受影响。
        assert_eq!(prepare_offer(&root, &host_b, &first).unwrap().1, 4);
        let _ = std::fs::remove_dir_all(root);
    }
}
