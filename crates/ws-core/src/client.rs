//! 底层单连接控制 / 数据客户端。

use crate::identity::{Identity, host_id_from_cert};
use crate::tls::{PinnedServerVerifier, VerifyFailure};
use crate::{ALPN_CONTROL, ALPN_DATA, HostId};
use quinn::Runtime;
use std::collections::HashMap;
use std::fmt;
use std::io::IoSliceMut;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot};
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::version::{API_MIN_REVISION, API_REVISION, RevisionRange, negotiate};
use ws_proto::wire::event::{ControlStateSnapshot, Event};
use ws_proto::wire::hello::{ClientHello, HelloReject, Resume, ServerHello};
use ws_proto::wire::ids::RequestId;
use ws_proto::wire::message::ControlMessage;
use ws_proto::wire::presence::PresenceLease;
use ws_proto::wire::rpc::{Delivery, Request, Response, RpcCall, RpcResult, WireError};

/// 控制连接参数。
#[derive(Clone)]
pub struct ConnectOptions {
    /// 对端地址。
    pub addr: SocketAddr,
    /// 可选本地绑定 IP。
    pub bind: Option<IpAddr>,
    /// 本机身份。
    pub identity: Identity,
    /// 期望对端 host_id。
    pub peer: HostId,
    /// 本端能力。
    pub capabilities: Vec<ws_proto::wire::Capability>,
    /// 会话恢复信息。
    pub resume: Option<Resume>,
    /// API 区间。
    pub revision: RevisionRange,
    /// keep-alive 间隔。
    pub keep_alive: Duration,
    /// 连接超时。
    pub connect_timeout: Duration,
    /// QUIC 传输 idle 超时兜底。
    pub max_idle_timeout: Duration,
    /// 可选单流接收窗口。
    pub stream_receive_window: Option<u32>,
    /// 可选连接接收窗口。
    pub receive_window: Option<u32>,
    /// 可选对端可发起双向流上限。
    pub max_concurrent_bidi_streams: Option<u64>,
    /// 可选对端可发起单向流上限。
    pub max_concurrent_uni_streams: Option<u64>,
}

impl ConnectOptions {
    /// 创建带默认 API 区间与超时的参数。
    pub fn new(addr: SocketAddr, identity: Identity, peer: HostId) -> Self {
        Self {
            addr,
            bind: None,
            identity,
            peer,
            capabilities: Vec::new(),
            resume: None,
            revision: RevisionRange {
                api_revision: API_REVISION,
                api_min_revision: API_MIN_REVISION,
            },
            keep_alive: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(3),
            max_idle_timeout: Duration::from_millis(15_000),
            stream_receive_window: None,
            receive_window: None,
            max_concurrent_bidi_streams: None,
            max_concurrent_uni_streams: None,
        }
    }
}

/// 连接错误。
#[derive(Debug, Error)]
pub enum ConnectError {
    /// 对端 SPKI 与锚定不符。
    #[error("pinned key mismatch: expected {expected}, actual {actual}")]
    PinnedKeyMismatch {
        /// 期望值。
        expected: HostId,
        /// 实际值。
        actual: HostId,
    },
    /// 证书过期。
    #[error("peer certificate expired")]
    CertExpired,
    /// 证书未生效。
    #[error("peer certificate not yet valid")]
    CertNotYetValid,
    /// 对端拒绝本机证书；多为本机 SPKI 不在对端信任库。
    #[error("peer rejected our certificate")]
    PeerRejectedCertificate,
    /// 版本不兼容。
    #[error("version incompatible: {message}")]
    VersionIncompatible {
        /// 服务端消息。
        message: String,
    },
    /// 连接超时。
    #[error("connect timeout")]
    Timeout,
    /// TLS 错误。
    #[error("TLS error: {0}")]
    Tls(String),
    /// I/O 或 QUIC 错误。
    #[error("I/O error: {0}")]
    Io(String),
    /// 协议错误。
    #[error("protocol error: {0}")]
    Protocol(String),
}
impl ConnectError {
    /// 映射为线协议错误码。
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::PinnedKeyMismatch { .. } | Self::PeerRejectedCertificate => {
                ErrorCode::PinnedKeyMismatch
            }
            Self::VersionIncompatible { .. } => ErrorCode::VersionIncompatible,
            Self::Timeout => ErrorCode::Timeout,
            _ => ErrorCode::Internal,
        }
    }
}

