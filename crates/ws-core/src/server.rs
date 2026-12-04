//! QUIC 控制连接服务端、会话、事件与 RPC 去重。

use crate::HostId;
use crate::identity::{Identity, host_id_from_cert};
use crate::logic::{DedupCache, DedupState, EventRing};
use crate::tls::TrustStore;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{Mutex, Notify, Semaphore, mpsc, oneshot, watch};
use ws_proto::RawCbor;
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::version::{API_MIN_REVISION, API_REVISION, RevisionRange, negotiate};
use ws_proto::wire::Capability;
use ws_proto::wire::event::{ControlStateSnapshot, Event, EventBody};
use ws_proto::wire::hello::{HelloReject, ResumeResult, ServerHello};
use ws_proto::wire::ids::{InstanceId, RequestId, SessionId};
use ws_proto::wire::message::ControlMessage;
use ws_proto::wire::rpc::{
    ClipOffer, Request, Response, RpcCall, RpcMethod, RpcResult, SessionPingResult, WireError,
};

/// 会话保留、重放与去重参数。
#[derive(Clone, Debug)]
pub struct SessionParams {
    /// 断线会话保留时间。
    pub retention: Duration,
    /// 重放环条数。
    pub replay_len: usize,
    /// 重放环年龄。
    pub replay_age: Duration,
    /// 去重缓存条数。
    pub dedup_len: usize,
    /// 去重缓存 TTL。
    pub dedup_ttl: Duration,
    /// Hello 超时。
    pub hello_timeout: Duration,
    /// 最大租约 TTL。
    pub max_lease_ttl: Duration,
}
impl Default for SessionParams {
    fn default() -> Self {
        Self {
            retention: Duration::from_secs(600),
            replay_len: 1024,
            replay_age: Duration::from_secs(120),
            dedup_len: 4096,
            dedup_ttl: Duration::from_secs(600),
            hello_timeout: Duration::from_secs(5),
            max_lease_ttl: Duration::from_secs(60),
        }
    }
}

/// 服务端连接与队列限制。
#[derive(Clone, Debug)]
pub struct ServerLimits {
    /// 总连接上限。
    pub max_connections: usize,
    /// 每 peer 会话上限。
    pub max_sessions_per_peer: usize,
    /// 每会话连接上限。
    pub max_connections_per_session: usize,
    /// 每会话同时在执行的 RPC 上限：只覆盖正在执行处理器的任务。
    pub max_inflight_per_session: usize,
    /// 每连接事件队列。
    pub event_queue_per_connection: usize,
    /// 每连接执行中 + 写出中任务的合计上限；耗尽时读循环停止读取（背压）。
    pub response_queue_per_connection: usize,
}
impl Default for ServerLimits {
    fn default() -> Self {
        Self {
            max_connections: 64,
            max_sessions_per_peer: 4,
            max_connections_per_session: 4,
            max_inflight_per_session: 32,
            event_queue_per_connection: 256,
            response_queue_per_connection: 64,
        }
    }
}

/// 服务端配置。
#[derive(Clone)]
pub struct ServerConfig {
    /// 监听地址。
    pub listen: Vec<SocketAddr>,
    /// 本机身份。
    pub identity: Identity,
    /// 客户端信任库。
    pub trust: TrustStore,
    /// 能力。
    pub capabilities: Vec<Capability>,
    /// 会话参数。
    pub session: SessionParams,
    /// 限制。
    pub limits: ServerLimits,
}

/// 已认证连接信息。
#[derive(Clone, Debug)]
pub struct PeerInfo {
    /// 对端 host_id。
    pub host_id: HostId,
    /// 对端地址。
    pub remote_addr: SocketAddr,
    /// 会话 id。
    pub session_id: SessionId,
    /// 连接 id。
    pub connection_id: u64,
    /// 该控制连接在 Hello 中声明了剪贴板能力。
    pub clipboard_capable: bool,
}

/// 业务处理器。
pub trait ServiceHandler: Send + Sync + 'static {
    /// 处理 RPC。
    fn handle(
        &self,
        peer: &PeerInfo,
        call: RpcCall,
    ) -> impl Future<Output = Result<RpcResult, WireError>> + Send;
    /// 生成状态快照。
    fn state_snapshot(&self, peer: &PeerInfo) -> impl Future<Output = RawCbor> + Send;
    /// 连接回调。
    fn on_connected(&self, _peer: &PeerInfo) {}
    /// 断连回调。
    fn on_disconnected(&self, _peer: &PeerInfo) {}
    /// 租约回调。
    fn on_lease(&self, _peer: &PeerInfo, _ttl: Duration) {}
    /// 租约到期，或租约有效期内所属会话被删除（淘汰 / 服务端关闭）时调用；
    /// 每次 `on_lease` 之后必有续租或恰好一次 `on_lease_expired`。
    fn on_lease_expired(&self, _peer: &PeerInfo) {}
    /// 数据连接回调；host_id 由已认证证书推导。
    fn on_data_connection(
        &self,
        _host_id: HostId,
        _remote_addr: SocketAddr,
        conn: quinn::Connection,
    ) -> impl Future<Output = ()> + Send {
        async move {
            conn.close(0u32.into(), b"unsupported");
        }
    }
    /// 配对连接回调；仅 `wsh-pair/1` 会到达这里。
    ///
    /// 默认实现立即拒绝；启用 CPace 的服务端必须覆盖此方法，并且只能
    /// 在本机 UDS 已打开配对窗口后接受连接。
    fn on_pair_connection(&self, conn: quinn::Connection) -> impl Future<Output = ()> + Send {
        async move {
            conn.close(0u32.into(), b"pair unsupported");
        }
    }
}

/// 服务端统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerStats {
    /// 接受连接数。
    pub connections_accepted: u64,
    /// 拒绝握手数。
    pub handshakes_rejected: u64,
    /// 收到请求数。
    pub requests_received: u64,
    /// 去重命中数。
    pub dedup_hits: u64,
    /// 处理器执行数。
    pub handler_executions: u64,
    /// 当前在线连接数。
    pub live_connections: u64,
    /// 当前会话数。
    pub sessions: u64,
}

#[derive(Default)]
struct StatsInner {
    connections_accepted: AtomicU64,
    handshakes_rejected: AtomicU64,
    requests_received: AtomicU64,
    dedup_hits: AtomicU64,
    handler_executions: AtomicU64,
    live_connections: AtomicU64,
}

struct ConnEntry {
    tx: mpsc::Sender<ControlMessage>,
    conn: quinn::Connection,
    clipboard_capable: bool,
}

struct Pending {
    result: watch::Sender<Option<Response>>,
}

impl Pending {
    fn new() -> Self {
        let (tx, _) = watch::channel(None);
        Self { result: tx }
    }

    fn complete(&self, r: Response) {
        self.result.send_replace(Some(r));
    }

    async fn wait(&self) -> Option<Response> {
        let mut rx = self.result.subscribe();
        match rx.wait_for(|value| value.is_some()).await {
            Ok(value) => value.clone(),
            Err(_) => None,
        }
    }
}

struct SessionState {
    host: HostId,
    clipboard_capable: bool,
    seq: u64,
    ring: EventRing<Event>,
    conns: HashMap<u64, ConnEntry>,
    dedup: DedupCache<RequestId, (RpcMethod, Response)>,
    pending: HashMap<RequestId, (RpcMethod, Arc<Pending>)>,
    detached_at: Option<Instant>,
    lease_tx: Option<watch::Sender<Option<Instant>>>,
    lease_serial: Arc<Mutex<()>>,
    inflight: Arc<Semaphore>,
}

impl SessionState {
    fn new(host: HostId, cfg: &ServerConfig, clipboard_capable: bool) -> Self {
        Self {
            host,
            clipboard_capable,
            seq: 0,
            ring: EventRing::new(cfg.session.replay_len, cfg.session.replay_age),
            conns: HashMap::new(),
            dedup: DedupCache::new(cfg.session.dedup_len, cfg.session.dedup_ttl),
            pending: HashMap::new(),
            detached_at: None,
            lease_tx: None,
            lease_serial: Arc::new(Mutex::new(())),
            inflight: Arc::new(Semaphore::new(cfg.limits.max_inflight_per_session)),
        }
    }
}

struct Shared {
    cfg: ServerConfig,
    sessions: StdMutex<HashMap<SessionId, SessionState>>,
    // TLS 已完成但 Hello 尚未挂接的控制连接：conn_id → (host, conn)。
    // disconnect_peer 依赖它覆盖挂接前信任被撤销的窗口。
    pending_hello: StdMutex<HashMap<u64, (HostId, quinn::Connection)>>,
    // 已认证的独立数据连接：conn_id → (host, conn)。
    pending_data: StdMutex<HashMap<u64, (HostId, quinn::Connection)>>,
    /// `wsh/1` + `wsh-data/1` 共享的受信连接配额。
    trusted_slots: Arc<Semaphore>,
    /// `wsh-pair/1` 独立配额。
    pair_slots: Arc<Semaphore>,
    /// 启用配对时保留独立入站 headroom。
    pair: Option<Arc<crate::cpace::PairWindowManager>>,
    stats: StatsInner,
    next_conn: AtomicU64,
    instance_id: InstanceId,
    expire_notify: Notify,
}

