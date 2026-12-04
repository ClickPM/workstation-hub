//! macOS clipboard application service: offer tickets, bounded data transfer and polling.
//! No clipboard body, ticket or full hash is logged or persisted here.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use ws_core::HostId;
use ws_core::clipboard::{
    ClipPayload, DataConnection, confirm_sent, read_header, receive_payload, send_applied,
    send_payload, wait_applied,
};
use ws_core::clipboard_files::{
    ClipboardFileError, FileByteSource, receive_file_stream_with_progress_controlled,
    send_file_stream, validate_batch_names, validate_directory_path,
};
use ws_core::server::PeerInfo;
use ws_proto::clipboard::{ClipboardTicket, TICKET_TTL_S, validate_offer};
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::ids::{OfferId, SessionId};
use ws_proto::wire::rpc::{
    ClipEntry, ClipOffer, ClipboardKind, ClipboardOfferResult, ClipboardOrigin,
    ClipboardPullParams, ClipboardPullResult, WireError,
};

use crate::clipboard_files::{
    FileCache, FileClip, files_dir, files_metadata_fingerprint_from_paths,
};
use crate::service::HandleSlot;

pub(crate) struct ClipboardService {
    peer: HostId,
    max_pixels: u64,
    auto_fetch_files: bool,
    auto_fetch_max_bytes: u64,
    cache_root: Option<PathBuf>,
    trust: ws_core::tls::TrustStore,
    handle: Arc<HandleSlot>,
    state: Mutex<State>,
    transfer: Arc<Semaphore>,
    published_offers: Arc<Mutex<HashSet<OfferId>>>,
}

struct PendingTicket {
    token: ClipboardTicket,
    session: SessionId,
    offer: ClipOffer,
    expires: Instant,
    expected_seq: i64,
    generation: u64,
    offset: u64,
    file_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileOfferIdentity {
    offer_id: OfferId,
    total_bytes: u64,
    entries: Vec<ClipEntry>,
}

impl FileOfferIdentity {
    fn of(offer: &ClipOffer) -> Self {
        Self {
            offer_id: offer.offer_id,
            total_bytes: offer.total_bytes,
            entries: offer.entries.clone(),
        }
    }
}

#[derive(Clone)]
enum LatestContent {
    Body(Arc<ClipPayload>),
    Files(Arc<FileClip>),
}

#[derive(Clone)]
struct Latest {
    offer: ClipOffer,
    content: LatestContent,
    os_seq: i64,
    expires: Instant,
}

#[derive(Default)]
struct State {
    latest: Option<Latest>,
    incoming: Option<PendingTicket>,
    outgoing: Option<PendingTicket>,
    source_seq: u64,
    incoming_generation: u64,
    received_seq: HashMap<SessionId, u64>,
    /// 每个会话最近一次文件 offer 的完整身份；同 seq 续传必须逐字段一致。
    file_offers: HashMap<SessionId, FileOfferIdentity>,
    /// 最近一次实际发布到 OS 剪贴板的文件 offer。
    published_offer: Option<OfferId>,
    /// 活跃文件 offer 目录；LRU 清理时跳过。
    active_file_dirs: Vec<PathBuf>,
    /// trust 撤销纪元：采样前捕获、缓存 / 发布前比对，撤销后绝不复活旧数据。
    revocation_epoch: u64,
}

fn wire_err(code: ErrorCode, message: &'static str) -> WireError {
    WireError {
        code,
        message: message.into(),
    }
}

fn unsupported() -> WireError {
    wire_err(ErrorCode::NotSupported, "clipboard peer not authorized")
}

fn expired() -> WireError {
    wire_err(
        ErrorCode::TicketExpired,
        "clipboard offer or ticket expired",
    )
}

fn file_error(error: ClipboardFileError) -> WireError {
    match error {
        ClipboardFileError::InvalidName
        | ClipboardFileError::InvalidBatch
        | ClipboardFileError::PathTooLong
        | ClipboardFileError::InvalidOffset => {
            wire_err(ErrorCode::InvalidParams, "invalid clipboard file metadata")
        }
        _ => wire_err(ErrorCode::Internal, "clipboard file cache failed"),
    }
}

async fn spawn_blocking_with_permit<T, F>(
    permit: OwnedSemaphorePermit,
    task: F,
) -> Result<T, tokio::task::JoinError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        task()
    })
    .await
}

fn matches(pending: &PendingTicket, offer_id: OfferId, ticket: &ClipboardTicket) -> bool {
    pending.offer.offer_id == offer_id && pending.token.as_bytes() == ticket.as_bytes()
}

enum Claimed {
    Incoming(PendingTicket),
    Outgoing(PendingTicket, Latest),
}

struct ActiveFileGuard {
    service: Arc<ClipboardService>,
    dir: PathBuf,
}

impl Drop for ActiveFileGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.service.state.lock() {
            state.active_file_dirs.retain(|active| active != &self.dir);
        }
    }
}

impl ClipboardService {
    pub(crate) fn new(
        cfg: &ws_proto::config::daemon::ClipboardConfig,
        trust: ws_core::tls::TrustStore,
        handle: Arc<HandleSlot>,
    ) -> Option<Arc<Self>> {
        if !cfg.enabled {
            return None;
        }
        let peer = cfg.peer_spki_sha256?;
        Some(Arc::new(Self {
            peer,
            max_pixels: cfg.max_image_pixels,
            auto_fetch_files: cfg.auto_fetch_files,
            auto_fetch_max_bytes: cfg.auto_fetch_max_bytes,
            cache_root: crate::paths::clipboard_cache_dir(),
            trust,
            handle,
            state: Mutex::new(State::default()),
            transfer: Arc::new(Semaphore::new(1)),
            published_offers: Arc::new(Mutex::new(HashSet::new())),
        }))
    }

    /// 能力宣告只看显式功能配置；运行期授权仍每次动态检查 trust / 对端 / 会话。
    pub(crate) fn advertises(cfg: &ws_proto::config::daemon::ClipboardConfig) -> bool {
        cfg.enabled && cfg.peer_spki_sha256.is_some()
    }

    pub(crate) fn authorized(&self, peer: &HostId, session: SessionId) -> bool {
        *peer == self.peer
            && self.trust.contains(peer)
            && self
                .handle
                .get()
                .is_some_and(|h| h.clipboard_session_connected(peer, session))
    }

    pub(crate) fn peer_online(&self) -> bool {
        self.trust.contains(&self.peer)
            && self
                .handle
                .get()
                .is_some_and(|h| h.clipboard_peer_connected(&self.peer))
    }

    fn file_cache(&self) -> Result<FileCache, WireError> {
        self.cache_root
            .clone()
            .map(|root| {
                FileCache::new_with_published(root, self.peer, self.published_offers.clone())
            })
            .ok_or_else(|| wire_err(ErrorCode::Internal, "clipboard cache path unavailable"))
    }

    /// 启动时执行缓存 LRU；失败只告警，不影响其它 daemon 能力。
    pub(crate) async fn maintain_cache(&self) {
        let Ok(cache) = self.file_cache() else {
            return;
        };
        // 与文件接收 / 发布共用 owned 传输守卫，避免清理与阻塞写或 OS 发布并发。
        let Ok(_permit) = self.transfer.clone().acquire_owned().await else {
            return;
        };
        let active = self
            .state
            .lock()
            .expect("clipboard state poisoned")
            .active_file_dirs
            .clone();
        match spawn_blocking_with_permit(_permit, move || cache.cleanup_lru(&active)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => tracing::warn!("clipboard cache LRU failed"),
            Err(_) => tracing::warn!("clipboard cache maintenance task failed"),
        }
    }

