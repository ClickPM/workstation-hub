//! QUIC 控制连接服务端、会话、事件与 RPC 去重。

use crate::HostId;
use crate::identity::{Identity, host_id_from_cert};
use crate::tls::TrustStore;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{Mutex, mpsc, oneshot};
use ws_proto::RawCbor;
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::version::{API_MIN_REVISION, API_REVISION};
use ws_proto::wire::Capability;
use ws_proto::wire::event::{ControlStateSnapshot, Event, EventBody};
use ws_proto::wire::hello::{HelloReject, ResumeResult, ServerHello};
use ws_proto::wire::ids::{InstanceId, RequestId, SessionId};
use ws_proto::wire::message::ControlMessage;
use ws_proto::wire::rpc::{
    Request, Response, RpcCall, RpcMethod, RpcResult, SessionPingResult, WireError,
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
    /// 每会话在途 RPC 上限。
    pub max_inflight_per_session: usize,
    /// 每连接事件队列。
    pub event_queue_per_connection: usize,
    /// 每连接响应队列。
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
    /// 租约过期回调。
    fn on_lease_expired(&self, _peer: &PeerInfo) {}
    /// 数据连接回调。
    fn on_data_connection(&self, _peer: &PeerInfo, conn: quinn::Connection) {
        conn.close(0u32.into(), b"unsupported");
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
}

#[derive(Default)]
struct StatsInner {
    connections_accepted: AtomicU64,
    handshakes_rejected: AtomicU64,
    requests_received: AtomicU64,
    dedup_hits: AtomicU64,
    handler_executions: AtomicU64,
}

struct ConnEntry {
    tx: mpsc::Sender<ControlMessage>,
    conn: quinn::Connection,
}

struct Pending {
    result: tokio::sync::watch::Sender<Option<Response>>,
}

enum DedupEntry {
    Pending(Arc<Pending>),
    Done(Response, Instant),
}

struct SessionState {
    host: HostId,
    seq: u64,
    ring: std::collections::VecDeque<(u64, Instant, Event)>,
    conns: HashMap<u64, ConnEntry>,
    dedup: HashMap<RequestId, (RpcMethod, DedupEntry)>,
    detached_at: Option<Instant>,
    lease_generation: u64,
}

struct Shared {
    cfg: ServerConfig,
    sessions: StdMutex<HashMap<SessionId, SessionState>>,
    stats: StatsInner,
    next_conn: AtomicU64,
}

impl SessionState {
    fn new(host: HostId) -> Self {
        Self {
            host,
            seq: 0,
            ring: Default::default(),
            conns: Default::default(),
            dedup: Default::default(),
            detached_at: None,
            lease_generation: 0,
        }
    }
    fn prune(&mut self, params: &SessionParams, now: Instant) {
        while self
            .ring
            .front()
            .is_some_and(|(_, at, _)| now.duration_since(*at) > params.replay_age)
        {
            self.ring.pop_front();
        }
        self.dedup.retain(|_, (_, entry)| match entry {
            DedupEntry::Pending(_) => true,
            DedupEntry::Done(_, at) => now.duration_since(*at) <= params.dedup_ttl,
        });
    }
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
    endpoints: StdMutex<Vec<(SocketAddr, quinn::Endpoint)>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl ServerHandle {
    /// 监听地址。
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        self.endpoints
            .lock()
            .expect("endpoints")
            .iter()
            .map(|(a, _)| *a)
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

    /// 断开 peer 现有连接。
    pub fn disconnect_peer(&self, peer: &HostId) {
        let conns: Vec<quinn::Connection> = self
            .shared
            .sessions
            .lock()
            .expect("sessions")
            .values()
            .filter(|s| s.host == *peer)
            .flat_map(|s| s.conns.values().map(|c| c.conn.clone()))
            .collect();
        for conn in conns {
            conn.close(0u32.into(), b"peer disconnected");
        }
    }

    /// 关闭监听地址。
    pub fn close_listener(&self, addr: SocketAddr) -> bool {
        let mut eps = self.endpoints.lock().expect("endpoints");
        if let Some(i) = eps.iter().position(|(a, _)| *a == addr) {
            let (_, ep) = eps.remove(i);
            ep.close(0u32.into(), b"listener closed");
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
        }
    }

    /// 关闭服务端。
    pub async fn shutdown(self) {
        for (_, ep) in self.endpoints.lock().expect("endpoints").drain(..) {
            ep.close(0u32.into(), b"shutdown");
        }
        for task in self.tasks.lock().await.drain(..) {
            task.abort();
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
        sess.ring.push_back((sess.seq, now, event.clone()));
        while sess.ring.len() > shared.cfg.session.replay_len {
            sess.ring.pop_front();
        }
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
    mut send: quinn::SendStream,
    initial: InitialEvents,
    mut rx: mpsc::Receiver<ControlMessage>,
) {
    match initial {
        InitialEvents::Replay(events) => {
            for event in events {
                if write_frame(&mut send, &ControlMessage::Event(event))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        InitialEvents::Snapshot(snapshot) => {
            let Ok(snapshot) = snapshot.await else {
                return;
            };
            if write_frame(&mut send, &ControlMessage::StateSnapshot(snapshot))
                .await
                .is_err()
            {
                return;
            }
        }
    }
    while let Some(msg) = rx.recv().await {
        if write_frame(&mut send, &msg).await.is_err() {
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

async fn handle_connection<H: ServiceHandler>(
    conn: quinn::Connection,
    shared: Arc<Shared>,
    handler: Arc<H>,
) {
    shared
        .stats
        .connections_accepted
        .fetch_add(1, Ordering::Relaxed);
    if alpn(&conn).as_deref() == Some(crate::ALPN_DATA) {
        let host = peer_cert_host(&conn).unwrap_or(HostId::from_bytes([0; 32]));
        let peer = PeerInfo {
            host_id: host,
            remote_addr: conn.remote_address(),
            session_id: SessionId::from([0; 16]),
            connection_id: 0,
        };
        handler.on_data_connection(&peer, conn);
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
    if hello.api_min_revision > API_REVISION || API_MIN_REVISION > hello.api_revision {
        let reject = HelloReject {
            code: ErrorCode::VersionIncompatible,
            api_revision: API_REVISION,
            api_min_revision: API_MIN_REVISION,
            message: format!(
                "版本区间不兼容：客户端 [{}, {}]，服务端 [{API_MIN_REVISION}, {API_REVISION}]；请升级较低一端",
                hello.api_min_revision, hello.api_revision
            ),
        };
        let _ = write_frame(&mut send, &ControlMessage::HelloReject(reject)).await;
        conn.close(0u32.into(), b"version incompatible");
        return;
    }

    let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    let (event_tx, event_rx) = mpsc::channel(shared.cfg.limits.event_queue_per_connection);
    let (snapshot_tx, snapshot_rx) = oneshot::channel();
    let now = Instant::now();
    let (session_id, snapshot_needed, initial, snapshot_seq) = {
        let mut sessions = shared.sessions.lock().expect("sessions");
        for sess in sessions.values_mut() {
            sess.prune(&shared.cfg.session, now);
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
        let (session_id, new_session) = if let Some((id, same_host, live)) = reusable {
            if same_host && live {
                (id, false)
            } else {
                (SessionId::from(rand::random::<[u8; 16]>()), true)
            }
        } else {
            (SessionId::from(rand::random::<[u8; 16]>()), true)
        };
        let sess = sessions
            .entry(session_id)
            .or_insert_with(|| SessionState::new(host));
        if sess.host != host {
            let session_id = SessionId::from(rand::random::<[u8; 16]>());
            sessions.insert(session_id, SessionState::new(host));
        }
        let sess = sessions.get_mut(&session_id).expect("session");
        sess.detached_at = None;
        let current = sess.seq;
        let (snapshot_needed, initial) = if new_session {
            (true, InitialEvents::Snapshot(snapshot_rx))
        } else if let Some(resume) = resume {
            match replay_events(sess, resume.last_event_seq) {
                Some(events) => (false, InitialEvents::Replay(events)),
                None => (true, InitialEvents::Snapshot(snapshot_rx)),
            }
        } else {
            (true, InitialEvents::Snapshot(snapshot_rx))
        };
        if sess.conns.len() >= shared.cfg.limits.max_connections_per_session {
            drop(sessions);
            conn.close(0u32.into(), b"too many session connections");
            return;
        }
        sess.conns.insert(
            conn_id,
            ConnEntry {
                tx: event_tx,
                conn: conn.clone(),
            },
        );
        (session_id, snapshot_needed, initial, current)
    };

    let server_hello = ServerHello {
        api_revision: API_REVISION,
        api_min_revision: API_MIN_REVISION,
        capabilities: shared.cfg.capabilities.clone(),
        instance_id: InstanceId::from(rand::random::<[u8; 16]>()),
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
        return;
    }
    let Ok(event_send) = conn.open_uni().await else {
        return;
    };
    tokio::spawn(event_writer(event_send, initial, event_rx));

    let peer = PeerInfo {
        host_id: host,
        remote_addr: conn.remote_address(),
        session_id,
        connection_id: conn_id,
    };
    handler.on_connected(&peer);
    if snapshot_needed {
        let state = handler.state_snapshot(&peer).await;
        let _ = snapshot_tx.send(ControlStateSnapshot {
            seq: snapshot_seq,
            state,
        });
    }

    let response_send = Arc::new(Mutex::new(send));
    let lease_conn = conn.clone();
    let lease_shared = shared.clone();
    let lease_handler = handler.clone();
    let lease_peer = peer.clone();
    tokio::spawn(async move {
        lease_reader(lease_conn, lease_shared, lease_handler, lease_peer).await;
    });

    loop {
        let body = match read_frame(&mut recv).await {
            Ok(body) => body,
            Err(_) => break,
        };
        let msg = match decode_payload::<ControlMessage>(&body) {
            Ok(msg) => msg,
            Err(_) => break,
        };
        match msg {
            ControlMessage::Request(req) => {
                shared
                    .stats
                    .requests_received
                    .fetch_add(1, Ordering::Relaxed);
                let shared2 = shared.clone();
                let handler2 = handler.clone();
                let peer2 = peer.clone();
                let response_send2 = response_send.clone();
                tokio::spawn(async move {
                    let response = process_request(&shared2, handler2, &peer2, req).await;
                    let mut guard = response_send2.lock().await;
                    let _ = write_frame(&mut guard, &ControlMessage::Response(response)).await;
                });
            }
            _ => {
                conn.close(0u32.into(), b"unexpected stream0 frame");
                break;
            }
        }
    }
    {
        let mut sessions = shared.sessions.lock().expect("sessions");
        if let Some(sess) = sessions.get_mut(&session_id) {
            sess.conns.remove(&conn_id);
            if sess.conns.is_empty() {
                sess.detached_at = Some(Instant::now());
            }
        }
    }
    handler.on_disconnected(&peer);
}

fn replay_events(sess: &SessionState, after: u64) -> Option<Vec<Event>> {
    if after > sess.seq {
        return None;
    }
    if after == sess.seq {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let mut expected = after + 1;
    for (seq, _, event) in &sess.ring {
        if *seq <= after {
            continue;
        }
        if *seq != expected {
            return None;
        }
        out.push(event.clone());
        expected += 1;
    }
    (expected == sess.seq + 1).then_some(out)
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
    while let Ok(body) = read_frame(&mut recv).await {
        let Ok(ControlMessage::PresenceLease(lease)) = decode_payload::<ControlMessage>(&body)
        else {
            continue;
        };
        let ttl =
            Duration::from_millis(u64::from(lease.ttl_ms)).min(shared.cfg.session.max_lease_ttl);
        let generation = {
            let mut sessions = shared.sessions.lock().expect("sessions");
            let Some(sess) = sessions.get_mut(&peer.session_id) else {
                continue;
            };
            sess.lease_generation += 1;
            sess.lease_generation
        };
        handler.on_lease(&peer, ttl);
        let shared2 = shared.clone();
        let handler2 = handler.clone();
        let peer2 = peer.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let expired = {
                let sessions = shared2.sessions.lock().expect("sessions");
                sessions
                    .get(&peer2.session_id)
                    .is_some_and(|s| s.lease_generation == generation)
            };
            if expired {
                handler2.on_lease_expired(&peer2);
            }
        });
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

    let pending_for_wait = {
        let mut sessions = shared.sessions.lock().expect("sessions");
        let Some(sess) = sessions.get_mut(&peer.session_id) else {
            return Response {
                request_id: req.request_id,
                method,
                outcome: Err(wire_error(ErrorCode::Internal, "missing session")),
            };
        };
        match sess.dedup.get(&req.request_id) {
            Some((old_method, DedupEntry::Done(response, _))) => {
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
                return response.clone();
            }
            Some((old_method, DedupEntry::Pending(pending))) => {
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
            }
            None => {
                let (tx, _) = tokio::sync::watch::channel(None);
                let pending = Arc::new(Pending { result: tx });
                sess.dedup
                    .insert(req.request_id, (method, DedupEntry::Pending(pending)));
                None
            }
        }
    };

    if let Some(pending) = pending_for_wait {
        let mut rx = pending.result.subscribe();
        if let Ok(Some(response)) = rx
            .wait_for(|value| value.is_some())
            .await
            .map(|value| value.clone())
        {
            return response;
        }
        return Response {
            request_id: req.request_id,
            method,
            outcome: Err(wire_error(ErrorCode::Internal, "pending request lost")),
        };
    }

    shared
        .stats
        .handler_executions
        .fetch_add(1, Ordering::Relaxed);
    let outcome = handler.handle(peer, req.call).await;
    let response = Response {
        request_id: req.request_id,
        method,
        outcome,
    };
    let pending = {
        let mut sessions = shared.sessions.lock().expect("sessions");
        if let Some(sess) = sessions.get_mut(&peer.session_id) {
            while sess.dedup.len() >= shared.cfg.session.dedup_len {
                let victim = sess
                    .dedup
                    .iter()
                    .filter_map(|(id, (_, entry))| match entry {
                        DedupEntry::Done(_, at) => Some((*id, *at)),
                        _ => None,
                    })
                    .min_by_key(|(_, at)| *at)
                    .map(|(id, _)| id);
                if let Some(victim) = victim {
                    sess.dedup.remove(&victim);
                } else {
                    break;
                }
            }
            let old = sess.dedup.insert(
                req.request_id,
                (method, DedupEntry::Done(response.clone(), Instant::now())),
            );
            match old {
                Some((_, DedupEntry::Pending(p))) => Some(p),
                _ => None,
            }
        } else {
            None
        }
    };
    if let Some(pending) = pending {
        let _ = pending.result.send(Some(response.clone()));
    }
    response
}

async fn expire_sessions(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = Instant::now();
        let mut sessions = shared.sessions.lock().expect("sessions");
        sessions.retain(|_, sess| {
            sess.prune(&shared.cfg.session, now);
            !(sess.conns.is_empty()
                && sess
                    .detached_at
                    .is_some_and(|at| now.duration_since(at) >= shared.cfg.session.retention))
        });
    }
}

/// 启动服务端。
pub async fn serve<H: ServiceHandler>(
    cfg: ServerConfig,
    handler: Arc<H>,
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
    let tls = crate::tls::server_tls_config(&cfg.identity, cfg.trust.clone())
        .map_err(|e| ServeError::Tls(e.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
        .map_err(|e| ServeError::Tls(e.to_string()))?;
    let mut server_cfg = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport.max_idle_timeout(Some(quinn::VarInt::from_u32(15_000).into()));
    server_cfg.transport_config(Arc::new(transport));

    let listen = cfg.listen.clone();
    let shared = Arc::new(Shared {
        cfg,
        sessions: StdMutex::new(HashMap::new()),
        stats: StatsInner::default(),
        next_conn: AtomicU64::new(1),
    });
    let mut endpoints = Vec::new();
    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(expire_sessions(shared.clone())));
    for addr in listen {
        let endpoint = quinn::Endpoint::server(server_cfg.clone(), addr)
            .map_err(|e| ServeError::Io(e.to_string()))?;
        let local = endpoint
            .local_addr()
            .map_err(|e| ServeError::Io(e.to_string()))?;
        endpoints.push((local, endpoint.clone()));
        let shared2 = shared.clone();
        let handler2 = handler.clone();
        tasks.push(tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                if shared2.stats.connections_accepted.load(Ordering::Relaxed) as usize
                    >= shared2.cfg.limits.max_connections
                {
                    incoming.refuse();
                    continue;
                }
                match incoming.accept() {
                    Ok(connecting) => {
                        let shared3 = shared2.clone();
                        let handler3 = handler2.clone();
                        tokio::spawn(async move {
                            match connecting.await {
                                Ok(conn) => handle_connection(conn, shared3, handler3).await,
                                Err(_) => {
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
        }));
    }
    Ok(ServerHandle {
        shared,
        endpoints: StdMutex::new(endpoints),
        tasks: Mutex::new(tasks),
    })
}