/// 退出时移除 pending_hello 条目的守卫；挂接时条目已被移除，Drop 为无操作。
struct PendingHelloGuard {
    shared: Arc<Shared>,
    conn_id: u64,
}

impl Drop for PendingHelloGuard {
    fn drop(&mut self) {
        self.shared
            .pending_hello
            .lock()
            .expect("pending_hello")
            .remove(&self.conn_id);
    }
}

/// 退出时移除 pending_data 条目的守卫。
struct PendingDataGuard {
    shared: Arc<Shared>,
    conn_id: u64,
}

impl Drop for PendingDataGuard {
    fn drop(&mut self) {
        self.shared
            .pending_data
            .lock()
            .expect("pending_data")
            .remove(&self.conn_id);
    }
}

/// 监听端点注册表项：closed 的条目上的连接仍计入上限，排空后移除。
struct Listener {
    addr: SocketAddr,
    ep: quinn::Endpoint,
    closed: bool,
}

/// 服务端错误。
#[derive(Debug, Error)]
pub enum ServeError {
    /// 配置错误。
    #[error("invalid server config: {0}")]
    Config(String),
    /// I/O 错误。
    #[error("I/O error: {0}")]
    Io(String),
    /// TLS 错误。
    #[error("TLS error: {0}")]
    Tls(String),
}

/// 服务端句柄。
pub struct ServerHandle {
    shared: Arc<Shared>,
    endpoints: Arc<StdMutex<Vec<Listener>>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl ServerHandle {
    /// 监听地址。
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        self.endpoints
            .lock()
            .expect("endpoints")
            .iter()
            .filter(|l| !l.closed)
            .map(|l| l.addr)
            .collect()
    }

    /// 向所有会话发布事件。
    pub fn publish(&self, body: EventBody) {
        publish_inner(&self.shared, None, body);
    }

    /// 向指定 peer 发布事件。
    pub fn publish_to(&self, peer: &HostId, body: EventBody) {
        publish_inner(&self.shared, Some(*peer), body);
    }

    /// 向当前在线且 Hello 声明剪贴板能力的指定 peer 控制连接发布 offer。
    /// 同一会话内未声明该能力的连接不会收到该事件。
    pub fn publish_clipboard_to(&self, peer: &HostId, body: ClipOffer) {
        let now = Instant::now();
        let mut sessions = self.shared.sessions.lock().expect("sessions");
        if !self.shared.cfg.trust.contains(peer) {
            return;
        }
        for sess in sessions.values_mut() {
            if sess.host != *peer
                || !sess
                    .conns
                    .values()
                    .any(|c| c.clipboard_capable && c.conn.close_reason().is_none())
            {
                continue;
            }
            sess.seq += 1;
            let event = Event {
                seq: sess.seq,
                body: EventBody::ClipOffer(body.clone()),
            };
            sess.ring.push(sess.seq, now, event.clone());
            for conn in sess
                .conns
                .values()
                .filter(|c| c.clipboard_capable && c.conn.close_reason().is_none())
            {
                if conn
                    .tx
                    .try_send(ControlMessage::Event(event.clone()))
                    .is_err()
                {
                    conn.conn.close(0u32.into(), b"event queue full");
                }
            }
        }
    }

    /// 指定 peer 的指定会话是否仍有在线且声明剪贴板能力的控制连接。
    pub fn clipboard_session_connected(&self, peer: &HostId, session: SessionId) -> bool {
        let sessions = self.shared.sessions.lock().expect("sessions");
        self.shared.cfg.trust.contains(peer)
            && sessions.get(&session).is_some_and(|sess| {
                sess.host == *peer
                    && sess
                        .conns
                        .values()
                        .any(|c| c.clipboard_capable && c.conn.close_reason().is_none())
            })
    }

    /// 指定 peer 的指定会话是否仍可恢复：在线，或在 retention 窗口内 detached；
    /// 同时要求当前 trust 与剪贴板能力。用于应用层高水位裁剪，不误杀可恢复的会话。
    pub fn clipboard_session_retained(&self, peer: &HostId, session: SessionId) -> bool {
        let sessions = self.shared.sessions.lock().expect("sessions");
        self.shared.cfg.trust.contains(peer)
            && sessions.get(&session).is_some_and(|sess| {
                sess.host == *peer
                    && sess.clipboard_capable
                    && (sess
                        .conns
                        .values()
                        .any(|c| c.clipboard_capable && c.conn.close_reason().is_none())
                        || sess
                            .detached_at
                            .is_some_and(|at| at.elapsed() <= self.shared.cfg.session.retention))
            })
    }

    /// 指定 peer 是否仍有任意在线且声明剪贴板能力的控制连接。
    pub fn clipboard_peer_connected(&self, peer: &HostId) -> bool {
        let sessions = self.shared.sessions.lock().expect("sessions");
        self.shared.cfg.trust.contains(peer)
            && sessions.values().any(|sess| {
                sess.host == *peer
                    && sess
                        .conns
                        .values()
                        .any(|c| c.clipboard_capable && c.conn.close_reason().is_none())
            })
    }

    /// peer 当前控制连接地址。
    pub fn peer_addrs(&self, peer: &HostId) -> Vec<SocketAddr> {
        self.shared
            .sessions
            .lock()
            .expect("sessions")
            .values()
            .filter(|s| s.host == *peer)
            .flat_map(|s| s.conns.values().map(|c| c.conn.remote_address()))
            .collect()
    }

    /// 断开 peer 现有连接，含 TLS 已完成但 Hello 未到的挂接前连接。
    /// 撤销信任时先 `TrustStore::remove` 再调本方法。
    pub fn disconnect_peer(&self, peer: &HostId) {
        // 锁序：sessions → pending_hello → pending_data。
        let sessions = self.shared.sessions.lock().expect("sessions");
        let pending = self.shared.pending_hello.lock().expect("pending_hello");
        let pending_data = self.shared.pending_data.lock().expect("pending_data");
        for conn in sessions
            .values()
            .filter(|s| s.host == *peer)
            .flat_map(|s| s.conns.values().map(|c| c.conn.clone()))
        {
            conn.close(0u32.into(), b"peer disconnected");
        }
        for (_, conn) in pending.values().filter(|(h, _)| h == peer) {
            conn.close(0u32.into(), b"peer disconnected");
        }
        for (_, conn) in pending_data.values().filter(|(h, _)| h == peer) {
            conn.close(0u32.into(), b"peer disconnected");
        }
    }

    /// 关闭监听地址。
    pub fn close_listener(&self, addr: SocketAddr) -> bool {
        let mut eps = self.endpoints.lock().expect("endpoints");
        if let Some(l) = eps.iter_mut().find(|l| l.addr == addr && !l.closed) {
            l.closed = true;
            l.ep.close(0u32.into(), b"listener closed");
            true
        } else {
            false
        }
    }

    /// 统计快照。
    pub fn stats(&self) -> ServerStats {
        let s = &self.shared.stats;
        ServerStats {
            connections_accepted: s.connections_accepted.load(Ordering::Relaxed),
            handshakes_rejected: s.handshakes_rejected.load(Ordering::Relaxed),
            requests_received: s.requests_received.load(Ordering::Relaxed),
            dedup_hits: s.dedup_hits.load(Ordering::Relaxed),
            handler_executions: s.handler_executions.load(Ordering::Relaxed),
            live_connections: s.live_connections.load(Ordering::Relaxed),
            sessions: self.shared.sessions.lock().expect("sessions").len() as u64,
        }
    }

    /// 关闭服务端。
    pub async fn shutdown(&self) {
        for l in self.endpoints.lock().expect("endpoints").drain(..) {
            l.ep.close(0u32.into(), b"shutdown");
        }
        // 显式关闭并清空全部会话：lease watchdog 等长睡眠任务持有 Shared，
        // 若会话（及其 conns / 事件发送端）滞留，连接对象被间接保活，
        // 监听 socket 最长 lease TTL 后才释放，服务端无法立即在原地址重启。
        let drained: Vec<SessionState> = self
            .shared
            .sessions
            .lock()
            .expect("sessions")
            .drain()
            .map(|(_, s)| s)
            .collect();
        for sess in drained {
            for (_, entry) in sess.conns {
                entry.conn.close(0u32.into(), b"shutdown");
            }
        }
        for (_, conn) in self
            .shared
            .pending_data
            .lock()
            .expect("pending_data")
            .values()
        {
            conn.close(0u32.into(), b"shutdown");
        }
        let tasks: Vec<_> = self.tasks.lock().await.drain(..).collect();
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
    }
}