/// RPC 调用错误。
#[derive(Debug, Error)]
pub enum CallError {
    /// 对端返回错误。
    #[error("remote error: {0:?}")]
    Remote(WireError),
    /// at-most-once 结果不可知。
    #[error("unknown outcome")]
    UnknownOutcome,
    /// 响应超时。
    #[error("RPC timeout")]
    Timeout,
    /// 本机不可达。
    #[error("not reachable: {0:?}")]
    NoRoute(ErrorCode),
    /// 连接关闭。
    #[error("connection closed")]
    Closed,
    /// 同一连接上该 request_id 已在途。
    #[error("request_id already in flight on this connection")]
    DuplicateRequestId,
}
impl Clone for CallError {
    fn clone(&self) -> Self {
        match self {
            Self::Remote(e) => Self::Remote(e.clone()),
            Self::UnknownOutcome => Self::UnknownOutcome,
            Self::Timeout => Self::Timeout,
            Self::NoRoute(c) => Self::NoRoute(*c),
            Self::Closed => Self::Closed,
            Self::DuplicateRequestId => Self::DuplicateRequestId,
        }
    }
}
impl CallError {
    /// 映射为线协议错误码。
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Remote(e) => e.code,
            Self::UnknownOutcome => ErrorCode::UnknownOutcome,
            Self::Timeout => ErrorCode::Timeout,
            Self::NoRoute(c) => *c,
            Self::Closed => ErrorCode::Internal,
            Self::DuplicateRequestId => ErrorCode::InvalidParams,
        }
    }
    /// 是否为本地连接类错误（区别于对端真实响应）。
    pub fn is_local_failure(&self) -> bool {
        matches!(self, Self::Closed | Self::Timeout | Self::UnknownOutcome)
    }
}

/// 记录最近一次收到数据报单调时刻的共享槽。
#[derive(Clone)]
pub(crate) struct LastRx {
    nanos: Arc<AtomicU64>,
    epoch: Instant,
}

impl LastRx {
    fn new() -> Self {
        let epoch = Instant::now();
        Self {
            nanos: Arc::new(AtomicU64::new(0)),
            epoch,
        }
    }
    fn stamp(&self) {
        let now = Instant::now();
        self.nanos.store(
            now.duration_since(self.epoch).as_nanos() as u64,
            Ordering::Relaxed,
        );
    }
    /// 最近一次收到数据报的时刻；初始为 socket 创建时刻。
    pub(crate) fn get(&self) -> Instant {
        self.epoch + Duration::from_nanos(self.nanos.load(Ordering::Relaxed))
    }
}

struct TimestampedSocket {
    inner: Arc<dyn quinn::AsyncUdpSocket>,
    last_rx: LastRx,
}

impl fmt::Debug for TimestampedSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimestampedSocket").finish_non_exhaustive()
    }
}

impl quinn::AsyncUdpSocket for TimestampedSocket {
    fn create_io_poller(self: Arc<Self>) -> std::pin::Pin<Box<dyn quinn::UdpPoller>> {
        self.inner.clone().create_io_poller()
    }
    fn try_send(&self, transmit: &quinn::udp::Transmit) -> std::io::Result<()> {
        self.inner.try_send(transmit)
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [quinn::udp::RecvMeta],
    ) -> Poll<std::io::Result<usize>> {
        let out = self.inner.poll_recv(cx, bufs, meta);
        if let Poll::Ready(Ok(n)) = out
            && n > 0
        {
            self.last_rx.stamp();
        }
        out
    }
    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }
    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }
    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

async fn write_frame(
    send: &mut quinn::SendStream,
    value: &ControlMessage,
) -> Result<(), CallError> {
    let frame = encode_frame(value).map_err(|_| CallError::Closed)?;
    send.write_all(&frame).await.map_err(|_| CallError::Closed)
}

async fn read_frame(recv: &mut quinn::RecvStream) -> Result<Vec<u8>, CallError> {
    let mut head = [0u8; 4];
    recv.read_exact(&mut head)
        .await
        .map_err(|_| CallError::Closed)?;
    let len = parse_frame_header(head, MAX_CONTROL_FRAME_LEN).map_err(|_| CallError::Closed)?;
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body)
        .await
        .map_err(|_| CallError::Closed)?;
    Ok(body)
}

