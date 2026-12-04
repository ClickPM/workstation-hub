//! Windows 剪贴板协调器（R5/R6）：远端 offer 接入、出站捕获发送、状态快照与取消。
//!
//! 关键不变量：
//! 1. 绝不记录 / 持久化剪贴板正文、ticket 或完整 hash；`recent` 只保留完成的元数据。
//! 2. 仅在 peer 已 opt-in 且当前有 live 授权路由时才读取本机剪贴板内容。
//! 3. 单 worker 串行处理双向传输（全局同一时刻至多一个正文任务）；`WM_CLIPBOARDUPDATE`
//!    高频通知经 watch 合并，忙碌期间不读取，完成后按最新序号重新判定。
//! 4. 授权门禁只有两道：registry 租约（reconcile 唯一权威失效）与当前任务租约
//!    （`clipboard.cancel` 只取消当前任务，绝不毒化未来任务）。平台 apply 在提交前
//!    以 `lock_live` 双守卫（registry → job 固定顺序）做最终判定，把取消 / 变更与提交排序。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{Mutex as TokioMutex, OwnedMutexGuard, mpsc};
use ws_core::HostId;
use ws_core::channel::{ChannelHandle, ClipboardRoute};
use ws_core::client::connect_data;
use ws_core::clipboard::{
    ClipPayload, confirm_sent, receive_payload, send_applied, send_payload, wait_applied,
    write_header,
};
use ws_core::clipboard_files::{self, ClipboardFileError, FileByteSource};
use ws_proto::clipboard::{FILES_MIME, MAX_IMAGE_PIXELS, TICKET_TTL_S, validate_offer};
use ws_proto::local::{
    ClipboardDirection, LocalClipboardEntry, LocalClipboardFileOffer, LocalClipboardFileState,
    LocalClipboardPullResult, LocalClipboardPullStatus, LocalClipboardState, SnapshotClipboard,
};
use ws_proto::wire::ids::{InstanceId, OfferId, SessionId};
use ws_proto::wire::rpc::Delivery;
use ws_proto::wire::rpc::{
    ClipOffer, ClipboardKind, ClipboardOrigin, ClipboardPullParams, RpcCall, RpcResult,
};

use crate::clipboard_cache;
use crate::registry::{ClipboardLease, HostRegistry};
use crate::win32::clipboard::{CapturedFiles, ClipboardPort, FileApplyControl, file_apply_phase};
use crate::win32::crash;

const JOB_QUEUE_LEN: usize = 16;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RECENT: usize = 8;
const MAX_PENDING_FILES: usize = 64;
const MAX_PENDING_FILE_METADATA_BYTES: usize = 64 * 1024;
/// 全部主机 `pending_files` 的 CBOR 编码总预算；为其它 snapshot topic 留足余量。
pub const MAX_SNAPSHOT_FILE_METADATA_BYTES: usize = 256 * 1024;
const FILE_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const FILE_TRANSFER_TIMEOUT: Duration = Duration::from_secs(120);

/// 最新在前的有界插入：满容量时淘汰最旧（尾部）。
fn push_recent(ring: &mut VecDeque<LocalClipboardEntry>, entry: LocalClipboardEntry) {
    ring.push_front(entry);
    while ring.len() > MAX_RECENT {
        ring.pop_back();
    }
}

/// 自动落盘仅限已启用 macOS 主机，且单项与总量都不超过该主机上限。
fn should_auto_fetch(host: &ws_proto::config::hosts::HostConfig, offer: &ClipOffer) -> bool {
    host.os == ws_proto::config::hosts::Os::Macos
        && host.enabled
        && host.clipboard.enabled
        && host.clipboard.auto_fetch_files
        && offer.total_bytes <= host.clipboard.auto_fetch_max_bytes
        && offer
            .entries
            .iter()
            .all(|entry| entry.size <= host.clipboard.auto_fetch_max_bytes)
}

fn validate_file_offer_metadata(offer: &ClipOffer) -> Result<(), ClipboardFileError> {
    if offer.kind != ClipboardKind::File
        || offer.mimes.as_slice() != [FILES_MIME]
        || offer.image.is_some()
        || offer.entries.is_empty()
        || offer.entries.len() > ws_proto::clipboard::MAX_FILE_ENTRIES
    {
        return Err(ClipboardFileError::InvalidBatch);
    }
    clipboard_files::validate_batch_names(offer.entries.iter().map(|entry| entry.name.as_str()))?;
    let total = offer
        .entries
        .iter()
        .try_fold(0u64, |sum, entry| sum.checked_add(entry.size))
        .filter(|total| *total <= ws_proto::clipboard::MAX_FILE_TOTAL_BYTES)
        .ok_or(ClipboardFileError::InvalidBatch)?;
    if total != offer.total_bytes {
        return Err(ClipboardFileError::InvalidBatch);
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn local_file_offer(record: &FileRecord) -> LocalClipboardFileOffer {
    let entries: Vec<ws_proto::local::LocalClipboardFileEntry> = record
        .offer
        .entries
        .iter()
        .map(|entry| ws_proto::local::LocalClipboardFileEntry {
            name: entry.name.clone(),
            size: entry.size,
        })
        .collect();
    let display_name = if entries.len() == 1 {
        entries[0].name.clone()
    } else {
        format!("{} files", entries.len())
    };
    LocalClipboardFileOffer {
        offer_id: record.offer.offer_id,
        direction: ClipboardDirection::Incoming,
        timestamp_ms: record.timestamp_ms,
        total_bytes: record.offer.total_bytes,
        file_count: entries.len() as u32,
        display_name,
        entries,
        state: record.state,
        bytes_done: Some(record.bytes_done),
    }
}

fn pending_file_metadata_bytes(offer: &ClipOffer) -> usize {
    offer
        .entries
        .iter()
        .map(|entry| entry.name.len() + 64)
        .sum::<usize>()
        .saturating_add(128)
}

fn encoded_file_offer_bytes(offer: &LocalClipboardFileOffer) -> usize {
    ws_proto::local::encode_raw(offer)
        .map(|raw| raw.as_bytes().len())
        .unwrap_or(usize::MAX)
}

/// 按确定性顺序裁剪较旧条目；活跃 / 最新优先，单主机 64 KiB 上限仍由入队路径保证。
fn trim_snapshot_file_budget(items: &mut [LocalClipboardState]) {
    let mut candidates = Vec::new();
    for (host_index, item) in items.iter().enumerate() {
        if let Some(files) = &item.pending_files {
            for (file_index, offer) in files.iter().enumerate() {
                let priority = match offer.state {
                    LocalClipboardFileState::Pulling => 0,
                    LocalClipboardFileState::Pending => 1,
                    LocalClipboardFileState::Completed
                    | LocalClipboardFileState::Failed
                    | LocalClipboardFileState::Expired => 2,
                    LocalClipboardFileState::Unknown => 3,
                };
                candidates.push((
                    priority,
                    std::cmp::Reverse(offer.timestamp_ms),
                    host_index,
                    file_index,
                    *offer.offer_id.as_bytes(),
                    encoded_file_offer_bytes(offer),
                ));
            }
        }
    }
    candidates.sort_by_key(|a| (a.0, a.1, a.2, a.4));
    let mut selected = vec![HashSet::<[u8; 16]>::new(); items.len()];
    let mut used = 0usize;
    for (_, _, host_index, _, offer_id, bytes) in candidates {
        if used.saturating_add(bytes) > MAX_SNAPSHOT_FILE_METADATA_BYTES {
            continue;
        }
        used += bytes;
        selected[host_index].insert(offer_id);
    }
    for (item, keep) in items.iter_mut().zip(selected) {
        if let Some(files) = item.pending_files.as_mut() {
            files.retain(|offer| keep.contains(offer.offer_id.as_bytes()));
        }
    }
}

fn validate_captured_files_with_identities(
    captured: &CapturedFiles,
    identities: &[[u64; 2]],
) -> Result<(), ClipboardFileError> {
    if captured.paths.len() != captured.entries.len()
        || captured.paths.is_empty()
        || captured.paths.len() > ws_proto::clipboard::MAX_FILE_ENTRIES
        || (!identities.is_empty() && identities.len() != captured.paths.len())
    {
        return Err(ClipboardFileError::InvalidBatch);
    }
    clipboard_files::validate_batch_names(
        captured.entries.iter().map(|entry| entry.name.as_str()),
    )?;
    for (index, (path, entry)) in captured.paths.iter().zip(&captured.entries).enumerate() {
        let (identity, size, modified) = clipboard_files::regular_file_identity(path)?;
        let mtime = modified
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ClipboardFileError::Integrity)?
            .as_millis();
        let mtime = i64::try_from(mtime).map_err(|_| ClipboardFileError::Integrity)?;
        if size != entry.size || mtime != entry.mtime {
            return Err(ClipboardFileError::Integrity);
        }
        if !identities.is_empty() && identities.get(index) != Some(&identity) {
            return Err(ClipboardFileError::Integrity);
        }
    }
    Ok(())
}

fn exceeds_local_dib_budget(offer: &ClipOffer) -> bool {
    if offer.kind != ClipboardKind::Image {
        return false;
    }
    let Some(info) = offer.image.as_ref() else {
        return true;
    };
    let Some(total) = (info.w as usize)
        .checked_mul(info.h as usize)
        .and_then(|n| n.checked_mul(4))
        .and_then(|px| 124usize.checked_add(px))
    else {
        return true;
    };
    total > crate::win32::clipboard::MAX_DIB_BYTES
}

struct Inner {
    /// 按当前已认证对端 SPKI 标记的完成元数据：身份并发变更时绝不暴露错配数据。
    recent: HashMap<String, (HostId, VecDeque<LocalClipboardEntry>)>,
    /// 每台主机仅保留当前 peer+instance 的最高序号：`(HostId, InstanceId, highest seq)`。
    high_water: HashMap<String, (HostId, InstanceId, u64)>,
    outbound_seq: u64,
    /// 每主机新到旧文件 offer；completed 保留用于幂等，总量最多 64。
    files: HashMap<String, VecDeque<FileRecord>>,
    /// 本地 OS 提交与后处理期间显式保护的 offer；独立于对外 `Completed` 状态。
    active_file_commits: HashSet<(HostId, OfferId)>,
    /// 失败后待重试的 Windows 出站文件；来源 / 会话未变时复用原 offer_id。
    outbound_files: HashMap<String, OutboundFileRecord>,
    /// 锁屏期间拒绝所有新缓存写入与拉取。
    session_locked: bool,
    /// 每次锁屏单调递增；用于识别 snapshot 元数据采样后发生的锁屏 / 解锁。
    lock_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilePullRefresh {
    Ready,
    Expired,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilePullMode {
    Automatic,
    Manual,
}

#[derive(Clone)]
struct FileRecord {
    offer: ClipOffer,
    peer: HostId,
    session: SessionId,
    instance: InstanceId,
    timestamp_ms: u64,
    /// Mac→Win 文件 offer 的本地保守截止（契约 TTL 60 秒）。
    expires: Instant,
    state: LocalClipboardFileState,
    bytes_done: u64,
}

struct OfferJob {
    host_id: String,
    peer: HostId,
    session: SessionId,
    instance: InstanceId,
    offer: ClipOffer,
    /// 入队时刻的本机剪贴板序号：延迟的 offer 不得使用更晚的序号基线。
    expected_os_seq: u32,
}

#[derive(Clone)]
struct OutboundFileRecord {
    captured: CapturedFiles,
    logical_seq: u64,
    offer_id: OfferId,
    session: SessionId,
    instance: InstanceId,
}

enum Job {
    Inbound(Box<OfferJob>),
    PullFile {
        host_id: String,
        offer_id: OfferId,
        expected_os_seq: u32,
    },
    RetryOutbound {
        host_id: String,
    },
}

struct PreparedFileApply<S> {
    paths: Vec<PathBuf>,
    send: S,
    conn: ws_core::clipboard::DataConnection,
    write_route: ClipboardRoute,
    bytes_done: u64,
    cache_guard: OwnedMutexGuard<()>,
}

enum FileTransferOutcome<S> {
    Prepared(Box<PreparedFileApply<S>>),
    Expired { bytes_done: u64 },
}

/// 本地文件拉取错误；消息固定且不含路径、票据或正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPullError {
    /// 协议错误码。
    pub code: ws_proto::error_code::ErrorCode,
    /// 安全说明。
    pub message: &'static str,
}

type TransferObserver = Arc<dyn Fn(&str, &LocalClipboardEntry) + Send + Sync>;

#[cfg(test)]
type CompletionNotifyHook = Arc<dyn Fn(&str) + Send + Sync>;

#[cfg(test)]
type SnapshotHostHook = Arc<dyn Fn(usize) + Send + Sync>;

#[cfg(test)]
type OfferBeforeInnerHook = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
type OfferAfterInnerHook = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
type SnapshotLeaseHook = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
type SnapshotAfterTrimHook = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
struct FileConfirmGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    connection: StdMutex<Option<ws_core::clipboard::DataConnection>>,
    applied_ok: StdMutex<Option<bool>>,
    confirm_ok: StdMutex<Option<bool>>,
}

#[cfg(test)]
struct CacheMaintenanceGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

/// 当前任务租约的 RAII 清理：无论完成 / 超时 / 取消 / abort 路径退出，
/// `active` 都被清空，绝不把失效任务留给下一次判定。
struct ActiveGuard<'a> {
    active: &'a StdMutex<Option<(String, ClipboardLease)>>,
    lease: ClipboardLease,
}

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        // 先失效任务租约（invalidate 内部锁随 send_replace 结束即释放），再取 active 锁；
        // cancel 方向为 active → lease，此处串行不嵌套，杜绝反向锁序。
        self.lease.invalidate();
        if let Ok(mut active) = self.active.lock()
            && let Some((_, current)) = &*active
            && current.same(&self.lease)
        {
            *active = None;
        }
    }
}

