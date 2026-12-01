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
async fn peer_rejected_certificate_maps_to_pinned_key_mismatch() {
    // 服务端信任库不含本机 SPKI：握手后服务端以 TLS alert 拒绝 → PeerRejectedCertificate。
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
    let server = ws_core::server::serve(cfg, handler).await.unwrap();
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(
        matches!(err, ConnectError::PeerRejectedCertificate),
        "expected PeerRejectedCertificate, got {err:?}"
    );
    assert_eq!(err.code(), ErrorCode::PinnedKeyMismatch);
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