fn peer_id(conn: &quinn::Connection) -> Result<HostId, ConnectError> {
    let any = conn
        .peer_identity()
        .ok_or_else(|| ConnectError::Protocol("missing peer certificate".into()))?;
    let certs = any
        .downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
        .map_err(|_| ConnectError::Protocol("unexpected peer identity".into()))?;
    host_id_from_cert(
        certs
            .first()
            .ok_or_else(|| ConnectError::Protocol("empty certificate chain".into()))?,
    )
    .map_err(|e| ConnectError::Tls(e.to_string()))
}

fn classify_handshake_error(
    err: &quinn::ConnectionError,
    verifier: &PinnedServerVerifier,
) -> ConnectError {
    if let Some(f) = verifier.last_failure() {
        return match f {
            VerifyFailure::PinnedKeyMismatch { expected, actual } => {
                ConnectError::PinnedKeyMismatch { expected, actual }
            }
            VerifyFailure::Expired => ConnectError::CertExpired,
            VerifyFailure::NotYetValid => ConnectError::CertNotYetValid,
            VerifyFailure::BadEncoding => ConnectError::Tls("bad certificate".into()),
        };
    }
    // QUIC crypto error 区间为 0x100..=0x1ff（TLS alert）；对端拒绝本机证书走这里。
    fn crypto_alert(code: quinn::TransportErrorCode) -> bool {
        (0x100..0x200).contains(&u64::from(code))
    }
    match err {
        quinn::ConnectionError::ConnectionClosed(close)
            if close.reason.as_ref() == b"pinned_key_mismatch" =>
        {
            ConnectError::PeerRejectedCertificate
        }
        quinn::ConnectionError::TransportError(t) if crypto_alert(t.code) => {
            ConnectError::PeerRejectedCertificate
        }
        quinn::ConnectionError::ConnectionClosed(close) if crypto_alert(close.error_code) => {
            ConnectError::PeerRejectedCertificate
        }
        quinn::ConnectionError::TimedOut => ConnectError::Timeout,
        _ => ConnectError::Io(err.to_string()),
    }
}

/// hello 阶段 I/O 失败时按连接关闭原因重分类（对端 TLS alert 拒绝本机证书等）。
async fn reclassify_io(
    conn: &quinn::Connection,
    err: ConnectError,
    verifier: &PinnedServerVerifier,
) -> ConnectError {
    if !matches!(err, ConnectError::Io(_) | ConnectError::Protocol(_)) {
        return err;
    }
    if let Ok(reason) = tokio::time::timeout(Duration::from_millis(200), conn.closed()).await {
        match classify_handshake_error(&reason, verifier) {
            ConnectError::Io(_) => err,
            other => other,
        }
    } else {
        err
    }
}

/// 已完成 mTLS 握手、尚未 Hello 的 QUIC 连接。
pub struct QuicConnection {
    conn: quinn::Connection,
    peer: HostId,
    last_rx: LastRx,
    endpoint: quinn::Endpoint,
    verifier: Arc<PinnedServerVerifier>,
}

impl QuicConnection {
    /// 底层 QUIC 连接。
    pub fn connection(&self) -> &quinn::Connection {
        &self.conn
    }
    /// 已认证对端 host_id。
    pub fn peer(&self) -> HostId {
        self.peer
    }
    /// 对端 socket 地址。
    pub fn remote_addr(&self) -> SocketAddr {
        self.conn.remote_address()
    }
    /// 该连接 UDP socket 最后一次收到数据报的单调时刻。
    pub fn last_rx(&self) -> Instant {
        self.last_rx.get()
    }
    /// 等待连接关闭。
    pub async fn closed(&self) {
        let _ = self.conn.closed().await;
    }

    /// 执行控制连接 Hello；`resume` 由调用方按会话锁串行化后传入。
    pub async fn hello(
        self,
        opts: &ConnectOptions,
        resume: Option<Resume>,
    ) -> Result<ControlClient, ConnectError> {
        let conn = self.conn.clone();
        let verifier = self.verifier.clone();
        let fut = self.hello_inner(opts, resume);
        match tokio::time::timeout(opts.connect_timeout, fut).await {
            Ok(Ok(client)) => Ok(client),
            Ok(Err(err)) => Err(reclassify_io(&conn, err, &verifier).await),
            Err(_) => {
                conn.close(0u32.into(), b"hello timeout");
                Err(ConnectError::Timeout)
            }
        }
    }

