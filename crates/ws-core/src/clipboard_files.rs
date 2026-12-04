//! R6 文件剪贴板路径净化、连续 `.part` 前缀与跨文件分片原语。

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;
use ws_proto::clipboard::{MAX_CHUNK_BYTES, MAX_FILE_ENTRIES, MAX_FILE_TOTAL_BYTES};
use ws_proto::wire::rpc::ClipEntry;

/// 文件剪贴板错误；诊断文本不包含路径或内容。
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum ClipboardFileError {
    /// 文件名非法。
    #[error("invalid clipboard file name")]
    InvalidName,
    /// 同批名称冲突或 entries 非法。
    #[error("invalid clipboard file batch")]
    InvalidBatch,
    /// 完整路径超过平台上限。
    #[error("clipboard file path is too long")]
    PathTooLong,
    /// 缓存路径不是安全普通目录。
    #[error("unsafe clipboard cache path")]
    UnsafePath,
    /// 请求偏移不是连续已校验前缀。
    #[error("invalid clipboard resume offset")]
    InvalidOffset,
    /// 分片或总长度不符。
    #[error("clipboard file stream integrity check failed")]
    Integrity,
    /// 本地文件 I/O 失败。
    #[error("clipboard file I/O failed: {0}")]
    Io(String),
}

fn io_error(error: io::Error) -> ClipboardFileError {
    ClipboardFileError::Io(error.to_string())
}

/// 单个文件名的 UTF-8 字节上限（与常见文件系统组件上限一致，避免畸形元数据占用内存）。
pub const MAX_FILE_NAME_BYTES: usize = 255;

/// 净化单个文件名；不静默重命名，NFC 仅用于同批冲突检测。
pub fn sanitize_file_name(name: &str) -> Result<(), ClipboardFileError> {
    if name.is_empty() || name.len() > MAX_FILE_NAME_BYTES || name == "." || name == ".." {
        return Err(ClipboardFileError::InvalidName);
    }
    if name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        return Err(ClipboardFileError::InvalidName);
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.starts_with("COM") && matches!(&stem.as_bytes()[3..], [b'1'..=b'9']))
        || (stem.starts_with("LPT") && matches!(&stem.as_bytes()[3..], [b'1'..=b'9']))
        || matches!(
            stem.as_str(),
            "COM¹" | "COM²" | "COM³" | "LPT¹" | "LPT²" | "LPT³"
        );
    if reserved {
        return Err(ClipboardFileError::InvalidName);
    }
    Ok(())
}

fn conflict_key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// 校验同批名称冲突；大小写或 NFC/NFD 变体整批拒绝。
/// 最终名与另一文件的 `.part` 暂存名共用同一键空间，避免 `report` 与
/// `report.part` 在批量接收 / finalize 时互相覆盖。
pub fn validate_batch_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), ClipboardFileError> {
    let names = names.into_iter().collect::<Vec<_>>();
    let mut seen = std::collections::HashSet::new();
    for name in &names {
        sanitize_file_name(name)?;
        if !seen.insert(conflict_key(name)) {
            return Err(ClipboardFileError::InvalidBatch);
        }
    }
    for name in names {
        if !seen.insert(conflict_key(&format!("{name}.part"))) {
            return Err(ClipboardFileError::InvalidBatch);
        }
    }
    Ok(())
}

/// 校验 entries 数量、名称冲突与完整 `.part` 路径长度。
pub fn validate_file_batch(
    entries: &[ClipEntry],
    offer_dir: &Path,
    max_path: usize,
) -> Result<(), ClipboardFileError> {
    if entries.is_empty() || entries.len() > MAX_FILE_ENTRIES {
        return Err(ClipboardFileError::InvalidBatch);
    }
    validate_batch_names(entries.iter().map(|entry| entry.name.as_str()))?;
    let total = entries
        .iter()
        .try_fold(0u64, |sum, entry| sum.checked_add(entry.size))
        .filter(|value| *value <= MAX_FILE_TOTAL_BYTES)
        .ok_or(ClipboardFileError::InvalidBatch)?;
    if total > MAX_FILE_TOTAL_BYTES {
        return Err(ClipboardFileError::InvalidBatch);
    }
    for entry in entries {
        let part = offer_dir.join(format!("{}.part", entry.name));
        let len = path_units(&part);
        if len > max_path {
            return Err(ClipboardFileError::PathTooLong);
        }
    }
    Ok(())
}

fn path_units(path: &Path) -> usize {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().count()
    }
    #[cfg(not(windows))]
    {
        path.as_os_str().to_string_lossy().len()
    }
}

/// Windows `MAX_PATH`；其他平台使用保守的 4096 字节上限。
pub fn platform_max_path() -> usize {
    if cfg!(windows) { 260 } else { 4096 }
}

