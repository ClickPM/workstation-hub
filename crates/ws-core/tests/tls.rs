mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use support::*;
use ws_core::client::{ConnectError, ConnectOptions, connect_control, connect_data};
use ws_core::identity::Identity;
use ws_core::server::serve;
use ws_core::tls::TrustStore;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::Capability;
use ws_proto::wire::rpc::{HostInfoParams, RpcCall};

fn ids() -> (Identity, Identity) {
    (Identity::generate().unwrap(), Identity::generate().unwrap())
}

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

async fn start(
    server: Identity,
    client: Identity,
) -> (ws_core::server::ServerHandle, Arc<TestHandler>) {
    let handler = Arc::new(TestHandler::default());
    let cfg = server_config(vec![loopback()], server, client.host_id());
    let handle = serve(cfg, handler.clone()).await.unwrap();
    (handle, handler)
}

#[tokio::test]
async fn handshake_ok_mutual_pins() {
    let (server_id, client_id) = ids();
    let (server, handler) = start(server_id.clone(), client_id.clone()).await;
    let addr = server.local_addrs()[0];
    let mut opts = ConnectOptions::new(addr, client_id, server_id.host_id());
    opts.capabilities = vec![Capability::Ddc];
    let client = connect_control(opts).await.unwrap();
    assert_eq!(client.peer(), server_id.host_id());
    assert_eq!(
        client.server_hello().api_revision,
        ws_proto::version::API_REVISION
    );
    client
        .call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
        .await
        .unwrap();
    wait_until(|| handler.connected.load(std::sync::atomic::Ordering::Relaxed) == 1).await;
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_server_spki_mismatch() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id, client_id.clone()).await;
    let wrong = Identity::generate().unwrap();
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        wrong.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(err, ConnectError::PinnedKeyMismatch { .. }));
    assert_eq!(err.code(), ErrorCode::PinnedKeyMismatch);
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_expired_server_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let server_id = server_id
        .with_validity(
            now - Duration::from_secs(7200),
            now - Duration::from_secs(3600),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::CertExpired | ConnectError::Io(_)
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_not_yet_valid_server_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let server_id = server_id
        .with_validity(
            now + Duration::from_secs(3600),
            now + Duration::from_secs(7200),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::CertNotYetValid | ConnectError::Io(_)
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn server_rejects_unknown_client_spki() {
    let (server_id, trusted_client) = ids();
    let unknown = Identity::generate().unwrap();
    let (server, handler) = start(server_id.clone(), trusted_client).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        unknown,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        handler.connected.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(server.stats().handshakes_rejected > 0);
    server.shutdown().await;
}

#[tokio::test]
async fn trust_remove_rejects_new_connections() {
    let (server_id, client_id) = ids();
    let trust = TrustStore::new([client_id.host_id()]);
    let handler = Arc::new(TestHandler::default());
    let cfg = ws_core::server::ServerConfig {
        listen: vec![loopback()],
        identity: server_id.clone(),
        trust: trust.clone(),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let server = serve(cfg, handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let c1 = connect_control(ConnectOptions::new(
        addr,
        client_id.clone(),
        server_id.host_id(),
    ))
    .await
    .unwrap();
    assert!(trust.remove(&client_id.host_id()));
    let err = connect_control(ConnectOptions::new(
        addr,
        client_id.clone(),
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    assert!(
        c1.call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
            .await
            .is_ok()
    );
    server.disconnect_peer(&client_id.host_id());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        c1.call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
            .await
            .is_err()
    );
    server.shutdown().await;
}

#[tokio::test]
async fn data_alpn_authenticated() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let conn = connect_data(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap();
    assert_eq!(conn.remote_address(), server.local_addrs()[0]);
    server.shutdown().await;
}

#[tokio::test]
async fn serve_rejects_unspecified_listen() {
    let (server_id, client_id) = ids();
    let cfg = server_config(
        vec![SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))],
        server_id,
        client_id.host_id(),
    );
    assert!(serve(cfg, Arc::new(TestHandler::default())).await.is_err());
}

#[tokio::test]
async fn client_rejects_server_key_swap() {
    let (server_id, client_id) = ids();
    let pinned = Identity::generate().unwrap();
    // 服务端换了密钥，但客户端仍钉原 host_id。
    let (server, _) = start(server_id, client_id.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        pinned.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(err, ConnectError::PinnedKeyMismatch { .. }));
    assert_eq!(err.code(), ErrorCode::PinnedKeyMismatch);
    server.shutdown().await;
}

#[tokio::test]
async fn server_rejects_client_key_swap() {
    let (server_id, client_id) = ids();
    let swapped = Identity::generate().unwrap();
    let (server, _) = start(server_id.clone(), client_id).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        swapped,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    assert!(server.stats().handshakes_rejected > 0);
    server.shutdown().await;
}

#[tokio::test]
async fn server_rejects_expired_client_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let expired = client_id
        .with_validity(
            now - Duration::from_secs(7200),
            now - Duration::from_secs(3600),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), expired.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        expired,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn server_rejects_not_yet_valid_client_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let future = client_id
        .with_validity(
            now + Duration::from_secs(3600),
            now + Duration::from_secs(7200),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), future.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        future,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn untrusted_control_is_closed_before_hello() {
    // 服务端信任库不含本机 SPKI：TLS 真实性校验通过后，必须在读取 Hello 前立即断开。
    let (server_id, client_id) = ids();
    let other = Identity::generate().unwrap();
    let handler = Arc::new(TestHandler::default());
    let cfg = ws_core::server::ServerConfig {
        listen: vec![loopback()],
        identity: server_id.clone(),
        trust: TrustStore::new([other.host_id()]),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let server = ws_core::server::serve(cfg, handler.clone()).await.unwrap();
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConnectError::PeerRejectedCertificate | ConnectError::Io(_) | ConnectError::Protocol(_)
        ),
        "untrusted control connection must be rejected, got {err:?}"
    );
    assert_eq!(
        handler.connected.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(
        handler
            .executions
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    server.shutdown().await;
}

#[tokio::test]
async fn version_incompatible_hello_reject() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let mut opts = ConnectOptions::new(server.local_addrs()[0], client_id, server_id.host_id());
    opts.revision = ws_proto::version::RevisionRange {
        api_revision: 99,
        api_min_revision: 99,
    };
    let err = connect_control(opts).await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::VersionIncompatible);
    match err {
        ConnectError::VersionIncompatible { message } => {
            assert!(
                message.contains("升级"),
                "message missing upgrade hint: {message}"
            );
            assert!(message.contains('['), "message missing ranges: {message}");
        }
        other => panic!("expected VersionIncompatible, got {other:?}"),
    }
    server.shutdown().await;
}

#[tokio::test]
async fn unknown_alpn_rejected() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let opts = ConnectOptions::new(server.local_addrs()[0], client_id, server_id.host_id());
    let r = ws_core::client::connect_quic(&opts, b"ws/unknown").await;
    assert!(r.is_err(), "unknown alpn must fail");
    let err = r.err().unwrap();
    assert!(matches!(
        err,
        ConnectError::Io(_)
            | ConnectError::Tls(_)
            | ConnectError::Timeout
            | ConnectError::PeerRejectedCertificate
    ));
    server.shutdown().await;
}

#[test]
fn asserting_verifier_would_accept_key_swap() {
    // 换密钥语义：钉 a 的校验器收到 b 的证书必须拒绝并记录失败；改钉 b 后同一张证书被接受。
    use rustls::client::danger::ServerCertVerifier;
    use ws_core::tls::PinnedServerVerifier;
    let provider: std::sync::Arc<rustls::crypto::CryptoProvider> =
        rustls::crypto::ring::default_provider().into();
    let (a, _) = ids();
    let b = Identity::generate().unwrap();
    let verifier = PinnedServerVerifier::new(a.host_id(), provider.clone());
    let cert = b.certificate_der();
    let out = verifier.verify_server_cert(
        &rustls::pki_types::CertificateDer::from(cert.to_vec()),
        &[],
        &rustls::pki_types::ServerName::try_from("localhost").unwrap(),
        &[],
        rustls::pki_types::UnixTime::now(),
    );
    assert!(out.is_err(), "key swap must be rejected");
    assert!(verifier.last_failure().is_some());
    let verifier2 = PinnedServerVerifier::new(b.host_id(), provider);
    let out2 = verifier2.verify_server_cert(
        &rustls::pki_types::CertificateDer::from(cert.to_vec()),
        &[],
        &rustls::pki_types::ServerName::try_from("localhost").unwrap(),
        &[],
        rustls::pki_types::UnixTime::now(),
    );
    assert!(out2.is_ok(), "pinned key must be accepted: {out2:?}");
}

#[test]
fn verifiers_reject_tls12_signatures() {
    use rustls::client::danger::ServerCertVerifier;
    use ws_core::tls::PinnedServerVerifier;
    let (a, _) = ids();
    let verifier =
        PinnedServerVerifier::new(a.host_id(), rustls::crypto::ring::default_provider().into());
    // TLS 1.3 only：支持签名方案不得包含 TLS1.2 专用方案。
    let schemes = verifier.supported_verify_schemes();
    assert!(schemes.contains(&rustls::SignatureScheme::ED25519));
    for scheme in schemes {
        assert!(
            !matches!(
                scheme,
                rustls::SignatureScheme::RSA_PKCS1_SHA256
                    | rustls::SignatureScheme::RSA_PKCS1_SHA384
                    | rustls::SignatureScheme::RSA_PKCS1_SHA512
                    | rustls::SignatureScheme::ECDSA_NISTP256_SHA256
                    | rustls::SignatureScheme::ECDSA_NISTP384_SHA384
            ),
            "tls1.2-era scheme {scheme:?} must not be advertised"
        );
    }
}

#[test]
fn client_verifier_mismatch_is_pinned_key_mismatch() {
    use rustls::client::danger::ServerCertVerifier;
    use ws_core::tls::PinnedServerVerifier;
    let (a, _) = ids();
    let b = Identity::generate().unwrap();
    let verifier =
        PinnedServerVerifier::new(a.host_id(), rustls::crypto::ring::default_provider().into());
    let out = verifier.verify_server_cert(
        &rustls::pki_types::CertificateDer::from(b.certificate_der().to_vec()),
        &[],
        &rustls::pki_types::ServerName::try_from("localhost").unwrap(),
        &[],
        rustls::pki_types::UnixTime::now(),
    );
    let msg = format!("{:?}", out.unwrap_err());
    assert!(
        msg.contains("PinnedKeyMismatch") || msg.contains("mismatch"),
        "unexpected error: {msg}"
    );
}

// ---- TLS 1.2 真实内存握手负例 ----

/// 在 ClientConnection 与 ServerConnection 之间搬字节，返回双方的首个错误。
fn pump_handshake(
    client: &mut rustls::ClientConnection,
    server: &mut rustls::ServerConnection,
) -> Result<(), rustls::Error> {
    for _ in 0..200 {
        // client -> server
        let mut buf = Vec::new();
        while client.wants_write() {
            match client.write_tls(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(rustls::Error::General(format!("client write: {e}"))),
            }
        }
        if !buf.is_empty() {
            let mut slice = buf.as_slice();
            if server.read_tls(&mut slice).is_err() {
                return Err(rustls::Error::General("server read".into()));
            }
            server.process_new_packets()?;
        }
        // server -> client
        let mut buf = Vec::new();
        while server.wants_write() {
            match server.write_tls(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(rustls::Error::General(format!("server write: {e}"))),
            }
        }
        if !buf.is_empty() {
            let mut slice = buf.as_slice();
            if client.read_tls(&mut slice).is_err() {
                return Err(rustls::Error::General("client read".into()));
            }
            client.process_new_packets()?;
        }
        if !client.is_handshaking() && !server.is_handshaking() {
            return Ok(());
        }
    }
    Err(rustls::Error::General("handshake did not complete".into()))
}

fn tls12_server_config(id: &Identity) -> rustls::ServerConfig {
    rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(id.certificate_chain(), id.private_key_der())
        .unwrap()
}

fn tls12_client_config(id: &Identity) -> rustls::ClientConfig {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    #[derive(Debug)]
    struct Any;
    impl ServerCertVerifier for Any {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            vec![rustls::SignatureScheme::ED25519]
        }
    }
    rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Any))
        .with_client_auth_cert(id.certificate_chain(), id.private_key_der())
        .unwrap()
}