fn publish_inner(shared: &Shared, host: Option<HostId>, body: EventBody) {
    let now = Instant::now();
    let mut sessions = shared.sessions.lock().expect("sessions");
    for sess in sessions.values_mut() {
        if host.is_some_and(|h| h != sess.host) {
            continue;
        }
        sess.seq += 1;
        let event = Event {
            seq: sess.seq,
            body: body.clone(),
        };
        sess.ring.push(sess.seq, now, event.clone());
        for conn in sess.conns.values() {
            if conn
                .tx
                .try_send(ControlMessage::Event(event.clone()))
                .is_err()
            {
                conn.conn.close(0u32.into(), b"event queue full");
            }
        }
    }
}

async fn write_frame(send: &mut quinn::SendStream, msg: &ControlMessage) -> Result<(), ()> {
    let frame = encode_frame(msg).map_err(|_| ())?;
    send.write_all(&frame).await.map_err(|_| ())
}

/// 响应统一写出：编码失败降级为 internal 错误响应（再失败则关闭连接）；
/// 写失败立即关闭连接。返回是否成功写出。
async fn write_response(
    response_send: &Mutex<quinn::SendStream>,
    conn: &quinn::Connection,
    response: Response,
) -> bool {
    let request_id = response.request_id;
    let method = response.method;
    let frame = match encode_frame(&ControlMessage::Response(response)) {
        Ok(frame) => frame,
        Err(_) => {
            let fallback = ControlMessage::Response(Response {
                request_id,
                method,
                outcome: Err(wire_error(ErrorCode::Internal, "response not encodable")),
            });
            match encode_frame(&fallback) {
                Ok(frame) => frame,
                Err(_) => {
                    conn.close(0u32.into(), b"response write failed");
                    return false;
                }
            }
        }
    };
    let mut guard = response_send.lock().await;
    if guard.write_all(&frame).await.is_err() {
        conn.close(0u32.into(), b"response write failed");
        return false;
    }
    true
}

async fn read_frame(recv: &mut quinn::RecvStream) -> Result<Vec<u8>, ()> {
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.map_err(|_| ())?;
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).map_err(|_| ())?;
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.map_err(|_| ())?;
    Ok(body)
}

fn peer_cert_host(conn: &quinn::Connection) -> Option<HostId> {
    let any = conn.peer_identity()?;
    let certs = any
        .downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
        .ok()?;
    host_id_from_cert(certs.first()?).ok()
}

fn wire_error(code: ErrorCode, message: impl Into<String>) -> WireError {
    WireError {
        code,
        message: message.into(),
    }
}

enum InitialEvents {
    Replay(Vec<Event>),
    Snapshot(oneshot::Receiver<ControlStateSnapshot>),
}

async fn event_writer(
    conn: quinn::Connection,
    mut send: quinn::SendStream,
    initial: InitialEvents,
    mut rx: mpsc::Receiver<ControlMessage>,
) {
    write_events(&mut send, initial, &mut rx).await;
    // 任何退出路径（写失败、快照 oneshot 丢失、发送端全部析构）都关闭整条
    // 连接：发现的一方负责关闭，连接槽位不留到对端自己察觉。
    conn.close(0u32.into(), b"event stream ended");
}