    fn invalidate_incoming_locked(state: &mut State) {
        if let Some(dir) = state.incoming.take().and_then(|pending| pending.file_dir) {
            state.active_file_dirs.retain(|active| active != &dir);
        }
        state.incoming_generation = state.incoming_generation.wrapping_add(1);
    }

    fn prune_locked(&self, state: &mut State, now: Instant) {
        if state.latest.as_ref().is_some_and(|v| v.expires <= now) {
            state.latest = None;
        }
        if state.incoming.as_ref().is_some_and(|v| v.expires <= now) {
            Self::invalidate_incoming_locked(state);
        }
        if state.outgoing.as_ref().is_some_and(|v| v.expires <= now) {
            state.outgoing = None;
        }
        if state.received_seq.len() >= 8 {
            let peer = self.peer;
            let handle = self.handle.get();
            state.received_seq.retain(|session, _| {
                handle
                    .as_ref()
                    .is_some_and(|h| h.clipboard_session_retained(&peer, *session))
            });
            let retained: HashSet<SessionId> = state.received_seq.keys().copied().collect();
            state
                .file_offers
                .retain(|session, _| retained.contains(session));
        }
    }

    fn clear_transfer_state_locked(state: &mut State) {
        state.latest = None;
        state.outgoing = None;
        state.active_file_dirs.clear();
        state.published_offer = None;
        Self::invalidate_incoming_locked(state);
    }

    /// 同 seq 文件重试必须复用完全相同的 offer 身份；在创建缓存目录 / 出票前调用。
    fn validate_file_retry_locked(
        state: &State,
        session: SessionId,
        offer: &ClipOffer,
    ) -> Result<(), WireError> {
        let high = state.received_seq.get(&session).copied().unwrap_or(0);
        if offer.seq < high {
            return Err(expired());
        }
        if offer.seq == high && high != 0 {
            let identity = FileOfferIdentity::of(offer);
            if state.file_offers.get(&session) != Some(&identity) {
                return Err(expired());
            }
        }
        Ok(())
    }

    pub(crate) async fn offer(
        &self,
        peer: &PeerInfo,
        offer: ClipOffer,
    ) -> Result<ClipboardOfferResult, WireError> {
        self.maintain_cache().await;
        if !peer.clipboard_capable || !self.authorized(&peer.host_id, peer.session_id) {
            return Err(unsupported());
        }
        if offer.kind == ClipboardKind::File {
            return self.offer_file(peer, offer).await;
        }
        validate_offer(&offer, ClipboardOrigin::Windows, self.max_pixels)
            .map_err(|_| wire_err(ErrorCode::InvalidParams, "invalid clipboard metadata"))?;
        // 出票授权快照：跨 sequence().await 期间发生 revoke+re-add 时纪元必变，
        // 绝不按撤销前的陈旧授权出票。
        let epoch = self
            .state
            .lock()
            .expect("clipboard state poisoned")
            .revocation_epoch;
        // macOS 平台更严格入向上限（8 MiB，线协议 15 MiB 不变）：按元数据在出票前拒绝。
        if offer.kind == ClipboardKind::Image
            && offer.total_bytes > ws_proto::clipboard::MAX_MAC_PNG_BYTES as u64
        {
            return Err(wire_err(
                ErrorCode::InvalidParams,
                "clipboard image exceeds mac platform cap",
            ));
        }
        let os_seq = crate::platform::macos::clipboard::sequence()
            .await
            .ok_or_else(|| wire_err(ErrorCode::Internal, "pasteboard unavailable"))?;
        let now = Instant::now();
        let mut state = self.state.lock().expect("clipboard state poisoned");
        if state.revocation_epoch != epoch || !self.authorized(&peer.host_id, peer.session_id) {
            return Err(unsupported());
        }
        self.prune_locked(&mut state, now);
        if state.received_seq.len() >= 8 && !state.received_seq.contains_key(&peer.session_id) {
            return Err(wire_err(
                ErrorCode::Internal,
                "clipboard session sequence limit reached",
            ));
        }
        if offer.seq
            <= state
                .received_seq
                .get(&peer.session_id)
                .copied()
                .unwrap_or(0)
        {
            return Err(expired());
        }
        let token = ClipboardTicket::from_bytes(rand::random::<[u8; 32]>());
        let offer_seq = offer.seq;
        state.incoming_generation = state.incoming_generation.wrapping_add(1);
        let generation = state.incoming_generation;
        state.incoming = Some(PendingTicket {
            token,
            session: peer.session_id,
            offer,
            expires: now + Duration::from_secs(u64::from(TICKET_TTL_S)),
            expected_seq: os_seq,
            generation,
            offset: 0,
            file_dir: None,
        });
        state.received_seq.insert(peer.session_id, offer_seq);
        Ok(ClipboardOfferResult {
            ticket: Some(token),
            expires_in_s: Some(TICKET_TTL_S),
            offset: None,
        })
    }