#[test]
fn tls12_rejected_client_side() {
    // 我方 client（TLS1.3 only）对 TLS1.2-only 对端：握手必须失败。
    let (server_id, client_id) = ids();
    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        server_id.host_id(),
        rustls::crypto::ring::default_provider().into(),
    ));
    let cfg = ws_core::tls::client_tls_config(&client_id, verifier, b"ws/test").unwrap();
    let mut client = rustls::ClientConnection::new(
        Arc::new(cfg),
        rustls::pki_types::ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let mut server =
        rustls::ServerConnection::new(Arc::new(tls12_server_config(&server_id))).unwrap();
    let out = pump_handshake(&mut client, &mut server);
    assert!(
        out.is_err(),
        "TLS1.2-only peer must not complete handshake with TLS1.3-only client"
    );
}

#[test]
fn tls12_rejected_server_side() {
    // 我方 server（TLS1.3 only）被 TLS1.2-only client 连接：握手必须失败。
    let (server_id, client_id) = ids();
    let cfg = ws_core::tls::server_tls_config(&server_id, TrustStore::new([client_id.host_id()]))
        .unwrap();
    let mut server = rustls::ServerConnection::new(Arc::new(cfg)).unwrap();
    let mut client = rustls::ClientConnection::new(
        Arc::new(tls12_client_config(&client_id)),
        rustls::pki_types::ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let out = pump_handshake(&mut client, &mut server);
    assert!(
        out.is_err(),
        "TLS1.2-only client must not complete handshake with TLS1.3-only server"
    );
}

#[test]
fn server_verifier_mismatch_is_pinned_key_mismatch() {
    use rustls::server::danger::ClientCertVerifier;
    let (a, _) = ids();
    let b = Identity::generate().unwrap();
    let verifier = ws_core::tls::PinnedClientVerifier::new(
        TrustStore::new([a.host_id()]),
        rustls::crypto::ring::default_provider().into(),
    );
    let out = verifier.verify_client_cert(
        &rustls::pki_types::CertificateDer::from(b.certificate_der().to_vec()),
        &[],
        rustls::pki_types::UnixTime::now(),
    );
    let msg = format!("{:?}", out.unwrap_err());
    assert!(
        msg.contains("PinnedKeyMismatch") || msg.contains("mismatch"),
        "unexpected error: {msg}"
    );
}

// ---- #21 TLS1.3 签名失败负例：锚定证书通过、握手签名错误 ----

fn any_cert_verifier() -> Arc<dyn rustls::client::danger::ServerCertVerifier> {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    #[derive(Debug)]
    struct Any;
    impl ServerCertVerifier for Any {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            vec![rustls::SignatureScheme::ED25519]
        }
    }
    Arc::new(Any)
}

