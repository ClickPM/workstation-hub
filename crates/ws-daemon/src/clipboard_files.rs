//! macOS 文件剪贴板缓存、连续 `.part` 前缀与来源标记。
//!
//! 本模块只处理净化后的展示名与元数据；绝对路径只存在于进程内，绝不上线或记录日志。

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ws_core::clipboard::ClipFingerprint;
use ws_core::clipboard_files::{
    ClipboardFileError, FileByteSource, ensure_cache_directory, sanitize_file_name,
    validate_batch_names, validate_directory_path, validate_file_batch, validate_regular_file,
    validated_resume_offset,
};
use ws_proto::clipboard::{FILES_MIME, MAX_FILE_ENTRIES, MAX_FILE_TOTAL_BYTES};
use ws_proto::wire::ids::OfferId;
use ws_proto::wire::rpc::{ClipEntry, ClipOffer, ClipboardKind, ClipboardOrigin};

/// 缓存总上限：2 GiB。
pub const MAX_CACHE_BYTES: u64 = MAX_FILE_TOTAL_BYTES;
/// offer 目录最长保留时间：6 小时。
pub const MAX_CACHE_AGE: Duration = Duration::from_secs(6 * 60 * 60);
/// 只有实际发布到 OS 剪贴板后才写入的完成标记。
const PUBLISHED_MARKER: &str = ".published";

/// 采样得到的单个普通文件；路径只用于本机读取。
#[derive(Clone)]
pub struct LocalFile {
    path: PathBuf,
    entry: ClipEntry,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl LocalFile {
    /// 校验并采样普通文件元数据；不读取正文。
    pub fn from_path(path: PathBuf) -> Result<Self, ClipboardFileError> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(ClipboardFileError::InvalidName)?
            .to_owned();
        sanitize_file_name(&name)?;
        let metadata = validate_regular_file(&path)?;
        let entry = ClipEntry {
            name,
            size: metadata.len(),
            mtime: unix_mtime_ms(&metadata),
        };
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        };
        Ok(Self {
            path,
            entry,
            #[cfg(unix)]
            identity,
        })
    }

    fn revalidate_metadata(&self) -> Result<(), ClipboardFileError> {
        let metadata = validate_regular_file(&self.path)?;
        if metadata.len() != self.entry.size || unix_mtime_ms(&metadata) != self.entry.mtime {
            return Err(ClipboardFileError::UnsafePath);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (metadata.dev(), metadata.ino()) != self.identity {
                return Err(ClipboardFileError::UnsafePath);
            }
        }
        Ok(())
    }

    fn open(&self) -> Result<File, ClipboardFileError> {
        self.revalidate_metadata()?;
        File::open(&self.path).map_err(|error| ClipboardFileError::Io(error.to_string()))
    }
}

#[cfg(unix)]
fn unix_mtime_ms(metadata: &fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    let millis =
        i128::from(metadata.mtime()) * 1000 + i128::from(metadata.mtime_nsec()) / 1_000_000;
    i64::try_from(millis).unwrap_or(if millis < 0 { i64::MIN } else { i64::MAX })
}

#[cfg(not(unix))]
fn unix_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// 每次读取前重新核验类型、大小、mtime 与 inode 的文件字节源。
pub struct VerifiedFileSource {
    file: File,
    local: LocalFile,
}

impl FileByteSource for VerifiedFileSource {
    fn len(&self) -> u64 {
        self.local.entry.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.local
            .revalidate_metadata()
            .map_err(|_| io::Error::other("clipboard source file changed"))?;
        <File as FileByteSource>::read_at(&self.file, offset, buf)
    }
}

/// 一批已校验的普通文件；公告只包含净化后的元数据。
pub struct FileClip {
    files: Vec<LocalFile>,
    total_bytes: u64,
}

