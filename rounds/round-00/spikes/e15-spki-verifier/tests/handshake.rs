//! In-memory mutual-TLS handshake tests for the pinned-SPKI verifiers.
//! No network: bytes are pumped between ClientConnection and ServerConnection.

use std::sync::Arc;

use e15_spki_verifier::{PinnedKeyMismatch, client_config, peer_id, server_config, spki_sha256};
use rustls::client::ResolvesClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, ClientConnection, DigitallySignedStruct, Error, ServerConnection,
    SignatureScheme,
};

struct TestIdentity {
    cert_der: CertificateDer<'static>,
    pkcs8_bytes: Vec<u8>,
    spki: [u8; 32],
}

fn ed25519_cert(nb: (i32, u8, u8), na: (i32, u8, u8)) -> TestIdentity {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
    params.not_before = rcgen::date_time_ymd(nb.0, nb.1, nb.2);
    params.not_after = rcgen::date_time_ymd(na.0, na.1, na.2);
    let cert = params.self_signed(&key).unwrap();
    let cert_der = cert.der().clone();
    let spki = spki_sha256(cert_der.as_ref()).unwrap();
    TestIdentity {
        cert_der,
        pkcs8_bytes: key.serialize_der(),
        spki,
    }
}

fn valid_identity() -> TestIdentity {
    ed25519_cert((2020, 1, 1), (2040, 1, 1))
}

impl TestIdentity {
    fn key_der(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.pkcs8_bytes.clone()).into()
    }
}

fn signing_key_from(pkcs8: &[u8]) -> Arc<dyn rustls::sign::SigningKey> {
    rustls::crypto::ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(pkcs8.to_vec()))
        .expect("ed25519 signing key")
}

#[derive(Debug)]
struct FixedServerResolver(Arc<CertifiedKey>);

impl ResolvesServerCert for FixedServerResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

#[derive(Debug)]
struct FixedClientResolver(Arc<CertifiedKey>);

impl ResolvesClientCert for FixedClientResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

fn mismatched_certified_key(
    cert: &CertificateDer<'static>,
    wrong_pkcs8: &[u8],
) -> Arc<CertifiedKey> {
    Arc::new(CertifiedKey {
        cert: vec![cert.clone()],
        key: signing_key_from(wrong_pkcs8),
        ocsp: None,
    })
}

/// Pump bytes between client and server until the handshake settles.
/// Returns (client_error, server_error); at most one side usually errors first,
/// the alert is still delivered so the peer typically errors too.
fn pump(
    client: &mut ClientConnection,
    server: &mut ServerConnection,
) -> (Option<Error>, Option<Error>) {
    let mut cerr = None;
    let mut serr = None;
    for _ in 0..1000 {
        let mut progress = false;
        // client -> server
        while client.wants_write() {
            let mut buf = Vec::new();
            match client.write_tls(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    progress = true;
                    let mut slice = &buf[..];
                    if server.read_tls(&mut slice).is_err() && serr.is_none() {
                        serr = Some(Error::General("server read_tls failed".into()));
                    }
                }
                Err(e) => {
                    if cerr.is_none() {
                        cerr = Some(Error::General(format!("client write_tls: {e}")));
                    }
                    break;
                }
            }
        }
        if let Err(e) = server.process_new_packets()
            && serr.is_none()
        {
            serr = Some(e);
        }
        // server -> client
        while server.wants_write() {
            let mut buf = Vec::new();
            match server.write_tls(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    progress = true;
                    let mut slice = &buf[..];
                    if client.read_tls(&mut slice).is_err() && cerr.is_none() {
                        cerr = Some(Error::General("client read_tls failed".into()));
                    }
                }
                Err(e) => {
                    if serr.is_none() {
                        serr = Some(Error::General(format!("server write_tls: {e}")));
                    }
                    break;
                }
            }
        }
        if let Err(e) = client.process_new_packets()
            && cerr.is_none()
        {
            cerr = Some(e);
        }
        let done = !client.is_handshaking() && !server.is_handshaking();
        let stuck = !progress;
        if stuck || done || (cerr.is_some() && serr.is_some()) {
            break;
        }
    }
    (cerr, serr)
}