#[derive(Debug)]
struct FixedServerResolver {
    key: Arc<rustls::sign::CertifiedKey>,
}
impl rustls::server::ResolvesServerCert for FixedServerResolver {
    fn resolve(
        &self,
        _: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.key.clone())
    }
}

#[derive(Debug)]
struct FixedClientResolver {
    key: Arc<rustls::sign::CertifiedKey>,
}
impl rustls::client::ResolvesClientCert for FixedClientResolver {
    fn resolve(
        &self,
        _: &[&[u8]],
        _: &[rustls::SignatureScheme],
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.key.clone())
    }
    fn has_certs(&self) -> bool {
        true
    }
}

/// 出示 `cert_id` 的证书、却用 `key_id` 的私钥签名的 TLS1.3 服务端配置。
fn swapped_key_server_config(cert_id: &Identity, key_id: &Identity) -> rustls::ServerConfig {
    let signing =
        rustls::crypto::ring::sign::any_supported_type(&key_id.private_key_der()).unwrap();
    let certified = rustls::sign::CertifiedKey::new(cert_id.certificate_chain(), signing);
    rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(FixedServerResolver {
            key: Arc::new(certified),
        }))
}

/// 出示 `cert_id` 的证书、却用 `key_id` 的私钥签名的 TLS1.3 客户端配置（不验服务端）。
fn swapped_key_client_config(cert_id: &Identity, key_id: &Identity) -> rustls::ClientConfig {
    let signing =
        rustls::crypto::ring::sign::any_supported_type(&key_id.private_key_der()).unwrap();
    let certified = rustls::sign::CertifiedKey::new(cert_id.certificate_chain(), signing);
    rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(any_cert_verifier())
        .with_client_cert_resolver(Arc::new(FixedClientResolver {
            key: Arc::new(certified),
        }))
}