    async fn hello_inner(
        self,
        opts: &ConnectOptions,
        resume: Option<Resume>,
    ) -> Result<ControlClient, ConnectError> {
        let conn = self.conn;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| ConnectError::Io(e.to_string()))?;
        let hello = ClientHello {
            api_revision: opts.revision.api_revision,
            api_min_revision: opts.revision.api_min_revision,
            capabilities: opts.capabilities.clone(),
            resume,
        };
        write_frame(&mut send, &ControlMessage::ClientHello(hello))
            .await
            .map_err(|e| ConnectError::Io(e.to_string()))?;
        let body = read_frame(&mut recv)
            .await
            .map_err(|e| ConnectError::Io(e.to_string()))?;
        let msg: ControlMessage =
            decode_payload(&body).map_err(|e| ConnectError::Protocol(e.to_string()))?;
        let hello = match msg {
            ControlMessage::ServerHello(h) => h,
            ControlMessage::HelloReject(HelloReject { message, .. }) => {
                return Err(ConnectError::VersionIncompatible { message });
            }
            _ => return Err(ConnectError::Protocol("expected server_hello".into())),
        };
        negotiate(
            opts.revision,
            RevisionRange {
                api_revision: hello.api_revision,
                api_min_revision: hello.api_min_revision,
            },
        )
        .map_err(|e| ConnectError::VersionIncompatible {
            message: e.to_string(),
        })?;

        // Stream 0 写任务 + 读任务（按 request_id 分发）。
        let (write_tx, write_rx) = mpsc::channel::<QueuedRequest>(64);
        let pending: Arc<StdMutex<PendingTable>> = Arc::new(StdMutex::new(PendingTable {
            alive: true,
            map: HashMap::new(),
            next_token: 0,
        }));
        tokio::spawn(stream0_writer(
            send,
            write_rx,
            conn.clone(),
            pending.clone(),
        ));
        tokio::spawn(stream0_reader(recv, pending.clone(), conn.clone()));

        // Stream 1 读任务进有界 mpsc。
        let (s1_tx, s1_rx) = mpsc::channel::<Stream1Message>(256);
        tokio::spawn(stream1_reader(conn.clone(), s1_tx));

        Ok(ControlClient {
            conn,
            hello,
            peer: self.peer,
            last_rx: self.last_rx,
            endpoint: self.endpoint,
            write_tx,
            pending,
            inflight: Arc::new(Semaphore::new(32)),
            stream1: Mutex::new(Some(s1_rx)),
            stream2: Mutex::new(None),
        })
    }
}

/// 写队列元素：token 与 pending 表条目配对，取消的条目在写出前剔除。
struct QueuedRequest {
    token: u64,
    req: Request,
}

async fn stream0_writer(
    mut send: quinn::SendStream,
    mut rx: mpsc::Receiver<QueuedRequest>,
    conn: quinn::Connection,
    pending: Arc<StdMutex<PendingTable>>,
) {
    while let Some(item) = rx.recv().await {
        // 写前核对条目：排队期间被取消（id+token 不再匹配）的请求不得写出。
        {
            let mut table = pending.lock().expect("pending");
            let live = table
                .map
                .get_mut(&item.req.request_id)
                .is_some_and(|entry| entry.token == item.token);
            if !live {
                continue;
            }
            if let Some(entry) = table.map.get_mut(&item.req.request_id) {
                entry.written = true;
            }
        }
        let msg = ControlMessage::Request(item.req);
        if write_frame(&mut send, &msg).await.is_err() {
            conn.close(0u32.into(), b"stream0 ended");
            return;
        }
    }
    // 接收端关闭意味着 ControlClient 已 drop；连接不应残留。
    conn.close(0u32.into(), b"stream0 ended");
}

struct PendingEntry {
    tx: Option<oneshot::Sender<Response>>,
    token: u64,
    written: bool,
    /// 许可随实际在途的请求持有：响应到达或表清理时才释放。
    _permit: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Default)]
struct PendingTable {
    alive: bool,
    map: HashMap<RequestId, PendingEntry>,
    next_token: u64,
}