fn make_client(id: &TestIdentity, pinned_server: [u8; 32]) -> ClientConnection {
    let cfg = client_config(vec![id.cert_der.clone()], id.key_der(), pinned_server).unwrap();
    ClientConnection::new(
        Arc::new(cfg),
        ServerName::try_from("localhost").unwrap().to_owned(),
    )
    .unwrap()
}

fn make_server(id: &TestIdentity, trusted: Vec<[u8; 32]>) -> ServerConnection {
    let cfg = server_config(vec![id.cert_der.clone()], id.key_der(), trusted).unwrap();
    ServerConnection::new(Arc::new(cfg)).unwrap()
}

fn is_pinned_mismatch(e: &Error) -> bool {
    if let Error::InvalidCertificate(CertificateError::Other(other)) = e {
        other.0.downcast_ref::<PinnedKeyMismatch>().is_some()
    } else {
        false
    }
}

fn cert_err_kind(e: &Error) -> Option<CertificateError> {
    if let Error::InvalidCertificate(kind) = e {
        Some(kind.clone())
    } else {
        None
    }
}

#[test]
fn ok_mutual_pins() {
    let server_id = valid_identity();
    let client_id = valid_identity();
    let mut client = make_client(&client_id, server_id.spki);
    let mut server = make_server(&server_id, vec![client_id.spki]);
    let (cerr, serr) = pump(&mut client, &mut server);
    assert!(cerr.is_none(), "client error: {cerr:?}");
    assert!(serr.is_none(), "server error: {serr:?}");
    assert!(!client.is_handshaking());
    assert!(!server.is_handshaking());
    assert_eq!(peer_id(&client).unwrap(), server_id.spki);
    assert_eq!(peer_id(&server).unwrap(), client_id.spki);
    assert_eq!(client.alpn_protocol(), Some(b"wsh/1".as_slice()));
}

#[test]
fn server_spki_mismatch() {
    let pinned_id = valid_identity();
    let other_server = valid_identity(); // different keypair
    let client_id = valid_identity();
    let mut client = make_client(&client_id, pinned_id.spki);
    let mut server = make_server(&other_server, vec![client_id.spki]);
    let (cerr, _serr) = pump(&mut client, &mut server);
    let cerr = cerr.expect("client must reject mismatched server SPKI");
    assert!(
        is_pinned_mismatch(&cerr),
        "expected PinnedKeyMismatch, got {cerr:?}"
    );
}

/// Verifier whose tls13 signature check is keyed to the *pinned* cert bytes,
/// but the server signs with a different private key.
#[test]
fn server_key_swap() {
    let server_id = valid_identity();
    let wrong_key = valid_identity(); // only used for its private key
    let client_id = valid_identity();

    let mut client = make_client(&client_id, server_id.spki);

    // server presents the pinned certificate but signs with wrong_key
    let ck = mismatched_certified_key(&server_id.cert_der, &wrong_key.pkcs8_bytes);
    let trusted = vec![client_id.spki];
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(e15_spki_verifier::PinnedClientVerifier::new(
        trusted,
        provider.clone(),
    ));
    let scfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(Arc::new(FixedServerResolver(ck)));
    let mut scfg = scfg;
    scfg.alpn_protocols = vec![b"wsh/1".to_vec()];
    let mut server = ServerConnection::new(Arc::new(scfg)).unwrap();

    let (cerr, serr) = pump(&mut client, &mut server);
    assert!(
        cerr.is_some() || serr.is_some(),
        "key-swap handshake must fail"
    );
    assert!(
        client.is_handshaking() || server.is_handshaking(),
        "handshake must not complete"
    );
}

#[test]
fn server_expired() {
    let server_id = ed25519_cert((2020, 1, 1), (2021, 1, 1)); // long expired
    let client_id = valid_identity();
    let mut client = make_client(&client_id, server_id.spki);
    let mut server = make_server(&server_id, vec![client_id.spki]);
    let (cerr, _) = pump(&mut client, &mut server);
    let cerr = cerr.expect("client must reject expired server cert");
    assert_eq!(cert_err_kind(&cerr), Some(CertificateError::Expired));
}

