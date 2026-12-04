//! `wsh-pair/1` QUIC 配对流程；信任库持久化由调用方提供。

use crate::cpace::{
    CpaceAttempt, PairCode, PairWindowError, PairWindowManager, client_mac, pair_context,
    server_mac, verify_mac,
};
use crate::identity::{Identity, host_id_from_cert};
use crate::tls::{
    PairClientCertVerifier, PairServerCertVerifier, pair_client_tls_config, pair_server_tls_config,
    ring_provider,
};
use crate::{ALPN_PAIR, HostId};
use quinn::{ClientConfig, Connection, Endpoint, Runtime, ServerConfig, TransportConfig, VarInt};
use rustls::pki_types::CertificateDer;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::wire::pair::{
    PairChallenge, PairFinish, PairListenAddrs, PairMessage, PairOs, PairReject, PairResponse,
    PairStart,
};

/// 配对连接错误；消息固定，不包含配对码、密钥或剪贴板内容。
#[derive(Debug, Error)]
pub enum PairError {
    /// 配对码非法。
    #[error("invalid pair code")]
    InvalidCode,
    /// TLS / QUIC 连接失败。
    #[error("pair connection failed: {0}")]
    Connect(String),
    /// 对端 SPKI 前缀不符。
    #[error("pinned key mismatch")]
    PinnedKeyMismatch,
    /// 配对帧或状态非法。
    #[error("pair protocol error: {0}")]
    Protocol(String),
    /// 服务端业务拒绝。
    #[error("pair rejected: {code:?}: {message}")]
    Rejected {
        /// 错误码。
        code: ErrorCode,
        /// 固定安全说明。
        message: String,
        /// 剩余尝试次数。
        remaining_attempts: Option<u8>,
    },
    /// 服务端确认 MAC 校验失败。
    #[error("pair confirmation failed")]
    ConfirmationFailed,
    /// 信任库持久化失败。
    #[error("pair persistence failed")]
    PersistenceFailed,
    /// 配对窗口已关闭。
    #[error("pair window is closed")]
    WindowClosed,
    /// 配对超时。
    #[error("pair operation timed out")]
    Timeout,
}

/// 客户端配对参数。
#[derive(Clone)]
pub struct PairClientOptions {
    /// 对端地址。
    pub addr: SocketAddr,
    /// 可选本机绑定 IP。
    pub bind: Option<IpAddr>,
    /// 本机身份。
    pub identity: Identity,
    /// 发现得到的 SPKI 前 8 字节。
    pub spki_prefix: [u8; 8],
    /// 配对码。
    pub code: PairCode,
    /// 客户端展示名。
    pub client_label: String,
    /// 整体超时。
    pub timeout: Duration,
}

/// `pair_finish` 的只读展示信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairFinishInfo {
    /// 服务端操作系统。
    pub os: PairOs,
    /// 服务端展示名。
    pub hostname: String,
    /// 初始监听地址。
    pub listen_addrs: Vec<String>,
}

/// 配对成功后由调用方原子持久化信任关系。
pub trait PairTrustPersistence: Send + Sync + 'static {
    /// 写入信任库；成功后窗口才会关闭并发送 `pair_finish`。
    fn persist<'a>(
        &'a self,
        client_spki_sha256: HostId,
        client_label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), PairError>> + Send + 'a>>;
}

fn alpn(conn: &Connection) -> Option<Vec<u8>> {
    conn.handshake_data()?
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .ok()?
        .protocol
}

fn ensure_pair_alpn(conn: &Connection) -> Result<(), PairError> {
    if alpn(conn).as_deref() == Some(ALPN_PAIR) {
        Ok(())
    } else {
        Err(PairError::Protocol("unexpected ALPN".into()))
    }
}

fn peer_host_id(conn: &Connection) -> Result<HostId, PairError> {
    let any = conn
        .peer_identity()
        .ok_or_else(|| PairError::Protocol("missing peer certificate".into()))?;
    let certs = any
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| PairError::Protocol("unexpected peer identity".into()))?;
    host_id_from_cert(
        certs
            .first()
            .ok_or_else(|| PairError::Protocol("empty certificate chain".into()))?,
    )
    .map_err(|_| PairError::Protocol("bad peer certificate".into()))
}

async fn write_pair(send: &mut quinn::SendStream, message: &PairMessage) -> Result<(), PairError> {
    let frame =
        encode_frame(message).map_err(|_| PairError::Protocol("invalid outbound frame".into()))?;
    send.write_all(&frame)
        .await
        .map_err(|_| PairError::Protocol("frame write failed".into()))
}