/// 文件 offer 的活跃目录保护；从本地提交前一直持有到缓存后处理结束。
/// 保护键独立于对外状态，避免 `on_applied` 提前置 `Completed` 时 LRU 失去保护。
struct ActiveFileGuard<'a> {
    inner: &'a StdMutex<Inner>,
    key: (HostId, OfferId),
}

impl<'a> ActiveFileGuard<'a> {
    fn new(inner: &'a StdMutex<Inner>, key: (HostId, OfferId)) -> Self {
        inner
            .lock()
            .expect("clipboard inner")
            .active_file_commits
            .insert(key);
        Self { inner, key }
    }
}

impl Drop for ActiveFileGuard<'_> {
    fn drop(&mut self) {
        self.inner
            .lock()
            .expect("clipboard inner")
            .active_file_commits
            .remove(&self.key);
    }
}

/// Windows 剪贴板协调器；拥有可选平台端口、注册表引用、有界状态与单 worker。
pub struct ClipboardCoordinator {
    registry: Arc<HostRegistry>,
    port: Option<ClipboardPort>,
    inner: Arc<StdMutex<Inner>>,
    /// bit 0 为锁屏状态，高 63 位为 `Inner::lock_epoch`；供 offer 无锁入口快速拒绝并识别跨锁采样。
    lock_state: AtomicU64,
    /// 当前在途任务 `(host_id, job lease)`；与 registry 租约相互独立。
    active: StdMutex<Option<(String, ClipboardLease)>>,
    /// 文件缓存操作门禁；锁屏磁盘清理等待在途写入退出后再执行。
    cache_lock: Arc<TokioMutex<()>>,
    jobs_tx: mpsc::Sender<Job>,
    jobs_rx: StdMutex<Option<mpsc::Receiver<Job>>>,
    on_transfer: Option<TransferObserver>,
    /// worker 启动后填入，用于把文件终态主动推给 UI。
    state_notify: StdMutex<Option<mpsc::Sender<String>>>,
    #[cfg(test)]
    file_transfer_timeout: Duration,
    #[cfg(test)]
    cache_max_bytes: u64,
    #[cfg(test)]
    file_confirm_gate: StdMutex<Option<Arc<FileConfirmGate>>>,
    #[cfg(test)]
    completion_notify_hook: StdMutex<Option<CompletionNotifyHook>>,
    #[cfg(test)]
    platform_task_done_hook: StdMutex<Option<CompletionNotifyHook>>,
    #[cfg(test)]
    cache_maintenance_gate: StdMutex<Option<Arc<CacheMaintenanceGate>>>,
    #[cfg(test)]
    snapshot_host_hook: StdMutex<Option<SnapshotHostHook>>,
    #[cfg(test)]
    snapshot_lease_hook: StdMutex<Option<SnapshotLeaseHook>>,
    #[cfg(test)]
    snapshot_after_trim_hook: StdMutex<Option<SnapshotAfterTrimHook>>,
    #[cfg(test)]
    offer_before_inner_hook: StdMutex<Option<OfferBeforeInnerHook>>,
    #[cfg(test)]
    offer_after_inner_hook: StdMutex<Option<OfferAfterInnerHook>>,
}

impl ClipboardCoordinator {
    /// 构造协调器；`port` 为 `None` 时全部主机 `supported=false` 且不读取本机剪贴板。
    pub fn new(registry: Arc<HostRegistry>, port: Option<ClipboardPort>) -> Arc<Self> {
        Self::new_with_transfer_observer(registry, port, None)
    }

    /// 构造协调器并可选观察已完成传输元数据；观察者不得接触正文、哈希或票据。
    pub fn new_with_transfer_observer(
        registry: Arc<HostRegistry>,
        port: Option<ClipboardPort>,
        observer: Option<TransferObserver>,
    ) -> Arc<Self> {
        let (jobs_tx, jobs_rx) = mpsc::channel(JOB_QUEUE_LEN);
        let cache_root = registry.paths().clipboard_cache_dir();
        if let Err(error) = clipboard_cache::ensure_root(&cache_root) {
            tracing::warn!(%error, "failed to secure clipboard cache");
        } else if let Err(error) =
            clipboard_cache::cleanup(&cache_root, &HashSet::new(), std::time::SystemTime::now())
        {
            tracing::warn!(%error, "failed clean clipboard cache");
        }
        Arc::new(Self {
            registry,
            port,
            inner: Arc::new(StdMutex::new(Inner {
                recent: HashMap::new(),
                high_water: HashMap::new(),
                outbound_seq: 0,
                files: HashMap::new(),
                active_file_commits: HashSet::new(),
                outbound_files: HashMap::new(),
                session_locked: false,
                lock_epoch: 0,
            })),
            lock_state: AtomicU64::new(0),
            active: StdMutex::new(None),
            cache_lock: Arc::new(TokioMutex::new(())),
            jobs_tx,
            jobs_rx: StdMutex::new(Some(jobs_rx)),
            on_transfer: observer,
            state_notify: StdMutex::new(None),
            #[cfg(test)]
            file_transfer_timeout: FILE_TRANSFER_TIMEOUT,
            #[cfg(test)]
            cache_max_bytes: clipboard_cache::MAX_CACHE_BYTES,
            #[cfg(test)]
            file_confirm_gate: StdMutex::new(None),
            #[cfg(test)]
            completion_notify_hook: StdMutex::new(None),
            #[cfg(test)]
            platform_task_done_hook: StdMutex::new(None),
            #[cfg(test)]
            cache_maintenance_gate: StdMutex::new(None),
            #[cfg(test)]
            snapshot_host_hook: StdMutex::new(None),
            #[cfg(test)]
            snapshot_lease_hook: StdMutex::new(None),
            #[cfg(test)]
            snapshot_after_trim_hook: StdMutex::new(None),
            #[cfg(test)]
            offer_before_inner_hook: StdMutex::new(None),
            #[cfg(test)]
            offer_after_inner_hook: StdMutex::new(None),
        })
    }

    /// 主机移除 / 身份变更：清除高水位与历史元数据（设置翻转不清历史，
    /// 由 registry 租约失效表达，避免 stale replay）。
    pub fn purge_host(&self, host_id: &str) {
        let mut inner = self.inner.lock().expect("clipboard inner");
        inner.high_water.remove(host_id);
        inner.recent.remove(host_id);
        inner.files.remove(host_id);
        inner.outbound_files.remove(host_id);
    }

    /// `clipboard.cancel`：仅当存在匹配主机的**当前在途**任务且仍 live 时取消它；
    /// 每次任务使用全新租约，取消绝不毒化后续任务。空闲返回 false。
    pub fn cancel(&self, host_id: &str) -> bool {
        let active = self.active.lock().expect("clipboard active");
        match &*active {
            Some((id, lease)) if id == host_id && lease.live() => {
                lease.invalidate();
                true
            }
            _ => false,
        }
    }

    /// Windows 锁屏：立即拒绝新任务、失效在途任务并清空内存元数据；
    /// 磁盘缓存清空等待写入门禁释放，绝不提前清空活跃文件提交保护。
    pub fn on_session_locked(&self) {
        self.shutdown();
        {
            let mut inner = self.inner.lock().expect("clipboard inner");
            inner.session_locked = true;
            inner.lock_epoch = inner.lock_epoch.wrapping_add(1) & (u64::MAX >> 1);
            inner.files.clear();
            inner.recent.clear();
            inner.high_water.clear();
            inner.outbound_files.clear();
            self.lock_state
                .store((inner.lock_epoch << 1) | 1, Ordering::Release);
        }
        let root = self.registry.paths().clipboard_cache_dir();
        if let Ok(_guard) = self.cache_lock.try_lock() {
            Self::clear_locked_cache_disk(&root);
        } else {
            let cache_lock = self.cache_lock.clone();
            tokio::spawn(async move {
                let _guard = cache_lock.lock().await;
                Self::clear_locked_cache_disk(&root);
            });
        }
    }

    fn clear_locked_cache_disk(root: &std::path::Path) {
        if let Err(error) = clipboard_cache::clear(root) {
            tracing::warn!(%error, "failed to clear clipboard cache on session lock");
        }
    }

    /// Windows 解锁：恢复自动拉取与手动拉取；缓存仍保持锁屏时的空状态。
    pub fn on_session_unlocked(&self) {
        let mut inner = self.inner.lock().expect("clipboard inner");
        inner.session_locked = false;
        self.lock_state
            .store(inner.lock_epoch << 1, Ordering::Release);
    }