async fn write_events(
    send: &mut quinn::SendStream,
    initial: InitialEvents,
    rx: &mut mpsc::Receiver<ControlMessage>,
) {
    match initial {
        InitialEvents::Replay(events) => {
            for event in events {
                if write_frame(send, &ControlMessage::Event(event))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        InitialEvents::Snapshot(snapshot) => {
            let Ok(snapshot) = snapshot.await else { return };
            if write_frame(send, &ControlMessage::StateSnapshot(snapshot))
                .await
                .is_err()
            {
                return;
            }
        }
    }
    while let Some(msg) = rx.recv().await {
        if write_frame(send, &msg).await.is_err() {
            break;
        }
    }
}

fn alpn(conn: &quinn::Connection) -> Option<Vec<u8>> {
    conn.handshake_data()?
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .ok()?
        .protocol
}

/// 在线连接计数 guard。
struct LiveConnGuard {
    shared: Arc<Shared>,
}
impl LiveConnGuard {
    fn new(shared: Arc<Shared>) -> Self {
        shared
            .stats
            .live_connections
            .fetch_add(1, Ordering::Relaxed);
        Self { shared }
    }
}
impl Drop for LiveConnGuard {
    fn drop(&mut self) {
        self.shared
            .stats
            .live_connections
            .fetch_sub(1, Ordering::Relaxed);
    }
}

/// 会话挂接 guard：drop 时移除连接，空会话设置脱附时刻并唤醒过期计时。
struct ConnGuard {
    shared: Arc<Shared>,
    session_id: SessionId,
    conn_id: u64,
}
impl Drop for ConnGuard {
    fn drop(&mut self) {
        let mut sessions = self.shared.sessions.lock().expect("sessions");
        if let Some(sess) = sessions.get_mut(&self.session_id) {
            sess.conns.remove(&self.conn_id);
            if sess.conns.is_empty() && sess.detached_at.is_none() {
                sess.detached_at = Some(Instant::now());
                drop(sessions);
                self.shared.expire_notify.notify_one();
            }
        }
    }
}

async fn handle_connection<H: ServiceHandler>(
    conn: quinn::Connection,
    shared: Arc<Shared>,
    handler: Arc<H>,
    _live: LiveConnGuard,
) {
    shared
        .stats
        .connections_accepted
        .fetch_add(1, Ordering::Relaxed);
    if alpn(&conn).as_deref() == Some(crate::ALPN_PAIR) {
        let Ok(_pair_slot) = shared.pair_slots.clone().try_acquire_owned() else {
            conn.close(0u32.into(), b"too many pair connections");
            return;
        };
        handler.on_pair_connection(conn).await;
        return;
    }
    let trusted_alpn = matches!(
        alpn(&conn).as_deref(),
        Some(crate::ALPN_CONTROL) | Some(crate::ALPN_DATA)
    );
    let _trusted_slot = if trusted_alpn {
        match shared.trusted_slots.clone().try_acquire_owned() {
            Ok(slot) => Some(slot),
            Err(_) => {
                conn.close(0u32.into(), b"too many trusted connections");
                return;
            }
        }
    } else {
        None
    };
    if alpn(&conn).as_deref() == Some(crate::ALPN_DATA) {
        let Some(host) = peer_cert_host(&conn) else {
            conn.close(0u32.into(), b"missing peer certificate");
            return;
        };
        let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
        if !shared.cfg.trust.contains(&host) {
            conn.close(0u32.into(), b"pinned_key_mismatch");
            return;
        }
        {
            let mut pending = shared.pending_data.lock().expect("pending_data");
            if pending.len() >= shared.cfg.limits.max_connections {
                conn.close(0u32.into(), b"too many data connections");
                return;
            }
            pending.insert(conn_id, (host, conn.clone()));
        }
        // 数据连接不需要 client 侧 uni；初始传输上限已约束 bi=1/uni=1/64KiB 窗口。
        // 认证后不再抬高接收窗口：流式滑动窗口即可吞吐（见 serve 传输配置注释）。
        conn.set_max_concurrent_uni_streams(quinn::VarInt::from_u32(0));
        let _pending_guard = PendingDataGuard {
            shared: shared.clone(),
            conn_id,
        };
        handler
            .on_data_connection(host, conn.remote_address(), conn)
            .await;
        return;
    }
    if alpn(&conn).as_deref() != Some(crate::ALPN_CONTROL) {
        conn.close(0u32.into(), b"unsupported alpn");
        return;
    }
    let Some(host) = peer_cert_host(&conn) else {
        shared
            .stats
            .handshakes_rejected
            .fetch_add(1, Ordering::Relaxed);
        conn.close(0u32.into(), b"untrusted");
        return;
    };
    // TLS 完成即登记：覆盖 Hello 到达前信任被撤销 / disconnect_peer 的窗口。
    let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    if !shared.cfg.trust.contains(&host) {
        shared
            .stats
            .handshakes_rejected
            .fetch_add(1, Ordering::Relaxed);
        conn.close(0u32.into(), b"pinned_key_mismatch");
        return;
    }
    shared
        .pending_hello
        .lock()
        .expect("pending_hello")
        .insert(conn_id, (host, conn.clone()));
    let _pending_guard = PendingHelloGuard {
        shared: shared.clone(),
        conn_id,
    };
    // 登记后立刻复核信任：TLS 验证与登记之间信任可能已被撤销。
    if !shared.cfg.trust.contains(&host) {
        shared
            .stats
            .handshakes_rejected
            .fetch_add(1, Ordering::Relaxed);
        conn.close(0u32.into(), b"pinned_key_mismatch");
        return;
    }
    let accepted = tokio::time::timeout(shared.cfg.session.hello_timeout, conn.accept_bi()).await;
    let Ok(Ok((send, mut recv))) = accepted else {
        shared
            .stats
            .handshakes_rejected
            .fetch_add(1, Ordering::Relaxed);
        conn.close(0u32.into(), b"hello timeout");
        return;
    };
    let mut send = send;
    let body =
        match tokio::time::timeout(shared.cfg.session.hello_timeout, read_frame(&mut recv)).await {
            Ok(Ok(body)) => body,
            _ => {
                shared
                    .stats
                    .handshakes_rejected
                    .fetch_add(1, Ordering::Relaxed);
                conn.close(0u32.into(), b"hello timeout");
                return;
            }
        };
    let hello = match decode_payload::<ControlMessage>(&body) {
        Ok(ControlMessage::ClientHello(hello)) => hello,
        _ => {
            shared
                .stats
                .handshakes_rejected
                .fetch_add(1, Ordering::Relaxed);
            conn.close(0u32.into(), b"expected client_hello");
            return;
        }
    };
    let client_range = RevisionRange {
        api_revision: hello.api_revision,
        api_min_revision: hello.api_min_revision,
    };
    let server_range = RevisionRange {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
    };
    if let Err(mismatch) = negotiate(server_range, client_range) {
        let reject = HelloReject {
            code: ErrorCode::VersionIncompatible,
            api_revision: API_REVISION,
            api_min_revision: API_MIN_REVISION,
            message: mismatch.to_string(),
        };
        // 先确保拒绝帧送达（finish 后等对端 ack，受 hello_timeout 约束），
        // 再主动关闭：不主动关的连接占着配额直到对端自己发现。
        let reject = ControlMessage::HelloReject(reject);
        let _ = tokio::time::timeout(shared.cfg.session.hello_timeout, async {
            if write_frame(&mut send, &reject).await.is_ok() {
                let _ = send.finish();
                let _ = send.stopped().await;
            }
        })
        .await;
        conn.close(0u32.into(), b"version incompatible");
        return;
    }

    let hello_capable = hello.capabilities.contains(&Capability::Clipboard);
    let (event_tx, event_rx) = mpsc::channel(shared.cfg.limits.event_queue_per_connection);
    let (snapshot_tx, snapshot_rx) = oneshot::channel();
    let now = Instant::now();
    let (session_id, snapshot_needed, initial, snapshot_seq, inflight) = {
        let mut sessions = shared.sessions.lock().expect("sessions");
        // 挂接前复核信任：TLS 完成后、Hello 到达前信任可能已被撤销，
        // disconnect_peer 的扫描看不到尚未挂接的连接。锁序只许 sessions → trust。
        if !shared.cfg.trust.contains(&host) {
            drop(sessions);
            shared
                .stats
                .handshakes_rejected
                .fetch_add(1, Ordering::Relaxed);
            conn.close(0u32.into(), b"pinned_key_mismatch");
            return;
        }
        let resume = hello.resume.clone();
        let reusable = resume.as_ref().and_then(|r| {
            sessions.get(&r.session_id).map(|s| {
                (
                    r.session_id,
                    s.host == host,
                    s.detached_at
                        .is_none_or(|t| now.duration_since(t) <= shared.cfg.session.retention),
                )
            })
        });
        let (mut session_id, new_session) = if let Some((id, same_host, live)) = reusable {
            if same_host && live {
                (id, false)
            } else {
                (SessionId::from(rand::random::<[u8; 16]>()), true)
            }
        } else {
            (SessionId::from(rand::random::<[u8; 16]>()), true)
        };
        if new_session {
            // 每 peer 会话数上限：先淘汰最旧的已脱附会话，没有可淘汰的则拒绝。
            let count = sessions.values().filter(|s| s.host == host).count();
            if count >= shared.cfg.limits.max_sessions_per_peer {
                let victim = sessions
                    .iter()
                    .filter(|(_, s)| s.host == host && s.conns.is_empty())
                    .min_by_key(|(_, s)| s.detached_at.unwrap_or(Instant::now()))
                    .map(|(id, _)| *id);
                if let Some(victim) = victim {
                    sessions.remove(&victim);
                } else {
                    drop(sessions);
                    conn.close(0u32.into(), b"too many sessions");
                    return;
                }
            }
            sessions.insert(
                session_id,
                SessionState::new(host, &shared.cfg, hello_capable),
            );
        }
        sessions.entry(session_id).or_insert_with(|| {
            session_id = SessionId::from(rand::random::<[u8; 16]>());
            SessionState::new(host, &shared.cfg, hello_capable)
        });
        let sess = sessions.get_mut(&session_id).expect("session");
        if sess.clipboard_capable != hello_capable {
            drop(sessions);
            conn.close(0u32.into(), b"clipboard capability flip");
            return;
        }
        let inflight = sess.inflight.clone();
        if sess.conns.len() >= shared.cfg.limits.max_connections_per_session {
            drop(sessions);
            conn.close(0u32.into(), b"too many session connections");
            return;
        }
        sess.detached_at = None;
        let current = sess.seq;
        let (snapshot_needed, initial) = if new_session {
            (true, InitialEvents::Snapshot(snapshot_rx))
        } else if let Some(resume) = resume {
            match replay_events(sess, resume.last_event_seq, now) {
                Some(events) => (false, InitialEvents::Replay(events)),
                None => (true, InitialEvents::Snapshot(snapshot_rx)),
            }
        } else {
            (true, InitialEvents::Snapshot(snapshot_rx))
        };
        sess.conns.insert(
            conn_id,
            ConnEntry {
                tx: event_tx,
                conn: conn.clone(),
                clipboard_capable: hello_capable,
            },
        );
        // 已挂接：移出 pending_hello（锁序 sessions → pending_hello）。
        shared
            .pending_hello
            .lock()
            .expect("pending_hello")
            .remove(&conn_id);
        (session_id, snapshot_needed, initial, current, inflight)
    };
    // 此后任何提前返回都必须脱附；guard 负责。
    let conn_guard = ConnGuard {
        shared: shared.clone(),
        session_id,
        conn_id,
    };

    let server_hello = ServerHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: shared.cfg.capabilities.clone(),
        instance_id: shared.instance_id,
        session_id,
        resume_result: if snapshot_needed {
            ResumeResult::SnapshotRequired
        } else {
            ResumeResult::Replayed
        },
    };
    if write_frame(&mut send, &ControlMessage::ServerHello(server_hello))
        .await
        .is_err()
    {
        conn.close(0u32.into(), b"hello write failed");
        return;
    }
    let Ok(event_send) = conn.open_uni().await else {
        conn.close(0u32.into(), b"event stream failed");
        return;
    };
    tokio::spawn(event_writer(conn.clone(), event_send, initial, event_rx));

    let peer = PeerInfo {
        host_id: host,
        remote_addr: conn.remote_address(),
        session_id,
        connection_id: conn_id,
        clipboard_capable: hello_capable,
    };
    handler.on_connected(&peer);
    if snapshot_needed {
        let state = handler.state_snapshot(&peer).await;
        let _ = snapshot_tx.send(ControlStateSnapshot {
            seq: snapshot_seq,
            state,
        });
    }

    // 多余流监控：第二条双向流即违规。
    let monitor_conn = conn.clone();
    tokio::spawn(async move {
        while monitor_conn.accept_bi().await.is_ok() {
            monitor_conn.close(0u32.into(), b"unexpected extra bidirectional stream");
        }
    });

    let response_send = Arc::new(Mutex::new(send));
    let lease_conn = conn.clone();
    let lease_shared = shared.clone();
    let lease_handler = handler.clone();
    let lease_peer = peer.clone();
    tokio::spawn(async move {
        lease_reader(lease_conn, lease_shared, lease_handler, lease_peer).await;
    });

    let send_slots = Arc::new(Semaphore::new(
        shared.cfg.limits.response_queue_per_connection,
    ));
    loop {
        // 完整读取一帧后才申请执行许可：空闲连接的读等待不占在途配额（背压仍在：
        // 许可耗尽时本循环停在下一次 acquire，不再继续读）。
        let body = match read_frame(&mut recv).await {
            Ok(body) => body,
            Err(_) => break,
        };
        let msg = match decode_payload::<ControlMessage>(&body) {
            Ok(msg) => msg,
            Err(_) => {
                // 类型化解码失败但信封可辨认：回 invalid_params 后继续读下一帧。
                if let Some((request_id, method)) = Request::peek_head(&body) {
                    let response = Response {
                        request_id,
                        method,
                        outcome: Err(wire_error(ErrorCode::InvalidParams, "invalid params")),
                    };
                    if !write_response(&response_send, &conn, response).await {
                        break;
                    }
                    continue;
                }
                break;
            }
        };
        match msg {
            ControlMessage::Request(req) => {
                shared
                    .stats
                    .requests_received
                    .fetch_add(1, Ordering::Relaxed);
                // 先取每连接发送位再取会话执行许可：发送位排队发生在读循环里
                // （背压停止读取），执行许可只覆盖真正在执行的任务，
                // 停滞连接的写出排队因此不再耗尽会话在途配额。
                // 两处等待同时观察连接关闭：对端已走时立即退出读循环脱附，
                // 而不是把连接槽位占到许可可用为止。
                let slot = tokio::select! {
                    r = send_slots.clone().acquire_owned() => match r {
                        Ok(slot) => slot,
                        Err(_) => break,
                    },
                    _ = conn.closed() => break,
                };
                let permit = tokio::select! {
                    r = inflight.clone().acquire_owned() => match r {
                        Ok(permit) => permit,
                        Err(_) => break,
                    },
                    _ = conn.closed() => break,
                };
                let shared2 = shared.clone();
                let handler2 = handler.clone();
                let peer2 = peer.clone();
                let response_send2 = response_send.clone();
                let conn2 = conn.clone();
                tokio::spawn(async move {
                    let response = process_request(&shared2, handler2, &peer2, req).await;
                    drop(permit);
                    write_response(&response_send2, &conn2, response).await;
                    drop(slot);
                });
            }
            _ => {
                conn.close(0u32.into(), b"unexpected stream0 frame");
                break;
            }
        }
    }
    conn.close(0u32.into(), b"control stream ended");
    drop(conn_guard);
    handler.on_disconnected(&peer);
}

fn replay_events(sess: &SessionState, after: u64, now: Instant) -> Option<Vec<Event>> {
    let events = sess.ring.replay_after(after, sess.seq, now)?;
    Some(events.into_iter().cloned().collect())
}

async fn lease_reader<H: ServiceHandler>(
    conn: quinn::Connection,
    shared: Arc<Shared>,
    handler: Arc<H>,
    peer: PeerInfo,
) {
    let mut recv = match conn.accept_uni().await {
        Ok(recv) => recv,
        Err(_) => return,
    };
    // 第二条单向流即违规。
    let extra_conn = conn.clone();
    tokio::spawn(async move {
        while extra_conn.accept_uni().await.is_ok() {
            extra_conn.close(0u32.into(), b"unexpected extra unidirectional stream");
        }
    });
    while let Ok(body) = read_frame(&mut recv).await {
        let Ok(ControlMessage::PresenceLease(lease)) = decode_payload::<ControlMessage>(&body)
        else {
            continue;
        };
        let ttl =
            Duration::from_millis(u64::from(lease.ttl_ms)).min(shared.cfg.session.max_lease_ttl);
        let deadline = Instant::now() + ttl;
        // sessions 锁内只取句柄；续租与到期回调在 lease_serial 下串行。
        let (tx, serial) = {
            let mut sessions = shared.sessions.lock().expect("sessions");
            let Some(sess) = sessions.get_mut(&peer.session_id) else {
                continue;
            };
            if sess.lease_tx.is_none() {
                let (tx, rx) = watch::channel(None::<Instant>);
                sess.lease_tx = Some(tx);
                tokio::spawn(lease_watchdog(
                    handler.clone(),
                    peer.clone(),
                    rx,
                    sess.lease_serial.clone(),
                ));
            }
            (
                sess.lease_tx.clone().expect("lease_tx"),
                sess.lease_serial.clone(),
            )
        };
        let _g = serial.lock().await;
        // 串行锁等待期间会话可能已被淘汰：不再发布续租。
        if !shared
            .sessions
            .lock()
            .expect("sessions")
            .contains_key(&peer.session_id)
        {
            continue;
        }
        tx.send_replace(Some(deadline));
        handler.on_lease(&peer, ttl);
    }
}

async fn lease_watchdog<H: ServiceHandler>(
    handler: Arc<H>,
    peer: PeerInfo,
    mut rx: watch::Receiver<Option<Instant>>,
    serial: Arc<Mutex<()>>,
) {
    let mut fired_for: Option<Instant> = None;
    // 配对不变量：会话删除也算到期——发送端全部丢弃（会话状态销毁）时，
    // 最后一个未结清的租约必须恰好补发一次 on_lease_expired。
    async fn fire_once_on_drop<H: ServiceHandler>(
        handler: &Arc<H>,
        peer: &PeerInfo,
        rx: &watch::Receiver<Option<Instant>>,
        fired_for: Option<Instant>,
        serial: &Arc<Mutex<()>>,
    ) -> bool {
        let last = *rx.borrow();
        if let Some(d) = last
            && fired_for != Some(d)
        {
            let _g = serial.lock().await;
            handler.on_lease_expired(peer);
            return true;
        }
        false
    }
    loop {
        let deadline = *rx.borrow();
        match deadline {
            None => {
                if rx.changed().await.is_err() {
                    fire_once_on_drop(&handler, &peer, &rx, fired_for, &serial).await;
                    return;
                }
            }
            Some(d) if fired_for == Some(d) => {
                if rx.changed().await.is_err() {
                    return;
                }
            }
            Some(d) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(d)) => {
                        // 与续租同一串行锁：到账的续租要么先于本锁被处理
                        // （则下面的复核失败、不再误报），要么排在回调之后。
                        let _g = serial.lock().await;
                        if rx.borrow().as_ref() == Some(&d) {
                            fired_for = Some(d);
                            // 会话删除同样算到期（配对不变量），照常回调。
                            handler.on_lease_expired(&peer);
                        }
                    }
                    changed = rx.changed() => {
                        if changed.is_err() {
                            fire_once_on_drop(&handler, &peer, &rx, fired_for, &serial).await;
                            return;
                        }
                    }
                }
            }
        }
    }
}