async fn read_pair(recv: &mut quinn::RecvStream) -> Result<PairMessage, PairError> {
    let mut header = [0u8; 4];
    recv.read_exact(&mut header)
        .await
        .map_err(|_| PairError::Protocol("frame header read failed".into()))?;
    let len = parse_frame_header(header, MAX_CONTROL_FRAME_LEN)
        .map_err(|_| PairError::Protocol("invalid frame length".into()))?;
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|_| PairError::Protocol("frame body read failed".into()))?;
    decode_payload(&payload).map_err(|_| PairError::Protocol("invalid pair frame".into()))
}

fn reject_error(reject: PairReject) -> PairError {
    PairError::Rejected {
        code: reject.code,
        message: reject.message,
        remaining_attempts: reject.remaining_attempts,
    }
}

async fn connect_pair(
    opts: &PairClientOptions,
) -> Result<(Connection, HostId, Endpoint), PairError> {
    let verifier = Arc::new(PairServerCertVerifier::new(
        opts.spki_prefix,
        ring_provider(),
    ));
    let tls = pair_client_tls_config(&opts.identity, verifier.clone())
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(
        VarInt::from_u32(opts.timeout.as_millis().max(1) as u32).into(),
    ));
    transport.keep_alive_interval(Some(Duration::from_secs(1)));
    transport.max_concurrent_uni_streams(0u32.into());
    config.transport_config(Arc::new(transport));

    let bind_ip = opts.bind.unwrap_or(if opts.addr.is_ipv4() {
        IpAddr::from([0, 0, 0, 0])
    } else {
        IpAddr::from([0u16; 8])
    });
    let socket = std::net::UdpSocket::bind(SocketAddr::new(bind_ip, 0))
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let runtime = Arc::new(quinn::TokioRuntime);
    let inner = runtime
        .wrap_udp_socket(socket)
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let mut endpoint =
        Endpoint::new_with_abstract_socket(quinn::EndpointConfig::default(), None, inner, runtime)
            .map_err(|err| PairError::Connect(err.to_string()))?;
    endpoint.set_default_client_config(config);
    let connecting = endpoint
        .connect(opts.addr, "workstation-hub")
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let conn = match connecting.await {
        Ok(conn) => conn,
        Err(_) if verifier.prefix_mismatched() => return Err(PairError::PinnedKeyMismatch),
        Err(_) => {
            return Err(PairError::Connect(
                "TLS/QUIC handshake failed or timed out".into(),
            ));
        }
    };
    ensure_pair_alpn(&conn).map_err(|_| PairError::Connect("unexpected pairing ALPN".into()))?;
    let server = verifier
        .authenticated_peer()
        .ok_or_else(|| PairError::Protocol("missing authenticated server identity".into()))?;
    if server != peer_host_id(&conn)? || server.as_bytes()[..8] != opts.spki_prefix {
        return Err(PairError::PinnedKeyMismatch);
    }
    Ok((conn, server, endpoint))
}

/// 客户端配对成功结果；完整服务端 SPKI 只来自已认证 TLS 握手。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairClientOutcome {
    /// 配对完成帧。
    pub finish: PairFinish,
    /// 已认证服务端完整 SPKI SHA-256。
    pub server_spki: HostId,
}

/// 运行客户端 CPace 配对；仅在验证 `server_mac` 后返回。
pub async fn run_pair_client(opts: PairClientOptions) -> Result<PairFinish, PairError> {
    run_pair_client_authenticated(opts)
        .await
        .map(|outcome| outcome.finish)
}