fn connect_pair(
    client_cfg: rustls::ClientConfig,
    server_cfg: rustls::ServerConfig,
) -> (rustls::ClientConnection, rustls::ServerConnection) {
    let client = rustls::ClientConnection::new(
        Arc::new(client_cfg),
        rustls::pki_types::ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let server = rustls::ServerConnection::new(Arc::new(server_cfg)).unwrap();
    (client, server)
}

/// 证书校验委托生产校验器、但 verify_tls13_signature 直接断言通过的包装。
#[derive(Debug)]
struct AssertingServerSigVerifier {
    inner: Arc<ws_core::tls::PinnedServerVerifier>,
}
impl rustls::client::danger::ServerCertVerifier for AssertingServerSigVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("tls12".into()))
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![rustls::SignatureScheme::ED25519]
    }
}

#[derive(Debug)]
struct AssertingClientSigVerifier {
    inner: ws_core::tls::PinnedClientVerifier,
}
impl rustls::server::danger::ClientCertVerifier for AssertingClientSigVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }
    fn client_auth_mandatory(&self) -> bool {
        true
    }
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        self.inner
            .verify_client_cert(end_entity, intermediates, now)
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("tls12".into()))
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![rustls::SignatureScheme::ED25519]
    }
}

fn server_config_with_client_verifier(
    verifier: Arc<dyn rustls::server::danger::ClientCertVerifier>,
) -> rustls::ServerConfig {
    let id = Identity::generate().unwrap();
    rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(id.certificate_chain(), id.private_key_der())
        .unwrap()
}