#[test]
fn server_not_yet_valid() {
    let server_id = ed25519_cert((2030, 1, 1), (2040, 1, 1)); // valid in the future
    let client_id = valid_identity();
    let mut client = make_client(&client_id, server_id.spki);
    let mut server = make_server(&server_id, vec![client_id.spki]);
    let (cerr, _) = pump(&mut client, &mut server);
    let cerr = cerr.expect("client must reject not-yet-valid server cert");
    assert_eq!(cert_err_kind(&cerr), Some(CertificateError::NotValidYet));
}

#[test]
fn client_unknown() {
    let server_id = valid_identity();
    let client_id = valid_identity();
    let stranger = valid_identity();
    let mut client = make_client(&client_id, server_id.spki);
    let mut server = make_server(&server_id, vec![stranger.spki]); // client's spki not trusted
    let (_, serr) = pump(&mut client, &mut server);
    let serr = serr.expect("server must reject unknown client");
    assert!(
        is_pinned_mismatch(&serr) || matches!(serr, Error::General(_)),
        "unexpected server error: {serr:?}"
    );
    assert!(client.is_handshaking() || server.is_handshaking());
}

#[test]
fn client_key_swap() {
    let server_id = valid_identity();
    let client_id = valid_identity();
    let wrong_key = valid_identity();

    let mut server = make_server(&server_id, vec![client_id.spki]);

    // client presents the trusted certificate but signs with the wrong key
    let ck = mismatched_certified_key(&client_id.cert_der, &wrong_key.pkcs8_bytes);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(e15_spki_verifier::PinnedServerVerifier::new(
        server_id.spki,
        provider.clone(),
    ));
    let mut ccfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_cert_resolver(Arc::new(FixedClientResolver(ck)));
    ccfg.alpn_protocols = vec![b"wsh/1".to_vec()];
    let mut client = ClientConnection::new(
        Arc::new(ccfg),
        ServerName::try_from("localhost").unwrap().to_owned(),
    )
    .unwrap();

    let (cerr, serr) = pump(&mut client, &mut server);
    assert!(
        cerr.is_some() || serr.is_some(),
        "client key-swap handshake must fail"
    );
    assert!(client.is_handshaking() || server.is_handshaking());
}

/// Teeth check: a verifier that blindly asserts signature validity — the exact
/// shortcut forbidden by AGENTS.md rule 7 — makes scenario server_key_swap
/// *succeed*, proving that test detects the shortcut.
#[derive(Debug)]
struct AssertingVerifier {
    inner: e15_spki_verifier::PinnedServerVerifier,
}

impl ServerCertVerifier for AssertingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        // cert checks (pin + validity) still applied; only the signature check is short-cut
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

#[test]
fn teeth_asserting_verifier_lets_key_swap_pass() {
    let server_id = valid_identity();
    let wrong_key = valid_identity();
    let client_id = valid_identity();

    // client uses the asserting verifier over the correct pin
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(AssertingVerifier {
        inner: e15_spki_verifier::PinnedServerVerifier::new(server_id.spki, provider.clone()),
    });
    let mut ccfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![client_id.cert_der.clone()], client_id.key_der())
        .unwrap();
    ccfg.alpn_protocols = vec![b"wsh/1".to_vec()];
    let mut client = ClientConnection::new(
        Arc::new(ccfg),
        ServerName::try_from("localhost").unwrap().to_owned(),
    )
    .unwrap();

    // server still presents pinned cert but signs with the wrong key
    let ck = mismatched_certified_key(&server_id.cert_der, &wrong_key.pkcs8_bytes);
    let sprovider = Arc::new(rustls::crypto::ring::default_provider());
    let sverifier = Arc::new(e15_spki_verifier::PinnedClientVerifier::new(
        vec![client_id.spki],
        sprovider.clone(),
    ));
    let mut scfg = rustls::ServerConfig::builder_with_provider(sprovider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(sverifier)
        .with_cert_resolver(Arc::new(FixedServerResolver(ck)));
    scfg.alpn_protocols = vec![b"wsh/1".to_vec()];
    let mut server = ServerConnection::new(Arc::new(scfg)).unwrap();

    let (cerr, serr) = pump(&mut client, &mut server);
    assert!(
        cerr.is_none() && serr.is_none(),
        "asserting verifier should let the attack through: {cerr:?} {serr:?}"
    );
    assert!(!client.is_handshaking() && !server.is_handshaking());
}