/// 运行客户端 CPace 配对并返回已认证的完整服务端 SPKI，供调用方原子写入信任锚点。
pub async fn run_pair_client_authenticated(
    opts: PairClientOptions,
) -> Result<PairClientOutcome, PairError> {
    if opts.client_label.is_empty()
        || opts.client_label.len() > 128
        || opts.client_label.chars().any(char::is_control)
    {
        return Err(PairError::Protocol("invalid client_label".into()));
    }
    let operation = async {
        let (conn, server_spki, _endpoint) = connect_pair(&opts).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|_| PairError::Protocol("failed to open pair stream".into()))?;
        let client_nonce = rand::random::<[u8; 16]>();
        write_pair(&mut send, &PairMessage::Start(PairStart { client_nonce })).await?;
        let challenge = match read_pair(&mut recv).await? {
            PairMessage::Challenge(challenge) => challenge,
            PairMessage::Reject(reject) => return Err(reject_error(reject)),
            _ => return Err(PairError::Protocol("expected pair_challenge".into())),
        };
        let attempt = CpaceAttempt::initiator(
            &opts.code,
            &opts.identity.host_id(),
            &server_spki,
            client_nonce,
            challenge.server_nonce,
            challenge.server_msg,
        )
        .map_err(|_| PairError::Protocol("invalid server CPace message".into()))?;
        let isk = attempt
            .finish(challenge.server_msg)
            .map_err(|_| PairError::Protocol("invalid server CPace message".into()))?;
        let context = pair_context(
            &opts.identity.host_id(),
            &server_spki,
            client_nonce,
            challenge.server_nonce,
        );
        let client_msg = attempt.public_message();
        let mac = client_mac(
            &isk,
            &context,
            &challenge.server_msg,
            &client_msg,
            opts.client_label.as_bytes(),
        );
        write_pair(
            &mut send,
            &PairMessage::Response(PairResponse {
                client_msg,
                client_mac: mac,
                client_label: opts.client_label.clone(),
            }),
        )
        .await?;
        match read_pair(&mut recv).await? {
            PairMessage::Finish(finish) => {
                let expected = server_mac(
                    &isk,
                    &context,
                    &challenge.server_msg,
                    &client_msg,
                    opts.client_label.as_bytes(),
                );
                if !verify_mac(&finish.server_mac, &expected) {
                    return Err(PairError::ConfirmationFailed);
                }
                conn.close(0u32.into(), b"pair complete");
                Ok(PairClientOutcome {
                    finish,
                    server_spki,
                })
            }
            PairMessage::Reject(reject) => Err(reject_error(reject)),
            _ => Err(PairError::Protocol("expected pair_finish".into())),
        }
    };
    match tokio::time::timeout(opts.timeout, operation).await {
        Ok(result) => result,
        Err(_) => Err(PairError::Timeout),
    }
}

async fn send_reject(
    send: &mut quinn::SendStream,
    code: ErrorCode,
    message: &'static str,
    remaining_attempts: Option<u8>,
) {
    let _ = write_pair(
        send,
        &PairMessage::Reject(PairReject {
            code,
            message: message.to_owned(),
            remaining_attempts,
        }),
    )
    .await;
    let _ = send.finish();
    let _ = send.stopped().await;
}

/// 服务端处理一条已完成 mTLS 的配对连接。
///
/// 仅当 `client_mac` 验证通过、调用方持久化回调成功且窗口停止接受新连接后，
/// 才发送 `pair_finish`。`server_spki` 必须来自服务端本机身份，不得取自帧内字段。
/// 窗口提交 / 锁定时关闭同窗口其它配对连接；参数为单调递增 window_id。
pub type PairCommitHook = Arc<dyn Fn(u64) + Send + Sync>;

struct ExtraStreamMonitor {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for ExtraStreamMonitor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 服务端处理一条已完成 mTLS 的配对连接，并施加独立硬截止时间。
pub async fn handle_pair_connection<P: PairTrustPersistence>(
    conn: Connection,
    manager: Arc<PairWindowManager>,
    persistence: Arc<P>,
    finish_info: PairFinishInfo,
    server_spki: HostId,
    on_commit: Option<PairCommitHook>,
) -> Result<(), PairError> {
    let timeout = match manager.remaining_duration() {
        Some(remaining) => remaining.min(crate::cpace::PAIR_CONNECTION_TIMEOUT),
        None => crate::cpace::PAIR_CLOSED_STREAM_TIMEOUT,
    };
    let result = tokio::time::timeout(
        timeout,
        handle_pair_connection_inner(
            conn.clone(),
            manager,
            persistence,
            finish_info,
            server_spki,
            on_commit,
        ),
    )
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            conn.close(0u32.into(), b"pair rejected");
            Err(error)
        }
        Err(_) => {
            conn.close(0u32.into(), b"pair timeout");
            Err(PairError::Timeout)
        }
    }
}