async fn stream0_reader(
    mut recv: quinn::RecvStream,
    pending: Arc<StdMutex<PendingTable>>,
    conn: quinn::Connection,
) {
    loop {
        let body = match read_frame(&mut recv).await {
            Ok(body) => body,
            Err(_) => break,
        };
        let msg = match decode_payload::<ControlMessage>(&body) {
            Ok(msg) => msg,
            Err(_) => break,
        };
        if let ControlMessage::Response(resp) = msg {
            let entry = pending
                .lock()
                .expect("pending")
                .map
                .remove(&resp.request_id);
            if let Some(mut entry) = entry
                && let Some(tx) = entry.tx.take()
            {
                let _ = tx.send(resp);
            }
        }
    }
    // 连接读侧结束：所有 pending 立即失败；之后的新插入直接拒绝。
    // 控制流终结后连接不再可用，主动关闭避免残留半开连接。
    conn.close(0u32.into(), b"stream0 ended");
    let mut table = pending.lock().expect("pending");
    table.alive = false;
    table.map.clear();
}

async fn stream1_reader(conn: quinn::Connection, tx: mpsc::Sender<Stream1Message>) {
    let mut recv = match conn.accept_uni().await {
        Ok(recv) => recv,
        Err(_) => return,
    };
    loop {
        let body = match read_frame(&mut recv).await {
            Ok(body) => body,
            Err(_) => {
                conn.close(0u32.into(), b"stream1 ended");
                return;
            }
        };
        let msg = match decode_payload::<ControlMessage>(&body) {
            Ok(msg) => msg,
            Err(_) => {
                conn.close(0u32.into(), b"stream1 ended");
                return;
            }
        };
        let out = match msg {
            ControlMessage::Event(e) => Stream1Message::Event(e),
            ControlMessage::StateSnapshot(s) => Stream1Message::Snapshot(s),
            _ => continue,
        };
        // 队列满即停止读取（QUIC 流控背压）；消费端离去不算连接失效。
        if tx.send(out).await.is_err() {
            return;
        }
    }
}

/// Stream 1 消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stream1Message {
    /// 事件。
    Event(Event),
    /// 全量快照。
    Snapshot(ControlStateSnapshot),
}

/// 单条控制连接客户端。
pub struct ControlClient {
    conn: quinn::Connection,
    hello: ServerHello,
    peer: HostId,
    last_rx: LastRx,
    #[allow(dead_code)]
    endpoint: quinn::Endpoint,
    write_tx: mpsc::Sender<QueuedRequest>,
    pending: Arc<StdMutex<PendingTable>>,
    inflight: Arc<Semaphore>,
    stream1: Mutex<Option<mpsc::Receiver<Stream1Message>>>,
    stream2: Mutex<Option<quinn::SendStream>>,
}

impl fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlClient")
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

impl ControlClient {
    /// 服务端 Hello。
    pub fn server_hello(&self) -> &ServerHello {
        &self.hello
    }
    /// 已认证对端 host_id。
    pub fn peer(&self) -> HostId {
        self.peer
    }
    /// 对端 socket 地址。
    pub fn remote_addr(&self) -> SocketAddr {
        self.conn.remote_address()
    }
    /// QUIC 连接。
    pub fn connection(&self) -> &quinn::Connection {
        &self.conn
    }
    /// 该连接 UDP socket 最后一次收到数据报的单调时刻。
    pub fn last_rx(&self) -> Instant {
        self.last_rx.get()
    }
    /// 等待连接关闭。
    pub async fn closed(&self) {
        let _ = self.conn.closed().await;
    }