impl FileClip {
    /// 采样 1..=64 个普通文件，并校验名称冲突与 2 GiB 总量上限。
    pub fn from_paths(paths: Vec<PathBuf>) -> Result<Self, ClipboardFileError> {
        if paths.is_empty() || paths.len() > MAX_FILE_ENTRIES {
            return Err(ClipboardFileError::InvalidBatch);
        }
        let files = paths
            .into_iter()
            .map(LocalFile::from_path)
            .collect::<Result<Vec<_>, _>>()?;
        validate_batch_names(files.iter().map(|file| file.entry.name.as_str()))?;
        let total_bytes = files
            .iter()
            .try_fold(0u64, |sum, file| sum.checked_add(file.entry.size))
            .filter(|total| *total <= MAX_FILE_TOTAL_BYTES)
            .ok_or(ClipboardFileError::InvalidBatch)?;
        Ok(Self { files, total_bytes })
    }

    /// 生成不含本地绝对路径的线协议 offer。
    pub fn offer(&self, seq: u64) -> ClipOffer {
        ClipOffer {
            offer_id: OfferId::from(rand::random::<[u8; 16]>()),
            origin: ClipboardOrigin::Macos,
            seq,
            kind: ClipboardKind::File,
            mimes: vec![FILES_MIME.to_owned()],
            total_bytes: self.total_bytes,
            entries: self.files.iter().map(|file| file.entry.clone()).collect(),
            image: None,
        }
    }

    /// 仅由净化后的 `(name, size)` 元数据生成防回环指纹，绝不读取正文。
    pub fn metadata_fingerprint(&self) -> ClipFingerprint {
        files_metadata_fingerprint(
            &self
                .files
                .iter()
                .map(|file| file.entry.clone())
                .collect::<Vec<_>>(),
        )
    }

    /// 打开全部已复核的数据源；发送过程会在每片读取前再次复核。
    pub fn open_sources(&self) -> Result<Vec<VerifiedFileSource>, ClipboardFileError> {
        self.files
            .iter()
            .map(|local| {
                Ok(VerifiedFileSource {
                    file: local.open()?,
                    local: local.clone(),
                })
            })
            .collect()
    }
}

/// 文件元数据防回环指纹：按顺序绑定净化名与大小，不读取文件内容。
pub fn files_metadata_fingerprint(entries: &[ClipEntry]) -> ClipFingerprint {
    let mut metadata = Vec::new();
    for entry in entries {
        metadata.extend_from_slice(&(entry.name.len() as u64).to_le_bytes());
        metadata.extend_from_slice(entry.name.as_bytes());
        metadata.extend_from_slice(&entry.size.to_le_bytes());
    }
    ClipFingerprint::of(ClipboardKind::File, &metadata)
}

/// `clip-cache/` 安全目录与 LRU 维护。
#[derive(Clone)]
pub struct FileCache {
    root: PathBuf,
}