#[cfg(unix)]
fn reject_hard_link(metadata: &std::fs::Metadata) -> Result<(), ClipboardFileError> {
    use std::os::unix::fs::MetadataExt;
    if metadata.nlink() != 1 {
        return Err(ClipboardFileError::UnsafePath);
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn reject_hard_link(_metadata: &std::fs::Metadata) -> Result<(), ClipboardFileError> {
    Ok(())
}

/// 返回普通文件的稳定身份与修改时间，用于发送前逐片复核。
pub fn regular_file_identity(
    path: &Path,
) -> Result<([u64; 2], u64, std::time::SystemTime), ClipboardFileError> {
    let metadata = validate_regular_file(path)?;
    let modified = metadata.modified().map_err(io_error)?;
    #[cfg(windows)]
    {
        let file = File::open(path).map_err(io_error)?;
        let information = winapi_util::file::information(&file).map_err(io_error)?;
        Ok((
            [information.volume_serial_number(), information.file_index()],
            metadata.len(),
            modified,
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(([metadata.dev(), metadata.ino()], metadata.len(), modified))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        let _ = metadata;
        let _ = modified;
        Err(ClipboardFileError::UnsafePath)
    }
}

/// 校验已有路径为普通、非符号链接、非硬链接、非重解析点文件。
pub fn validate_regular_file(path: &Path) -> Result<std::fs::Metadata, ClipboardFileError> {
    let metadata = std::fs::symlink_metadata(path).map_err(io_error)?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(ClipboardFileError::UnsafePath);
    }
    #[cfg(unix)]
    reject_hard_link(&metadata)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(ClipboardFileError::UnsafePath);
        }
        let file = File::open(path).map_err(io_error)?;
        let information = winapi_util::file::information(&file).map_err(io_error)?;
        if information.number_of_links() != 1 {
            return Err(ClipboardFileError::UnsafePath);
        }
    }
    Ok(metadata)
}

/// 校验已有缓存目录链；不存在组件允许由调用方创建。
pub fn validate_directory_path(path: &Path) -> Result<(), ClipboardFileError> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
                    return Err(ClipboardFileError::UnsafePath);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(ClipboardFileError::UnsafePath);
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(())
}

/// 创建缓存目录并在 Unix 上设置为 `0700`。
pub fn ensure_cache_directory(path: &Path) -> Result<(), ClipboardFileError> {
    validate_directory_path(path)?;
    std::fs::create_dir_all(path).map_err(io_error)?;
    validate_directory_path(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    }
    Ok(())
}

fn part_path(offer_dir: &Path, name: &str) -> PathBuf {
    offer_dir.join(format!("{name}.part"))
}