    /// 发送 RPC 并等待响应；在途上限 32，响应按 request_id 分发，可并发。
    /// 同一连接上 request_id 已在途时立即返回 `DuplicateRequestId`。
    /// 取消语义：写队列中取消 → 请求不再写出、许可释放；写出后取消 → 仅放弃
    /// 响应，条目与许可保留到响应到达或连接读侧清理（服务器仍可能正在执行）。
    /// 不内置超时：超时与重发策略由调用方（channel）控制；连接关闭时立即返回 `Closed`。
    pub async fn send_request(&self, req: Request) -> Result<Response, CallError> {
        // 已关闭的连接优先报 Closed：读任务清表之前，在途 id 仍留在表里。
        if self.conn.close_reason().is_some() {
            return Err(CallError::Closed);
        }
        // 重复 id 在等许可之前拒绝：许可占满时调用方不应为一个
        // 注定失败的请求阻塞。
        if self
            .pending
            .lock()
            .expect("pending")
            .map
            .contains_key(&req.request_id)
        {
            return Err(CallError::DuplicateRequestId);
        }
        let permit = self
            .inflight
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CallError::Closed)?;
        let (tx, rx) = oneshot::channel();
        let token = {
            let mut table = self.pending.lock().expect("pending");
            if !table.alive {
                return Err(CallError::Closed);
            }
            if table.map.contains_key(&req.request_id) {
                return Err(CallError::DuplicateRequestId);
            }
            let token = table.next_token;
            table.next_token += 1;
            table.map.insert(
                req.request_id,
                PendingEntry {
                    tx: Some(tx),
                    token,
                    written: false,
                    _permit: permit,
                },
            );
            token
        };
        // 取消守卫（按 id+token 核对，避免误清后到的同 id 条目）：
        // 写入前取消 → 移除条目释放许可；写入后取消 → 仅放弃响应。
        struct SendGuard<'a> {
            pending: &'a StdMutex<PendingTable>,
            id: RequestId,
            token: u64,
        }
        impl Drop for SendGuard<'_> {
            fn drop(&mut self) {
                let mut table = self.pending.lock().expect("pending");
                let same = table
                    .map
                    .get(&self.id)
                    .is_some_and(|entry| entry.token == self.token);
                if !same {
                    return;
                }
                if table.map[&self.id].written {
                    if let Some(entry) = table.map.get_mut(&self.id) {
                        entry.tx = None;
                    }
                } else {
                    table.map.remove(&self.id);
                }
            }
        }
        let guard = SendGuard {
            pending: &self.pending,
            id: req.request_id,
            token,
        };
        if self
            .write_tx
            .send(QueuedRequest {
                token,
                req: req.clone(),
            })
            .await
            .is_err()
        {
            return Err(CallError::Closed);
        }
        let result = match rx.await {
            Ok(resp) => Ok(resp),
            Err(_) => Err(CallError::Closed),
        };
        drop(guard);
        result
    }

    /// 生成 request_id 并调用。
    pub async fn call(&self, call: RpcCall, delivery: Delivery) -> Result<RpcResult, CallError> {
        let req = Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery,
            call,
        };
        let resp = self.send_request(req).await?;
        resp.outcome.map_err(CallError::Remote)
    }

    /// 读取下一条 Stream 1 消息。
    pub async fn next_stream1(&self) -> Option<Stream1Message> {
        let mut slot = self.stream1.lock().await;
        let rx = slot.as_mut()?;
        rx.recv().await
    }

    /// 取出 Stream 1 接收端交给 channel 排序器；只能取一次。
    pub async fn take_stream1(&self) -> Option<mpsc::Receiver<Stream1Message>> {
        self.stream1.lock().await.take()
    }

    /// 发送 presence lease。
    pub async fn send_lease(&self, ttl: Duration) -> Result<(), CallError> {
        let mut slot = self.stream2.lock().await;
        if slot.is_none() {
            *slot = Some(self.conn.open_uni().await.map_err(|_| CallError::Closed)?);
        }
        let stream = slot.as_mut().ok_or(CallError::Closed)?;
        let lease = PresenceLease {
            ttl_ms: ttl.as_millis() as u32,
        };
        // 写半帧即被取消会让 Stream 2 帧序永久错位（服务端不接受第二条
        // uni 流，无法换新流）：写出 await 期间被取消必须关闭整条连接。
        // 等 stream2 锁或 open_uni 阶段尚未写字节，取消无需关连接。
        struct WriteGuard {
            conn: quinn::Connection,
            done: bool,
        }
        impl Drop for WriteGuard {
            fn drop(&mut self) {
                if !self.done {
                    self.conn.close(0u32.into(), b"stream2 write cancelled");
                }
            }
        }
        let mut guard = WriteGuard {
            conn: self.conn.clone(),
            done: false,
        };
        let out = write_frame(stream, &ControlMessage::PresenceLease(lease)).await;
        guard.done = true;
        out
    }

    /// 优雅退出时在 Stream 2 发送 `ttl_ms = 0`（LeaseDisarm）并结束写端，等待对端确认 FIN。
    pub async fn disarm_lease(&self) -> Result<(), CallError> {
        let mut slot = self.stream2.lock().await;
        if slot.is_none() {
            *slot = Some(self.conn.open_uni().await.map_err(|_| CallError::Closed)?);
        }
        let stream = slot.as_mut().ok_or(CallError::Closed)?;
        let lease = PresenceLease { ttl_ms: 0 };
        write_frame(stream, &ControlMessage::PresenceLease(lease)).await?;
        let _ = stream.finish();
        let _ = stream.stopped().await;
        Ok(())
    }

    /// 关闭连接。
    pub fn close(&self) {
        self.conn.close(0u32.into(), b"close");
    }
}