async fn handle_pair_connection_inner<P: PairTrustPersistence>(
    conn: Connection,
    manager: Arc<PairWindowManager>,
    persistence: Arc<P>,
    finish_info: PairFinishInfo,
    server_spki: HostId,
    on_commit: Option<PairCommitHook>,
) -> Result<(), PairError> {
    ensure_pair_alpn(&conn)?;
    let client_spki = peer_host_id(&conn)?;
    let (attempt, _pair_slot) = match manager.try_begin_attempt(std::time::Instant::now()) {
        Ok(attempt) => attempt,
        Err(PairWindowError::Closed) => {
            if let Ok((mut send, _recv)) = conn.accept_bi().await {
                send_reject(
                    &mut send,
                    ErrorCode::PairWindowClosed,
                    "pair window is closed",
                    None,
                )
                .await;
            }
            conn.close(0u32.into(), b"pair window closed");
            return Err(PairError::WindowClosed);
        }
        Err(PairWindowError::Busy | PairWindowError::InvalidTtl) => {
            conn.close(0u32.into(), b"pair window error");
            return Err(PairError::WindowClosed);
        }
    };
    conn.set_max_concurrent_uni_streams(0u32.into());
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|_| PairError::Protocol("pair stream not opened".into()))?;
    // 主处理器独占取得首条合法流之后，才监视额外流；guard 覆盖全部早退路径。
    let monitor_conn = conn.clone();
    let _monitor = ExtraStreamMonitor {
        task: tokio::spawn(async move {
            while monitor_conn.accept_bi().await.is_ok() {
                monitor_conn.close(0u32.into(), b"unexpected extra pair stream");
            }
        }),
    };
    let start = match read_pair(&mut recv).await? {
        PairMessage::Start(start) => start,
        _ => return Err(PairError::Protocol("expected pair_start".into())),
    };
    let server_nonce = rand::random::<[u8; 16]>();
    let responder = CpaceAttempt::responder(
        &attempt.code,
        &client_spki,
        &server_spki,
        start.client_nonce,
        server_nonce,
    )
    .map_err(|_| PairError::Protocol("CPace responder failed".into()))?;
    let expires_in_s = manager
        .remaining_seconds(std::time::Instant::now())
        .unwrap_or_else(|| {
            attempt
                .expires_at
                .saturating_duration_since(std::time::Instant::now())
                .as_secs() as u32
        });
    write_pair(
        &mut send,
        &PairMessage::Challenge(PairChallenge {
            server_nonce,
            server_msg: responder.public_message(),
            remaining_attempts: attempt.remaining_attempts,
            expires_in_s,
        }),
    )
    .await?;
    let response = match read_pair(&mut recv).await? {
        PairMessage::Response(response) => response,
        _ => return Err(PairError::Protocol("expected pair_response".into())),
    };
    let isk = responder
        .finish(response.client_msg)
        .map_err(|_| PairError::Protocol("invalid client CPace message".into()))?;
    let context = pair_context(&client_spki, &server_spki, start.client_nonce, server_nonce);
    let expected = client_mac(
        &isk,
        &context,
        &responder.public_message(),
        &response.client_msg,
        response.client_label.as_bytes(),
    );
    if !verify_mac(&response.client_mac, &expected) {
        match manager.fail_attempt(
            attempt.window_id,
            attempt.attempt_id,
            std::time::Instant::now(),
        ) {
            Ok(0) => {
                // 只有真实第 3 次失败才关闭同 window_id 的其它在途连接；
                // 当前连接仍用于发送终止帧。
                if let Some(on_close) = on_commit {
                    on_close(attempt.window_id);
                }
                send_reject(
                    &mut send,
                    ErrorCode::PairLocked,
                    "pair window locked after three failures",
                    Some(0),
                )
                .await;
            }
            Ok(remaining) => {
                send_reject(
                    &mut send,
                    ErrorCode::PinRejected,
                    "pair code or confirmation rejected",
                    Some(remaining),
                )
                .await;
            }
            Err(PairWindowError::Closed) => {
                // 迟到的错误确认可能发生在另一连接已成功提交 / 窗口已关闭之后。
                // 绝不能把 Closed 误当作第 3 次失败去关闭已赢得提交权的连接。
                send_reject(
                    &mut send,
                    ErrorCode::PairWindowClosed,
                    "pair window is already closed",
                    None,
                )
                .await;
            }
            Err(PairWindowError::Busy | PairWindowError::InvalidTtl) => {
                return Err(PairError::WindowClosed);
            }
        }
        conn.close(0u32.into(), b"pair rejected");
        return Err(PairError::ConfirmationFailed);
    }
    let now = std::time::Instant::now();
    if !manager.attempt_is_current(attempt.window_id, attempt.attempt_id, now) {
        conn.close(0u32.into(), b"pair window closed");
        return Err(PairError::WindowClosed);
    }
    // 先停止接受新配对，使其它在途尝试立即失效；随后才原子持久化信任。
    manager
        .complete_attempt(
            attempt.window_id,
            attempt.attempt_id,
            std::time::Instant::now(),
        )
        .map_err(|_| PairError::WindowClosed)?;
    if let Some(on_commit) = on_commit {
        on_commit(attempt.window_id);
    }
    // 提交任务独立于连接等待：外层超时只能取消等待 / pair_finish，不能留下
    // trust.toml 已写而运行时 TrustStore 未刷新的分裂状态。
    let persistence_task = {
        let persistence = persistence.clone();
        let client_label = response.client_label.clone();
        tokio::spawn(async move { persistence.persist(client_spki, &client_label).await })
    };
    persistence_task
        .await
        .map_err(|_| PairError::PersistenceFailed)?
        .map_err(|_| PairError::PersistenceFailed)?;
    let finish = PairMessage::Finish(PairFinish {
        server_mac: server_mac(
            &isk,
            &context,
            &responder.public_message(),
            &response.client_msg,
            response.client_label.as_bytes(),
        ),
        os: finish_info.os,
        hostname: finish_info.hostname,
        listen_addrs: PairListenAddrs::new(finish_info.listen_addrs),
    });
    write_pair(&mut send, &finish).await?;
    send.finish()
        .map_err(|_| PairError::Protocol("pair finish failed".into()))?;
    let _ = send.stopped().await;
    conn.close(0u32.into(), b"pair complete");
    Ok(())
}

