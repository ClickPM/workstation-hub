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
    let conn = connecting.await.map_err(|_| PairError::PinnedKeyMismatch)?;
    ensure_pair_alpn(&conn)?;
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
pub async fn handle_pair_connection<P: PairTrustPersistence>(
    conn: Connection,
    manager: Arc<PairWindowManager>,
    persistence: Arc<P>,
    finish_info: PairFinishInfo,
    server_spki: HostId,
) -> Result<(), PairError> {
    ensure_pair_alpn(&conn)?;
    let client_spki = peer_host_id(&conn)?;
    let attempt = match manager.begin_attempt(std::time::Instant::now()) {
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
    let monitor = conn.clone();
    tokio::spawn(async move {
        while monitor.accept_bi().await.is_ok() {
            monitor.close(0u32.into(), b"unexpected extra pair stream");
        }
    });
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|_| PairError::Protocol("pair stream not opened".into()))?;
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
        let remaining = manager
            .fail_attempt(
                attempt.window_id,
                attempt.attempt_id,
                std::time::Instant::now(),
            )
            .unwrap_or(0);
        if remaining == 0 {
            send_reject(
                &mut send,
                ErrorCode::PairLocked,
                "pair window locked after three failures",
                Some(0),
            )
            .await;
        } else {
            send_reject(
                &mut send,
                ErrorCode::PinRejected,
                "pair code or confirmation rejected",
                Some(remaining),
            )
            .await;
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
    persistence
        .persist(client_spki, &response.client_label)
        .await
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