async fn process_request<H: ServiceHandler>(
    shared: &Shared,
    handler: Arc<H>,
    peer: &PeerInfo,
    req: Request,
) -> Response {
    let method = req.call.method();
    if method == RpcMethod::Unknown {
        return Response {
            request_id: req.request_id,
            method,
            outcome: Err(wire_error(ErrorCode::UnknownMethod, "unknown method")),
        };
    }
    if req.validate().is_err() {
        return Response {
            request_id: req.request_id,
            method,
            outcome: Err(wire_error(ErrorCode::InvalidParams, "invalid params")),
        };
    }
    if method == RpcMethod::SessionPing {
        return Response {
            request_id: req.request_id,
            method,
            outcome: Ok(RpcResult::SessionPing(SessionPingResult {})),
        };
    }

    let now = Instant::now();
    let mut own_pending: Option<Arc<Pending>> = None;
    let pending_for_wait = {
        let mut sessions = shared.sessions.lock().expect("sessions");
        let Some(sess) = sessions.get_mut(&peer.session_id) else {
            return Response {
                request_id: req.request_id,
                method,
                outcome: Err(wire_error(ErrorCode::Internal, "missing session")),
            };
        };
        if let Some((old_method, pending)) = sess.pending.get(&req.request_id) {
            shared.stats.dedup_hits.fetch_add(1, Ordering::Relaxed);
            if *old_method != method {
                return Response {
                    request_id: req.request_id,
                    method,
                    outcome: Err(wire_error(
                        ErrorCode::InvalidParams,
                        "request_id reused with different method",
                    )),
                };
            }
            Some(pending.clone())
        } else if let Some(DedupState::Done((old_method, response))) =
            sess.dedup.get(&req.request_id, now).cloned()
        {
            shared.stats.dedup_hits.fetch_add(1, Ordering::Relaxed);
            if old_method != method {
                return Response {
                    request_id: req.request_id,
                    method,
                    outcome: Err(wire_error(
                        ErrorCode::InvalidParams,
                        "request_id reused with different method",
                    )),
                };
            }
            return response;
        } else {
            let own = Arc::new(Pending::new());
            sess.pending.insert(req.request_id, (method, own.clone()));
            sess.dedup.insert(req.request_id, now, DedupState::Pending);
            own_pending = Some(own);
            None
        }
    };

    if let Some(pending) = pending_for_wait {
        return match pending.wait().await {
            Some(response) => response,
            None => Response {
                request_id: req.request_id,
                method,
                outcome: Err(wire_error(ErrorCode::Internal, "pending request lost")),
            },
        };
    }

    // 在独立任务里执行处理器：panic / 取消不会拖死等待者。
    let handler_peer = peer.clone();
    let handler_call = req.call.clone();
    let handler2 = handler.clone();
    let joined =
        tokio::spawn(async move { handler2.handle(&handler_peer, handler_call).await }).await;
    shared
        .stats
        .handler_executions
        .fetch_add(1, Ordering::Relaxed);
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(_) => Err(wire_error(
            ErrorCode::Internal,
            "handler panicked or was cancelled",
        )),
    };
    let response = Response {
        request_id: req.request_id,
        method,
        outcome,
    };

    // 会话存在与否只决定去重缓存的写入；自己在插入时保留的 Pending 必须总是完成，
    // 否则会话在处理器执行期间被淘汰时等待者永远挂起。
    {
        let mut sessions = shared.sessions.lock().expect("sessions");
        if let Some(sess) = sessions.get_mut(&peer.session_id) {
            sess.pending.remove(&req.request_id);
            sess.dedup.insert(
                req.request_id,
                Instant::now(),
                DedupState::Done((method, response.clone())),
            );
        }
    }
    if let Some(own) = own_pending {
        own.complete(response.clone());
    }
    response
}

