//! 底层单连接控制 / 数据客户端。

use crate::identity::{Identity, host_id_from_cert};
use crate::tls::{PinnedServerVerifier, VerifyFailure};
use crate::{ALPN_CONTROL, ALPN_DATA, HostId};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Mutex;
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
            Self::PinnedKeyMismatch { .. } => ErrorCode::PinnedKeyMismatch,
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
        }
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

async fn connect_quinn(
    opts: &ConnectOptions,
    alpn: &[u8],
) -> Result<(quinn::Connection, Arc<PinnedServerVerifier>), ConnectError> {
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
    tc.max_idle_timeout(Some(quinn::VarInt::from_u32(15_000).into()));
    cc.transport_config(Arc::new(tc));
    let bind_ip = opts.bind.unwrap_or(if opts.addr.is_ipv4() {
        IpAddr::from([0, 0, 0, 0])
    } else {
        IpAddr::from([0u16; 8])
    });
    let mut ep = quinn::Endpoint::client(SocketAddr::new(bind_ip, 0))
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    ep.set_default_client_config(cc);
    let connecting = ep
        .connect(opts.addr, "workstation-hub")
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    let conn = match tokio::time::timeout(opts.connect_timeout, connecting).await {
        Ok(Ok(conn)) => conn,
        Ok(Err(e)) => {
            if let Some(f) = verifier.last_failure() {
                return Err(match f {
                    VerifyFailure::PinnedKeyMismatch { expected, actual } => {
                        ConnectError::PinnedKeyMismatch { expected, actual }
                    }
                    VerifyFailure::Expired => ConnectError::CertExpired,
                    VerifyFailure::NotYetValid => ConnectError::CertNotYetValid,
                    VerifyFailure::BadEncoding => ConnectError::Tls("bad certificate".into()),
                });
            }
            return Err(ConnectError::Io(e.to_string()));
        }
        Err(_) => return Err(ConnectError::Timeout),
    };
    Ok((conn, verifier))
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
    stream0: Mutex<(quinn::SendStream, quinn::RecvStream)>,
    stream1: Mutex<Option<quinn::RecvStream>>,
    stream2: Mutex<Option<quinn::SendStream>>,
}

impl core::fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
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

    /// 发送 RPC 并等待响应。
    pub async fn send_request(&self, req: Request) -> Result<Response, CallError> {
        let mut guard = self.stream0.lock().await;
        write_frame(&mut guard.0, &ControlMessage::Request(req.clone())).await?;
        let body = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut guard.1))
            .await
            .map_err(|_| CallError::Timeout)??;
        let msg: ControlMessage = decode_payload(&body).map_err(|_| CallError::Closed)?;
        match msg {
            ControlMessage::Response(r) if r.request_id == req.request_id => Ok(r),
            _ => Err(CallError::Closed),
        }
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

    /// 接收服务端事件流；通道管理器接管后使用。
    pub async fn accept_stream1(&self) -> Result<quinn::RecvStream, CallError> {
        self.conn.accept_uni().await.map_err(|_| CallError::Closed)
    }

    /// 读取下一条 Stream 1 消息。
    pub async fn next_stream1(&mut self) -> Option<Stream1Message> {
        let mut slot = self.stream1.lock().await;
        if slot.is_none() {
            *slot = self.conn.accept_uni().await.ok();
        }
        let recv = slot.as_mut()?;
        let body = read_frame(recv).await.ok()?;
        match decode_payload::<ControlMessage>(&body).ok()? {
            ControlMessage::Event(e) => Some(Stream1Message::Event(e)),
            ControlMessage::StateSnapshot(s) => Some(Stream1Message::Snapshot(s)),
            _ => None,
        }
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
        write_frame(stream, &ControlMessage::PresenceLease(lease)).await
    }

    /// 关闭连接。
    pub fn close(&self) {
        self.conn.close(0u32.into(), b"close");
    }
}

/// 建立控制连接并完成 Hello。
pub async fn connect_control(opts: ConnectOptions) -> Result<ControlClient, ConnectError> {
    let (conn, _) = connect_quinn(&opts, ALPN_CONTROL).await?;
    let peer = peer_id(&conn)?;
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    let hello = ClientHello {
        api_revision: opts.revision.api_revision,
        api_min_revision: opts.revision.api_min_revision,
        capabilities: opts.capabilities,
        resume: opts.resume,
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
    Ok(ControlClient {
        conn,
        hello,
        peer,
        stream0: Mutex::new((send, recv)),
        stream1: Mutex::new(None),
        stream2: Mutex::new(None),
    })
}

/// 建立已认证数据连接。
pub async fn connect_data(opts: ConnectOptions) -> Result<quinn::Connection, ConnectError> {
    Ok(connect_quinn(&opts, ALPN_DATA).await?.0)
}