/// 只做 mTLS 握手，不 Hello。
pub async fn connect_quic(
    opts: &ConnectOptions,
    alpn: &[u8],
) -> Result<QuicConnection, ConnectError> {
    let verifier = Arc::new(PinnedServerVerifier::new(
        opts.peer,
        crate::tls::ring_provider(),
    ));
    let tls = crate::tls::client_tls_config(&opts.identity, verifier.clone(), alpn)
        .map_err(|e| ConnectError::Tls(e.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|e| ConnectError::Tls(e.to_string()))?;
    let mut cc = quinn::ClientConfig::new(Arc::new(crypto));
    let mut tc = quinn::TransportConfig::default();
    tc.keep_alive_interval(Some(opts.keep_alive));
    tc.max_idle_timeout(Some(
        quinn::VarInt::from_u32(opts.max_idle_timeout.as_millis() as u32).into(),
    ));
    if let Some(value) = opts.stream_receive_window {
        tc.stream_receive_window(quinn::VarInt::from_u32(value));
    }
    if let Some(value) = opts.receive_window {
        tc.receive_window(quinn::VarInt::from_u32(value));
    }
    if let Some(value) = opts.max_concurrent_bidi_streams {
        tc.max_concurrent_bidi_streams(
            quinn::VarInt::from_u64(value).unwrap_or(quinn::VarInt::MAX),
        );
    }
    if let Some(value) = opts.max_concurrent_uni_streams {
        tc.max_concurrent_uni_streams(quinn::VarInt::from_u64(value).unwrap_or(quinn::VarInt::MAX));
    }
    cc.transport_config(Arc::new(tc));

    let bind_ip = opts.bind.unwrap_or(if opts.addr.is_ipv4() {
        IpAddr::from([0, 0, 0, 0])
    } else {
        IpAddr::from([0u16; 8])
    });
    let socket = std::net::UdpSocket::bind(SocketAddr::new(bind_ip, 0))
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    let runtime = Arc::new(quinn::TokioRuntime);
    let inner = runtime
        .wrap_udp_socket(socket)
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    let last_rx = LastRx::new();
    let ts = Arc::new(TimestampedSocket {
        inner,
        last_rx: last_rx.clone(),
    });
    let mut ep = quinn::Endpoint::new_with_abstract_socket(
        quinn::EndpointConfig::default(),
        None,
        ts,
        runtime,
    )
    .map_err(|e| ConnectError::Io(e.to_string()))?;
    ep.set_default_client_config(cc);
    let connecting = ep
        .connect(opts.addr, "workstation-hub")
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    let conn = match tokio::time::timeout(opts.connect_timeout, connecting).await {
        Ok(Ok(conn)) => conn,
        Ok(Err(e)) => return Err(classify_handshake_error(&e, &verifier)),
        Err(_) => return Err(ConnectError::Timeout),
    };
    if matches!(
        conn.close_reason(),
        Some(quinn::ConnectionError::ConnectionClosed(close))
            if close.reason.as_ref() == b"pinned_key_mismatch"
    ) {
        return Err(ConnectError::PeerRejectedCertificate);
    }
    let peer = peer_id(&conn)?;
    Ok(QuicConnection {
        conn,
        peer,
        last_rx,
        endpoint: ep,
        verifier,
    })
}

/// 建立控制连接并完成 Hello。
pub async fn connect_control(opts: ConnectOptions) -> Result<ControlClient, ConnectError> {
    let resume = opts.resume.clone();
    let quic = connect_quic(&opts, ALPN_CONTROL).await?;
    quic.hello(&opts, resume).await
}

/// 建立已认证数据连接。
pub async fn connect_data(opts: ConnectOptions) -> Result<quinn::Connection, ConnectError> {
    connect_quinn_data(opts).await
}

async fn connect_quinn_data(opts: ConnectOptions) -> Result<quinn::Connection, ConnectError> {
    Ok(connect_quic(&opts, ALPN_DATA).await?.conn)
}