impl FileCache {
    /// 创建缓存管理器。
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// 创建 `0700` 根目录、Spotlight 排除标记与 Time Machine 排除标记。
    pub fn prepare(&self) -> Result<(), ClipboardFileError> {
        ensure_cache_directory(&self.root)?;
        let marker = self.root.join(".metadata_never_index");
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                validate_regular_file(&marker)?;
            }
            Err(error) => return Err(ClipboardFileError::Io(error.to_string())),
        }
        crate::platform::macos::clipboard::exclude_from_backup(&self.root)
            .map_err(|_| ClipboardFileError::Io("cache backup exclusion failed".into()))
    }

    /// 返回指定 offer 的私有目录。
    pub fn offer_dir(&self, offer_id: OfferId) -> PathBuf {
        let mut name = String::with_capacity(32);
        for byte in offer_id.as_bytes() {
            use std::fmt::Write as _;
            write!(&mut name, "{byte:02x}").expect("write hex to String");
        }
        self.root.join(name)
    }

    /// 创建并校验 offer 目录。
    pub fn prepare_offer(&self, offer_id: OfferId) -> Result<PathBuf, ClipboardFileError> {
        self.prepare()?;
        let dir = self.offer_dir(offer_id);
        ensure_cache_directory(&dir)?;
        Ok(dir)
    }

    /// 判断该 offer 的全部最终文件是否已存在；用于拒绝完成后的重放。
    pub fn is_complete(
        &self,
        offer_id: OfferId,
        offer: &ClipOffer,
    ) -> Result<bool, ClipboardFileError> {
        let dir = self.offer_dir(offer_id);
        validate_directory_path(&dir)?;
        if !self.published_marker_matches(offer_id)? {
            return Ok(false);
        }
        for entry in &offer.entries {
            let path = dir.join(&entry.name);
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    if validate_regular_file(&path)?.len() != entry.size {
                        return Ok(false);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(ClipboardFileError::Io(error.to_string())),
            }
        }
        Ok(true)
    }

    /// 原子记录已实际发布到 OS 剪贴板的 offer。
    pub fn mark_published(&self, offer_id: OfferId) -> Result<(), ClipboardFileError> {
        let dir = self.offer_dir(offer_id);
        validate_directory_path(&dir)?;
        if self.published_marker_matches(offer_id)? {
            return Ok(());
        }
        let marker = dir.join(PUBLISHED_MARKER);
        let temp = dir.join(format!("{PUBLISHED_MARKER}.tmp"));
        let mut text = String::with_capacity(32);
        for byte in offer_id.as_bytes() {
            use std::fmt::Write as _;
            write!(&mut text, "{byte:02x}").expect("write hex to String");
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
        use std::io::Write as _;
        file.write_all(text.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
        drop(file);
        fs::rename(&temp, &marker).map_err(|error| ClipboardFileError::Io(error.to_string()))?;
        Ok(())
    }

    fn published_marker_matches(&self, offer_id: OfferId) -> Result<bool, ClipboardFileError> {
        let marker = self.offer_dir(offer_id).join(PUBLISHED_MARKER);
        match fs::symlink_metadata(&marker) {
            Ok(_) => {
                validate_regular_file(&marker)?;
                let bytes =
                    fs::read(&marker).map_err(|error| ClipboardFileError::Io(error.to_string()))?;
                let mut expected = String::with_capacity(32);
                for byte in offer_id.as_bytes() {
                    use std::fmt::Write as _;
                    write!(&mut expected, "{byte:02x}").expect("write hex to String");
                }
                Ok(bytes == expected.as_bytes())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(ClipboardFileError::Io(error.to_string())),
        }
    }

    /// 清理已 rename 但尚未发布的最终文件；保留 `.part`，以便恢复可续传状态。
    pub fn remove_unpublished_finals(
        &self,
        offer_id: OfferId,
        offer: &ClipOffer,
    ) -> Result<(), ClipboardFileError> {
        let dir = self.offer_dir(offer_id);
        validate_directory_path(&dir)?;
        if !dir.exists() {
            return Ok(());
        }
        for entry in &offer.entries {
            let target = dir.join(&entry.name);
            match fs::symlink_metadata(&target) {
                Ok(metadata) => {
                    validate_regular_file(&target)?;
                    if !metadata.is_file() {
                        return Err(ClipboardFileError::UnsafePath);
                    }
                    fs::remove_file(&target)
                        .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(ClipboardFileError::Io(error.to_string())),
            }
        }
        Ok(())
    }

    /// 丢弃尚未发布的最终产物与 `.part`，使后续重试从 offset 0 重新完成。
    pub fn discard_unpublished(&self, offer_id: OfferId) -> Result<(), ClipboardFileError> {
        let dir = self.offer_dir(offer_id);
        validate_directory_path(&dir)?;
        match fs::symlink_metadata(&dir) {
            Ok(metadata) => {
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(ClipboardFileError::UnsafePath);
                }
                fs::remove_dir_all(&dir)
                    .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(ClipboardFileError::Io(error.to_string())),
        }
    }

    /// 校验元数据并返回连续已校验 `.part` 前缀。
    pub fn resume_offset(
        &self,
        offer_id: OfferId,
        offer: &ClipOffer,
    ) -> Result<u64, ClipboardFileError> {
        let dir = self.prepare_offer(offer_id)?;
        validate_file_batch(
            &offer.entries,
            &dir,
            ws_core::clipboard_files::platform_max_path(),
        )?;
        validated_resume_offset(&offer.entries, &dir)
    }

    /// 全部 `.part` 完成后再逐个设置权限与 quarantine；全部标记成功后才原子 rename。
    pub fn finalize_offer(
        &self,
        offer_id: OfferId,
        offer: &ClipOffer,
    ) -> Result<Vec<PathBuf>, ClipboardFileError> {
        self.finalize_offer_with_marker(offer_id, offer, |path| {
            crate::platform::macos::clipboard::quarantine_file(path)
                .map_err(|_| ClipboardFileError::Io("quarantine marker failed".into()))
        })
    }

    fn finalize_offer_with_marker(
        &self,
        offer_id: OfferId,
        offer: &ClipOffer,
        marker: impl Fn(&Path) -> Result<(), ClipboardFileError>,
    ) -> Result<Vec<PathBuf>, ClipboardFileError> {
        let dir = self.offer_dir(offer_id);
        validate_directory_path(&dir)?;
        validate_file_batch(
            &offer.entries,
            &dir,
            ws_core::clipboard_files::platform_max_path(),
        )?;
        for entry in &offer.entries {
            let target = dir.join(&entry.name);
            if target.exists() || fs::symlink_metadata(&target).is_ok() {
                return Err(ClipboardFileError::UnsafePath);
            }
            let source = dir.join(format!("{}.part", entry.name));
            if entry.size == 0 && !source.exists() {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options
                    .open(&source)
                    .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            }
            if (entry.size != 0 || source.exists())
                && validate_regular_file(&source)?.len() != entry.size
            {
                return Err(ClipboardFileError::Integrity);
            }
        }
        // 第一阶段只标记 `.part`；任一失败都不会产生最终文件名。
        for entry in &offer.entries {
            let source = dir.join(format!("{}.part", entry.name));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&source, fs::Permissions::from_mode(0o600))
                    .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            }
            marker(&source)?;
        }
        // 第二阶段仅执行原子 rename，不再做可能失败的平台标记。
        let mut paths = Vec::with_capacity(offer.entries.len());
        for entry in &offer.entries {
            let source = dir.join(format!("{}.part", entry.name));
            let target = dir.join(&entry.name);
            fs::rename(&source, &target)
                .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            paths.push(target);
        }
        Ok(paths)
    }

    /// 启动及写入后执行 LRU：先删除超过 6 小时的目录，再按最旧到最新淘汰到 2 GiB。
    /// `active` 中的 offer 目录（含活跃 `.part`）永不被动淘汰。
    pub fn cleanup_lru(&self, active: &[PathBuf]) -> Result<(), ClipboardFileError> {
        if !self.root.exists() {
            return Ok(());
        }
        validate_directory_path(&self.root)?;
        let now = SystemTime::now();
        let mut entries = Vec::new();
        let read =
            fs::read_dir(&self.root).map_err(|error| ClipboardFileError::Io(error.to_string()))?;
        for entry in read {
            let entry = entry.map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            if active.iter().any(|active| active == &path) {
                continue;
            }
            let (size, modified) = dir_metrics(&path)?;
            entries.push((path, size, modified));
        }
        let mut total = entries
            .iter()
            .try_fold(0u64, |sum, (_, size, _)| sum.checked_add(*size))
            .ok_or(ClipboardFileError::InvalidBatch)?;
        let mut retained = Vec::with_capacity(entries.len());
        for (path, size, modified) in entries {
            let expired = now.duration_since(modified).unwrap_or_default() > MAX_CACHE_AGE;
            if expired {
                fs::remove_dir_all(&path)
                    .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
                total = total.saturating_sub(size);
            } else {
                retained.push((path, size, modified));
            }
        }
        let mut entries = retained;
        entries.sort_by_key(|(_, _, modified)| *modified);
        for (path, size, _) in entries {
            if total <= MAX_CACHE_BYTES {
                break;
            }
            fs::remove_dir_all(&path).map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}

fn dir_metrics(root: &Path) -> Result<(u64, SystemTime), ClipboardFileError> {
    let mut stack = vec![root.to_path_buf()];
    let mut total = 0u64;
    let mut modified = UNIX_EPOCH;
    while let Some(path) = stack.pop() {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| ClipboardFileError::Io(error.to_string()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if let Ok(value) = metadata.modified() {
            modified = modified.max(value);
        }
        if metadata.is_dir() {
            let read =
                fs::read_dir(&path).map_err(|error| ClipboardFileError::Io(error.to_string()))?;
            for entry in read {
                stack.push(
                    entry
                        .map_err(|error| ClipboardFileError::Io(error.to_string()))?
                        .path(),
                );
            }
        } else if metadata.is_file() {
            total = total
                .checked_add(metadata.len())
                .ok_or(ClipboardFileError::InvalidBatch)?;
        }
    }
    Ok((total, modified))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use ws_proto::wire::rpc::ClipEntry;

    fn entry(name: &str, size: u64) -> ClipEntry {
        ClipEntry {
            name: name.to_owned(),
            size,
            mtime: 0,
        }
    }

    #[test]
    fn cache_is_private_and_resume_requires_contiguous_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("clip-cache");
        let cache = FileCache::new(root);
        cache.prepare().unwrap();
        assert_eq!(
            fs::metadata(&cache.root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(cache.root.join(".metadata_never_index").is_file());

        let offer = ClipOffer {
            offer_id: OfferId::from([7; 16]),
            origin: ClipboardOrigin::Windows,
            seq: 1,
            kind: ClipboardKind::File,
            mimes: vec![FILES_MIME.to_owned()],
            total_bytes: 7,
            entries: vec![entry("a.bin", 4), entry("b.bin", 3)],
            image: None,
        };
        let dir = cache.prepare_offer(offer.offer_id).unwrap();
        fs::write(dir.join("a.bin.part"), b"abcd").unwrap();
        fs::write(dir.join("b.bin.part"), b"ef").unwrap();
        assert_eq!(cache.resume_offset(offer.offer_id, &offer).unwrap(), 6);
        fs::remove_file(dir.join("a.bin.part")).unwrap();
        assert!(cache.resume_offset(offer.offer_id, &offer).is_err());
    }

    #[test]
    fn finalized_files_are_not_complete_until_published_and_failed_publish_can_retry() {
        let temp = tempfile::tempdir().unwrap();
        let cache = FileCache::new(
            std::fs::canonicalize(temp.path())
                .unwrap()
                .join("clip-cache"),
        );
        let offer = ClipOffer {
            offer_id: OfferId::from([11; 16]),
            origin: ClipboardOrigin::Windows,
            seq: 1,
            kind: ClipboardKind::File,
            mimes: vec![FILES_MIME.to_owned()],
            total_bytes: 4,
            entries: vec![entry("a.bin", 2), entry("b.bin", 2)],
            image: None,
        };
        let dir = cache.prepare_offer(offer.offer_id).unwrap();
        fs::write(dir.join("a.bin.part"), b"aa").unwrap();
        fs::write(dir.join("b.bin.part"), b"bb").unwrap();
        cache
            .finalize_offer_with_marker(offer.offer_id, &offer, |_| Ok(()))
            .unwrap();
        assert!(!cache.is_complete(offer.offer_id, &offer).unwrap());

        // 模拟首次 publish_files 失败：清理未发布最终文件，重试从 0 重新接收并再次发布。
        cache.discard_unpublished(offer.offer_id).unwrap();
        assert!(!cache.is_complete(offer.offer_id, &offer).unwrap());
        let dir = cache.prepare_offer(offer.offer_id).unwrap();
        fs::write(dir.join("a.bin.part"), b"aa").unwrap();
        fs::write(dir.join("b.bin.part"), b"bb").unwrap();
        cache
            .finalize_offer_with_marker(offer.offer_id, &offer, |_| Ok(()))
            .unwrap();
        cache.mark_published(offer.offer_id).unwrap();
        assert!(cache.is_complete(offer.offer_id, &offer).unwrap());
    }

    #[test]
    fn finalize_marks_parts_before_rename_and_failure_leaves_no_final_files() {
        let temp = tempfile::tempdir().unwrap();
        let cache = FileCache::new(
            std::fs::canonicalize(temp.path())
                .unwrap()
                .join("clip-cache"),
        );
        let offer = ClipOffer {
            offer_id: OfferId::from([9; 16]),
            origin: ClipboardOrigin::Windows,
            seq: 1,
            kind: ClipboardKind::File,
            mimes: vec![FILES_MIME.to_owned()],
            total_bytes: 4,
            entries: vec![entry("a.bin", 2), entry("b.bin", 2)],
            image: None,
        };
        let dir = cache.prepare_offer(offer.offer_id).unwrap();
        fs::write(dir.join("a.bin.part"), b"aa").unwrap();
        fs::write(dir.join("b.bin.part"), b"bb").unwrap();
        cache
            .finalize_offer_with_marker(offer.offer_id, &offer, |path| {
                assert!(path.exists());
                assert!(!dir.join("a.bin").exists());
                assert!(!dir.join("b.bin").exists());
                crate::platform::macos::clipboard::quarantine_file(path).unwrap();
                let output = std::process::Command::new("xattr")
                    .args(["-p", "com.apple.quarantine"])
                    .arg(path)
                    .output()
                    .unwrap();
                assert!(output.status.success());
                assert!(String::from_utf8_lossy(&output.stdout).contains("Workstation Hub"));
                Ok(())
            })
            .unwrap();
        assert!(dir.join("a.bin").exists());
        assert!(dir.join("b.bin").exists());

        let failed = ClipOffer {
            offer_id: OfferId::from([10; 16]),
            ..offer.clone()
        };
        let dir = cache.prepare_offer(failed.offer_id).unwrap();
        fs::write(dir.join("a.bin.part"), b"aa").unwrap();
        fs::write(dir.join("b.bin.part"), b"bb").unwrap();
        assert!(
            cache
                .finalize_offer_with_marker(failed.offer_id, &failed, |path| {
                    if path.file_name().is_some_and(|name| name == "b.bin.part") {
                        Err(ClipboardFileError::Io("injected marker failure".into()))
                    } else {
                        Ok(())
                    }
                })
                .is_err()
        );
        assert!(!dir.join("a.bin").exists());
        assert!(!dir.join("b.bin").exists());
    }

    #[test]
    fn lru_removes_stale_and_oversize_but_keeps_active_parts() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("clip-cache");
        let cache = FileCache::new(root);
        cache.prepare().unwrap();

        let stale = cache.root.join("stale");
        fs::create_dir(&stale).unwrap();
        let stale_file = stale.join("old.bin");
        fs::write(&stale_file, b"old").unwrap();
        let old = SystemTime::now() - MAX_CACHE_AGE - Duration::from_secs(60);
        let times = fs::FileTimes::new().set_modified(old);
        fs::File::options()
            .write(true)
            .open(&stale_file)
            .unwrap()
            .set_times(times)
            .unwrap();

        let huge = cache.root.join("huge");
        fs::create_dir(&huge).unwrap();
        let huge_file = fs::File::options()
            .write(true)
            .create_new(true)
            .open(huge.join("large.bin"))
            .unwrap();
        huge_file.set_len(MAX_CACHE_BYTES + 1).unwrap();
        drop(huge_file);

        let active = cache.root.join("active");
        fs::create_dir(&active).unwrap();
        fs::write(active.join("file.bin.part"), b"partial").unwrap();

        cache.cleanup_lru(std::slice::from_ref(&active)).unwrap();
        assert!(!stale.exists());
        assert!(!huge.exists());
        assert!(active.join("file.bin.part").is_file());
    }
}