async fn expire_sessions(shared: Arc<Shared>) {
    loop {
        let now = Instant::now();
        let (next_deadline, expired) = {
            let mut sessions = shared.sessions.lock().expect("sessions");
            let retention = shared.cfg.session.retention;
            let expired: Vec<SessionId> = sessions
                .iter()
                .filter(|(_, s)| {
                    s.conns.is_empty()
                        && s.detached_at
                            .is_some_and(|at| now.duration_since(at) >= retention)
                })
                .map(|(id, _)| *id)
                .collect();
            for id in &expired {
                sessions.remove(id);
            }
            let next = sessions
                .values()
                .filter(|s| s.conns.is_empty())
                .filter_map(|s| s.detached_at.map(|at| at + retention))
                .min();
            (next, expired)
        };
        if !expired.is_empty() {
            continue;
        }
        match next_deadline {
            Some(deadline) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                    _ = shared.expire_notify.notified() => {}
                }
            }
            None => {
                shared.expire_notify.notified().await;
            }
        }
    }
}

/// 启动服务端；未显式提供配对窗口管理器时使用独立关闭窗口。
pub async fn serve<H: ServiceHandler>(
    cfg: ServerConfig,
    handler: Arc<H>,
) -> Result<ServerHandle, ServeError> {
    serve_impl(
        cfg,
        handler,
        Arc::new(crate::cpace::PairWindowManager::default()),
        false,
    )
    .await
}

/// 启动服务端，并让 TLS 握手阶段的配对窗口门禁与本机 UDS 使用同一管理器。
pub async fn serve_with_pair_windows<H: ServiceHandler>(
    cfg: ServerConfig,
    handler: Arc<H>,
    pair_windows: Arc<crate::cpace::PairWindowManager>,
) -> Result<ServerHandle, ServeError> {
    serve_impl(cfg, handler, pair_windows, true).await
}