    /// 进程关停：失效当前任务租约（registry 租约由 `HostRegistry::shutdown` 失效）。
    pub fn shutdown(&self) {
        if let Some((_, lease)) = self.active.lock().expect("clipboard active").take() {
            lease.invalidate();
        }
    }

    /// 远端 offer（仅元数据）入队；队列满或元数据非法时丢弃，绝不读取正文。
    pub fn offer(
        &self,
        host_id: String,
        peer: HostId,
        session: SessionId,
        instance: InstanceId,
        offer: ClipOffer,
    ) {
        let entry_lock = self.lock_state.load(Ordering::Acquire);
        if (entry_lock & 1) != 0 {
            return;
        }
        let entry_epoch = entry_lock >> 1;
        // OS 序号必须在等待 Inner 之前采样：等待期间用户的新复制会使序号推进，
        // 后续应用据此放弃旧任务，绝不能把旧 offer 覆盖到新复制之上。
        // `ClipboardPort::sequence()` 只读取 Win32 sequence / mock atomic，不接触 Inner 或 lease。
        let Some(port) = &self.port else { return };
        let expected_os_seq = port.sequence();
        if expected_os_seq == 0 {
            return;
        }
        #[cfg(test)]
        {
            let hook = self
                .offer_before_inner_hook
                .lock()
                .expect("clipboard offer before inner hook")
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        // 锁屏检查、元数据校验与写入仍共享同一 Inner 临界区，保持锁屏排序原子性。
        let mut inner = self.inner.lock().expect("clipboard inner");
        if inner.session_locked || inner.lock_epoch != entry_epoch {
            return;
        }
        #[cfg(test)]
        {
            let hook = self
                .offer_after_inner_hook
                .lock()
                .expect("clipboard offer after inner hook")
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        if validate_offer(&offer, ClipboardOrigin::Macos, MAX_IMAGE_PIXELS).is_err()
            || exceeds_local_dib_budget(&offer)
        {
            return;
        }
        if offer.kind == ClipboardKind::File && validate_file_offer_metadata(&offer).is_err() {
            return;
        }
        // 所有 offer 先通过认证源 `(peer, instance, seq)` 严格单调防重放，再暴露元数据。
        let stale = match inner.high_water.get(&host_id) {
            Some((known_peer, known_instance, high)) => {
                *known_peer == peer && *known_instance == instance && offer.seq <= *high
            }
            None => false,
        };
        if stale {
            return;
        }
        inner
            .high_water
            .insert(host_id.clone(), (peer, instance, offer.seq));
        if offer.kind == ClipboardKind::File {
            let records = inner.files.entry(host_id.clone()).or_default();
            if records
                .iter()
                .any(|record| record.offer.offer_id == offer.offer_id)
            {
                return;
            }
            records.push_front(FileRecord {
                offer: offer.clone(),
                peer,
                session,
                instance,
                timestamp_ms: now_ms(),
                expires: Instant::now() + Duration::from_secs(u64::from(TICKET_TTL_S)),
                state: LocalClipboardFileState::Pending,
                bytes_done: 0,
            });
            while records.len() > MAX_PENDING_FILES
                || records
                    .iter()
                    .map(|record| pending_file_metadata_bytes(&record.offer))
                    .sum::<usize>()
                    > MAX_PENDING_FILE_METADATA_BYTES
            {
                records.pop_back();
            }
        }
        drop(inner);
        let job = Job::Inbound(Box::new(OfferJob {
            host_id,
            peer,
            session,
            instance,
            offer,
            expected_os_seq,
        }));
        // 有界队列：满时丢弃而不是阻塞事件 relay（规则 12）。
        let _ = self.jobs_tx.try_send(job);
    }

    /// 经注册表授权与当前路由证明后接收远端 offer；未授权绝不进入 pending/队列。
    pub async fn offer_authenticated(
        &self,
        host_id: String,
        peer: HostId,
        session: SessionId,
        instance: InstanceId,
        offer: ClipOffer,
    ) -> bool {
        let hosts = self.registry.clipboard_hosts().await;
        let Some((host, handle, lease)) = hosts.into_iter().find(|(host, _, _)| host.id == host_id)
        else {
            return false;
        };
        if host.os != ws_proto::config::hosts::Os::Macos
            || !Self::kind_enabled(&host, offer.kind)
            || HostId::from_bytes(*host.pinned_spki_sha256.as_bytes()) != peer
            || !lease.live()
        {
            return false;
        }
        let Some(handle) = handle else { return false };
        let Some(route) = handle.clipboard_route().await else {
            return false;
        };
        if route.session_id != session || route.instance_id != instance {
            return false;
        }
        self.offer(host_id, peer, session, instance, offer);
        true
    }

    /// 按需拉取文件 offer；已完成幂等返回 completed，缺失/过期返回 ticket_expired。
    pub async fn pull_file(
        &self,
        host_id: &str,
        offer_id: OfferId,
    ) -> Result<LocalClipboardPullResult, ClipboardPullError> {
        if self.inner.lock().expect("clipboard inner").session_locked {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "session is locked",
            });
        }
        let hosts = self.registry.clipboard_hosts().await;
        let Some((host, handle, lease)) = hosts.into_iter().find(|(host, _, _)| host.id == host_id)
        else {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::InvalidParams,
                message: "unknown host",
            });
        };
        if host.os != ws_proto::config::hosts::Os::Macos || self.port.is_none() {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "file clipboard pull is only supported for macOS hosts on Windows",
            });
        }
        if !host.enabled || !host.clipboard.enabled || !lease.live() {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "clipboard sync is disabled for this host",
            });
        }
        let route = match &handle {
            Some(handle) => handle.clipboard_route().await,
            None => None,
        };
        let (state, expired) = {
            let mut inner = self.inner.lock().expect("clipboard inner");
            let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
                records
                    .iter_mut()
                    .find(|record| record.offer.offer_id == offer_id)
            }) else {
                return Err(ClipboardPullError {
                    code: ws_proto::error_code::ErrorCode::TicketExpired,
                    message: "file offer is missing or expired",
                });
            };
            let peer = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
            let route_matches = route.as_ref().is_some_and(|route| {
                route.session_id == record.session && route.instance_id == record.instance
            });
            let expired = record.state != LocalClipboardFileState::Completed
                && (record.expires <= Instant::now() || record.peer != peer || !route_matches);
            if expired {
                record.state = LocalClipboardFileState::Expired;
            }
            (record.state, expired)
        };
        if expired {
            self.notify_state_async(host_id).await;
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::TicketExpired,
                message: "file offer session is no longer current",
            });
        }
        if state == LocalClipboardFileState::Completed {
            return Ok(LocalClipboardPullResult {
                offer_id,
                status: LocalClipboardPullStatus::Completed,
            });
        }
        if state == LocalClipboardFileState::Expired {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::TicketExpired,
                message: "file offer is missing or expired",
            });
        }
        if state == LocalClipboardFileState::Pulling {
            return Ok(LocalClipboardPullResult {
                offer_id,
                status: LocalClipboardPullStatus::Pulling,
            });
        }
        let expected_os_seq = self.port.as_ref().map(|port| port.sequence()).unwrap_or(0);
        if expected_os_seq == 0 {
            return Err(ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "Windows clipboard is unavailable",
            });
        }
        self.jobs_tx
            .try_send(Job::PullFile {
                host_id: host_id.to_owned(),
                offer_id,
                expected_os_seq,
            })
            .map_err(|_| ClipboardPullError {
                code: ws_proto::error_code::ErrorCode::Internal,
                message: "clipboard job queue is full",
            })?;
        Ok(LocalClipboardPullResult {
            offer_id,
            status: LocalClipboardPullStatus::Pulling,
        })
    }

    fn recent_and_pending_file_offers(
        &self,
        host_id: &str,
        peer: HostId,
        lease: &ClipboardLease,
    ) -> (Vec<LocalClipboardEntry>, Vec<LocalClipboardFileOffer>) {
        if !lease.live() {
            return (Vec::new(), Vec::new());
        }
        // recent 与文件终态必须从同一 Inner 快照读取：否则 on_applied 在两次读取之间
        // 原子发布时，UI 可能看到 Completed 却缺少本次 recent。
        let inner = self.inner.lock().expect("clipboard inner");
        if inner.session_locked {
            return (Vec::new(), Vec::new());
        }
        Self::recent_and_pending_file_offers_locked(&inner, host_id, peer)
    }

    fn recent_and_pending_file_offers_locked(
        inner: &Inner,
        host_id: &str,
        peer: HostId,
    ) -> (Vec<LocalClipboardEntry>, Vec<LocalClipboardFileOffer>) {
        let recent = inner
            .recent
            .get(host_id)
            .filter(|(known_peer, _)| *known_peer == peer)
            .map(|(_, ring)| ring.iter().cloned().collect())
            .unwrap_or_default();
        let pending_files = inner
            .files
            .get(host_id)
            .map(|records| {
                records
                    .iter()
                    .filter(|record| record.peer == peer)
                    .map(local_file_offer)
                    .collect()
            })
            .unwrap_or_default();
        (recent, pending_files)
    }

    /// 单主机行快照 + 同期观察到的租约：调用方用 `publish_clipboard_if_current`
    /// 把编码后的 upsert/remove 与 registry 当前代匹配，防止替换 / 删除后的过期发布。
    pub async fn snapshot_row(
        &self,
        host_id: &str,
    ) -> (Option<LocalClipboardState>, Option<ClipboardLease>) {
        let hosts = self.registry.clipboard_hosts().await;
        let Some((host, handle, lease)) = hosts.iter().find(|(h, _, _)| h.id == host_id).cloned()
        else {
            return (None, None);
        };
        let is_mac = host.os == ws_proto::config::hosts::Os::Macos;
        let routed = match &handle {
            Some(h) => h.clipboard_route().await.is_some(),
            None => false,
        };
        let supported = self.port.is_some() && is_mac && host.enabled && routed;
        let pinned = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
        let (recent, pending_files) = self.recent_and_pending_file_offers(&host.id, pinned, &lease);
        (
            Some(LocalClipboardState {
                host_id: host.id.clone(),
                enabled: host.clipboard.enabled,
                text: host.clipboard.text,
                image: host.clipboard.image,
                supported,
                recent,
                auto_fetch_files: Some(host.clipboard.auto_fetch_files),
                pending_files: Some(pending_files),
            }),
            Some(lease),
        )
    }

    /// 生成 `state_snapshot.clipboard` 节。`supported` 要求平台端口可用、主机启用、
    /// macOS 且对端当前 negotiated clipboard 路由；Linux / 其他主机照常列出，
    /// `supported` 为 false。
    pub async fn snapshot(&self, host_id: Option<&str>) -> SnapshotClipboard {
        let hosts = self.registry.clipboard_hosts().await;
        let mut routed_hosts = Vec::new();
        for (host, handle, lease) in hosts {
            if let Some(filter) = host_id
                && host.id != filter
            {
                continue;
            }
            let is_mac = host.os == ws_proto::config::hosts::Os::Macos;
            let routed = match &handle {
                Some(h) => h.clipboard_route().await.is_some(),
                None => false,
            };
            let supported = self.port.is_some() && is_mac && host.enabled && routed;
            let pinned = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
            routed_hosts.push((host, supported, pinned, lease));
            #[cfg(test)]
            {
                let hook = self
                    .snapshot_host_hook
                    .lock()
                    .expect("clipboard snapshot host hook")
                    .clone();
                if let Some(hook) = hook {
                    hook(routed_hosts.len());
                }
            }
        }

        // 所有跨主机路由查询完成后，全部 recent / pending_files 只在同一 Inner 原子时刻读取。
        // 路由遍历期间的锁屏 + 解锁因此不会让锁屏前元数据混入最终快照。
        let mut items = Vec::with_capacity(routed_hosts.len());
        let captured_epoch = {
            let inner = self.inner.lock().expect("clipboard inner");
            let session_locked = inner.session_locked;
            let captured_epoch = inner.lock_epoch;
            for (host, supported, pinned, _) in &routed_hosts {
                let (recent, pending_files) = if session_locked {
                    (Vec::new(), Vec::new())
                } else {
                    Self::recent_and_pending_file_offers_locked(&inner, &host.id, *pinned)
                };
                items.push(LocalClipboardState {
                    host_id: host.id.clone(),
                    enabled: host.clipboard.enabled,
                    text: host.clipboard.text,
                    image: host.clipboard.image,
                    supported: *supported,
                    recent,
                    auto_fetch_files: Some(host.clipboard.auto_fetch_files),
                    pending_files: Some(pending_files),
                });
            }
            captured_epoch
        };
        // 租约检查放在 Inner 锁外，保持 registry lease -> Inner 的固定锁序。
        for (item, (_, _, _, lease)) in items.iter_mut().zip(&routed_hosts) {
            #[cfg(test)]
            {
                let hook = self
                    .snapshot_lease_hook
                    .lock()
                    .expect("clipboard snapshot lease hook")
                    .clone();
                if let Some(hook) = hook {
                    hook();
                }
            }
            if !lease.live() {
                item.recent.clear();
                item.pending_files = Some(Vec::new());
            }
        }
        trim_snapshot_file_budget(&mut items);
        #[cfg(test)]
        {
            let hook = self
                .snapshot_after_trim_hook
                .lock()
                .expect("clipboard snapshot after trim hook")
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        // 元数据采样后，租约核验或文件预算裁剪期间都可能发生锁屏，甚至锁屏后立即解锁；
        // epoch 让后者也能作废整批已采样元数据，同时保留主机与设置字段。
        {
            let inner = self.inner.lock().expect("clipboard inner");
            if inner.session_locked || inner.lock_epoch != captured_epoch {
                for item in &mut items {
                    item.recent.clear();
                    item.pending_files = Some(Vec::new());
                }
            }
        }
        SnapshotClipboard { items }
    }

    /// 记录完成元数据：仅在 registry 租约仍 live 时写入（绝不复活已移除 /
    /// 已变更主机的数据）；最新在前（push_front），超出容量 pop_back。
    fn record_entry(
        &self,
        host_id: &str,
        peer: &HostId,
        lease: &ClipboardLease,
        entry: LocalClipboardEntry,
    ) {
        // lock_live 守卫横跨整个元数据插入：身份移除 / 失效与写入严格排序，
        // 已移除身份绝不复活数据。
        let Some(_permit) = lease.lock_live() else {
            return;
        };
        let mut inner = self.inner.lock().expect("clipboard inner");
        Self::record_entry_locked(&mut inner, host_id, peer, entry, self.on_transfer.as_ref());
    }

    /// 调用方必须已持有 registry 租约守卫；与文件终态一起在唯一 Inner 锁内发布。
    fn record_entry_locked(
        inner: &mut Inner,
        host_id: &str,
        peer: &HostId,
        entry: LocalClipboardEntry,
        observer: Option<&TransferObserver>,
    ) {
        // peer 标记不一致（身份已并发变更）时替换为新 peer 的空环，绝不混入旧身份数据。
        let entry_slot = inner
            .recent
            .entry(host_id.to_owned())
            .or_insert_with(|| (*peer, VecDeque::new()));
        if entry_slot.0 != *peer {
            *entry_slot = (*peer, VecDeque::new());
        }
        push_recent(&mut entry_slot.1, entry.clone());
        if let Some(observer) = observer {
            observer(host_id, &entry);
        }
    }

    fn entry(
        payload_kind: ClipboardKind,
        direction: ClipboardDirection,
        total_bytes: u64,
        fingerprint_prefix: String,
    ) -> LocalClipboardEntry {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        LocalClipboardEntry {
            kind: payload_kind.into(),
            direction,
            timestamp_ms,
            total_bytes,
            hash_prefix: Some(fingerprint_prefix),
        }
    }

    /// 唯一 worker：串行处理出站捕获与入站兑换；`notify_tx` 为仅含 host_id 的
    /// 有界非丢失元数据通道（规则 12：订阅侧 broadcaster 负责 resync）。
    pub async fn run(self: Arc<Self>, notify_tx: mpsc::Sender<String>) {
        *self.state_notify.lock().expect("state notify") = Some(notify_tx.clone());
        let Some(mut rx) = self.jobs_rx.lock().expect("jobs rx").take() else {
            return;
        };
        let mut cleanup_tick = tokio::time::interval(Duration::from_secs(15 * 60));
        cleanup_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        self.maintain_cache().await;
        let mut changes = self.port.as_ref().map(|p| p.changes());
        let mut last_captured = None;
        loop {
            if let Some(watch_rx) = changes.as_mut() {
                tokio::select! {
                    job = rx.recv() => {
                        let Some(job) = job else { return };
                        self.process_job(job, &notify_tx).await;
                    }
                    changed = watch_rx.changed() => {
                        if changed.is_err() {
                            changes = None;
                            continue;
                        }
                        // 以 watch 合并后的精确序号为准，绝不替换为"当前"序号。
                        let os_seq = *watch_rx.borrow_and_update();
                        if last_captured != Some(os_seq)
                            && let Some(effective_seq) =
                                self.process_outbound(os_seq, &notify_tx).await
                        {
                            last_captured = Some(effective_seq);
                        }
                    }
                    _ = cleanup_tick.tick() => self.maintain_cache().await,
                }
            } else {
                tokio::select! {
                    job = rx.recv() => {
                        let Some(job) = job else { return };
                        self.process_job(job, &notify_tx).await;
                    }
                    _ = cleanup_tick.tick() => self.maintain_cache().await,
                }
            }
        }
    }

    async fn maintain_cache(&self) {
        // 与接收 / 提交共用同一门禁；必须先在门禁内采样最新活跃集合，再把 owned
        // 守卫移入阻塞清理，覆盖扫描与淘汰全过程。
        let cache_guard = self.cache_lock.clone().lock_owned().await;
        #[cfg(test)]
        let cache_maintenance_gate = self
            .cache_maintenance_gate
            .lock()
            .expect("clipboard cache maintenance gate")
            .clone();
        #[cfg(test)]
        if let Some(gate) = cache_maintenance_gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let root = self.registry.paths().clipboard_cache_dir();
        let active = self.active_file_ids();
        #[cfg(test)]
        let max_bytes = self.cache_max_bytes;
        #[cfg(not(test))]
        let max_bytes = clipboard_cache::MAX_CACHE_BYTES;
        let _ = tokio::task::spawn_blocking(move || {
            let _cache_guard = cache_guard;
            clipboard_cache::cleanup_with_limits(
                &root,
                &active,
                std::time::SystemTime::now(),
                max_bytes,
                clipboard_cache::MAX_CACHE_AGE,
            )
        })
        .await;
    }

    async fn notify_state_async(&self, host_id: &str) {
        let tx = self.state_notify.lock().expect("state notify").clone();
        if let Some(tx) = tx {
            let _ = tx.send(host_id.to_owned()).await;
        }
    }

    async fn process_job(&self, job: Job, notify: &mpsc::Sender<String>) {
        if self.inner.lock().expect("clipboard inner").session_locked {
            return;
        }
        match job {
            Job::Inbound(offer_job) => self.process_inbound(*offer_job, notify).await,
            Job::PullFile {
                host_id,
                offer_id,
                expected_os_seq,
            } => {
                self.process_file_pull(&host_id, offer_id, expected_os_seq, notify)
                    .await
            }
            Job::RetryOutbound { host_id } => {
                self.process_outbound_file_retry(&host_id, notify).await;
            }
        }
    }

    fn kind_enabled(host: &ws_proto::config::hosts::HostConfig, kind: ClipboardKind) -> bool {
        host.enabled
            && host.clipboard.enabled
            && match kind {
                ClipboardKind::Text => host.clipboard.text,
                ClipboardKind::Image => host.clipboard.image,
                ClipboardKind::File => true,
                ClipboardKind::Unknown => false,
            }
    }

    /// 开始一个任务的租约并登记 active；返回 `(job lease, RAII 清理守卫)`。
    fn begin_job(&self, host_id: &str) -> (ClipboardLease, ActiveGuard<'_>) {
        let lease = ClipboardLease::new();
        {
            let mut active = self.active.lock().expect("clipboard active");
            *active = Some((host_id.to_owned(), lease.clone()));
        }
        let guard = ActiveGuard {
            active: &self.active,
            lease: lease.clone(),
        };
        (lease, guard)
    }

    async fn process_inbound(&self, job: OfferJob, notify: &mpsc::Sender<String>) {
        let hosts = self.registry.clipboard_hosts().await;
        let Some((host, handle, registry_lease)) =
            hosts.iter().find(|(h, _, _)| h.id == job.host_id).cloned()
        else {
            return;
        };
        if *host.pinned_spki_sha256.as_bytes() != *job.peer.as_bytes() {
            return;
        }
        if !Self::kind_enabled(&host, job.offer.kind) || exceeds_local_dib_budget(&job.offer) {
            return;
        }
        if !registry_lease.live() {
            return;
        }
        let Some(handle) = handle else { return };
        let Some(route) = handle.clipboard_route().await else {
            if job.offer.kind == ClipboardKind::File {
                self.set_file_state(
                    &job.host_id,
                    job.offer.offer_id,
                    LocalClipboardFileState::Expired,
                    0,
                );
                let _ = notify.send(job.host_id.clone()).await;
            }
            return;
        };
        // 路由证明必须先匹配事件 relay 捕获的会话 / 实例；actor 替换后旧 offer fail closed。
        // 高水位变更不得先于路由证明。
        if route.session_id != job.session || route.instance_id != job.instance {
            if job.offer.kind == ClipboardKind::File {
                self.set_file_state(
                    &job.host_id,
                    job.offer.offer_id,
                    LocalClipboardFileState::Expired,
                    0,
                );
                let _ = notify.send(job.host_id.clone()).await;
            }
            return;
        }
        // 高水位已在 offer 入队前原子检查；这里只处理已认证元数据。
        if job.offer.kind == ClipboardKind::File {
            self.process_file_offer(job, &host, &handle, &route, &registry_lease, notify)
                .await;
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let (job_lease, _active_guard) = self.begin_job(&job.host_id);
        // 序号基线来自入队时刻（expected_os_seq），出队后绝不重新采样。
        let expected_seq = job.expected_os_seq;
        if port.sequence() != expected_seq {
            return;
        }
        let result = self
            .transfer_inbound(
                &job,
                &handle,
                &route,
                &port,
                &registry_lease,
                &job_lease,
                expected_seq,
            )
            .await;
        // 元数据已在 transfer_inbound 内于 ack 之前记录；此处仅触发通知。
        if result.is_some() {
            let _ = notify.send(job.host_id.clone()).await;
        }
    }

    async fn process_file_offer(
        &self,
        job: OfferJob,
        host: &ws_proto::config::hosts::HostConfig,
        handle: &ChannelHandle,
        route: &ClipboardRoute,
        registry_lease: &ClipboardLease,
        notify: &mpsc::Sender<String>,
    ) {
        let auto = should_auto_fetch(host, &job.offer);
        if !auto {
            self.expire_file_if_due(&job.host_id, job.offer.offer_id);
            let _ = notify.send(job.host_id.clone()).await;
            return;
        }
        if !self.try_set_file_pull_state(
            &job.host_id,
            job.offer.offer_id,
            FilePullMode::Automatic,
            0,
        ) {
            let _ = notify.send(job.host_id.clone()).await;
            return;
        }
        let _ = notify.send(job.host_id.clone()).await;
        let Some(record) = self.file_record(&job.host_id, job.offer.offer_id) else {
            return;
        };
        let (job_lease, _active_guard) = self.begin_job(&job.host_id);
        let expected_seq = job.expected_os_seq;
        if self.port.as_ref().map(|port| port.sequence()) != Some(expected_seq) {
            self.set_file_state(
                &job.host_id,
                job.offer.offer_id,
                LocalClipboardFileState::Pending,
                0,
            );
            return;
        }
        let _ = self
            .transfer_file(
                &job.host_id,
                &job.peer,
                record,
                handle,
                route,
                registry_lease,
                &job_lease,
                expected_seq,
                notify,
            )
            .await;
    }

    async fn process_file_pull(
        &self,
        host_id: &str,
        offer_id: OfferId,
        expected_os_seq: u32,
        notify: &mpsc::Sender<String>,
    ) {
        let hosts = self.registry.clipboard_hosts().await;
        let Some((host, handle, registry_lease)) =
            hosts.into_iter().find(|(host, _, _)| host.id == host_id)
        else {
            return;
        };
        if host.os != ws_proto::config::hosts::Os::Macos
            || !host.enabled
            || !host.clipboard.enabled
            || !registry_lease.live()
        {
            return;
        }
        let Some(handle) = handle else { return };
        let Some(route) = handle.clipboard_route().await else {
            if self.expire_host_files(host_id) {
                let _ = notify.send(host_id.to_owned()).await;
            }
            return;
        };
        let Some(record) = self.file_record(host_id, offer_id) else {
            return;
        };
        let peer = HostId::from_bytes(*host.pinned_spki_sha256.as_bytes());
        if record.peer != peer
            || record.session != route.session_id
            || record.instance != route.instance_id
        {
            self.set_file_state(
                host_id,
                offer_id,
                LocalClipboardFileState::Expired,
                record.bytes_done,
            );
            let _ = notify.send(host_id.to_owned()).await;
            return;
        }
        if record.state == LocalClipboardFileState::Completed
            || record.state == LocalClipboardFileState::Pulling
        {
            return;
        }
        if !self.try_set_file_pull_state(host_id, offer_id, FilePullMode::Manual, record.bytes_done)
        {
            let _ = notify.send(host_id.to_owned()).await;
            return;
        }
        let _ = notify.send(host_id.to_owned()).await;
        let (job_lease, _active_guard) = self.begin_job(host_id);
        let _ = self
            .transfer_file(
                host_id,
                &peer,
                record,
                &handle,
                &route,
                &registry_lease,
                &job_lease,
                expected_os_seq,
                notify,
            )
            .await;
    }

    fn file_record(&self, host_id: &str, offer_id: OfferId) -> Option<FileRecord> {
        self.inner
            .lock()
            .expect("clipboard inner")
            .files
            .get(host_id)
            .and_then(|records| {
                records
                    .iter()
                    .find(|record| record.offer.offer_id == offer_id)
                    .cloned()
            })
    }

    /// 控制连接断开 / 会话更替：立即把未完成文件 offer 置为终态并返回是否实际变更。
    pub fn on_control_disconnected(&self, host_id: &str) -> bool {
        self.expire_host_files(host_id)
    }

    /// 断连后仅在文件状态实际变更时直接等待有界通知通道，不创建额外任务。
    pub async fn on_control_disconnected_and_notify(&self, host_id: &str) -> bool {
        let changed = self.on_control_disconnected(host_id);
        if changed {
            self.notify_state_async(host_id).await;
        }
        changed
    }

    fn expire_host_files(&self, host_id: &str) -> bool {
        let mut changed = false;
        if let Some(records) = self
            .inner
            .lock()
            .expect("clipboard inner")
            .files
            .get_mut(host_id)
        {
            for record in records {
                if matches!(
                    record.state,
                    LocalClipboardFileState::Pending | LocalClipboardFileState::Pulling
                ) {
                    record.state = LocalClipboardFileState::Expired;
                    changed = true;
                }
            }
        }
        changed
    }

    fn expire_file_if_due(&self, host_id: &str, offer_id: OfferId) -> bool {
        let now = Instant::now();
        let mut inner = self.inner.lock().expect("clipboard inner");
        let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
            records
                .iter_mut()
                .find(|record| record.offer.offer_id == offer_id)
        }) else {
            return false;
        };
        if record.expires > now
            || !matches!(
                record.state,
                LocalClipboardFileState::Pending | LocalClipboardFileState::Failed
            )
        {
            return false;
        }
        record.state = LocalClipboardFileState::Expired;
        true
    }

    fn try_set_file_pull_state(
        &self,
        host_id: &str,
        offer_id: OfferId,
        mode: FilePullMode,
        bytes_done: u64,
    ) -> bool {
        let now = Instant::now();
        let mut inner = self.inner.lock().expect("clipboard inner");
        let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
            records
                .iter_mut()
                .find(|record| record.offer.offer_id == offer_id)
        }) else {
            return false;
        };
        if record.expires <= now {
            record.state = LocalClipboardFileState::Expired;
            return false;
        }
        match record.state {
            LocalClipboardFileState::Pending => {}
            LocalClipboardFileState::Failed => {
                if mode != FilePullMode::Manual {
                    return false;
                }
            }
            LocalClipboardFileState::Pulling
            | LocalClipboardFileState::Completed
            | LocalClipboardFileState::Expired
            | LocalClipboardFileState::Unknown => return false,
        }
        record.state = LocalClipboardFileState::Pulling;
        record.bytes_done = bytes_done;
        true
    }

    fn refresh_file_pull_state(
        &self,
        host_id: &str,
        offer_id: OfferId,
        bytes_done: u64,
    ) -> FilePullRefresh {
        let mut inner = self.inner.lock().expect("clipboard inner");
        let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
            records
                .iter_mut()
                .find(|record| record.offer.offer_id == offer_id)
        }) else {
            return FilePullRefresh::Unavailable;
        };
        if record.state != LocalClipboardFileState::Pulling {
            return FilePullRefresh::Unavailable;
        }
        if record.expires <= Instant::now() {
            record.state = LocalClipboardFileState::Expired;
            record.bytes_done = bytes_done;
            return FilePullRefresh::Expired;
        }
        record.bytes_done = bytes_done;
        FilePullRefresh::Ready
    }

    fn set_file_state(
        &self,
        host_id: &str,
        offer_id: OfferId,
        state: LocalClipboardFileState,
        bytes_done: u64,
    ) -> bool {
        let mut inner = self.inner.lock().expect("clipboard inner");
        let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
            records
                .iter_mut()
                .find(|record| record.offer.offer_id == offer_id)
        }) else {
            return false;
        };
        if record.state == state && record.bytes_done == bytes_done {
            return false;
        }
        record.state = state;
        record.bytes_done = bytes_done;
        true
    }

    fn active_file_ids(&self) -> HashSet<(HostId, OfferId)> {
        let inner = self.inner.lock().expect("clipboard inner");
        inner
            .files
            .values()
            .flatten()
            .filter(|record| record.state == LocalClipboardFileState::Pulling)
            .map(|record| (record.peer, record.offer.offer_id))
            .chain(inner.active_file_commits.iter().copied())
            .collect()
    }

    async fn ensure_file_failure(
        &self,
        host_id: &str,
        offer_id: OfferId,
        notify: &mpsc::Sender<String>,
    ) {
        let changed = {
            let mut inner = self.inner.lock().expect("clipboard inner");
            let Some(record) = inner.files.get_mut(host_id).and_then(|records| {
                records
                    .iter_mut()
                    .find(|record| record.offer.offer_id == offer_id)
            }) else {
                return;
            };
            if matches!(
                record.state,
                LocalClipboardFileState::Pending | LocalClipboardFileState::Pulling
            ) {
                record.state = LocalClipboardFileState::Failed;
                true
            } else {
                false
            }
        };
        if changed {
            let _ = notify.send(host_id.to_owned()).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn transfer_file(
        &self,
        host_id: &str,
        peer: &HostId,
        record: FileRecord,
        handle: &ChannelHandle,
        route: &ClipboardRoute,
        registry_lease: &ClipboardLease,
        job_lease: &ClipboardLease,
        expected_seq: u32,
        notify: &mpsc::Sender<String>,
    ) -> bool {
        let offer_id = record.offer.offer_id;
        let completed = self
            .transfer_file_inner(
                host_id,
                peer,
                record,
                handle,
                route,
                registry_lease,
                job_lease,
                expected_seq,
                notify,
            )
            .await;
        if !completed {
            self.ensure_file_failure(host_id, offer_id, notify).await;
        }
        completed
    }

    #[allow(clippy::too_many_arguments)]
    async fn transfer_file_inner(
        &self,
        host_id: &str,
        peer: &HostId,
        record: FileRecord,
        handle: &ChannelHandle,
        _route: &ClipboardRoute,
        registry_lease: &ClipboardLease,
        job_lease: &ClipboardLease,
        expected_seq: u32,
        notify: &mpsc::Sender<String>,
    ) -> bool {
        if self.inner.lock().expect("clipboard inner").session_locked {
            return false;
        }
        let cache_guard = self.cache_lock.clone().lock_owned().await;
        if self.inner.lock().expect("clipboard inner").session_locked {
            return false;
        }
        let Some(port) = self.port.clone() else {
            return false;
        };
        let root = self.registry.paths().clipboard_cache_dir();
        if clipboard_cache::ensure_root(&root).is_err() {
            return false;
        }
        let Ok((dir, offset)) = clipboard_cache::prepare_offer(&root, peer, &record.offer) else {
            return false;
        };
        let files = clipboard_cache::files_dir(&dir);
        if offset > record.offer.total_bytes {
            if self.set_file_state(
                host_id,
                record.offer.offer_id,
                LocalClipboardFileState::Failed,
                offset,
            ) {
                let _ = notify.send(host_id.to_owned()).await;
            }
            return false;
        }
        match self.refresh_file_pull_state(host_id, record.offer.offer_id, offset) {
            FilePullRefresh::Ready => {}
            FilePullRefresh::Expired => {
                self.set_file_state(
                    host_id,
                    record.offer.offer_id,
                    LocalClipboardFileState::Expired,
                    offset,
                );
                let _ = notify.send(host_id.to_owned()).await;
                drop(cache_guard);
                self.maintain_cache().await;
                return false;
            }
            FilePullRefresh::Unavailable => {
                let _ = notify.send(host_id.to_owned()).await;
                return false;
            }
        }
        let _ = notify.send(host_id.to_owned()).await;
        let registry2 = registry_lease.clone();
        let job2 = job_lease.clone();
        let deadline = Instant::now() + {
            #[cfg(test)]
            {
                self.file_transfer_timeout
            }
            #[cfg(not(test))]
            {
                FILE_TRANSFER_TIMEOUT
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let applied = Arc::new(AtomicBool::new(false));
        let op_cancel = cancel.clone();
        let op = async {
            crash::suppress_memory_dumps_for_clipboard();
            if port.sequence() != expected_seq || !registry2.live() || !job2.live() {
                return None;
            }
            let current = handle.clipboard_route().await?;
            if current.session_id != record.session || current.instance_id != record.instance {
                return None;
            }
            let pull = match handle
                .call(
                    RpcCall::ClipboardPull(ClipboardPullParams {
                        offer_id: record.offer.offer_id,
                        offset: Some(offset),
                    }),
                    Delivery::AtMostOnce,
                )
                .await
            {
                Ok(RpcResult::ClipboardPull(result)) => result,
                Ok(_) => return None,
                Err(error) => {
                    if error.code() == ws_proto::error_code::ErrorCode::TicketExpired {
                        return Some(FileTransferOutcome::Expired { bytes_done: offset });
                    }
                    return None;
                }
            };
            if !registry2.live() || !job2.live() || port.sequence() != expected_seq {
                return None;
            }
            let refreshed = handle.clipboard_route().await?;
            if refreshed.session_id != record.session || refreshed.instance_id != record.instance {
                return None;
            }
            let conn = connect_data(refreshed.options.clone()).await.ok()?;
            let (mut send, mut recv) = conn.open_bi().await.ok()?;
            write_header(&mut send, record.offer.offer_id, &pull.ticket)
                .await
                .ok()?;
            let mut last_progress = Instant::now() - FILE_PROGRESS_INTERVAL;
            let (received, cache_guard) =
                clipboard_files::receive_file_stream_with_progress_controlled(
                    &mut recv,
                    &record.offer.entries,
                    &files,
                    offset,
                    |bytes_done| {
                        let now = Instant::now();
                        if now.duration_since(last_progress) < FILE_PROGRESS_INTERVAL {
                            return;
                        }
                        last_progress = now;
                        self.set_file_state(
                            host_id,
                            record.offer.offer_id,
                            LocalClipboardFileState::Pulling,
                            bytes_done,
                        );
                        let _ = notify.try_send(host_id.to_owned());
                    },
                    cache_guard,
                    op_cancel.clone(),
                    Some(deadline),
                )
                .await
                .ok()?;
            if !registry2.live() || !job2.live() || conn.close_reason().is_some() {
                return None;
            }
            let entries = record.offer.entries.clone();
            let finalize_dir = files.clone();
            let finalize_cancel = op_cancel.clone();
            let (finalized, cache_guard) = tokio::task::spawn_blocking(move || {
                if finalize_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return (false, cache_guard);
                }
                let finalized = clipboard_files::finalize_files(&entries, &finalize_dir).is_ok();
                if finalize_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return (false, cache_guard);
                }
                (finalized, cache_guard)
            })
            .await
            .ok()?;
            if !finalized {
                return None;
            }
            let paths: Vec<PathBuf> = record
                .offer
                .entries
                .iter()
                .map(|entry| files.join(&entry.name))
                .collect();
            let write_route = handle.clipboard_route().await?;
            if write_route.session_id != record.session
                || write_route.instance_id != record.instance
                || !write_route.is_live()
                || port.sequence() != expected_seq
            {
                return None;
            }
            Some(FileTransferOutcome::Prepared(Box::new(PreparedFileApply {
                paths,
                send,
                conn,
                write_route,
                bytes_done: received,
                cache_guard,
            })))
        };
        let outcome = tokio::select! {
            biased;
            result = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), op) => result.unwrap_or(None),
            _ = registry_lease.invalidated() => None,
            _ = job_lease.invalidated() => None,
        };
        match outcome {
            Some(FileTransferOutcome::Prepared(prepared)) => {
                let PreparedFileApply {
                    paths,
                    mut send,
                    conn,
                    write_route,
                    bytes_done,
                    cache_guard,
                } = *prepared;
                let active_file_guard =
                    ActiveFileGuard::new(&self.inner, (*peer, record.offer.offer_id));
                let apply_conn = conn.clone();
                let apply_port = port.clone();
                let apply_registry = registry2.clone();
                let apply_job = job2.clone();
                let apply_paths = paths.clone();
                let apply_cancel = cancel.clone();
                let apply_completed = applied.clone();
                let apply_phase = Arc::new(AtomicU8::new(file_apply_phase::PREPARING));
                let phase = apply_phase.clone();
                let commit_inner = self.inner.clone();
                let commit_host = host_id.to_owned();
                let commit_offer = record.offer.offer_id;
                let commit_peer = *peer;
                let commit_observer = self.on_transfer.clone();
                let commit_entry = LocalClipboardEntry {
                    kind: ws_proto::local::LocalClipboardEntryKind::File,
                    direction: ClipboardDirection::Incoming,
                    timestamp_ms: now_ms(),
                    total_bytes: record.offer.total_bytes,
                    hash_prefix: None,
                };
                let on_applied = move || {
                    let mut inner = commit_inner.lock().expect("clipboard inner");
                    if let Some(record) = inner.files.get_mut(&commit_host).and_then(|records| {
                        records
                            .iter_mut()
                            .find(|record| record.offer.offer_id == commit_offer)
                    }) {
                        record.state = LocalClipboardFileState::Completed;
                        record.bytes_done = bytes_done;
                    }
                    // 平台线程此时持有有效 registry 租约守卫；recent 与 Completed 必须在
                    // 同一 Inner 锁内发布，旧进度通知触发的快照才能原子看到两者。
                    Self::record_entry_locked(
                        &mut inner,
                        &commit_host,
                        &commit_peer,
                        commit_entry,
                        commit_observer.as_ref(),
                    );
                };
                // 平台线程可能立刻取得两把 lock_live 守卫；必须在启动它之前同步建立
                // 失效订阅，select! 此后只轮询接收端，绝不阻塞 Tokio worker。
                let registry_invalidated = registry_lease.invalidated_receiver();
                let job_invalidated = job_lease.invalidated_receiver();
                #[cfg(test)]
                let platform_task_done_hook = self
                    .platform_task_done_hook
                    .lock()
                    .expect("clipboard platform task done hook")
                    .clone();
                #[cfg(test)]
                let platform_task_done_host = host_id.to_owned();
                // 准备阶段可被原子取消；一旦 CAS 进入 Committing，就必须等待 OS 提交收尾，
                // 绝不能把仍在提交或已经写入 OS 的传输误判为 Failed。cache_guard 始终
                // 留在异步外层：准备超时赢得 CAS 后可立即释放，无需等待脱离的阻塞任务。
                let mut apply_handle = tokio::task::spawn_blocking(move || {
                    let control = FileApplyControl {
                        phase: &apply_phase,
                        cancel: &apply_cancel,
                        deadline,
                    };
                    let apply_check = || {
                        if Instant::now() >= deadline
                            || apply_conn.close_reason().is_some()
                            || !write_route.is_live()
                            || apply_port.sequence() != expected_seq
                        {
                            return None;
                        }
                        let registry_guard = apply_registry.lock_live()?;
                        let job_guard = apply_job.lock_live()?;
                        Some((registry_guard, job_guard, write_route))
                    };
                    let applied_result = apply_port.apply_files(
                        expected_seq,
                        &apply_paths,
                        control,
                        &apply_completed,
                        on_applied,
                        apply_check,
                    );
                    #[cfg(test)]
                    if let Some(hook) = platform_task_done_hook {
                        hook(&platform_task_done_host);
                    }
                    applied_result
                });
                let wait_result = tokio::select! {
                    biased;
                    result = &mut apply_handle => Some(result),
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => None,
                    _ = ClipboardLease::wait_invalidated(registry_invalidated) => None,
                    _ = ClipboardLease::wait_invalidated(job_invalidated) => None,
                };
                let apply_returned = match wait_result {
                    Some(Ok(applied)) => applied,
                    Some(Err(_)) => false,
                    None => {
                        cancel.store(true, Ordering::Release);
                        if phase
                            .compare_exchange(
                                file_apply_phase::PREPARING,
                                file_apply_phase::ABORTED,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            // 已证明尚未且永不会进入 OS 写入；不等待卡住的准备任务。
                            false
                        } else {
                            // 已进入 Committing / Applied：只等待短小不可逆提交落定。
                            apply_handle.await.unwrap_or_default()
                        }
                    }
                };
                let completed = apply_returned || applied.load(Ordering::Acquire);
                if !completed {
                    cancel.store(true, Ordering::Release);
                    for path in paths {
                        let _ = std::fs::remove_file(path);
                    }
                    drop(active_file_guard);
                    drop(cache_guard);
                    self.ensure_file_failure(host_id, record.offer.offer_id, notify)
                        .await;
                    self.maintain_cache().await;
                    return false;
                }

                // on_applied 已在平台线程的同一 Inner 锁内发布 recent + Completed；
                // 此处只做缓存后处理与通知，不再延后补写 recent。
                let active = self.active_file_ids();
                let _ = clipboard_cache::cleanup(&root, &active, std::time::SystemTime::now());
                // 本地提交与缓存后处理结束后立即释放门禁；QUIC 确认不得拖住锁屏清缓存。
                drop(cache_guard);
                drop(active_file_guard);
                #[cfg(test)]
                if let Some(hook) = self
                    .completion_notify_hook
                    .lock()
                    .expect("clipboard completion notify hook")
                    .clone()
                {
                    hook(host_id);
                }
                let _ = notify.send(host_id.to_owned()).await;

                if Instant::now() < deadline {
                    #[cfg(test)]
                    let confirm_gate = self
                        .file_confirm_gate
                        .lock()
                        .expect("clipboard confirm gate")
                        .clone();
                    let confirmation = async {
                        #[cfg(test)]
                        if let Some(gate) = &confirm_gate {
                            *gate.connection.lock().expect("confirm connection") =
                                Some(conn.clone());
                            gate.entered.notify_one();
                            gate.release.notified().await;
                        }
                        #[cfg(test)]
                        let applied_result = send_applied(&mut send).await;
                        #[cfg(not(test))]
                        let _ = send_applied(&mut send).await;
                        #[cfg(test)]
                        if let Some(gate) = &confirm_gate {
                            *gate.applied_ok.lock().expect("confirm applied result") =
                                Some(applied_result.is_ok());
                        }
                        #[cfg(test)]
                        let confirm_result = confirm_sent(&mut send).await;
                        #[cfg(not(test))]
                        let _ = confirm_sent(&mut send).await;
                        #[cfg(test)]
                        if let Some(gate) = &confirm_gate {
                            *gate.confirm_ok.lock().expect("confirm sent result") =
                                Some(confirm_result.is_ok());
                        }
                    };
                    tokio::select! {
                        biased;
                        _ = registry_lease.invalidated() => {}
                        _ = job_lease.invalidated() => {}
                        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                        _ = confirmation => {}
                    }
                }
                true
            }
            Some(FileTransferOutcome::Expired { bytes_done }) => {
                if self.set_file_state(
                    host_id,
                    record.offer.offer_id,
                    LocalClipboardFileState::Expired,
                    bytes_done,
                ) {
                    let _ = notify.send(host_id.to_owned()).await;
                }
                self.maintain_cache().await;
                false
            }
            None => {
                cancel.store(true, Ordering::Release);
                self.ensure_file_failure(host_id, record.offer.offer_id, notify)
                    .await;
                self.maintain_cache().await;
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn transfer_inbound(
        &self,
        job: &OfferJob,
        handle: &ChannelHandle,
        _route: &ClipboardRoute,
        port: &ClipboardPort,
        registry_lease: &ClipboardLease,
        job_lease: &ClipboardLease,
        expected_seq: u32,
    ) -> Option<()> {
        let registry2 = registry_lease.clone();
        let job2 = job_lease.clone();
        // 在任何 RPC 之前启用崩溃转储抑制（poll 可能在响应中返回 ticket，
        // ticket/正文同属敏感材料；单调不可逆，与捕获同语义）。
        crash::suppress_memory_dumps_for_clipboard();
        // deadline 覆盖全部 RPC + 连接 + 正文工作，在 op 之前捕获。
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        let op = async {
            // pull 前复核序号基线未漂移。
            if port.sequence() != expected_seq {
                return None;
            }
            let pull = handle
                .call(
                    RpcCall::ClipboardPull(ClipboardPullParams {
                        offer_id: job.offer.offer_id,
                        offset: None,
                    }),
                    Delivery::AtMostOnce,
                )
                .await
                .ok()?;
            let RpcResult::ClipboardPull(result) = pull else {
                return None;
            };
            // pull 后写前复核：路由证明仍匹配、租约仍 live。
            if !registry2.live() || !job2.live() {
                return None;
            }
            let current = handle.clipboard_route().await?;
            if current.session_id != job.session || current.instance_id != job.instance {
                return None;
            }
            let conn = connect_data(current.options.clone()).await.ok()?;
            let (mut send, mut recv) = conn.open_bi().await.ok()?;
            write_header(&mut send, job.offer.offer_id, &result.ticket)
                .await
                .ok()?;
            if conn.close_reason().is_some() || !registry2.live() || !job2.live() {
                return None;
            }
            // 正文接收与平台写入在控制连接存活监测下进行：
            // Active 控制连接断开即失去授权上下文（ticket 绑定会话）。
            let body_and_apply = async {
                let payload = receive_payload(&mut recv, &job.offer, MAX_IMAGE_PIXELS)
                    .await
                    .ok()?;
                Some(payload)
            };
            let payload = tokio::select! {
                biased;
                _ = current.closed() => None,
                r = body_and_apply => r,
            }?;
            if conn.close_reason().is_some() || !registry2.live() || !job2.live() {
                return None;
            }
            // 阻塞写入前重新获取匹配的 Active 路由（session/instance 必须一致，
            // 绝不静默换用其他会话），移入写入守卫：控制连接在提交瞬间必须存活。
            let write_route = handle.clipboard_route().await?;
            if write_route.session_id != job.session
                || write_route.instance_id != job.instance
                || !write_route.is_live()
            {
                return None;
            }
            // 平台层提交前最终判定：固定顺序先 registry 后 job 获取双 lock_live 守卫，
            // 守卫持有到提交完成，把取消 / registry 变更与提交严格排序。
            let apply_conn = conn.clone();
            let apply_port = port.clone();
            let apply_port2 = port.clone();
            let apply_registry = registry2.clone();
            let apply_job = job2.clone();
            let (applied, payload) = tokio::task::spawn_blocking(move || {
                // 租约在本闭包作用域内持有：lock_live 守卫在 apply 帧内创建并销毁，
                // 随提交完成才释放（固定顺序先 registry 后 job，避免锁序死锁）。
                let apply_check = || {
                    if Instant::now() >= deadline
                        || apply_conn.close_reason().is_some()
                        || !write_route.is_live()
                        || apply_port.sequence() != expected_seq
                    {
                        return None;
                    }
                    let g_registry = apply_registry.lock_live()?;
                    let g_job = apply_job.lock_live()?;
                    Some((g_registry, g_job, write_route))
                };
                let applied = apply_port2.apply(expected_seq, &payload, apply_check);
                (applied, payload)
            })
            .await
            .ok()?;
            if !applied {
                return None;
            }
            // 元数据在成功 apply 后立即计算并记录，先于 ack：
            // ack 失败不丢本地已完成事实，正文也不再跨 await 保留。
            let entry = Self::entry(
                payload.kind(),
                ClipboardDirection::Incoming,
                payload.bytes().len() as u64,
                payload.fingerprint().prefix(),
            );
            drop(payload);
            self.record_entry(&job.host_id, &job.peer, registry_lease, entry);
            // applied / ack 写出失败不影响本地已接收且已记录的事实；不重试。
            let _ = send_applied(&mut send).await;
            let _ = confirm_sent(&mut send).await;
            Some(())
        };
        tokio::select! {
            biased;
            _ = registry_lease.invalidated() => None,
            _ = job_lease.invalidated() => None,
            r = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), op) => r.ok().flatten(),
        }
    }

    async fn process_outbound(&self, os_seq: u32, notify: &mpsc::Sender<String>) -> Option<u32> {
        if self.inner.lock().expect("clipboard inner").session_locked {
            return None;
        }
        let port = self.port.clone()?;
        // 先判定操作态：无合格主机 / 无 live 路由 / 租约失效时绝不读取内容。
        let hosts = self.registry.clipboard_hosts().await;
        let mut eligible = Vec::new();
        for (host, handle, lease) in hosts {
            if !host.enabled || !host.clipboard.enabled {
                continue;
            }
            if host.os != ws_proto::config::hosts::Os::Macos {
                continue;
            }
            if !lease.live() {
                continue;
            }
            let Some(handle) = handle else { continue };
            let Some(route) = handle.clipboard_route().await else {
                continue;
            };
            eligible.push((host, handle, route, lease));
        }
        if eligible.is_empty() {
            return None;
        }
        let allow_text = eligible.iter().any(|(h, _, _, _)| h.clipboard.text);
        let allow_image = eligible.iter().any(|(h, _, _, _)| h.clipboard.image);
        if os_seq == 0 || port.sequence() != os_seq {
            return None;
        }
        // 首次内容访问前启用崩溃转储抑制（单调，进程生命周期内不可逆）。
        crash::suppress_memory_dumps_for_clipboard();
        // 捕获许可谓词按种类拆分：图像 / 文本各自要求该种类仍有合格主机的 live 租约，
        // 避免一台 opt-out 主机借用其他种类的授权读取正文。
        let text_leases: Vec<ClipboardLease> = eligible
            .iter()
            .filter(|(h, _, _, _)| h.clipboard.text)
            .map(|(_, _, _, l)| l.clone())
            .collect();
        let image_leases: Vec<ClipboardLease> = eligible
            .iter()
            .filter(|(h, _, _, _)| h.clipboard.image)
            .map(|(_, _, _, l)| l.clone())
            .collect();
        let file_leases: Vec<ClipboardLease> = eligible
            .iter()
            .map(|(_, _, _, lease)| lease.clone())
            .collect();
        let capture_port = port.clone();
        let file_permitted = move |kind: ClipboardKind| {
            kind == ClipboardKind::File && file_leases.iter().any(|lease| lease.live())
        };
        let captured_files =
            tokio::task::spawn_blocking(move || capture_port.capture_files(os_seq, file_permitted))
                .await;
        if let Ok(Some(files)) = captured_files {
            self.send_captured_files(files, eligible, notify).await;
            return Some(os_seq);
        }
        let permitted = move |kind: ClipboardKind| match kind {
            ClipboardKind::Text => text_leases.iter().any(|l| l.live()),
            ClipboardKind::Image => image_leases.iter().any(|l| l.live()),
            _ => false,
        };
        let capture_port = port.clone();
        let captured = tokio::task::spawn_blocking(move || {
            capture_port.capture(os_seq, allow_text, allow_image, permitted)
        })
        .await;
        let Ok(Some((payload, effective_seq))) = captured else {
            return None;
        };
        // 逐台串行发送；正文在主机间共享只读引用，绝不克隆正文。
        for (host, handle, route, registry_lease) in eligible {
            if !Self::kind_enabled(&host, payload.kind()) {
                continue;
            }
            // 出站前再次确认当前序号未变（忙碌合并语义）。
            if port.sequence() != effective_seq {
                break;
            }
            let logical_seq = {
                let mut inner = self.inner.lock().expect("clipboard inner");
                inner.outbound_seq = inner.outbound_seq.saturating_add(1);
                inner.outbound_seq
            };
            let (job_lease, _active_guard) = self.begin_job(&host.id);
            let sent = self
                .transfer_outbound(
                    &host.id,
                    &handle,
                    &route,
                    &port,
                    effective_seq,
                    &payload,
                    logical_seq,
                    &registry_lease,
                    &job_lease,
                )
                .await;
            if sent {
                let fingerprint = payload.fingerprint().prefix();
                self.record_entry(
                    &host.id,
                    &HostId::from_bytes(*host.pinned_spki_sha256.as_bytes()),
                    &registry_lease,
                    Self::entry(
                        payload.kind(),
                        ClipboardDirection::Outgoing,
                        payload.bytes().len() as u64,
                        fingerprint,
                    ),
                );
                let _ = notify.send(host.id.clone()).await;
            }
        }
        Some(effective_seq)
    }

    async fn send_captured_files(
        &self,
        captured: CapturedFiles,
        eligible: Vec<(
            ws_proto::config::hosts::HostConfig,
            ChannelHandle,
            ClipboardRoute,
            ClipboardLease,
        )>,
        notify: &mpsc::Sender<String>,
    ) {
        for (host, handle, route, registry_lease) in eligible {
            let logical_seq = {
                let mut inner = self.inner.lock().expect("clipboard inner");
                inner.outbound_seq = inner.outbound_seq.saturating_add(1);
                inner.outbound_seq
            };
            let (job_lease, _active_guard) = self.begin_job(&host.id);
            let sent = self
                .transfer_outbound_files(
                    &host.id,
                    &handle,
                    &route,
                    &captured,
                    logical_seq,
                    &registry_lease,
                    &job_lease,
                    notify,
                )
                .await;
            if sent {
                let entry = LocalClipboardEntry {
                    kind: ws_proto::local::LocalClipboardEntryKind::File,
                    direction: ClipboardDirection::Outgoing,
                    timestamp_ms: now_ms(),
                    total_bytes: captured.total_bytes,
                    hash_prefix: None,
                };
                self.record_entry(
                    &host.id,
                    &HostId::from_bytes(*host.pinned_spki_sha256.as_bytes()),
                    &registry_lease,
                    entry,
                );
                let _ = notify.send(host.id.clone()).await;
            }
        }
    }

    /// 信道恢复 / 重连时把未完成出站文件重试排队；仍由唯一 worker 串行执行。
    pub async fn retry_outbound_files_for(&self, host_id: &str) {
        let _ = self.jobs_tx.try_send(Job::RetryOutbound {
            host_id: host_id.to_owned(),
        });
    }

    async fn process_outbound_file_retry(&self, host_id: &str, notify: &mpsc::Sender<String>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        let Some((pending, route, registry_lease)) = (async {
            let hosts = self.registry.clipboard_hosts().await;
            let (host, handle, lease) =
                hosts.into_iter().find(|(host, _, _)| host.id == host_id)?;
            if !host.enabled || !host.clipboard.enabled || !lease.live() {
                return None;
            }
            let handle = handle?;
            let route = handle.clipboard_route().await?;
            let pending = self
                .inner
                .lock()
                .expect("clipboard inner")
                .outbound_files
                .get(host_id)
                .cloned()?;
            Some((pending, route, lease))
        })
        .await
        else {
            return;
        };
        if pending.session != route.session_id
            || pending.instance != route.instance_id
            || port.sequence() != pending.captured.sequence
        {
            self.inner
                .lock()
                .expect("clipboard inner")
                .outbound_files
                .remove(host_id);
            return;
        }
        let Some(handle) = self.registry.active_channel_handle(host_id).await else {
            return;
        };
        let (job_lease, _active_guard) = self.begin_job(host_id);
        let _ = self
            .transfer_outbound_files(
                host_id,
                &handle,
                &route,
                &pending.captured,
                pending.logical_seq,
                &registry_lease,
                &job_lease,
                notify,
            )
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn transfer_outbound_files(
        &self,
        host_id: &str,
        handle: &ChannelHandle,
        route: &ClipboardRoute,
        captured: &CapturedFiles,
        logical_seq: u64,
        registry_lease: &ClipboardLease,
        job_lease: &ClipboardLease,
        notify: &mpsc::Sender<String>,
    ) -> bool {
        let Some(port) = self.port.clone() else {
            return false;
        };
        let registry2 = registry_lease.clone();
        let job2 = job_lease.clone();
        let route_session = route.session_id;
        let route_instance = route.instance_id;
        let deadline = Instant::now() + FILE_TRANSFER_TIMEOUT;
        let cancel = Arc::new(AtomicBool::new(false));
        let op_cancel = cancel.clone();
        let op = async {
            if port.sequence() != captured.sequence || !registry2.live() || !job2.live() {
                return None;
            }
            let captured_for_validate = captured.clone();
            let validate_cancel = op_cancel.clone();
            tokio::task::spawn_blocking(move || {
                if validate_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return None;
                }
                validate_captured_files_with_identities(
                    &captured_for_validate,
                    &captured_for_validate.identities,
                )
                .ok()?;
                if validate_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return None;
                }
                Some(())
            })
            .await
            .ok()??;
            let current = handle.clipboard_route().await?;
            if current.session_id != route_session || current.instance_id != route_instance {
                return None;
            }
            let (offer_id, logical_seq) = {
                let mut inner = self.inner.lock().expect("clipboard inner");
                let reusable = inner.outbound_files.get(host_id).and_then(|pending| {
                    (pending.session == route_session
                        && pending.instance == route_instance
                        && pending.captured.sequence == captured.sequence
                        && pending.captured.total_bytes == captured.total_bytes
                        && pending.captured.entries == captured.entries
                        && pending.captured.identities == captured.identities)
                        .then_some((pending.offer_id, pending.logical_seq))
                });
                let value =
                    reusable.unwrap_or((OfferId::from(rand::random::<[u8; 16]>()), logical_seq));
                inner.outbound_files.insert(
                    host_id.to_owned(),
                    OutboundFileRecord {
                        captured: captured.clone(),
                        logical_seq: value.1,
                        offer_id: value.0,
                        session: route_session,
                        instance: route_instance,
                    },
                );
                value
            };
            let offer = ClipOffer {
                offer_id,
                origin: ClipboardOrigin::Windows,
                seq: logical_seq,
                kind: ClipboardKind::File,
                mimes: vec![FILES_MIME.to_owned()],
                total_bytes: captured.total_bytes,
                entries: captured.entries.clone(),
                image: None,
            };
            let result = handle
                .call(RpcCall::ClipboardOffer(offer), Delivery::AtMostOnce)
                .await
                .ok()?;
            let RpcResult::ClipboardOffer(result) = result else {
                return None;
            };
            let (Some(ticket), Some(_expires)) = (result.ticket, result.expires_in_s) else {
                return None;
            };
            if !registry2.live() || !job2.live() || port.sequence() != captured.sequence {
                return None;
            }
            let refreshed = handle.clipboard_route().await?;
            if refreshed.session_id != route_session || refreshed.instance_id != route_instance {
                return None;
            }
            let conn = connect_data(refreshed.options.clone()).await.ok()?;
            let (mut send, mut recv) = conn.open_bi().await.ok()?;
            write_header(&mut send, offer_id, &ticket).await.ok()?;
            let captured_for_open = captured.clone();
            let open_cancel = op_cancel.clone();
            let files: Vec<std::fs::File> = tokio::task::spawn_blocking(move || {
                if open_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return None;
                }
                validate_captured_files_with_identities(
                    &captured_for_open,
                    &captured_for_open.identities,
                )
                .ok()?;
                let files = captured_for_open
                    .paths
                    .iter()
                    .map(|path| std::fs::File::open(path).ok())
                    .collect::<Option<Vec<_>>>()?;
                if open_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return None;
                }
                validate_captured_files_with_identities(
                    &captured_for_open,
                    &captured_for_open.identities,
                )
                .ok()?;
                Some(files)
            })
            .await
            .ok()??;
            let sources: Vec<std::sync::Arc<dyn FileByteSource>> = files
                .into_iter()
                .map(|file| std::sync::Arc::new(file) as std::sync::Arc<dyn FileByteSource>)
                .collect();
            let captured_for_validate = captured.clone();
            let validate_cancel = op_cancel.clone();
            let validate = move || {
                if validate_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return Err(ClipboardFileError::Io("file transfer cancelled".into()));
                }
                validate_captured_files_with_identities(
                    &captured_for_validate,
                    &captured_for_validate.identities,
                )
            };
            clipboard_files::send_file_stream_validated_controlled(
                &mut send,
                &sources,
                result.offset.unwrap_or(0),
                validate,
                op_cancel.clone(),
                Some(deadline),
            )
            .await
            .ok()?;
            wait_applied(&mut recv).await.ok()?;
            let remove_pending = self
                .inner
                .lock()
                .expect("clipboard inner")
                .outbound_files
                .get(host_id)
                .is_some_and(|pending| pending.offer_id == offer_id);
            if remove_pending {
                self.inner
                    .lock()
                    .expect("clipboard inner")
                    .outbound_files
                    .remove(host_id);
            }
            let _ = notify.try_send(host_id.to_owned());
            Some(true)
        };
        let completed = tokio::select! {
            biased;
            _ = registry_lease.invalidated() => false,
            _ = job_lease.invalidated() => false,
            result = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), op) => result.unwrap_or(None).unwrap_or(false),
        };
        if !completed {
            cancel.store(true, Ordering::Release);
        }
        completed
    }

    #[allow(clippy::too_many_arguments)]
    async fn transfer_outbound(
        &self,
        _host_id: &str,
        handle: &ChannelHandle,
        route: &ClipboardRoute,
        port: &ClipboardPort,
        effective_seq: u32,
        payload: &ClipPayload,
        logical_seq: u64,
        registry_lease: &ClipboardLease,
        job_lease: &ClipboardLease,
    ) -> bool {
        let registry2 = registry_lease.clone();
        let job2 = job_lease.clone();
        let route_session = route.session_id;
        let route_instance = route.instance_id;
        let port2 = port.clone();
        let op = async {
            // 发送请求前复核：租约 live + 本机剪贴板序号未变 + 路由证明未变。
            if !registry2.live() || !job2.live() || port2.sequence() != effective_seq {
                return None;
            }
            let current = handle.clipboard_route().await?;
            if current.session_id != route_session || current.instance_id != route_instance {
                return None;
            }
            if !registry2.live() || !job2.live() || port2.sequence() != effective_seq {
                return None;
            }
            let offer = payload.offer(ClipboardOrigin::Windows, logical_seq);
            let result = handle
                .call(RpcCall::ClipboardOffer(offer.clone()), Delivery::AtMostOnce)
                .await;
            let Ok(RpcResult::ClipboardOffer(result)) = result else {
                return None;
            };
            let (Some(ticket), Some(_expires)) = (result.ticket, result.expires_in_s) else {
                return None;
            };
            // 取得 ticket 后复核；路由沿用刷新的 Active 路由（同 session/instance 下
            // 端点可能已切换，数据连接必须用刷新后的 options）。
            if !registry2.live() || !job2.live() || port2.sequence() != effective_seq {
                return None;
            }
            let refreshed = handle.clipboard_route().await?;
            if refreshed.session_id != route_session || refreshed.instance_id != route_instance {
                return None;
            }
            let conn = connect_data(refreshed.options.clone()).await.ok()?;
            // 连接建立后、正文开始前最终复核。
            if conn.close_reason().is_some()
                || !registry2.live()
                || !job2.live()
                || port2.sequence() != effective_seq
            {
                return None;
            }
            let (mut send, mut recv) = conn.open_bi().await.ok()?;
            write_header(&mut send, offer.offer_id, &ticket)
                .await
                .ok()?;
            // 头发出后、正文开始前复核刷新路由：hairpin 下控制流可能已消失。
            let before_body = handle.clipboard_route().await?;
            if before_body.session_id != route_session
                || before_body.instance_id != route_instance
                || !before_body.is_live()
                || conn.close_reason().is_some()
                || !registry2.live()
                || !job2.live()
                || port2.sequence() != effective_seq
            {
                return None;
            }
            send_payload(&mut send, payload).await.ok()?;
            wait_applied(&mut recv).await.ok()?;
            Some(())
        };
        tokio::select! {
            biased;
            _ = registry_lease.invalidated() => false,
            _ = job_lease.invalidated() => false,
            r = tokio::time::timeout(TRANSFER_TIMEOUT, op) => r.ok().flatten().is_some(),
        }
    }
}

#[cfg(test)]
mod tests;