/// 创建配对服务端 QUIC 配置。
pub fn pair_quic_server_config(
    identity: &Identity,
    verifier: Arc<PairClientCertVerifier>,
) -> Result<ServerConfig, PairError> {
    let tls = pair_server_tls_config(identity, verifier)
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
        .map_err(|err| PairError::Connect(err.to_string()))?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(VarInt::from_u32(15_000).into()));
    transport.max_concurrent_bidi_streams(1u32.into());
    transport.max_concurrent_uni_streams(0u32.into());
    transport.receive_window((256 * 1024u32).into());
    transport.stream_receive_window((64 * 1024u32).into());
    config.transport_config(Arc::new(transport));
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tls::PairClientCertVerifier;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    #[derive(Default)]
    struct MemoryPersistence {
        clients: Mutex<Vec<(HostId, String)>>,
        fail: bool,
    }

    impl PairTrustPersistence for MemoryPersistence {
        fn persist<'a>(
            &'a self,
            client_spki_sha256: HostId,
            client_label: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), PairError>> + Send + 'a>> {
            Box::pin(async move {
                if self.fail {
                    return Err(PairError::PersistenceFailed);
                }
                self.clients
                    .lock()
                    .unwrap()
                    .push((client_spki_sha256, client_label.to_owned()));
                Ok(())
            })
        }
    }

    struct SlowPersistence {
        disk: Mutex<std::collections::HashSet<HostId>>,
        memory: crate::tls::TrustStore,
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    impl Default for SlowPersistence {
        fn default() -> Self {
            Self {
                disk: Mutex::new(std::collections::HashSet::new()),
                memory: crate::tls::TrustStore::new([]),
                started: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            }
        }
    }

    impl PairTrustPersistence for SlowPersistence {
        fn persist<'a>(
            &'a self,
            client_spki_sha256: HostId,
            _client_label: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), PairError>> + Send + 'a>> {
            Box::pin(async move {
                self.started.notify_one();
                self.release.notified().await;
                self.disk.lock().unwrap().insert(client_spki_sha256);
                self.memory.insert(client_spki_sha256);
                Ok(())
            })
        }
    }

    async fn server_once(
        server_identity: Identity,
        manager: Arc<PairWindowManager>,
        persistence: Arc<MemoryPersistence>,
    ) -> (SocketAddr, tokio::task::JoinHandle<Result<(), PairError>>) {
        let verifier = Arc::new(PairClientCertVerifier::new(ring_provider()));
        let config = pair_quic_server_config(&server_identity, verifier).unwrap();
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let incoming = endpoint.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            handle_pair_connection(
                conn,
                manager,
                persistence,
                PairFinishInfo {
                    os: PairOs::Macos,
                    hostname: "test-mac".into(),
                    listen_addrs: vec![addr.to_string()],
                },
                server_identity.host_id(),
                None,
            )
            .await
        });
        (addr, task)
    }

    fn options(addr: SocketAddr, identity: &Identity, code: &PairCode) -> PairClientOptions {
        PairClientOptions {
            addr,
            bind: None,
            identity: identity.clone(),
            spki_prefix: identity.host_id().as_bytes()[..8].try_into().unwrap(),
            code: code.clone(),
            client_label: "Windows".into(),
            timeout: Duration::from_secs(3),
        }
    }

    #[tokio::test]
    async fn timed_out_pair_wait_does_not_cancel_trust_commit() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(SlowPersistence::default());
        let verifier = Arc::new(PairClientCertVerifier::new(ring_provider()));
        let config = pair_quic_server_config(&server_identity, verifier).unwrap();
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        let server_host = server_identity.host_id();
        let server_persistence = persistence.clone();
        let server = tokio::spawn(async move {
            let conn = endpoint.accept().await.unwrap().await.unwrap();
            tokio::time::timeout(
                Duration::from_millis(80),
                handle_pair_connection_inner(
                    conn,
                    manager,
                    server_persistence,
                    PairFinishInfo {
                        os: PairOs::Macos,
                        hostname: "test-mac".into(),
                        listen_addrs: vec![addr.to_string()],
                    },
                    server_host,
                    None,
                ),
            )
            .await
        });
        let mut opts = options(addr, &client_identity, &opened.code);
        opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let client = tokio::spawn(run_pair_client(opts));
        tokio::time::timeout(Duration::from_secs(2), persistence.started.notified())
            .await
            .unwrap();
        let server_result: Result<Result<(), PairError>, tokio::time::error::Elapsed> =
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        assert!(server_result.is_err(), "{server_result:?}");
        persistence.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if persistence
                    .disk
                    .lock()
                    .unwrap()
                    .contains(&client_identity.host_id())
                    && persistence.memory.contains(&client_identity.host_id())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        client.abort();
        let _ = client.await;
    }

    #[tokio::test]
    async fn pair_client_server_roundtrip_persists_authenticated_identity() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(MemoryPersistence::default());
        let (addr, server) = server_once(
            server_identity.clone(),
            manager.clone(),
            persistence.clone(),
        )
        .await;
        // 客户端期望的 SPKI 必须来自服务端身份。
        let mut opts = options(addr, &client_identity, &opened.code);
        opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let finish = run_pair_client(opts).await.unwrap();
        assert_eq!(finish.os, PairOs::Macos);
        assert_eq!(finish.hostname, "test-mac");
        server.await.unwrap().unwrap();
        assert_eq!(
            persistence.clients.lock().unwrap().as_slice(),
            &[(client_identity.host_id(), "Windows".into())]
        );
        assert!(manager.begin_attempt(Instant::now()).is_err());
    }

    #[tokio::test]
    async fn late_failed_confirmation_does_not_recommit_or_close_successful_peer() {
        let server_identity = Identity::generate().unwrap();
        let client_a = Identity::generate().unwrap();
        let client_b = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(MemoryPersistence::default());
        let verifier = Arc::new(PairClientCertVerifier::new(ring_provider()));
        let config = pair_quic_server_config(&server_identity, verifier).unwrap();
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        let server_host = server_identity.host_id();
        let commits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_commits = commits.clone();
        let server = tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..2 {
                let conn = endpoint.accept().await.unwrap().await.unwrap();
                let manager = manager.clone();
                let persistence = persistence.clone();
                let commits = server_commits.clone();
                tasks.push(tokio::spawn(async move {
                    let on_commit: PairCommitHook = Arc::new(move |_| {
                        commits.fetch_add(1, Ordering::Relaxed);
                    });
                    let _ = handle_pair_connection(
                        conn,
                        manager,
                        persistence,
                        PairFinishInfo {
                            os: PairOs::Macos,
                            hostname: "test-mac".into(),
                            listen_addrs: vec![addr.to_string()],
                        },
                        server_host,
                        Some(on_commit),
                    )
                    .await;
                }));
            }
            for task in tasks {
                let _ = task.await;
            }
        });

        let mut a_opts = options(addr, &client_a, &opened.code);
        a_opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let mut b_opts = options(addr, &client_b, &opened.code);
        b_opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let (b_conn, _b_endpoint, _b_identity) = connect_pair(&b_opts).await.unwrap();
        let (mut b_send, mut b_recv) = b_conn.open_bi().await.unwrap();
        write_pair(
            &mut b_send,
            &PairMessage::Start(PairStart {
                client_nonce: [0x31; 16],
            }),
        )
        .await
        .unwrap();
        let PairMessage::Challenge(challenge) = read_pair(&mut b_recv).await.unwrap() else {
            panic!("expected pair_challenge");
        };

        let finish = run_pair_client(a_opts).await.unwrap();
        assert_eq!(finish.os, PairOs::Macos);
        assert_eq!(commits.load(Ordering::Relaxed), 1);

        let initiator = CpaceAttempt::initiator(
            &opened.code,
            &client_b.host_id(),
            &server_identity.host_id(),
            [0x31; 16],
            challenge.server_nonce,
            challenge.server_msg,
        )
        .unwrap();
        write_pair(
            &mut b_send,
            &PairMessage::Response(PairResponse {
                client_msg: initiator.public_message(),
                client_mac: [0xaa; 32],
                client_label: "Windows".into(),
            }),
        )
        .await
        .unwrap();
        match read_pair(&mut b_recv).await.unwrap() {
            PairMessage::Reject(reject) => {
                assert_eq!(reject.code, ErrorCode::PairWindowClosed);
            }
            other => panic!("unexpected late response: {other:?}"),
        }
        assert_eq!(commits.load(Ordering::Relaxed), 1);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn third_failure_closes_only_other_connections_in_same_window() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(MemoryPersistence::default());
        let verifier = Arc::new(PairClientCertVerifier::new(ring_provider()));
        let config = pair_quic_server_config(&server_identity, verifier).unwrap();
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        let server_host = server_identity.host_id();
        let registry = Arc::new(Mutex::new(std::collections::HashMap::<
            u64,
            (u64, Connection),
        >::new()));
        let next_id = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let server_registry = registry.clone();
        let server_next = next_id.clone();
        let server_manager = manager.clone();
        let server_persistence = persistence.clone();
        let server = tokio::spawn(async move {
            for _ in 0..5 {
                let conn = endpoint.accept().await.unwrap().await.unwrap();
                let id = server_next.fetch_add(1, Ordering::Relaxed);
                let window = server_manager.current_window_id().unwrap_or(0);
                server_registry
                    .lock()
                    .unwrap()
                    .insert(id, (window, conn.clone()));
                let hook_registry = server_registry.clone();
                let on_commit: PairCommitHook = Arc::new(move |window_id| {
                    let mut state = hook_registry.lock().unwrap();
                    if let Some((window, _)) = state.get_mut(&id) {
                        *window = window_id;
                    }
                    let close = state
                        .iter()
                        .filter(|(other_id, (window, _))| *window == window_id && **other_id != id)
                        .map(|(_, (_, conn))| conn.clone())
                        .collect::<Vec<_>>();
                    drop(state);
                    for conn in close {
                        conn.close(0u32.into(), b"pair window locked");
                    }
                });
                let manager = server_manager.clone();
                let persistence = server_persistence.clone();
                let registry = server_registry.clone();
                tokio::spawn(async move {
                    let _ = handle_pair_connection(
                        conn,
                        manager,
                        persistence,
                        PairFinishInfo {
                            os: PairOs::Macos,
                            hostname: "test-mac".into(),
                            listen_addrs: vec![addr.to_string()],
                        },
                        server_host,
                        Some(on_commit),
                    )
                    .await;
                    registry.lock().unwrap().remove(&id);
                });
            }
        });
        let mut base = options(addr, &client_identity, &opened.code);
        base.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let wrong = PairCode::normalize("22222222").unwrap();
        for _ in 0..2 {
            let mut opts = base.clone();
            opts.code = wrong.clone();
            assert!(matches!(
                run_pair_client(opts).await,
                Err(PairError::Rejected { .. })
            ));
        }

        let (stalled, _stalled_endpoint, _server_id) = connect_pair(&base).await.unwrap();
        let (mut send, mut recv) = stalled.open_bi().await.unwrap();
        write_pair(
            &mut send,
            &PairMessage::Start(PairStart {
                client_nonce: [9; 16],
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            read_pair(&mut recv).await.unwrap(),
            PairMessage::Challenge(_)
        ));
        let stalled_for_close = stalled.clone();
        let stalled_closed = tokio::spawn(async move { stalled_for_close.closed().await });

        let mut third = base;
        third.code = wrong;
        assert!(matches!(
            run_pair_client(third).await,
            Err(PairError::Rejected {
                code: ErrorCode::PairLocked,
                remaining_attempts: Some(0),
                ..
            })
        ));
        tokio::time::timeout(Duration::from_secs(1), stalled_closed)
            .await
            .unwrap()
            .unwrap();

        let reopened = manager.open(10, Instant::now()).unwrap();
        let mut fresh = options(addr, &client_identity, &reopened.code);
        fresh.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        run_pair_client(fresh).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn wrong_code_three_times_locks_window() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let wrong = PairCode::normalize("22222222").unwrap();
        for (index, remaining) in [2u8, 1, 0].into_iter().enumerate() {
            let persistence = Arc::new(MemoryPersistence::default());
            let (addr, server) = server_once(
                server_identity.clone(),
                manager.clone(),
                persistence.clone(),
            )
            .await;
            let mut opts = options(addr, &client_identity, &wrong);
            opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
                .try_into()
                .unwrap();
            let error = run_pair_client(opts).await.unwrap_err();
            match error {
                PairError::Rejected {
                    code,
                    remaining_attempts,
                    ..
                } => {
                    assert_eq!(
                        code,
                        if index == 2 {
                            ErrorCode::PairLocked
                        } else {
                            ErrorCode::PinRejected
                        }
                    );
                    assert_eq!(remaining_attempts, Some(remaining));
                }
                other => panic!("unexpected error: {other:?}"),
            }
            server.await.unwrap().unwrap_err();
            assert!(persistence.clients.lock().unwrap().is_empty());
        }
        assert!(manager.begin_attempt(Instant::now()).is_err());
        // 新窗口生成新配对码并重置次数。
        let reopened = manager.open(10, Instant::now()).unwrap();
        assert_ne!(reopened.code, opened.code);
    }

    #[tokio::test]
    async fn extra_pair_stream_is_rejected_after_first_stream_is_claimed() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(MemoryPersistence::default());
        let (addr, server) = server_once(server_identity.clone(), manager, persistence).await;
        let mut opts = options(addr, &client_identity, &opened.code);
        opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let (conn, _server, _endpoint) = connect_pair(&opts).await.unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_pair(
            &mut send,
            &PairMessage::Start(PairStart {
                client_nonce: [7; 16],
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            read_pair(&mut recv).await.unwrap(),
            PairMessage::Challenge(_)
        ));
        assert!(
            tokio::time::timeout(Duration::from_secs(1), conn.open_bi())
                .await
                .is_err()
        );
        conn.close(0u32.into(), b"test extra stream rejected");
        let _ = server.await;
    }

    #[tokio::test]
    async fn closed_window_stalled_pair_connection_is_bounded_and_closed() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let persistence = Arc::new(MemoryPersistence::default());
        let verifier = Arc::new(PairClientCertVerifier::new(ring_provider()));
        let config = pair_quic_server_config(&server_identity, verifier).unwrap();
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        let server_host = server_identity.host_id();
        let server = tokio::spawn(async move {
            let incoming = endpoint.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            handle_pair_connection(
                conn,
                manager,
                persistence,
                PairFinishInfo {
                    os: PairOs::Macos,
                    hostname: "test-mac".into(),
                    listen_addrs: vec![addr.to_string()],
                },
                server_host,
                None,
            )
            .await
        });
        let mut opts = options(
            addr,
            &client_identity,
            &PairCode::normalize("ABCDEFGH").unwrap(),
        );
        opts.spki_prefix = server_identity.host_id().as_bytes()[..8]
            .try_into()
            .unwrap();
        let (_conn, _server, _endpoint) = connect_pair(&opts).await.unwrap();
        let started = Instant::now();
        let error = tokio::time::timeout(Duration::from_secs(4), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(matches!(error, PairError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn refused_candidate_is_transport_error_not_pinned_mismatch() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        drop(socket);
        let identity = Identity::generate().unwrap();
        let opts = options(addr, &identity, &PairCode::normalize("ABCDEFGH").unwrap());
        let error = run_pair_client(opts).await.unwrap_err();
        assert!(
            matches!(error, PairError::Connect(_) | PairError::Timeout),
            "unexpected error: {error:?}"
        );
    }

    #[tokio::test]
    async fn wrong_spki_prefix_is_rejected_before_pair_start() {
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let manager = Arc::new(PairWindowManager::default());
        let opened = manager.open(10, Instant::now()).unwrap();
        let persistence = Arc::new(MemoryPersistence::default());
        let (addr, server) = server_once(
            server_identity.clone(),
            manager.clone(),
            persistence.clone(),
        )
        .await;
        let mut opts = options(addr, &client_identity, &opened.code);
        opts.spki_prefix = [0xaa; 8];
        assert!(matches!(
            run_pair_client(opts).await,
            Err(PairError::PinnedKeyMismatch)
        ));
        let _ = server.await;
        assert!(persistence.clients.lock().unwrap().is_empty());
    }
}