async fn serve_impl<H: ServiceHandler>(
    cfg: ServerConfig,
    handler: Arc<H>,
    pair_windows: Arc<crate::cpace::PairWindowManager>,
    pair_enabled: bool,
) -> Result<ServerHandle, ServeError> {
    if cfg.listen.is_empty() {
        return Err(ServeError::Config("listen must not be empty".into()));
    }
    if cfg
        .listen
        .iter()
        .any(|a| ws_proto::config::daemon::is_unspecified_ip(a.ip()))
    {
        return Err(ServeError::Config("unspecified listen address".into()));
    }
    for (name, value) in [
        (
            "event_queue_per_connection",
            cfg.limits.event_queue_per_connection,
        ),
        (
            "response_queue_per_connection",
            cfg.limits.response_queue_per_connection,
        ),
        (
            "max_inflight_per_session",
            cfg.limits.max_inflight_per_session,
        ),
    ] {
        if value == 0 || value > tokio::sync::Semaphore::MAX_PERMITS {
            return Err(ServeError::Config(format!(
                "{name} must be in 1..=Semaphore::MAX_PERMITS"
            )));
        }
    }
    let tls = crate::tls::server_tls_config_with_pair_windows(
        &cfg.identity,
        cfg.trust.clone(),
        pair_windows.clone(),
    )
    .map_err(|e| ServeError::Tls(e.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
        .map_err(|e| ServeError::Tls(e.to_string()))?;
    let mut server_cfg = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport.max_idle_timeout(Some(quinn::VarInt::from_u32(15_000).into()));
    // 握手完成前即生效的资源界：控制面恰好需要 1 条 client bidi（RPC）+ 1 条 client uni
    // （lease）；单流 64KiB 滑动窗口既限制单流缓冲，也足以流式吞吐任意大小的应用消息；
    // 连接级 receive_window 设为 512KiB（8x 单流窗口），避免 Stream 0 积压耗尽连接级窗口
    // 从而饿死 Stream 2 的 presence_lease 续租；send_window 512KiB 为发送侧上限。
    transport.max_concurrent_bidi_streams(1u32.into());
    transport.max_concurrent_uni_streams(1u32.into());
    transport.receive_window((512 * 1024u32).into());
    transport.stream_receive_window((64 * 1024u32).into());
    transport.send_window(512 * 1024);
    server_cfg.transport_config(Arc::new(transport));

    let listen = cfg.listen.clone();
    let trusted_slots = Arc::new(Semaphore::new(cfg.limits.max_connections));
    let shared = Arc::new(Shared {
        cfg,
        sessions: StdMutex::new(HashMap::new()),
        pending_hello: StdMutex::new(HashMap::new()),
        pending_data: StdMutex::new(HashMap::new()),
        trusted_slots,
        pair_slots: Arc::new(Semaphore::new(crate::cpace::PAIR_MAX_CONCURRENT_CONNS)),
        pair: pair_enabled.then_some(pair_windows),
        stats: StatsInner::default(),
        next_conn: AtomicU64::new(1),
        instance_id: InstanceId::from(rand::random::<[u8; 16]>()),
        expire_notify: Notify::new(),
    });
    // 先绑定全部监听地址，全部成功才启动任务；任一失败时关闭已创建的端点。
    let mut bound: Vec<Listener> = Vec::new();
    for addr in listen {
        let endpoint = match quinn::Endpoint::server(server_cfg.clone(), addr) {
            Ok(endpoint) => endpoint,
            Err(err) => {
                for l in &bound {
                    l.ep.close(0u32.into(), b"partial bind failure");
                }
                return Err(ServeError::Io(err.to_string()));
            }
        };
        let local = endpoint
            .local_addr()
            .map_err(|e| ServeError::Io(e.to_string()))?;
        bound.push(Listener {
            addr: local,
            ep: endpoint,
            closed: false,
        });
    }
    let endpoints = Arc::new(StdMutex::new(bound));
    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(expire_sessions(shared.clone())));
    let listeners: Vec<(SocketAddr, quinn::Endpoint)> = endpoints
        .lock()
        .expect("endpoints")
        .iter()
        .map(|l| (l.addr, l.ep.clone()))
        .collect();
    for (listen_addr, endpoint) in listeners {
        let shared2 = shared.clone();
        let handler2 = handler.clone();
        let registry = endpoints.clone();
        tasks.push(tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                // 注册表锁内检查并接受：quinn 在 accept() 时同步把连接计入
                // proto 表，检查-接受因此原子。计数覆盖握手、控制、数据、
                // 版本拒绝与 draining 连接的完整 QUIC 生命周期。
                let connecting = {
                    let eps = registry.lock().expect("endpoints");
                    // 计数含正在关闭的监听器：其上的连接在排空前仍占上限。
                    let pair_headroom = if shared2.pair.is_some() {
                        crate::cpace::PAIR_MAX_CONCURRENT_CONNS * 2
                    } else {
                        0
                    };
                    let open: usize = eps.iter().map(|l| l.ep.open_connections()).sum();
                    if open >= shared2.cfg.limits.max_connections + pair_headroom {
                        incoming.refuse();
                        continue;
                    }
                    incoming.accept()
                };
                match connecting {
                    Ok(connecting) => {
                        let shared3 = shared2.clone();
                        let handler3 = handler2.clone();
                        tokio::spawn(async move {
                            match tokio::time::timeout(
                                shared3.cfg.session.hello_timeout,
                                connecting,
                            )
                            .await
                            {
                                Ok(Ok(conn)) => {
                                    let live = LiveConnGuard::new(shared3.clone());
                                    handle_connection(conn, shared3, handler3, live).await;
                                }
                                _ => {
                                    shared3
                                        .stats
                                        .handshakes_rejected
                                        .fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        });
                    }
                    Err(_) => {
                        shared2
                            .stats
                            .handshakes_rejected
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            // accept 结束说明端点已关闭：等存量连接排空后移除注册表项，释放 socket。
            endpoint.wait_idle().await;
            registry
                .lock()
                .expect("endpoints")
                .retain(|l| !(l.addr == listen_addr && l.closed));
        }));
    }
    Ok(ServerHandle {
        shared,
        endpoints,
        tasks: Mutex::new(tasks),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dedup_pending_complete_before_wait_is_visible() {
        let pending = Pending::new();
        let response = Response {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            method: RpcMethod::HostInfo,
            outcome: Ok(RpcResult::SessionPing(SessionPingResult {})),
        };
        // 原请求在重复方订阅前完成：结果必须仍然可读。
        pending.complete(response.clone());
        let got = tokio::time::timeout(Duration::from_secs(1), pending.wait())
            .await
            .expect("wait must not hang");
        assert_eq!(got, Some(response));
    }

    #[derive(Default)]
    struct CountingHandler {
        rpc_calls: AtomicU64,
        data_connections: AtomicU64,
    }

    impl ServiceHandler for CountingHandler {
        async fn handle(&self, _peer: &PeerInfo, _call: RpcCall) -> Result<RpcResult, WireError> {
            self.rpc_calls.fetch_add(1, Ordering::Relaxed);
            Err(wire_error(ErrorCode::NotSupported, "not supported"))
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).expect("null")
        }

        async fn on_data_connection(
            &self,
            _host_id: HostId,
            _remote_addr: SocketAddr,
            conn: quinn::Connection,
        ) {
            self.data_connections.fetch_add(1, Ordering::Relaxed);
            conn.close(0u32.into(), b"unsupported");
        }
    }

    struct HoldPairHandler;

    impl ServiceHandler for HoldPairHandler {
        async fn handle(&self, _peer: &PeerInfo, _call: RpcCall) -> Result<RpcResult, WireError> {
            Err(wire_error(ErrorCode::NotSupported, "not supported"))
        }

        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).expect("null")
        }

        async fn on_pair_connection(&self, conn: quinn::Connection) {
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                return;
            };
            let mut header = [0u8; 4];
            if recv.read_exact(&mut header).await.is_err() {
                return;
            }
            let Ok(len) = parse_frame_header(header, MAX_CONTROL_FRAME_LEN) else {
                return;
            };
            let mut payload = vec![0u8; len];
            if recv.read_exact(&mut payload).await.is_err() {
                return;
            }
            if !matches!(
                decode_payload::<ws_proto::wire::pair::PairMessage>(&payload),
                Ok(ws_proto::wire::pair::PairMessage::Start(_))
            ) {
                return;
            }
            let challenge =
                ws_proto::wire::pair::PairMessage::Challenge(ws_proto::wire::pair::PairChallenge {
                    server_nonce: [7; 16],
                    server_msg: [8; 32],
                    remaining_attempts: 3,
                    expires_in_s: 10,
                });
            if send
                .write_all(&encode_frame(&challenge).expect("challenge frame"))
                .await
                .is_err()
            {
                return;
            }
            let _ = conn.closed().await;
        }
    }

    async fn pair_connection(
        addr: SocketAddr,
        identity: &crate::identity::Identity,
        server_id: &HostId,
    ) -> (quinn::Connection, quinn::Endpoint) {
        use crate::tls::{PairServerCertVerifier, pair_client_tls_config, ring_provider};
        let prefix: [u8; 8] = server_id.as_bytes()[..8].try_into().unwrap();
        let verifier = Arc::new(PairServerCertVerifier::new(prefix, ring_provider()));
        let tls = pair_client_tls_config(identity, verifier).unwrap();
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        let mut transport = quinn::TransportConfig::default();
        transport.max_idle_timeout(Some(quinn::VarInt::from_u32(15_000).into()));
        config.transport_config(Arc::new(transport));
        let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        endpoint.set_default_client_config(config);
        let conn = endpoint
            .connect(addr, "workstation-hub")
            .unwrap()
            .await
            .unwrap();
        (conn, endpoint)
    }

    async fn start_pair_connection(
        addr: SocketAddr,
        identity: &crate::identity::Identity,
        server_id: &HostId,
    ) -> (quinn::Connection, quinn::Endpoint) {
        let (conn, endpoint) = pair_connection(addr, identity, server_id).await;
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let start = ws_proto::wire::pair::PairMessage::Start(ws_proto::wire::pair::PairStart {
            client_nonce: [9; 16],
        });
        send.write_all(&encode_frame(&start).unwrap())
            .await
            .unwrap();
        let mut header = [0u8; 4];
        recv.read_exact(&mut header).await.unwrap();
        let len = parse_frame_header(header, MAX_CONTROL_FRAME_LEN).unwrap();
        let mut payload = vec![0u8; len];
        recv.read_exact(&mut payload).await.unwrap();
        assert!(matches!(
            decode_payload::<ws_proto::wire::pair::PairMessage>(&payload).unwrap(),
            ws_proto::wire::pair::PairMessage::Challenge(_)
        ));
        (conn, endpoint)
    }

    #[tokio::test]
    async fn pair_connections_do_not_consume_trusted_slots() {
        let server_id = crate::identity::Identity::generate().unwrap();
        let client_id = crate::identity::Identity::generate().unwrap();
        let pair_windows = Arc::new(crate::cpace::PairWindowManager::default());
        pair_windows.open(10, Instant::now()).unwrap();
        let server = serve_with_pair_windows(
            ServerConfig {
                listen: vec![SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))],
                identity: server_id.clone(),
                trust: crate::tls::TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: ServerLimits {
                    max_connections: 1,
                    ..Default::default()
                },
            },
            Arc::new(HoldPairHandler),
            pair_windows,
        )
        .await
        .unwrap();
        let addr = server.local_addrs()[0];
        let mut pairs = Vec::new();
        for _ in 0..2 {
            pairs.push(start_pair_connection(addr, &client_id, &server_id.host_id()).await);
        }
        let mut opts = crate::client::ConnectOptions::new(addr, client_id, server_id.host_id());
        opts.capabilities = vec![];
        let _trusted =
            tokio::time::timeout(Duration::from_secs(2), crate::client::connect_control(opts))
                .await
                .unwrap()
                .unwrap();
        _trusted.close();
        for (conn, _) in pairs {
            conn.close(0u32.into(), b"test done");
        }
        server.shutdown().await;
    }

    #[tokio::test]
    async fn draining_pair_connection_does_not_steal_last_trusted_slot() {
        let server_id = crate::identity::Identity::generate().unwrap();
        let client_id = crate::identity::Identity::generate().unwrap();
        let pair_windows = Arc::new(crate::cpace::PairWindowManager::default());
        pair_windows.open(10, Instant::now()).unwrap();
        let server = serve_with_pair_windows(
            ServerConfig {
                listen: vec![SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))],
                identity: server_id.clone(),
                trust: crate::tls::TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: ServerLimits {
                    max_connections: 1,
                    ..Default::default()
                },
            },
            Arc::new(HoldPairHandler),
            pair_windows,
        )
        .await
        .unwrap();
        let addr = server.local_addrs()[0];
        let mut pairs = Vec::new();
        for _ in 0..crate::cpace::PAIR_MAX_CONCURRENT_CONNS {
            pairs.push(start_pair_connection(addr, &client_id, &server_id.host_id()).await);
        }
        // 第 5 条配对连接在应用层立即关闭，但 QUIC draining 仍短暂计入外层资源上限。
        let (draining, _draining_endpoint) =
            pair_connection(addr, &client_id, &server_id.host_id()).await;
        tokio::time::timeout(Duration::from_secs(2), draining.closed())
            .await
            .unwrap();
        let mut opts =
            crate::client::ConnectOptions::new(addr, client_id.clone(), server_id.host_id());
        opts.capabilities = vec![];
        let trusted =
            tokio::time::timeout(Duration::from_secs(2), crate::client::connect_control(opts))
                .await
                .expect("draining pair headroom must not block the last trusted slot")
                .expect("trusted control connection");
        trusted.close();
        for (conn, _) in pairs {
            conn.close(0u32.into(), b"test done");
        }
        server.shutdown().await;
    }

    #[tokio::test]
    async fn full_trusted_slots_reject_second_control_but_allow_pairing() {
        let server_id = crate::identity::Identity::generate().unwrap();
        let client_id = crate::identity::Identity::generate().unwrap();
        let pair_windows = Arc::new(crate::cpace::PairWindowManager::default());
        pair_windows.open(10, Instant::now()).unwrap();
        let server = serve_with_pair_windows(
            ServerConfig {
                listen: vec![SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))],
                identity: server_id.clone(),
                trust: crate::tls::TrustStore::new([client_id.host_id()]),
                capabilities: vec![],
                session: Default::default(),
                limits: ServerLimits {
                    max_connections: 1,
                    ..Default::default()
                },
            },
            Arc::new(HoldPairHandler),
            pair_windows,
        )
        .await
        .unwrap();
        let addr = server.local_addrs()[0];
        let mut opts =
            crate::client::ConnectOptions::new(addr, client_id.clone(), server_id.host_id());
        opts.capabilities = vec![];
        let first = crate::client::connect_control(opts.clone()).await.unwrap();
        assert!(crate::client::connect_control(opts).await.is_err());
        let (pair, _endpoint) = tokio::time::timeout(
            Duration::from_secs(2),
            start_pair_connection(addr, &client_id, &server_id.host_id()),
        )
        .await
        .unwrap();
        assert_eq!(alpn(&pair).as_deref(), Some(crate::ALPN_PAIR));
        first.close();
        pair.close(0u32.into(), b"test done");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn untrusted_control_and_data_fail_handshake_when_closed_and_close_before_hello_when_pair_window_open()
     {
        let server_id = crate::identity::Identity::generate().unwrap();
        let client_id = crate::identity::Identity::generate().unwrap();
        // 配对窗口打开只影响 wsh-pair/1，绝不能放宽控制 / 数据连接的信任判定。
        let pair_windows = Arc::new(crate::cpace::PairWindowManager::default());
        pair_windows.open(10, Instant::now()).unwrap();
        let handler = Arc::new(CountingHandler::default());
        let server = serve_with_pair_windows(
            ServerConfig {
                listen: vec![SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))],
                identity: server_id.clone(),
                trust: crate::tls::TrustStore::new([]),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            },
            handler.clone(),
            pair_windows.clone(),
        )
        .await
        .unwrap();
        let addr = server.local_addrs()[0];
        for alpn in [crate::ALPN_CONTROL, crate::ALPN_DATA] {
            let opts =
                crate::client::ConnectOptions::new(addr, client_id.clone(), server_id.host_id());
            match crate::client::connect_quic(&opts, alpn).await {
                Ok(quic) => {
                    let conn = quic.connection();
                    assert!(
                        tokio::time::timeout(Duration::from_secs(2), conn.closed())
                            .await
                            .is_ok(),
                        "untrusted {alpn:?} connection must be closed immediately"
                    );
                    if let Ok(Ok((mut send, _recv))) =
                        tokio::time::timeout(Duration::from_millis(100), conn.open_bi()).await
                        && tokio::time::timeout(
                            Duration::from_millis(100),
                            send.write_all(b"not-a-rpc"),
                        )
                        .await
                        .is_ok()
                    {
                        let _ = send.finish();
                        assert!(
                            !matches!(
                                tokio::time::timeout(Duration::from_millis(100), send.stopped(),)
                                    .await,
                                Ok(Ok(None))
                            ),
                            "untrusted {alpn:?} stream must not be accepted by the server"
                        );
                    }
                }
                Err(_) => {
                    // 立即拒绝同样安全；某些平台上服务端关闭可能先于客户端握手 Future 返回。
                }
            }
        }
        assert_eq!(handler.rpc_calls.load(Ordering::Relaxed), 0);
        assert_eq!(handler.data_connections.load(Ordering::Relaxed), 0);
        assert!(pair_windows.begin_attempt(Instant::now()).is_ok());
        pair_windows.close();
        for alpn in [crate::ALPN_CONTROL, crate::ALPN_DATA] {
            let opts =
                crate::client::ConnectOptions::new(addr, client_id.clone(), server_id.host_id());
            match crate::client::connect_quic(&opts, alpn).await {
                Err(error) => assert_eq!(
                    error.code(),
                    ws_proto::error_code::ErrorCode::PinnedKeyMismatch
                ),
                Ok(quic) => {
                    let closed =
                        tokio::time::timeout(Duration::from_secs(2), quic.connection().closed())
                            .await
                            .expect("closed-window untrusted connection must close immediately");
                    assert!(
                        matches!(
                            closed,
                            quinn::ConnectionError::ConnectionClosed(ref close)
                                if (0x100..=0x1ff).contains(&u64::from(close.error_code))
                                    && close.reason.windows(b"PinnedKeyMismatch".len()).any(|window| window == b"PinnedKeyMismatch")
                        ),
                        "untrusted {alpn:?} must be rejected by TLS certificate verification: {closed:?}"
                    );
                }
            }
        }
        server.shutdown().await;
    }

    struct GateHandler {
        gate: Arc<Semaphore>,
        entered: AtomicU64,
    }

    impl ServiceHandler for GateHandler {
        async fn handle(&self, _peer: &PeerInfo, call: RpcCall) -> Result<RpcResult, WireError> {
            self.entered.fetch_add(1, Ordering::Relaxed);
            let _permit = self.gate.acquire().await.expect("gate");
            match call {
                RpcCall::HostInfo(_) => {
                    Ok(RpcResult::HostInfo(ws_proto::wire::rpc::HostInfoResult {
                        os: "test".into(),
                        os_version: "test".into(),
                        arch: "test".into(),
                        hostname: "test".into(),
                        sunshine: None,
                    }))
                }
                _ => Err(wire_error(ErrorCode::UnknownMethod, "nope")),
            }
        }
        async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
            RawCbor::from_bytes(vec![0xf6]).expect("null")
        }
    }

    #[tokio::test]
    async fn dedup_waiter_completes_after_session_evicted() {
        let server_id = crate::identity::Identity::generate().unwrap();
        let client_id = crate::identity::Identity::generate().unwrap();
        let cfg = ServerConfig {
            listen: vec![],
            identity: server_id,
            trust: crate::tls::TrustStore::new([client_id.host_id()]),
            capabilities: vec![],
            session: Default::default(),
            limits: Default::default(),
        };
        let trusted_slots = Arc::new(Semaphore::new(cfg.limits.max_connections));
        let shared = Shared {
            cfg,
            sessions: StdMutex::new(HashMap::new()),
            pending_hello: StdMutex::new(HashMap::new()),
            pending_data: StdMutex::new(HashMap::new()),
            trusted_slots,
            pair_slots: Arc::new(Semaphore::new(crate::cpace::PAIR_MAX_CONCURRENT_CONNS)),
            pair: None,
            stats: StatsInner::default(),
            next_conn: AtomicU64::new(1),
            instance_id: InstanceId::from(rand::random::<[u8; 16]>()),
            expire_notify: Notify::new(),
        };
        let session_id = SessionId::from(rand::random::<[u8; 16]>());
        let host = client_id.host_id();
        shared
            .sessions
            .lock()
            .expect("sessions")
            .insert(session_id, SessionState::new(host, &shared.cfg, false));
        let shared = Arc::new(shared);
        let peer = PeerInfo {
            host_id: host,
            remote_addr: "127.0.0.1:1".parse().unwrap(),
            session_id,
            connection_id: 1,
            clipboard_capable: false,
        };
        let gate = Arc::new(Semaphore::new(0));
        let handler = Arc::new(GateHandler {
            gate: gate.clone(),
            entered: AtomicU64::new(0),
        });
        let req = Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: ws_proto::wire::rpc::Delivery::AtLeastOnce,
            call: RpcCall::HostInfo(ws_proto::wire::rpc::HostInfoParams {}),
        };
        // 原请求进入处理器并卡住。
        let h1 = handler.clone();
        let sh1 = shared.clone();
        let p1 = peer.clone();
        let r1 = req.clone();
        let original = tokio::spawn(async move { process_request(&sh1, h1, &p1, r1).await });
        let spin = std::time::Instant::now();
        while handler.entered.load(Ordering::Relaxed) == 0 {
            assert!(
                spin.elapsed() < Duration::from_secs(2),
                "handler not entered"
            );
            tokio::task::yield_now().await;
        }
        // 重复请求拿到同一个 Pending。
        let h2 = handler.clone();
        let sh2 = shared.clone();
        let p2 = peer.clone();
        let r2 = req.clone();
        let duplicate = tokio::spawn(async move { process_request(&sh2, h2, &p2, r2).await });
        let spin = std::time::Instant::now();
        while shared.stats.dedup_hits.load(Ordering::Relaxed) == 0 {
            assert!(spin.elapsed() < Duration::from_secs(2), "no dedup hit");
            tokio::task::yield_now().await;
        }
        // 会话被淘汰后处理器才返回：等待者仍须拿到响应。
        shared
            .sessions
            .lock()
            .expect("sessions")
            .remove(&session_id);
        gate.add_permits(1);
        let (orig, dup) = tokio::time::timeout(Duration::from_secs(1), async {
            (original.await.unwrap(), duplicate.await.unwrap())
        })
        .await
        .expect("both futures must finish within 1s");
        assert_eq!(orig, dup);
        assert!(orig.outcome.is_ok());
    }
}