/// 计算跨文件连续、已校验 `.part` 前缀长度；发现空洞即拒绝。
pub fn validated_resume_offset(
    entries: &[ClipEntry],
    offer_dir: &Path,
) -> Result<u64, ClipboardFileError> {
    validate_file_batch(entries, offer_dir, platform_max_path())?;
    let mut before = 0u64;
    let mut stopped = false;
    for entry in entries {
        if entry.size == 0 {
            continue;
        }
        let path = part_path(offer_dir, &entry.name);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                if stopped {
                    return Err(ClipboardFileError::InvalidOffset);
                }
                let metadata = validate_regular_file(&path)?;
                if metadata.len() > entry.size {
                    return Err(ClipboardFileError::InvalidOffset);
                }
                before = before
                    .checked_add(metadata.len())
                    .ok_or(ClipboardFileError::InvalidOffset)?;
                if metadata.len() < entry.size {
                    stopped = true;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                stopped = true;
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(before)
}

/// 可由文件流原语读取的普通文件字节源。
pub trait FileByteSource: Send + Sync {
    /// 文件长度。
    fn len(&self) -> u64;
    /// 是否为空文件。
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// 从文件内偏移读取，读取 0 表示意外 EOF。
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
}

/// 内存文件字节源，供测试与安全调用方使用。
#[derive(Clone)]
pub struct MemoryFile {
    bytes: Vec<u8>,
}

impl MemoryFile {
    /// 构造内存文件。
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

impl FileByteSource for MemoryFile {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let offset = usize::try_from(offset).map_err(|_| io::Error::other("offset too large"))?;
        if offset > self.bytes.len() {
            return Err(io::Error::other("offset past EOF"));
        }
        let len = buf.len().min(self.bytes.len() - offset);
        buf[..len].copy_from_slice(&self.bytes[offset..offset + len]);
        Ok(len)
    }
}

impl FileByteSource for File {
    fn len(&self) -> u64 {
        self.metadata().map(|metadata| metadata.len()).unwrap_or(0)
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::unix::fs::FileExt;
        FileExt::read_at(self, buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::windows::fs::FileExt;
        self.seek_read(buf, offset)
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let _ = offset;
        Err(io::Error::unsupported())
    }
}

fn source_total(sources: &[&dyn FileByteSource]) -> Result<u64, ClipboardFileError> {
    if sources.is_empty() || sources.len() > MAX_FILE_ENTRIES {
        return Err(ClipboardFileError::InvalidBatch);
    }
    let mut total = 0u64;
    for source in sources {
        total = total
            .checked_add(source.len())
            .filter(|value| *value <= MAX_FILE_TOTAL_BYTES)
            .ok_or(ClipboardFileError::InvalidBatch)?;
    }
    Ok(total)
}

fn fill_chunk(
    sources: &[&dyn FileByteSource],
    mut global: u64,
    target: usize,
) -> Result<Vec<u8>, ClipboardFileError> {
    let total = source_total(sources)?;
    let mut out = Vec::with_capacity(target);
    let mut source_index = 0usize;
    let mut source_start = 0u64;
    while source_index < sources.len() && source_start + sources[source_index].len() <= global {
        source_start += sources[source_index].len();
        source_index += 1;
    }
    while out.len() < target {
        if source_index >= sources.len() || global >= total {
            return Err(ClipboardFileError::Integrity);
        }
        let source = sources[source_index];
        let source_offset = global - source_start;
        let wanted = (target - out.len()).min((source.len() - source_offset) as usize);
        if wanted == 0 {
            source_start += source.len();
            source_index += 1;
            continue;
        }
        let start = out.len();
        out.resize(start + wanted, 0);
        let read = source
            .read_at(source_offset, &mut out[start..])
            .map_err(|_| ClipboardFileError::Io("file read failed".into()))?;
        if read == 0 {
            return Err(ClipboardFileError::Integrity);
        }
        out.truncate(start + read);
        global += read as u64;
        if source_offset + read as u64 == source.len() {
            source_start += source.len();
            source_index += 1;
        }
    }
    Ok(out)
}

/// 计算全局偏移 `[offset, total)` 的分片；分片可跨文件边界。
pub fn plan_file_chunks(
    sources: &[&dyn FileByteSource],
    offset: u64,
) -> Result<Vec<Vec<u8>>, ClipboardFileError> {
    let total = source_total(sources)?;
    if offset > total {
        return Err(ClipboardFileError::InvalidOffset);
    }
    let mut chunks = Vec::new();
    let mut global = offset;
    while global < total {
        let len = (total - global).min(MAX_CHUNK_BYTES as u64) as usize;
        chunks.push(fill_chunk(sources, global, len)?);
        global += len as u64;
    }
    Ok(chunks)
}

fn write_chunk_frame<W: Write>(writer: &mut W, raw: &[u8]) -> Result<(), ClipboardFileError> {
    if raw.is_empty() || raw.len() > MAX_CHUNK_BYTES {
        return Err(ClipboardFileError::Integrity);
    }
    writer
        .write_all(&(raw.len() as u32).to_be_bytes())
        .map_err(io_error)?;
    writer
        .write_all(blake3::hash(raw).as_bytes())
        .map_err(io_error)?;
    writer.write_all(raw).map_err(io_error)
}

/// 将文件按全局 offset 写成 `Chunk` 帧到同步 writer。
pub fn write_file_chunks<W: Write>(
    writer: &mut W,
    sources: &[&dyn FileByteSource],
    offset: u64,
) -> Result<(), ClipboardFileError> {
    let total = source_total(sources)?;
    if offset > total {
        return Err(ClipboardFileError::InvalidOffset);
    }
    let mut global = offset;
    while global < total {
        let len = (total - global).min(MAX_CHUNK_BYTES as u64) as usize;
        write_chunk_frame(writer, &fill_chunk(sources, global, len)?)?;
        global += len as u64;
    }
    Ok(())
}

fn open_part(path: &Path, expected_len: u64) -> Result<File, ClipboardFileError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            validate_regular_file(path)?;
            if metadata.len() != expected_len {
                return Err(ClipboardFileError::InvalidOffset);
            }
            Ok(OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(io_error)?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            Ok(options.open(path).map_err(io_error)?)
        }
        Err(error) => Err(io_error(error)),
    }
}

fn locate_segment(entries: &[ClipEntry], global: u64) -> Result<(usize, u64), ClipboardFileError> {
    let mut before = 0u64;
    for (index, entry) in entries.iter().enumerate() {
        let end = before
            .checked_add(entry.size)
            .ok_or(ClipboardFileError::InvalidBatch)?;
        if global < end || (global == end && index + 1 == entries.len() && entry.size == 0) {
            return Ok((index, global - before));
        }
        before = end;
    }
    Err(ClipboardFileError::InvalidOffset)
}

fn commit_raw_chunk(
    entries: &[ClipEntry],
    offer_dir: &Path,
    global: u64,
    raw: &[u8],
) -> Result<(), ClipboardFileError> {
    let mut consumed = 0usize;
    let mut opened: Vec<(usize, File, u64)> = Vec::new();
    while consumed < raw.len() {
        let position = global + consumed as u64;
        let (index, file_offset) = locate_segment(entries, position)?;
        let entry = &entries[index];
        let amount = (raw.len() - consumed).min((entry.size - file_offset) as usize);
        if amount == 0 {
            consumed += 1;
            continue;
        }
        let path = part_path(offer_dir, &entry.name);
        let file = open_part(&path, file_offset)?;
        let before = file.metadata().map_err(io_error)?.len();
        opened.push((index, file, before));
        consumed += amount;
    }
    for (index, mut file, before) in opened {
        let entry = &entries[index];
        let segment_start = entries[..index]
            .iter()
            .try_fold(0u64, |sum, item| sum.checked_add(item.size))
            .ok_or(ClipboardFileError::InvalidBatch)?;
        let start = global.max(segment_start) - segment_start;
        let end = (global + raw.len() as u64).min(segment_start + entry.size) - segment_start;
        let raw_start = (start + segment_start - global) as usize;
        let raw_end = (end + segment_start - global) as usize;
        if let Err(error) = file
            .seek(std::io::SeekFrom::Start(start))
            .and_then(|_| file.write_all(&raw[raw_start..raw_end]))
        {
            let _ = file.set_len(before);
            return Err(io_error(error));
        }
        file.flush().map_err(io_error)?;
    }
    Ok(())
}

/// 接收跨文件 `Chunk` 流并写入连续 `.part` 前缀；校验完整 EOF 与总长度。
pub fn receive_file_chunks<R: Read>(
    reader: &mut R,
    entries: &[ClipEntry],
    offer_dir: &Path,
    offset: u64,
) -> Result<u64, ClipboardFileError> {
    validate_file_batch(entries, offer_dir, platform_max_path())?;
    validate_directory_path(offer_dir)?;
    let total = entries
        .iter()
        .try_fold(0u64, |sum, entry| sum.checked_add(entry.size))
        .filter(|value| *value <= MAX_FILE_TOTAL_BYTES)
        .ok_or(ClipboardFileError::InvalidBatch)?;
    let existing = validated_resume_offset(entries, offer_dir)?;
    if offset != existing || offset > total {
        return Err(ClipboardFileError::InvalidOffset);
    }
    std::fs::create_dir_all(offer_dir).map_err(io_error)?;
    validate_directory_path(offer_dir)?;
    let mut global = offset;
    while global < total {
        let mut head = [0u8; 36];
        reader.read_exact(&mut head).map_err(io_error)?;
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        if len == 0 || len > MAX_CHUNK_BYTES || len as u64 > total - global {
            return Err(ClipboardFileError::Integrity);
        }
        let mut raw = vec![0u8; len];
        reader.read_exact(&mut raw).map_err(io_error)?;
        if blake3::hash(&raw).as_bytes() != &head[4..] {
            return Err(ClipboardFileError::Integrity);
        }
        commit_raw_chunk(entries, offer_dir, global, &raw)?;
        global += raw.len() as u64;
    }
    let mut extra = [0u8; 1];
    if reader.read(&mut extra).map_err(io_error)? != 0 {
        return Err(ClipboardFileError::Integrity);
    }
    for entry in entries {
        let path = part_path(offer_dir, &entry.name);
        if entry.size == 0 && !path.exists() {
            continue;
        }
        let metadata = validate_regular_file(&path)?;
        if metadata.len() != entry.size {
            return Err(ClipboardFileError::Integrity);
        }
    }
    Ok(total)
}

/// 在 QUIC 发送流上写入跨文件 `Chunk` 帧并 FIN；调用方负责整体截止时间。
pub async fn send_file_stream(
    send: &mut quinn::SendStream,
    sources: &[Arc<dyn FileByteSource>],
    offset: u64,
) -> Result<(), ClipboardFileError> {
    send_file_stream_validated_controlled(
        send,
        sources,
        offset,
        || Ok(()),
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await
}

#[cfg(test)]
async fn read_chunk_blocking(
    sources: &[Arc<dyn FileByteSource>],
    global: u64,
    len: usize,
) -> Result<Vec<u8>, ClipboardFileError> {
    read_chunk_blocking_controlled(sources, global, len, Arc::new(AtomicBool::new(false)), None)
        .await
}

async fn read_chunk_blocking_controlled(
    sources: &[Arc<dyn FileByteSource>],
    global: u64,
    len: usize,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<Vec<u8>, ClipboardFileError> {
    check_file_control(&cancel, deadline)?;
    let sources = sources.to_vec();
    tokio::task::spawn_blocking(move || {
        check_file_control(&cancel, deadline)?;
        let refs = sources
            .iter()
            .map(|source| source.as_ref())
            .collect::<Vec<_>>();
        let result = fill_chunk(&refs, global, len)?;
        check_file_control(&cancel, deadline)?;
        Ok(result)
    })
    .await
    .map_err(|_| ClipboardFileError::Io("file read task failed".into()))?
}

async fn validate_blocking<F>(
    mut validate: F,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<F, ClipboardFileError>
where
    F: FnMut() -> Result<(), ClipboardFileError> + Send + 'static,
{
    check_file_control(&cancel, deadline)?;
    let task_cancel = cancel.clone();
    let (result, validate) = tokio::task::spawn_blocking(move || {
        let result = (|| {
            check_file_control(&task_cancel, deadline)?;
            let result = validate();
            check_file_control(&task_cancel, deadline)?;
            result
        })();
        (result, validate)
    })
    .await
    .map_err(|_| ClipboardFileError::Io("file validation task failed".into()))?;
    result?;
    check_file_control(&cancel, deadline)?;
    Ok(validate)
}

/// 文件流发送缝：每片读取前后调用 `validate`，全部同步元数据校验都在阻塞池执行。
pub async fn send_file_stream_validated(
    send: &mut quinn::SendStream,
    sources: &[Arc<dyn FileByteSource>],
    offset: u64,
    validate: impl FnMut() -> Result<(), ClipboardFileError> + Send + 'static,
) -> Result<(), ClipboardFileError> {
    send_file_stream_validated_controlled(
        send,
        sources,
        offset,
        validate,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await
}

/// 带取消与截止时间的发送形式；回到异步侧后再次复核，再向 QUIC 流写分片。
pub async fn send_file_stream_validated_controlled<F>(
    send: &mut quinn::SendStream,
    sources: &[Arc<dyn FileByteSource>],
    offset: u64,
    mut validate: F,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<(), ClipboardFileError>
where
    F: FnMut() -> Result<(), ClipboardFileError> + Send + 'static,
{
    check_file_control(&cancel, deadline)?;
    let sources_for_total = sources.to_vec();
    let total_cancel = cancel.clone();
    let total = tokio::task::spawn_blocking(move || {
        check_file_control(&total_cancel, deadline)?;
        let refs = sources_for_total
            .iter()
            .map(|source| source.as_ref())
            .collect::<Vec<_>>();
        let total = source_total(&refs)?;
        check_file_control(&total_cancel, deadline)?;
        Ok(total)
    })
    .await
    .map_err(|_| ClipboardFileError::Io("file length task failed".into()))??;
    check_file_control(&cancel, deadline)?;
    if offset > total {
        return Err(ClipboardFileError::InvalidOffset);
    }
    let mut global = offset;
    while global < total {
        validate = validate_blocking(validate, cancel.clone(), deadline).await?;
        let len = (total - global).min(MAX_CHUNK_BYTES as u64) as usize;
        let raw =
            read_chunk_blocking_controlled(sources, global, len, cancel.clone(), deadline).await?;
        validate = validate_blocking(validate, cancel.clone(), deadline).await?;
        check_file_control(&cancel, deadline)?;
        let mut head = [0u8; 36];
        head[..4].copy_from_slice(&(raw.len() as u32).to_be_bytes());
        head[4..].copy_from_slice(blake3::hash(&raw).as_bytes());
        send.write_all(&head)
            .await
            .map_err(|_| ClipboardFileError::Io("stream write failed".into()))?;
        check_file_control(&cancel, deadline)?;
        send.write_all(&raw)
            .await
            .map_err(|_| ClipboardFileError::Io("stream write failed".into()))?;
        global += raw.len() as u64;
    }
    check_file_control(&cancel, deadline)?;
    send.finish()
        .map_err(|_| ClipboardFileError::Io("stream finish failed".into()))?;
    Ok(())
}

/// 从 QUIC 接收流读取跨文件 `Chunk`，验证后写入连续 `.part` 前缀。
pub async fn receive_file_stream(
    recv: &mut quinn::RecvStream,
    entries: &[ClipEntry],
    offer_dir: &Path,
    offset: u64,
) -> Result<u64, ClipboardFileError> {
    receive_file_stream_with_progress(recv, entries, offer_dir, offset, |_| {}).await
}

/// 带已校验前缀进度回调的接收流；回调在每片成功落盘后调用。
pub async fn receive_file_stream_with_progress(
    recv: &mut quinn::RecvStream,
    entries: &[ClipEntry],
    offer_dir: &Path,
    offset: u64,
    progress: impl FnMut(u64),
) -> Result<u64, ClipboardFileError> {
    receive_file_stream_with_progress_controlled(
        recv,
        entries,
        offer_dir,
        offset,
        progress,
        (),
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await
    .map(|(total, ())| total)
}

fn check_file_control(
    cancel: &AtomicBool,
    deadline: Option<Instant>,
) -> Result<(), ClipboardFileError> {
    if cancel.load(Ordering::Acquire) || deadline.is_some_and(|deadline| Instant::now() >= deadline)
    {
        return Err(ClipboardFileError::Io("file transfer cancelled".into()));
    }
    Ok(())
}

async fn blocking_file_task<G, T>(
    write_guard: G,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
    task: impl FnOnce() -> Result<T, ClipboardFileError> + Send + 'static,
) -> Result<(T, G), ClipboardFileError>
where
    G: Send + 'static,
    T: Send + 'static,
{
    check_file_control(&cancel, deadline)?;
    let (result, write_guard) = tokio::task::spawn_blocking(move || {
        let result = (|| {
            check_file_control(&cancel, deadline)?;
            let value = task()?;
            check_file_control(&cancel, deadline)?;
            Ok(value)
        })();
        (result, write_guard)
    })
    .await
    .map_err(|_| ClipboardFileError::Io("blocking file task failed".into()))?;
    let value = result?;
    Ok((value, write_guard))
}

/// 接收流的高级形式：缓存写门禁与取消标记 / 截止时间一起移入每个阻塞任务，
/// 外层取消时门禁不会提前释放，锁屏清理与下一次续传严格等待阻塞写真正退出。
#[allow(clippy::too_many_arguments)]
pub async fn receive_file_stream_with_progress_controlled<G>(
    recv: &mut quinn::RecvStream,
    entries: &[ClipEntry],
    offer_dir: &Path,
    offset: u64,
    mut progress: impl FnMut(u64),
    write_guard: G,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<(u64, G), ClipboardFileError>
where
    G: Send + 'static,
{
    check_file_control(&cancel, deadline)?;
    let entries_owned = entries.to_vec();
    let dir_owned = offer_dir.to_path_buf();
    let (setup, mut write_guard) =
        blocking_file_task(write_guard, cancel.clone(), deadline, move || {
            validate_file_batch(&entries_owned, &dir_owned, platform_max_path())?;
            validate_directory_path(&dir_owned)?;
            let total = entries_owned
                .iter()
                .try_fold(0u64, |sum, entry| sum.checked_add(entry.size))
                .filter(|value| *value <= MAX_FILE_TOTAL_BYTES)
                .ok_or(ClipboardFileError::InvalidBatch)?;
            let existing = validated_resume_offset(&entries_owned, &dir_owned)?;
            std::fs::create_dir_all(&dir_owned).map_err(io_error)?;
            validate_directory_path(&dir_owned)?;
            Ok::<_, ClipboardFileError>((total, existing))
        })
        .await?;
    let (total, existing) = setup;
    if offset != existing || offset > total {
        return Err(ClipboardFileError::InvalidOffset);
    }
    let mut global = offset;
    while global < total {
        check_file_control(&cancel, deadline)?;
        let mut head = [0u8; 36];
        recv.read_exact(&mut head)
            .await
            .map_err(|_| ClipboardFileError::Io("stream read failed".into()))?;
        check_file_control(&cancel, deadline)?;
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        if len == 0 || len > MAX_CHUNK_BYTES || len as u64 > total - global {
            return Err(ClipboardFileError::Integrity);
        }
        let mut raw = vec![0u8; len];
        recv.read_exact(&mut raw)
            .await
            .map_err(|_| ClipboardFileError::Io("stream read failed".into()))?;
        check_file_control(&cancel, deadline)?;
        if blake3::hash(&raw).as_bytes() != &head[4..] {
            return Err(ClipboardFileError::Integrity);
        }
        let raw_len = raw.len() as u64;
        let entries_for_commit = entries.to_vec();
        let dir_for_commit = offer_dir.to_path_buf();
        let (_committed, guard) =
            blocking_file_task(write_guard, cancel.clone(), deadline, move || {
                commit_raw_chunk(&entries_for_commit, &dir_for_commit, global, &raw)
            })
            .await?;
        write_guard = guard;
        global += raw_len;
        progress(global);
    }
    check_file_control(&cancel, deadline)?;
    let mut extra = [0u8; 1];
    if recv
        .read(&mut extra)
        .await
        .map_err(|_| ClipboardFileError::Io("stream read failed".into()))?
        .is_some()
    {
        return Err(ClipboardFileError::Integrity);
    }
    check_file_control(&cancel, deadline)?;
    let entries_for_verify = entries.to_vec();
    let dir_for_verify = offer_dir.to_path_buf();
    let (_verified, write_guard) =
        blocking_file_task(write_guard, cancel.clone(), deadline, move || {
            for entry in &entries_for_verify {
                let path = part_path(&dir_for_verify, &entry.name);
                if entry.size == 0 && !path.exists() {
                    continue;
                }
                if validate_regular_file(&path)?.len() != entry.size {
                    return Err(ClipboardFileError::Integrity);
                }
            }
            Ok::<_, ClipboardFileError>(())
        })
        .await?;
    check_file_control(&cancel, deadline)?;
    Ok((total, write_guard))
}

/// Windows MOTW 来源标记；通过 NTFS ADS 写入，不修改文件正文。
#[cfg(windows)]
fn write_zone_identifier(path: &Path) -> Result<(), ClipboardFileError> {
    use std::io::Write;
    let mut ads = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path.with_file_name(format!(
            "{}:Zone.Identifier",
            path.file_name().unwrap_or_default().to_string_lossy()
        )))
        .map_err(io_error)?;
    ads.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")
        .and_then(|_| ads.flush())
        .map_err(io_error)
}

/// 所有 `.part` 完整后写入来源标记并原子 rename 到最终文件名；不覆盖已有最终文件。
pub fn finalize_files(entries: &[ClipEntry], offer_dir: &Path) -> Result<(), ClipboardFileError> {
    validate_file_batch(entries, offer_dir, platform_max_path())?;
    validate_directory_path(offer_dir)?;
    for entry in entries {
        let target = offer_dir.join(&entry.name);
        if target.exists() || std::fs::symlink_metadata(&target).is_ok() {
            return Err(ClipboardFileError::UnsafePath);
        }
        let source = part_path(offer_dir, &entry.name);
        if (entry.size != 0 || source.exists())
            && validate_regular_file(&source)?.len() != entry.size
        {
            return Err(ClipboardFileError::Integrity);
        }
    }
    for entry in entries {
        let source = part_path(offer_dir, &entry.name);
        let target = offer_dir.join(&entry.name);
        if target.exists() || std::fs::symlink_metadata(&target).is_ok() {
            return Err(ClipboardFileError::UnsafePath);
        }
        if entry.size == 0 && !source.exists() {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&source).map_err(io_error)?;
            #[cfg(windows)]
            write_zone_identifier(&source)?;
            std::fs::rename(&source, &target).map_err(io_error)?;
            continue;
        }
        let metadata = validate_regular_file(&source)?;
        if metadata.len() != entry.size {
            return Err(ClipboardFileError::Integrity);
        }
        #[cfg(windows)]
        write_zone_identifier(&source)?;
        std::fs::rename(&source, &target).map_err(io_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(name: &str, size: u64) -> ClipEntry {
        ClipEntry {
            name: name.to_owned(),
            size,
            mtime: 0,
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = rand::random::<u64>();
        let path = std::env::temp_dir().join(format!(
            "ws-r6-files-{label}-{}-{nonce:016x}",
            std::process::id()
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

    struct SlowFile {
        data: Vec<u8>,
        delay: Duration,
    }

    impl FileByteSource for SlowFile {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            std::thread::sleep(self.delay);
            let start = offset as usize;
            let len = buf.len().min(self.data.len().saturating_sub(start));
            buf[..len].copy_from_slice(&self.data[start..start + len]);
            Ok(len)
        }
    }

    #[tokio::test]
    async fn blocking_file_task_holds_owned_guard_until_cancelled_task_exits() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = lock.clone().lock_owned().await;
        let started = Arc::new(tokio::sync::Notify::new());
        let task_started = started.clone();
        let task = tokio::spawn(async move {
            let _ = blocking_file_task(guard, Arc::new(AtomicBool::new(false)), None, move || {
                task_started.notify_one();
                std::thread::sleep(Duration::from_millis(150));
                Ok(())
            })
            .await;
        });
        started.notified().await;
        task.abort();
        assert!(
            lock.clone().try_lock_owned().is_err(),
            "cancelled outer future must not release the guard while blocking work lives"
        );
        tokio::time::sleep(Duration::from_millis(220)).await;
        assert!(lock.clone().try_lock_owned().is_ok());
    }

    #[test]
    fn blocking_file_task_rechecks_cancel_after_queueing() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            let guard = lock.clone().lock_owned().await;
            let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let task_ran = ran.clone();
            let cancel = Arc::new(AtomicBool::new(false));

            let (blocker_started_tx, blocker_started_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                blocker_started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            blocker_started_rx.await.unwrap();

            let mut queued = Box::pin(blocking_file_task(guard, cancel.clone(), None, move || {
                task_ran.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }));
            std::future::poll_fn(|cx| {
                use std::task::Poll;
                Poll::Ready(queued.as_mut().poll(cx).is_pending())
            })
            .await;
            cancel.store(true, Ordering::Release);
            release_tx.send(()).unwrap();
            blocker.await.unwrap();

            assert!(queued.await.is_err());
            assert_eq!(ran.load(Ordering::Relaxed), 0);
        });
    }

    #[tokio::test]
    async fn blocking_file_task_cancel_prevents_disk_work() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = lock.clone().lock_owned().await;
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let task_ran = ran.clone();
        let cancel = Arc::new(AtomicBool::new(true));
        let result = blocking_file_task(guard, cancel, None, move || {
            task_ran.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(ran.load(Ordering::Relaxed), 0);
        assert!(lock.clone().try_lock_owned().is_ok());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn validation_runs_off_tokio_worker_and_honors_cancel() {
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let validation_ran = ran.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut started_tx = Some(started_tx);
        let runtime_tid = std::thread::current().id();
        let validate = move || {
            assert_ne!(std::thread::current().id(), runtime_tid);
            let blocking_thread = std::thread::current().id();
            if let Some(tx) = started_tx.take() {
                tx.send(blocking_thread).unwrap();
            }
            release_rx.recv().unwrap();
            validation_ran.fetch_add(1, Ordering::Relaxed);
            Ok(())
        };
        let worker_thread = std::thread::current().id();
        let validation = tokio::spawn(validate_blocking(
            validate,
            Arc::new(AtomicBool::new(false)),
            None,
        ));
        let blocking_thread = started_rx.await.unwrap();
        assert_ne!(blocking_thread, worker_thread);

        // The current-thread runtime must keep progressing while validation is still blocked.
        let bypass = tokio::spawn(async { 42u8 });
        assert_eq!(bypass.await.unwrap(), 42);
        assert_eq!(ran.load(Ordering::Relaxed), 0);
        assert!(!validation.is_finished());
        release_tx.send(()).unwrap();
        drop(validation.await.unwrap().unwrap());
        assert_eq!(ran.load(Ordering::Relaxed), 1);

        let cancelled_ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancelled_task_ran = cancelled_ran.clone();
        let result = validate_blocking(
            move || {
                cancelled_task_ran.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            Arc::new(AtomicBool::new(true)),
            None,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(cancelled_ran.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn slow_file_read_is_cancellable_without_blocking_tokio_worker() {
        let source: Arc<dyn FileByteSource> = Arc::new(SlowFile {
            data: b"abcdef".to_vec(),
            delay: Duration::from_millis(250),
        });
        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_millis(30),
            read_chunk_blocking(&[source], 0, 6),
        )
        .await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_millis(200));
        let worker = tokio::spawn(async {
            tokio::task::yield_now().await;
            42u8
        });
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(100), worker)
                .await
                .unwrap()
                .unwrap(),
            42
        );
        // 等待已取消的底层有界读任务自然结束，避免测试间共享 blocking pool。
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    #[test]
    fn sanitizes_windows_names_ads_paths_and_controls() {
        for valid in ["report.txt", "文件.txt", "COM10.txt", "LPT0.txt"] {
            assert!(sanitize_file_name(valid).is_ok(), "rejected {valid}");
        }
        for invalid in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "/absolute",
            "C:file",
            "CON",
            "con.txt",
            "PRN.log",
            "AUX",
            "NUL",
            "COM1.txt",
            "LPT9",
            "a:b",
            "a<b",
            "a>b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "a\0b",
            "a\nb",
            "trailing.",
            "trailing ",
        ] {
            assert!(sanitize_file_name(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn rejects_oversized_names_and_final_part_collisions() {
        assert!(sanitize_file_name(&"x".repeat(MAX_FILE_NAME_BYTES)).is_ok());
        assert_eq!(
            sanitize_file_name(&"x".repeat(MAX_FILE_NAME_BYTES + 1)),
            Err(ClipboardFileError::InvalidName)
        );
        assert_eq!(
            validate_batch_names(["report", "report.part"]),
            Err(ClipboardFileError::InvalidBatch)
        );
        assert_eq!(
            validate_batch_names(["Report", "report.PART"]),
            Err(ClipboardFileError::InvalidBatch)
        );
        let composed = "caf\u{e9}";
        let decomposed = "cafe\u{301}";
        assert_eq!(
            validate_batch_names([composed, &format!("{decomposed}.part")]),
            Err(ClipboardFileError::InvalidBatch)
        );
    }

    #[test]
    fn rejects_case_and_nfc_nfd_batch_conflicts() {
        assert!(validate_batch_names(["Report.txt", "other.txt"]).is_ok());
        assert!(validate_batch_names(["Report.txt", "report.txt"]).is_err());
        let composed = "caf\u{e9}.txt";
        let decomposed = "cafe\u{301}.txt";
        assert!(validate_batch_names([composed, decomposed]).is_err());
    }

    #[test]
    fn validates_part_path_max_path() {
        let dir = temp_dir("max-path");
        let long = format!("{}.txt", "x".repeat(250));
        assert_eq!(
            validate_file_batch(&[entry(&long, 1)], &dir, 260),
            Err(ClipboardFileError::PathTooLong)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resume_offset_requires_contiguous_prefix_and_rejects_holes() {
        let dir = temp_dir("resume");
        let entries = [entry("a.bin", 4), entry("b.bin", 3)];
        std::fs::write(part_path(&dir, "a.bin"), b"abcd").unwrap();
        assert_eq!(validated_resume_offset(&entries, &dir).unwrap(), 4);
        std::fs::write(part_path(&dir, "b.bin"), b"ef").unwrap();
        assert_eq!(validated_resume_offset(&entries, &dir).unwrap(), 6);
        std::fs::remove_file(part_path(&dir, "a.bin")).unwrap();
        assert_eq!(
            validated_resume_offset(&entries, &dir),
            Err(ClipboardFileError::InvalidOffset)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chunks_cross_file_boundaries_and_resume_at_global_offset() {
        let a = MemoryFile::new(b"abc".to_vec());
        let b = MemoryFile::new(b"defgh".to_vec());
        let sources: [&dyn FileByteSource; 2] = [&a, &b];
        let chunks = plan_file_chunks(&sources, 2).unwrap();
        assert_eq!(chunks, vec![b"cdefgh".to_vec()]);
        let mut encoded = Vec::new();
        write_file_chunks(&mut encoded, &sources, 0).unwrap();
        let mut decoded = Vec::new();
        let mut cursor = std::io::Cursor::new(encoded);
        loop {
            let mut head = [0u8; 36];
            if cursor.read_exact(&mut head).is_err() {
                break;
            }
            let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
            let mut raw = vec![0u8; len];
            cursor.read_exact(&mut raw).unwrap();
            assert_eq!(blake3::hash(&raw).as_bytes(), &head[4..]);
            decoded.extend_from_slice(&raw);
        }
        assert_eq!(decoded, b"abcdefgh");
    }

    #[test]
    fn receive_rejects_bad_hash_extra_bytes_and_finalizes_atomically() {
        let dir = temp_dir("receive");
        let entries = [entry("a.bin", 2), entry("b.bin", 2)];
        let raw = b"abcd";
        let mut stream = Vec::new();
        stream.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        stream.extend_from_slice(blake3::hash(raw).as_bytes());
        stream.extend_from_slice(raw);
        assert_eq!(
            receive_file_chunks(&mut std::io::Cursor::new(&stream), &entries, &dir, 0).unwrap(),
            4
        );
        finalize_files(&entries, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("a.bin")).unwrap(), b"ab");
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), b"cd");
        assert!(!part_path(&dir, "a.bin").exists());

        let dir2 = temp_dir("bad-hash");
        stream[36] ^= 1;
        assert_eq!(
            receive_file_chunks(&mut std::io::Cursor::new(&stream), &entries, &dir2, 0),
            Err(ClipboardFileError::Integrity)
        );
        let dir3 = temp_dir("extra");
        let mut extra = Vec::new();
        extra.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        extra.extend_from_slice(blake3::hash(raw).as_bytes());
        extra.extend_from_slice(raw);
        extra.push(0);
        assert_eq!(
            receive_file_chunks(&mut std::io::Cursor::new(extra), &entries, &dir3, 0),
            Err(ClipboardFileError::Integrity)
        );
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(dir2).unwrap();
        std::fs::remove_dir_all(dir3).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn finalized_files_receive_zone_identifier_marker() {
        let dir = temp_dir("zone");
        let entries = [entry("marked.txt", 2)];
        std::fs::write(part_path(&dir, "marked.txt"), b"ok").unwrap();
        finalize_files(&entries, &dir).unwrap();
        let marker = std::fs::read_to_string(dir.join("marked.txt:Zone.Identifier")).unwrap();
        assert_eq!(marker, "[ZoneTransfer]\r\nZoneId=3\r\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn completed_parts_resume_from_verified_prefix() {
        let dir = temp_dir("receive-resume");
        let entries = [entry("a.bin", 2), entry("b.bin", 2)];
        std::fs::write(part_path(&dir, "a.bin"), b"ab").unwrap();
        let raw = b"cd";
        let mut stream = Vec::new();
        stream.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        stream.extend_from_slice(blake3::hash(raw).as_bytes());
        stream.extend_from_slice(raw);
        assert_eq!(
            receive_file_chunks(&mut std::io::Cursor::new(stream), &entries, &dir, 2).unwrap(),
            4
        );
        finalize_files(&entries, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), b"cd");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