#[test]
fn tls13_signature_failure_rejected_client_side() {
    let (server_id, client_id) = ids();
    let other = Identity::generate().unwrap();
    let verifier = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        server_id.host_id(),
        rustls::crypto::ring::default_provider().into(),
    ));
    let client_cfg =
        ws_core::tls::client_tls_config(&client_id, verifier.clone(), b"ws/test").unwrap();
    let server_cfg = swapped_key_server_config(&server_id, &other);
    let (mut client, mut server) = connect_pair(client_cfg, server_cfg);
    let out = pump_handshake(&mut client, &mut server);
    let msg = format!("{out:?}");
    assert!(
        out.is_err(),
        "swapped-key server must not complete handshake"
    );
    assert!(
        !msg.contains("PinnedKeyMismatch") && !msg.contains("mismatch"),
        "failure must be a signature error, not pin mismatch: {msg}"
    );
    assert!(
        msg.contains("InvalidCertificate(BadSignature)"),
        "must be the TLS1.3 signature failure, got: {msg}"
    );
    // 钉检查已通过（证书就是锚定的那张），失败发生在签名验证。
    assert!(verifier.last_failure().is_none());
}

#[test]
fn tls13_signature_failure_accepted_when_signature_check_asserted_client_side() {
    // 灵敏度：同样的换钥签名，若 verify_tls13_signature 退化为断言通过，握手会成功。
    let (server_id, client_id) = ids();
    let other = Identity::generate().unwrap();
    let inner = Arc::new(ws_core::tls::PinnedServerVerifier::new(
        server_id.host_id(),
        rustls::crypto::ring::default_provider().into(),
    ));
    let verifier = Arc::new(AssertingServerSigVerifier { inner });
    // 与生产 client_tls_config 相同的 TLS1.3-only 客户端配置，只换校验器。
    let base = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(verifier)
    .with_client_auth_cert(client_id.certificate_chain(), client_id.private_key_der())
    .unwrap();
    let (mut client, mut server) =
        connect_pair(base, swapped_key_server_config(&server_id, &other));
    let out = pump_handshake(&mut client, &mut server);
    assert!(out.is_ok(), "asserting verifier must accept: {out:?}");
}

#[test]
fn tls13_signature_failure_rejected_server_side() {
    let (server_id, client_id) = ids();
    let other = Identity::generate().unwrap();
    let server_cfg =
        ws_core::tls::server_tls_config(&server_id, TrustStore::new([client_id.host_id()]))
            .unwrap();
    let client_cfg = swapped_key_client_config(&client_id, &other);
    let (mut client, mut server) = connect_pair(client_cfg, server_cfg);
    let out = pump_handshake(&mut client, &mut server);
    let msg = format!("{out:?}");
    assert!(
        out.is_err(),
        "swapped-key client must not complete handshake"
    );
    assert!(
        !msg.contains("PinnedKeyMismatch") && !msg.contains("mismatch"),
        "failure must be a signature error, not pin mismatch: {msg}"
    );
    assert!(
        msg.contains("InvalidCertificate(BadSignature)"),
        "must be the TLS1.3 signature failure, got: {msg}"
    );
}

#[test]
fn tls13_signature_failure_accepted_when_signature_check_asserted_server_side() {
    let (server_id, client_id) = ids();
    let other = Identity::generate().unwrap();
    let inner = ws_core::tls::PinnedClientVerifier::new(
        TrustStore::new([client_id.host_id()]),
        rustls::crypto::ring::default_provider().into(),
    );
    let verifier: Arc<dyn rustls::server::danger::ClientCertVerifier> =
        Arc::new(AssertingClientSigVerifier { inner });
    let server_cfg = server_config_with_client_verifier(verifier);
    let (mut client, mut server) =
        connect_pair(swapped_key_client_config(&client_id, &other), server_cfg);
    let out = pump_handshake(&mut client, &mut server);
    assert!(out.is_ok(), "asserting verifier must accept: {out:?}");
    let _ = server_id;
}