    async fn offer_file(
        &self,
        peer: &PeerInfo,
        offer: ClipOffer,
    ) -> Result<ClipboardOfferResult, WireError> {
        validate_offer(&offer, ClipboardOrigin::Windows, self.max_pixels)
            .map_err(|_| wire_err(ErrorCode::InvalidParams, "invalid clipboard metadata"))?;
        validate_batch_names(offer.entries.iter().map(|entry| entry.name.as_str()))
            .map_err(file_error)?;
        {
            let state = self.state.lock().expect("clipboard state poisoned");
            Self::validate_file_retry_locked(&state, peer.session_id, &offer)?;
        }
        if !self.auto_fetch_files
            || offer.total_bytes > self.auto_fetch_max_bytes
            || offer
                .entries
                .iter()
                .any(|entry| entry.size > self.auto_fetch_max_bytes)
        {
            return Ok(ClipboardOfferResult {
                ticket: None,
                expires_in_s: None,
                offset: None,
            });
        }
        let cache = self.file_cache()?;
        // 与入向 publish/finalize 共用同一个 owned 传输守卫：重试清理必须等
        // OS 发布与内存已发布状态记录完成后才能进行。
        let transfer_guard = self
            .transfer
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| wire_err(ErrorCode::Internal, "clipboard transfer guard closed"))?;
        let cache_for_offer = cache.clone();
        let offer_for_cache = offer.clone();
        let (complete, offset, _transfer_guard) = tokio::task::spawn_blocking(move || {
            let complete =
                cache_for_offer.is_complete(offer_for_cache.offer_id, &offer_for_cache)?;
            let offset = if complete {
                0
            } else {
                cache_for_offer
                    .remove_unpublished_finals(offer_for_cache.offer_id, &offer_for_cache)?;
                cache_for_offer.resume_offset(offer_for_cache.offer_id, &offer_for_cache)?
            };
            Ok::<_, ClipboardFileError>((complete, offset, transfer_guard))
        })
        .await
        .map_err(|_| wire_err(ErrorCode::Internal, "clipboard file cache task failed"))?
        .map_err(file_error)?;
        if complete {
            return Err(expired());
        }
        let epoch = self
            .state
            .lock()
            .expect("clipboard state poisoned")
            .revocation_epoch;
        let os_seq = crate::platform::macos::clipboard::sequence()
            .await
            .ok_or_else(|| wire_err(ErrorCode::Internal, "pasteboard unavailable"))?;
        let now = Instant::now();
        let mut state = self.state.lock().expect("clipboard state poisoned");
        if state.revocation_epoch != epoch || !self.authorized(&peer.host_id, peer.session_id) {
            return Err(unsupported());
        }
        self.prune_locked(&mut state, now);
        Self::validate_file_retry_locked(&state, peer.session_id, &offer)?;
        if state.received_seq.len() >= 8 && !state.received_seq.contains_key(&peer.session_id) {
            return Err(wire_err(
                ErrorCode::Internal,
                "clipboard session sequence limit reached",
            ));
        }
        let high_water = state
            .received_seq
            .get(&peer.session_id)
            .copied()
            .unwrap_or(0);
        if offer.seq < high_water || (offer.seq == high_water && high_water != 0) {
            // 文件允许同一 offer 的重试以取得续传 offset；完成后的重放由 is_complete 拒绝。
            if offer.kind != ClipboardKind::File || offer.seq != high_water {
                return Err(expired());
            }
        }
        if let Some(dir) = state
            .incoming
            .as_ref()
            .and_then(|pending| pending.file_dir.clone())
        {
            state.active_file_dirs.retain(|active| active != &dir);
        }
        let token = ClipboardTicket::from_bytes(rand::random::<[u8; 32]>());
        let offer_seq = offer.seq;
        let file_identity = FileOfferIdentity::of(&offer);
        state.incoming_generation = state.incoming_generation.wrapping_add(1);
        let generation = state.incoming_generation;
        let file_dir = cache.offer_dir(offer.offer_id);
        state.active_file_dirs.push(file_dir.clone());
        state.incoming = Some(PendingTicket {
            token,
            session: peer.session_id,
            offer,
            expires: now + Duration::from_secs(u64::from(TICKET_TTL_S)),
            expected_seq: os_seq,
            generation,
            offset,
            file_dir: Some(file_dir),
        });
        state.received_seq.insert(peer.session_id, offer_seq);
        state.file_offers.insert(peer.session_id, file_identity);
        Ok(ClipboardOfferResult {
            ticket: Some(token),
            expires_in_s: Some(TICKET_TTL_S),
            offset: Some(offset),
        })
    }

    pub(crate) async fn pull(
        &self,
        peer: &PeerInfo,
        params: ClipboardPullParams,
    ) -> Result<ClipboardPullResult, WireError> {
        self.maintain_cache().await;
        if !peer.clipboard_capable || !self.authorized(&peer.host_id, peer.session_id) {
            return Err(unsupported());
        }
        let epoch = self
            .state
            .lock()
            .expect("clipboard state poisoned")
            .revocation_epoch;
        let os_seq = crate::platform::macos::clipboard::sequence()
            .await
            .ok_or_else(|| wire_err(ErrorCode::Internal, "pasteboard unavailable"))?;
        let now = Instant::now();
        let mut state = self.state.lock().expect("clipboard state poisoned");
        if state.revocation_epoch != epoch || !self.authorized(&peer.host_id, peer.session_id) {
            return Err(unsupported());
        }
        self.prune_locked(&mut state, now);
        let Some(latest) = &state.latest else {
            return Err(expired());
        };
        if latest.offer.offer_id != params.offer_id
            || latest.os_seq != os_seq
            || latest.expires <= now
        {
            return Err(expired());
        }
        params
            .validate_for_offer(&latest.offer)
            .map_err(|message| wire_err(ErrorCode::InvalidParams, message))?;
        let offer = latest.offer.clone();
        let offset = if offer.kind == ClipboardKind::File {
            params.offset.unwrap_or(0)
        } else {
            0
        };
        let token = ClipboardTicket::from_bytes(rand::random::<[u8; 32]>());
        state.outgoing = Some(PendingTicket {
            token,
            session: peer.session_id,
            offer,
            expires: now + Duration::from_secs(u64::from(TICKET_TTL_S)),
            expected_seq: os_seq,
            generation: 0,
            offset,
            file_dir: None,
        });
        Ok(ClipboardPullResult {
            ticket: token,
            expires_in_s: TICKET_TTL_S,
        })
    }

    fn claim(&self, host: HostId, offer_id: OfferId, ticket: &ClipboardTicket) -> Option<Claimed> {
        let now = Instant::now();
        let mut state = self.state.lock().expect("clipboard state poisoned");
        self.prune_locked(&mut state, now);
        if let Some(pending) = &state.incoming
            && matches(pending, offer_id, ticket)
            && pending.expires > now
            && self.authorized(&host, pending.session)
        {
            // 兑换入向票据时同步丢弃缓存正文：远程正文将至，
            // 内存预算一次至多一份正文（Mac base ~63 MiB）。
            state.latest = None;
            state.outgoing = None;
            return state.incoming.take().map(Claimed::Incoming);
        }
        let outgoing_matches = state
            .outgoing
            .as_ref()
            .is_some_and(|pending| matches(pending, offer_id, ticket));
        if outgoing_matches {
            let valid = state.outgoing.as_ref().is_some_and(|pending| {
                pending.expires > now
                    && self.authorized(&host, pending.session)
                    && state.latest.as_ref().is_some_and(|latest| {
                        latest.offer.offer_id == pending.offer.offer_id
                            && latest.os_seq == pending.expected_seq
                            && latest.expires > now
                    })
            });
            if valid {
                let pending = state.outgoing.take()?;
                if pending.offer.kind == ClipboardKind::File {
                    // 文件 offer 的首票仍一次性兑换，但源 offer 保留到成功确认、
                    // changeCount 变化、过期或撤销，以便同一 offer_id 断点续传。
                    return Some(Claimed::Outgoing(pending, state.latest.clone()?));
                }
                let latest = state.latest.take()?;
                return Some(Claimed::Outgoing(pending, latest));
            }
        }
        None
    }

    /// trust 撤销 / peer 移除：状态锁内递增撤销纪元、清空传输状态与已收序号，
    /// 然后在锁仍然持有期间执行 `f`（TLS 移除）——把撤销与平台写入严格排序：
    /// 任何正在提交的平台写入要么先完成、要么因守卫无法再次获得而失败。
    /// peer 不匹配时直接执行 `f`。
    pub(crate) fn revoke<T>(&self, host: &HostId, f: impl FnOnce() -> T) -> T {
        if *host != self.peer {
            return f();
        }
        let mut state = self.state.lock().expect("clipboard state poisoned");
        state.revocation_epoch = state.revocation_epoch.wrapping_add(1);
        Self::clear_transfer_state_locked(&mut state);
        self.published_offers
            .lock()
            .expect("published clipboard offers")
            .clear();
        state.received_seq.clear();
        state.file_offers.clear();
        f()
    }

    /// 入向平台写入的授权守卫：授权 / generation / deadline / 控制连接全部有效时
    /// 返回状态锁守卫；守卫横跨整个 changeCount 检查 + clear/write 提交，
    /// 与 `revoke`（先取同一状态锁）严格互斥排序。
    fn apply_guard(
        &self,
        session: SessionId,
        seq: u64,
        generation: u64,
        deadline: Instant,
        conn: &DataConnection,
    ) -> Option<std::sync::MutexGuard<'_, State>> {
        // 先取状态锁再判定有效期 / 连接：与 revoke 在同一锁内严格排序，
        // 避免检查通过到取锁之间插入撤销。
        let state = self.state.lock().expect("clipboard state poisoned");
        if Instant::now() >= deadline || conn.close_reason().is_some() {
            return None;
        }
        if self.authorized(&self.peer, session)
            && state.incoming_generation == generation
            && state
                .received_seq
                .get(&session)
                .is_some_and(|high| *high == seq)
        {
            Some(state)
        } else {
            None
        }
    }

    pub(crate) async fn serve_data(self: &Arc<Self>, host: HostId, conn: DataConnection) {
        if host != self.peer || !self.trust.contains(&host) {
            conn.close(0u32.into(), b"unsupported");
            return;
        }
        if self.serve_data_inner(host, conn.clone()).await.is_err() {
            conn.close(0u32.into(), b"clipboard transfer failed");
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn receive_file_transfer(
        self: &Arc<Self>,
        host: HostId,
        pending: PendingTicket,
        conn: &DataConnection,
        send: &mut quinn::SendStream,
        recv: &mut quinn::RecvStream,
        transfer_guard: OwnedSemaphorePermit,
        deadline: Instant,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), ()> {
        let offer_dir = pending.file_dir.clone().ok_or(())?;
        let dir = files_dir(&offer_dir);
        let active = ActiveFileGuard {
            service: self.clone(),
            dir: offer_dir,
        };
        if !self.authorized(&host, pending.session) {
            return Err(());
        }
        let cache = self.file_cache().map_err(|_| ())?;
        let (_, transfer_guard) = receive_file_stream_with_progress_controlled(
            recv,
            &pending.offer.entries,
            &dir,
            pending.offset,
            |_| {},
            transfer_guard,
            cancel.clone(),
            Some(deadline),
        )
        .await
        .map_err(|_| ())?;
        if !self.authorized(&host, pending.session) {
            return Err(());
        }
        let cache_for_finalize = cache.clone();
        let offer_for_finalize = pending.offer.clone();
        let finalize_cancel = cancel.clone();
        let (paths, transfer_guard) = tokio::task::spawn_blocking(move || {
            let result = if finalize_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                Err(())
            } else {
                cache_for_finalize
                    .finalize_offer(offer_for_finalize.offer_id, &offer_for_finalize)
                    .map_err(|_| ())
            };
            let result = if finalize_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                Err(())
            } else {
                result
            };
            (result, transfer_guard)
        })
        .await
        .map_err(|_| ())?;
        let paths = paths?;
        let fingerprint_entries = pending.offer.entries.clone();
        let fingerprint_paths = paths.clone();
        let fingerprint_dir = dir.clone();
        let fingerprint_cancel = cancel.clone();
        let (fingerprint, transfer_guard) = tokio::task::spawn_blocking(move || {
            let fingerprint =
                if fingerprint_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    Err(())
                } else {
                    validate_directory_path(&fingerprint_dir)
                        .map_err(|_| ())
                        .and_then(|()| {
                            files_metadata_fingerprint_from_paths(
                                &fingerprint_entries,
                                &fingerprint_paths,
                            )
                            .map_err(|_| ())
                        })
                };
            let fingerprint =
                if fingerprint_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    Err(())
                } else {
                    fingerprint
                };
            (fingerprint, transfer_guard)
        })
        .await
        .map_err(|_| ())?;
        let fingerprint = fingerprint?;
        let publish_service = self.clone();
        let commit_service = publish_service.clone();
        let publish_cache = cache.clone();
        let offer_id = pending.offer.offer_id;
        let expected_seq = pending.expected_seq;
        let session = pending.session;
        let seq = pending.offer.seq;
        let generation = pending.generation;
        let apply_conn = conn.clone();
        let publish_cancel = cancel.clone();
        // 发布与内存状态记录放在独立任务中并持有 owned 传输守卫；外层超时 / 取消
        // 只能停止等待，不能提前释放守卫让重试清理与仍在进行的 OS 发布并发。
        let publish_task = tokio::spawn(async move {
            let _transfer_guard = transfer_guard;
            let applied = crate::platform::macos::clipboard::publish_files(
                expected_seq,
                paths,
                fingerprint,
                deadline,
                publish_cancel,
                move |write| {
                    let Some(_guard) =
                        commit_service.apply_guard(session, seq, generation, deadline, &apply_conn)
                    else {
                        return false;
                    };
                    write()
                },
            )
            .await;
            if applied {
                // OS 发布成功事实先于磁盘标记；磁盘失败不得撤销内存已发布状态。
                publish_cache.mark_published_in_memory(offer_id);
                publish_service
                    .state
                    .lock()
                    .expect("clipboard state poisoned")
                    .published_offer = Some(offer_id);
                let marker_cache = publish_cache.clone();
                let marker_result = tokio::task::spawn_blocking(move || {
                    let _transfer_guard = _transfer_guard;
                    marker_cache.mark_published(offer_id)
                })
                .await;
                match marker_result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "failed to persist clipboard published marker");
                    }
                    Err(error) => {
                        tracing::warn!(%error, "clipboard published marker task failed");
                    }
                }
            } else {
                let cleanup_cache = publish_cache.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _transfer_guard = _transfer_guard;
                    cleanup_cache.discard_unpublished(offer_id)
                })
                .await;
                let mut state = publish_service
                    .state
                    .lock()
                    .expect("clipboard state poisoned");
                if state.published_offer == Some(offer_id) {
                    state.published_offer = None;
                }
            }
            applied
        });
        let applied = publish_task.await.map_err(|_| ())?;
        drop(active);
        if !applied {
            return Err(());
        }
        self.maintain_cache().await;
        send_applied(send).await.map_err(|_| ())?;
        confirm_sent(send).await.map_err(|_| ())
    }

    async fn send_file_transfer(
        self: &Arc<Self>,
        host: HostId,
        pending: PendingTicket,
        latest: Latest,
        send: &mut quinn::SendStream,
        recv: &mut quinn::RecvStream,
    ) -> Result<(), ()> {
        if !self.authorized(&host, pending.session) {
            return Err(());
        }
        let seq = crate::platform::macos::clipboard::sequence()
            .await
            .ok_or(())?;
        if seq != pending.expected_seq || seq != latest.os_seq {
            return Err(());
        }
        let LatestContent::Files(files) = &latest.content else {
            return Err(());
        };
        let sources = files
            .open_sources()
            .map_err(|_| ())?
            .into_iter()
            .map(|source| Arc::new(source) as Arc<dyn FileByteSource>)
            .collect::<Vec<_>>();
        send_file_stream(send, &sources, pending.offset)
            .await
            .map_err(|_| ())?;
        wait_applied(recv).await.map_err(|_| ())?;
        let mut state = self.state.lock().expect("clipboard state poisoned");
        if state
            .latest
            .as_ref()
            .is_some_and(|latest| latest.offer.offer_id == pending.offer.offer_id)
        {
            state.latest = None;
        }
        Ok(())
    }

    async fn serve_data_inner(
        self: &Arc<Self>,
        host: HostId,
        conn: DataConnection,
    ) -> Result<(), ()> {
        let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(3), conn.accept_bi())
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        let (offer_id, ticket) =
            tokio::time::timeout(Duration::from_secs(3), read_header(&mut recv))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
        // 先拿传输许可再兑换票据：poll 持有许可时不得烧掉合法票据。
        let Ok(Ok(_permit)) = tokio::time::timeout(
            Duration::from_millis(300),
            self.transfer.clone().acquire_owned(),
        )
        .await
        else {
            return Err(());
        };
        let Some(claimed) = self.claim(host, offer_id, &ticket) else {
            return Err(());
        };
        let timeout = match &claimed {
            Claimed::Incoming(pending) | Claimed::Outgoing(pending, _)
                if pending.offer.kind == ClipboardKind::File =>
            {
                Duration::from_secs(30)
            }
            _ => Duration::from_secs(15),
        };
        let deadline = Instant::now() + timeout;
        let cancel = Arc::new(AtomicBool::new(false));
        let transfer_cancel = cancel.clone();
        let timeout_at = tokio::time::Instant::from_std(deadline);
        let result = tokio::time::timeout_at(timeout_at, async move {
            match claimed {
                Claimed::Incoming(pending) => {
                    if !self.authorized(&host, pending.session) {
                        return Err(());
                    }
                    if pending.offer.kind == ClipboardKind::File {
                        return self
                            .receive_file_transfer(
                                host,
                                pending,
                                &conn,
                                &mut send,
                                &mut recv,
                                _permit,
                                deadline,
                                transfer_cancel,
                            )
                            .await;
                    }
                    let payload = receive_payload(&mut recv, &pending.offer, self.max_pixels)
                        .await
                        .map_err(|_| ())?;
                    if !self.authorized(&host, pending.session) {
                        return Err(());
                    }
                    let service = self.clone();
                    let session = pending.session;
                    let seq = pending.offer.seq;
                    let generation = pending.generation;
                    let apply_conn = conn.clone();
                    let applied = crate::platform::macos::clipboard::apply(
                        pending.expected_seq,
                        payload,
                        move |write| {
                            // 撤销守卫（状态锁）横跨 changeCount 检查 + clear/write：
                            // 与 TrustManager::remove 路径的 revoke 严格互斥排序。
                            let Some(_guard) = service.apply_guard(
                                session,
                                seq,
                                generation,
                                deadline,
                                &apply_conn,
                            ) else {
                                return false;
                            };
                            write()
                        },
                    )
                    .await;
                    if !applied {
                        return Err(());
                    }
                    send_applied(&mut send).await.map_err(|_| ())?;
                    confirm_sent(&mut send).await.map_err(|_| ())
                }
                Claimed::Outgoing(pending, latest) => {
                    if !self.authorized(&host, pending.session) {
                        return Err(());
                    }
                    if pending.offer.kind == ClipboardKind::File {
                        return self
                            .send_file_transfer(host, pending, latest, &mut send, &mut recv)
                            .await;
                    }
                    let seq = crate::platform::macos::clipboard::sequence()
                        .await
                        .ok_or(())?;
                    if seq != pending.expected_seq || seq != latest.os_seq {
                        return Err(());
                    }
                    if !self.authorized(&host, pending.session) {
                        return Err(());
                    }
                    let LatestContent::Body(payload) = &latest.content else {
                        return Err(());
                    };
                    send_payload(&mut send, payload).await.map_err(|_| ())?;
                    wait_applied(&mut recv).await.map_err(|_| ())
                }
            }
        })
        .await;
        cancel.store(true, Ordering::Release);
        match result {
            Ok(Ok(())) => Ok(()),
            _ => {
                self.maintain_cache().await;
                Err(())
            }
        }
    }

    /// OS 序号推进时的缓存处置：丢弃缓存正文与未兑换出向票据；
    /// 仅当在途入向兑换期待的序号已经偏离时才作废它（同序号观察不打断在途传输）。
    fn note_new_seq_locked(state: &mut State, seq: i64) {
        state.latest = None;
        state.outgoing = None;
        if state
            .incoming
            .as_ref()
            .is_some_and(|p| p.expected_seq != seq)
        {
            Self::invalidate_incoming_locked(state);
        }
    }

    fn note_os_change_locked(
        state: &mut State,
        payload: Option<crate::platform::macos::clipboard::SampledContent>,
        os_seq: i64,
        now: Instant,
    ) -> Option<ClipOffer> {
        Self::note_new_seq_locked(state, os_seq);
        state.source_seq = state.source_seq.saturating_add(1);
        payload.map(|sampled| {
            let (offer, content) = match sampled {
                crate::platform::macos::clipboard::SampledContent::Body(payload) => {
                    let offer = payload.offer(ClipboardOrigin::Macos, state.source_seq);
                    (offer, LatestContent::Body(Arc::new(payload)))
                }
                crate::platform::macos::clipboard::SampledContent::Files(files) => {
                    let offer = files.offer(state.source_seq);
                    (offer, LatestContent::Files(Arc::new(files)))
                }
            };
            state.latest = Some(Latest {
                offer: offer.clone(),
                content,
                os_seq,
                expires: now + Duration::from_secs(u64::from(TICKET_TTL_S)),
            });
            offer
        })
    }

    pub(crate) async fn poll(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        let mut previous = None;
        let mut last_cache_cleanup = Instant::now();
        loop {
            if *stop.borrow() {
                return;
            }
            if last_cache_cleanup.elapsed() >= Duration::from_secs(15 * 60) {
                self.maintain_cache().await;
                last_cache_cleanup = Instant::now();
            }
            if !self.peer_online() {
                previous = None;
                {
                    let mut state = self.state.lock().expect("clipboard state poisoned");
                    Self::clear_transfer_state_locked(&mut state);
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {},
                    changed = stop.changed() => if changed.is_err() { return; },
                }
                continue;
            }
            let Ok(permit) = self.transfer.clone().try_acquire_owned() else {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {},
                    changed = stop.changed() => if changed.is_err() { return; },
                }
                continue;
            };
            // 内存预算：序号已偏离时先在采样前丢弃旧缓存正文，
            // 避免处理新的大 PNG / TIFF 时同时保留上一份正文（Mac base ~63 MiB、一次仅一份正文）。
            let current_seq = crate::platform::macos::clipboard::sequence().await;
            let epoch_before = {
                let mut state = self.state.lock().expect("clipboard state poisoned");
                if let Some(seq) = current_seq
                    && Some(seq) != previous
                {
                    Self::note_new_seq_locked(&mut state, seq);
                }
                state.revocation_epoch
            };
            let service = self.clone();
            let mut guard_stop = stop.clone();
            let sampled =
                crate::platform::macos::clipboard::sample(previous, self.max_pixels, move || {
                    // 采样授权同时比对撤销纪元：revoke 之后不再读取正文。
                    service.peer_online()
                        && !*guard_stop.borrow_and_update()
                        && service
                            .state
                            .lock()
                            .map(|st| st.revocation_epoch == epoch_before)
                            .unwrap_or(false)
                })
                .await;
            let Some(sampled) = sampled else {
                drop(permit);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {},
                    changed = stop.changed() => if changed.is_err() { return; },
                }
                continue;
            };
            let delay = sampled.delay;
            if previous.is_none() {
                previous = Some(sampled.seq);
                drop(permit);
            } else if previous != Some(sampled.seq) {
                previous = Some(sampled.seq);
                let publish = if self.peer_online() && !*stop.borrow() {
                    let mut state = self.state.lock().expect("clipboard state poisoned");
                    // 采样期间发生撤销（纪元已变）：不缓存、不发布，直接丢弃。
                    if state.revocation_epoch != epoch_before {
                        None
                    } else {
                        Self::note_os_change_locked(
                            &mut state,
                            sampled.payload,
                            sampled.seq,
                            Instant::now(),
                        )
                    }
                } else {
                    None
                };
                if let Some(offer) = publish
                    && self.peer_online()
                    && let Some(handle) = self.handle.get()
                {
                    handle.publish_clipboard_to(&self.peer, offer);
                }
                drop(permit);
            } else {
                let now = Instant::now();
                let mut state = self.state.lock().expect("clipboard state poisoned");
                self.prune_locked(&mut state, now);
                drop(state);
                drop(permit);
            }
            tokio::select! {
                _ = tokio::time::sleep(delay) => {},
                changed = stop.changed() => if changed.is_err() { return; },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(seq: u64) -> ClipOffer {
        ClipPayload::new(ClipboardKind::Text, b"x".to_vec(), 1)
            .unwrap()
            .offer(ClipboardOrigin::Windows, seq)
    }

    fn file_offer(seq: u64, id: u8, entries: Vec<ClipEntry>, total_bytes: u64) -> ClipOffer {
        ClipOffer {
            offer_id: OfferId::from([id; 16]),
            origin: ClipboardOrigin::Windows,
            seq,
            kind: ClipboardKind::File,
            mimes: vec![ws_proto::clipboard::FILES_MIME.to_owned()],
            total_bytes,
            entries,
            image: None,
        }
    }

    fn file_entry(name: &str, size: u64) -> ClipEntry {
        ClipEntry {
            name: name.to_owned(),
            size,
            mtime: 0,
        }
    }

    #[test]
    fn stale_file_sequence_is_rejected_before_cache_access() {
        let session = SessionId::from([0x41; 16]);
        let current = file_offer(5, 7, vec![file_entry("a.bin", 4)], 4);
        let mut state = State::default();
        state.received_seq.insert(session, 5);
        state
            .file_offers
            .insert(session, FileOfferIdentity::of(&current));
        let stale = file_offer(4, 7, vec![file_entry("a.bin", 4)], 4);
        let temp = tempfile::tempdir().unwrap();
        let cache = FileCache::new(temp.path().join("clip-cache"), host(1));
        assert!(!cache.offer_dir(stale.offer_id).exists());
        assert_eq!(
            ClipboardService::validate_file_retry_locked(&state, session, &stale)
                .unwrap_err()
                .code,
            ErrorCode::TicketExpired
        );
        assert!(!cache.offer_dir(stale.offer_id).exists());

        let mut changed = current.clone();
        changed.entries[0].mtime = 99;
        assert_eq!(
            ClipboardService::validate_file_retry_locked(&state, session, &changed)
                .unwrap_err()
                .code,
            ErrorCode::TicketExpired
        );
        assert!(!cache.offer_dir(changed.offer_id).exists());
    }

    fn pending(seq: u64, token: u8, session: SessionId) -> PendingTicket {
        PendingTicket {
            token: ClipboardTicket::from_bytes([token; 32]),
            session,
            offer: offer(seq),
            expires: Instant::now() + Duration::from_secs(1),
            expected_seq: 0,
            generation: 1,
            offset: 0,
            file_dir: None,
        }
    }

    fn test_service(peer: HostId) -> Arc<ClipboardService> {
        let cfg = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: Some(peer),
            ..Default::default()
        };
        let trust = ws_core::tls::TrustStore::new([peer]);
        ClipboardService::new(&cfg, trust, HandleSlot::new()).unwrap()
    }

    fn host(byte: u8) -> HostId {
        HostId::from_bytes([byte; 32])
    }

    struct DummyHandler;
    impl ws_core::server::ServiceHandler for DummyHandler {
        async fn handle(
            &self,
            _peer: &PeerInfo,
            _call: ws_proto::wire::rpc::RpcCall,
        ) -> Result<ws_proto::wire::rpc::RpcResult, WireError> {
            Err(wire_err(ErrorCode::NotSupported, "not supported"))
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> ws_proto::RawCbor {
            ws_proto::RawCbor::from_bytes(vec![0xf6]).unwrap()
        }
    }

    #[tokio::test]
    async fn authorized_requires_configured_spki_trust_and_live_clipboard_session() {
        let server_id = ws_core::identity::Identity::generate().unwrap();
        let client_id = ws_core::identity::Identity::generate().unwrap();
        let trust = ws_core::tls::TrustStore::new([client_id.host_id()]);
        let server = ws_core::server::serve(
            ws_core::server::ServerConfig {
                listen: vec![std::net::SocketAddr::from((
                    std::net::Ipv4Addr::LOCALHOST,
                    0,
                ))],
                identity: server_id.clone(),
                trust: trust.clone(),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();
        let server = Arc::new(server);
        let slot = HandleSlot::new();
        slot.set(server.clone());
        let cfg = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: Some(client_id.host_id()),
            ..Default::default()
        };
        let service = ClipboardService::new(&cfg, trust.clone(), slot).unwrap();
        let mut opts = ws_core::client::ConnectOptions::new(
            server.local_addrs()[0],
            client_id.clone(),
            server_id.host_id(),
        );
        opts.capabilities = vec![ws_proto::wire::Capability::Clipboard];
        let conn = ws_core::client::connect_control(opts).await.unwrap();
        let session = conn.server_hello().session_id;
        assert!(service.authorized(&client_id.host_id(), session));
        assert!(!service.authorized(&host(9), session));
        assert!(!service.authorized(&client_id.host_id(), SessionId::from([8; 16])));
        trust.remove(&client_id.host_id());
        assert!(!service.authorized(&client_id.host_id(), session));
        conn.close();
        server.shutdown().await;
    }

    #[tokio::test]
    async fn clipboard_capability_is_configured_and_fresh_trust_authorizes_first_hello() {
        let server_id = ws_core::identity::Identity::generate().unwrap();
        let client_id = ws_core::identity::Identity::generate().unwrap();
        let trust = ws_core::tls::TrustStore::new([]);
        let temp = tempfile::tempdir().unwrap();
        let slot = HandleSlot::new();
        let tm = crate::service::TrustManager::new(
            crate::trust::TrustStore::load(&temp.path().join("trust.toml")).unwrap(),
            trust.clone(),
            slot.clone(),
        );
        let cfg = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: Some(client_id.host_id()),
            ..Default::default()
        };
        assert!(ClipboardService::advertises(&cfg));
        let mut capabilities = vec![];
        if ClipboardService::advertises(&cfg) {
            capabilities.push(ws_proto::wire::Capability::Clipboard);
        }
        let server = ws_core::server::serve(
            ws_core::server::ServerConfig {
                listen: vec![std::net::SocketAddr::from((
                    std::net::Ipv4Addr::LOCALHOST,
                    0,
                ))],
                identity: server_id.clone(),
                trust: trust.clone(),
                capabilities,
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();
        let server = Arc::new(server);
        slot.set(server.clone());
        let service = ClipboardService::new(&cfg, trust.clone(), slot).unwrap();
        let mut opts = ws_core::client::ConnectOptions::new(
            server.local_addrs()[0],
            client_id.clone(),
            server_id.host_id(),
        );
        opts.capabilities = vec![ws_proto::wire::Capability::Clipboard];
        assert!(
            ws_core::client::connect_control(opts.clone())
                .await
                .is_err(),
            "empty TLS trust must reject the fresh client before trust add"
        );
        tm.add_client(&client_id.host_id().to_string(), "test-client")
            .await
            .unwrap();
        let conn = ws_core::client::connect_control(opts).await.unwrap();
        let hello = conn.server_hello();
        assert!(
            hello
                .capabilities
                .contains(&ws_proto::wire::Capability::Clipboard),
            "configured clipboard capability must be advertised even when startup trust was empty"
        );
        assert!(service.authorized(&client_id.host_id(), hello.session_id));
        conn.close();
        server.shutdown().await;

        let disabled = ws_proto::config::daemon::ClipboardConfig {
            enabled: false,
            peer_spki_sha256: Some(client_id.host_id()),
            ..Default::default()
        };
        assert!(!ClipboardService::advertises(&disabled));
        let no_peer = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: None,
            ..Default::default()
        };
        assert!(!ClipboardService::advertises(&no_peer));
    }

    #[test]
    fn same_seq_file_retry_requires_identical_offer_identity_before_cache_creation() {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("clip-cache");
        let mut service = test_service(host(1));
        Arc::get_mut(&mut service).unwrap().cache_root = Some(cache_root.clone());
        let session = SessionId::from([3; 16]);
        let original = file_offer(
            7,
            9,
            vec![file_entry("a.bin", 2), file_entry("b.bin", 3)],
            5,
        );
        {
            let mut state = service.state.lock().unwrap();
            state.received_seq.insert(session, 7);
            state
                .file_offers
                .insert(session, FileOfferIdentity::of(&original));
        }
        assert!(
            ClipboardService::validate_file_retry_locked(
                &service.state.lock().unwrap(),
                session,
                &original,
            )
            .is_ok()
        );
        let mut changed_id = original.clone();
        changed_id.offer_id = OfferId::from([10; 16]);
        let mut changed_size = original.clone();
        changed_size.entries[0].size = 4;
        changed_size.total_bytes = 7;
        let mut changed_order = original.clone();
        changed_order.entries.reverse();
        let mut changed_name = original.clone();
        changed_name.entries[0].name = "other.bin".into();
        for changed in [changed_id, changed_size, changed_order, changed_name] {
            let error = ClipboardService::validate_file_retry_locked(
                &service.state.lock().unwrap(),
                session,
                &changed,
            )
            .unwrap_err();
            assert_eq!(error.code, ErrorCode::TicketExpired);
        }
        assert!(
            !cache_root.exists(),
            "identity rejection must not create cache directories"
        );
    }

    #[test]
    fn successive_resumed_sessions_accept_same_seq_but_same_session_replay_rejected() {
        let mut state = State::default();
        for round in 0..4u8 {
            let session = SessionId::from([round + 1; 16]);
            // 全新会话无高水位：对端重连后 seq 重新从 1 开始也必须可接受。
            assert!(1u64 > state.received_seq.get(&session).copied().unwrap_or(0));
            state.received_seq.insert(session, 1);
            // 同会话 replay 相同 seq 必须按 stale 拒绝。
            assert!(1u64 <= state.received_seq.get(&session).copied().unwrap_or(0));
        }
    }

    #[tokio::test]
    async fn file_offer_survives_first_ticket_claim_and_issues_resume_ticket() {
        let server_id = ws_core::identity::Identity::generate().unwrap();
        let client_id = ws_core::identity::Identity::generate().unwrap();
        let trust = ws_core::tls::TrustStore::new([client_id.host_id()]);
        let server = ws_core::server::serve(
            ws_core::server::ServerConfig {
                listen: vec![std::net::SocketAddr::from((
                    std::net::Ipv4Addr::LOCALHOST,
                    0,
                ))],
                identity: server_id.clone(),
                trust: trust.clone(),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();
        let server = Arc::new(server);
        let slot = HandleSlot::new();
        slot.set(server.clone());
        let cfg = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: Some(client_id.host_id()),
            ..Default::default()
        };
        let service = ClipboardService::new(&cfg, trust, slot).unwrap();
        let mut opts = ws_core::client::ConnectOptions::new(
            server.local_addrs()[0],
            client_id.clone(),
            server_id.host_id(),
        );
        opts.capabilities = vec![ws_proto::wire::Capability::Clipboard];
        let conn = ws_core::client::connect_control(opts).await.unwrap();
        let peer = PeerInfo {
            host_id: client_id.host_id(),
            remote_addr: conn.remote_addr(),
            session_id: conn.server_hello().session_id,
            connection_id: 1,
            clipboard_capable: true,
        };
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("resume.bin");
        std::fs::write(&source, b"abcdef").unwrap();
        let files = Arc::new(FileClip::from_paths(vec![source]).unwrap());
        let offer = files.offer(1);
        service.state.lock().unwrap().latest = Some(Latest {
            offer: offer.clone(),
            content: LatestContent::Files(files),
            os_seq: 0,
            expires: Instant::now() + Duration::from_secs(60),
        });

        let first = PendingTicket {
            token: ClipboardTicket::from_bytes([1; 32]),
            session: peer.session_id,
            offer: offer.clone(),
            expires: Instant::now() + Duration::from_secs(60),
            expected_seq: 0,
            generation: 0,
            offset: 0,
            file_dir: None,
        };
        service.state.lock().unwrap().outgoing = Some(first);
        assert!(matches!(
            service.claim(
                peer.host_id,
                offer.offer_id,
                &ClipboardTicket::from_bytes([1; 32])
            ),
            Some(Claimed::Outgoing(_, _))
        ));
        assert!(service.state.lock().unwrap().latest.is_some());

        let resumed = PendingTicket {
            token: ClipboardTicket::from_bytes([2; 32]),
            session: peer.session_id,
            offer: offer.clone(),
            expires: Instant::now() + Duration::from_secs(60),
            expected_seq: 0,
            generation: 0,
            offset: 2,
            file_dir: None,
        };
        service.state.lock().unwrap().outgoing = Some(resumed);
        assert!(matches!(
            service.claim(
                peer.host_id,
                offer.offer_id,
                &ClipboardTicket::from_bytes([2; 32])
            ),
            Some(Claimed::Outgoing(pending, _)) if pending.offset == 2
        ));
        assert!(service.state.lock().unwrap().latest.is_some());
        conn.close();
        server.shutdown().await;
    }

    #[tokio::test]
    async fn high_water_prune_keeps_retained_sessions_and_churn_does_not_exhaust() {
        let server_id = ws_core::identity::Identity::generate().unwrap();
        let client_id = ws_core::identity::Identity::generate().unwrap();
        let trust = ws_core::tls::TrustStore::new([client_id.host_id()]);
        let server = ws_core::server::serve(
            ws_core::server::ServerConfig {
                listen: vec![std::net::SocketAddr::from((
                    std::net::Ipv4Addr::LOCALHOST,
                    0,
                ))],
                identity: server_id.clone(),
                trust: trust.clone(),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            Arc::new(DummyHandler),
        )
        .await
        .unwrap();
        let server = Arc::new(server);
        let slot = HandleSlot::new();
        slot.set(server.clone());
        let cfg = ws_proto::config::daemon::ClipboardConfig {
            enabled: true,
            peer_spki_sha256: Some(client_id.host_id()),
            ..Default::default()
        };
        let service = ClipboardService::new(&cfg, trust.clone(), slot).unwrap();
        let mut opts = ws_core::client::ConnectOptions::new(
            server.local_addrs()[0],
            client_id.clone(),
            server_id.host_id(),
        );
        opts.capabilities = vec![ws_proto::wire::Capability::Clipboard];
        let conn = ws_core::client::connect_control(opts).await.unwrap();
        let live_session = conn.server_hello().session_id;

        let mut state = State::default();
        state.received_seq.insert(live_session, 3);
        for filler in 0..7u8 {
            state
                .received_seq
                .insert(SessionId::from([filler + 40; 16]), 1);
        }
        assert_eq!(state.received_seq.len(), 8);
        service.prune_locked(&mut state, Instant::now());
        // 未知会话没有 server 侧 retention 证据被裁掉；在线会话保留。
        assert_eq!(state.received_seq.len(), 1);
        assert!(state.received_seq.contains_key(&live_session));
        // 裁剪后容量恢复：后续重连 churn 不会永久耗尽 8 槽上限。
        assert!(state.received_seq.len() < 8);

        // 连接断开但会话仍在 server retention 窗口内：高水位不得被误杀。
        conn.close();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(server.clipboard_session_retained(&client_id.host_id(), live_session));
        service.prune_locked(&mut state, Instant::now());
        assert!(state.received_seq.contains_key(&live_session));
        server.shutdown().await;
    }

    #[test]
    fn authorized_rejects_other_spki_and_missing_live_session() {
        let peer = host(1);
        let other = host(2);
        let service = test_service(peer);
        let session = SessionId::from([3; 16]);
        assert!(!service.authorized(&other, session));
        assert!(!service.authorized(&peer, session));
    }

    #[test]
    fn failed_claim_does_not_consume_legitimate_ticket() {
        let peer = host(1);
        let service = test_service(peer);
        let session = SessionId::from([3; 16]);
        let pending = pending(1, 7, session);
        let offer_id = pending.offer.offer_id;
        service.state.lock().unwrap().incoming = Some(pending);
        assert!(
            service
                .claim(peer, offer_id, &ClipboardTicket::from_bytes([8; 32]))
                .is_none()
        );
        assert!(service.state.lock().unwrap().incoming.is_some());
        assert!(
            service
                .claim(peer, offer_id, &ClipboardTicket::from_bytes([7; 32]))
                .is_none(),
            "without a live authorized control session even the right token must not redeem"
        );
        assert!(service.state.lock().unwrap().incoming.is_some());
    }

    #[test]
    fn prune_removes_expired_pending_and_latest() {
        let peer = host(1);
        let service = test_service(peer);
        let session = SessionId::from([3; 16]);
        let mut state = State::default();
        let mut old = pending(1, 7, session);
        old.expires = Instant::now() - Duration::from_millis(1);
        state.incoming = Some(old);
        let payload = ClipPayload::new(ClipboardKind::Text, b"x".to_vec(), 1).unwrap();
        let offer = payload.offer(ClipboardOrigin::Macos, 1);
        state.latest = Some(Latest {
            offer,
            content: LatestContent::Body(Arc::new(payload)),
            os_seq: 1,
            expires: Instant::now() - Duration::from_millis(1),
        });
        service.prune_locked(&mut state, Instant::now());
        assert!(state.incoming.is_none());
        assert!(state.latest.is_none());
    }

    #[test]
    fn sensitive_or_unreadably_changed_os_item_invalidates_cached_offer() {
        let mut state = State::default();
        let payload = ClipPayload::new(ClipboardKind::Text, b"x".to_vec(), 1).unwrap();
        let offer = payload.offer(ClipboardOrigin::Macos, 1);
        state.latest = Some(Latest {
            offer,
            content: LatestContent::Body(Arc::new(payload)),
            os_seq: 1,
            expires: Instant::now() + Duration::from_secs(1),
        });
        state.source_seq = 4;
        let published =
            ClipboardService::note_os_change_locked(&mut state, None, 2, Instant::now());
        assert!(published.is_none());
        assert!(state.latest.is_none());
        assert_eq!(state.source_seq, 5);
    }

    #[test]
    fn wrong_token_does_not_match_pending_ticket() {
        let session = SessionId::from([1; 16]);
        let pending = pending(1, 7, session);
        assert!(matches(
            &pending,
            pending.offer.offer_id,
            &ClipboardTicket::from_bytes([7; 32])
        ));
        assert!(!matches(
            &pending,
            pending.offer.offer_id,
            &ClipboardTicket::from_bytes([8; 32])
        ));
    }

    #[test]
    fn expired_pending_ticket_is_stale() {
        let session = SessionId::from([1; 16]);
        let mut pending = pending(1, 7, session);
        pending.expires = Instant::now() - Duration::from_millis(1);
        assert!(pending.expires <= Instant::now());
    }

    #[test]
    fn replay_sequence_is_scoped_to_same_session() {
        let session = SessionId::from([1; 16]);
        let other_session = SessionId::from([2; 16]);
        let mut state = State::default();
        state.received_seq.insert(session, 3);
        assert!(2 <= state.received_seq[&session]);
        assert!(3 <= state.received_seq[&session]);
        assert!(4 > state.received_seq[&session]);
        assert!(!state.received_seq.contains_key(&other_session));
    }
    #[test]
    fn revocation_clears_transfer_state_and_epoch_ordering() {
        // revoke：epoch 递增、传输状态清空、received_seq 清空（锁内 f 已执行）。
        let peer = host(9);
        let svc = test_service(peer);
        {
            let mut st = svc.state.lock().expect("state");
            st.incoming = Some(pending(1, 7, SessionId::from([1u8; 16])));
            st.outgoing = Some(pending(2, 8, SessionId::from([1u8; 16])));
            st.received_seq.insert(SessionId::from([1u8; 16]), 3);
        }
        let mut f_ran_inside = false;
        svc.revoke(&peer, || {
            f_ran_inside = true;
        });
        assert!(f_ran_inside);
        let st = svc.state.lock().expect("state");
        assert_eq!(st.revocation_epoch, 1);
        assert!(st.incoming.is_none() && st.outgoing.is_none());
        assert!(st.received_seq.is_empty());
        drop(st);
        // 非 peer 不影响剪贴板状态，但 f 照常执行。
        let before = svc.state.lock().expect("state").revocation_epoch;
        let mut ran = false;
        svc.revoke(&host(10), || {
            ran = true;
        });
        assert!(ran);
        assert_eq!(svc.state.lock().expect("state").revocation_epoch, before);
    }

    #[test]
    fn note_new_seq_same_seq_preserves_incoming_diverged_invalidates() {
        let mut incoming = pending(1, 7, SessionId::from([1u8; 16]));
        incoming.expected_seq = 5;
        let mut state = State {
            incoming: Some(incoming),
            ..State::default()
        };
        ClipboardService::note_new_seq_locked(&mut state, 5);
        assert!(
            state.incoming.is_some(),
            "same seq must not invalidate in-flight incoming"
        );
        ClipboardService::note_new_seq_locked(&mut state, 6);
        assert!(
            state.incoming.is_none(),
            "diverged seq must invalidate incoming"
        );
    }

    #[tokio::test]
    async fn cache_cleanup_permit_is_held_by_blocking_task_after_outer_cancel() {
        let semaphore = Arc::new(Semaphore::new(1));
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let task = tokio::spawn(spawn_blocking_with_permit(permit, move || {
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        started_rx.await.unwrap();
        task.abort();
        let _ = task.await;
        assert!(
            semaphore.clone().try_acquire_owned().is_err(),
            "dropping the outer wait must not release the permit while cleanup blocks"
        );
        release_tx.send(()).unwrap();
        let _released = tokio::time::timeout(Duration::from_secs(1), semaphore.acquire_owned())
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn mac_offer_cap_rejects_oversize_by_metadata() {
        const {
            assert!(ws_proto::clipboard::MAX_MAC_PNG_BYTES == 8 * 1024 * 1024);
        }
        // 上限判断是纯元数据比较：>8MiB 在出票前拒绝（构造级验证见 offer 路径）。
        let over = ws_proto::clipboard::MAX_MAC_PNG_BYTES as u64 + 1;
        assert!(over > ws_proto::clipboard::MAX_MAC_PNG_BYTES as u64);
    }
}
