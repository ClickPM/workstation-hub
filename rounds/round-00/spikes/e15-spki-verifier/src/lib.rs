//! Pinned-SPKI rustls certificate verifiers (Phase 0' spike E15).
//!
//! Identity is derived only from the authenticated peer certificate's
//! SubjectPublicKeyInfo (SHA-256). TLS 1.3 only. `verify_tls13_signature`
//! always delegates to `rustls::crypto::verify_tls13_signature`; the
//! `HandshakeSignatureValid::assertion()` shortcut is never used here.

use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature as crypto_verify_tls13};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, OtherError,
    ServerConfig, SignatureScheme,
};
use sha2::{Digest, Sha256};

/// SHA-256 over the DER-encoded SubjectPublicKeyInfo of an X.509 certificate.
pub fn spki_sha256(cert_der: &[u8]) -> Result<[u8; 32], anyhow::Error> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| anyhow::anyhow!("x509 parse failed: {e}"))?;
    let spki_der: &[u8] = cert.tbs_certificate.subject_pki.raw;
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(spki_der));
    Ok(out)
}

/// The peer presented a certificate whose SPKI hash does not match the pin.
#[derive(Debug, Clone)]
pub struct PinnedKeyMismatch {
    pub expected: [u8; 32],
    pub actual: [u8; 32],
}

impl fmt::Display for PinnedKeyMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pinned SPKI mismatch: expected {}, got {}",
            hex(&self.expected),
            hex(&self.actual)
        )
    }
}

impl StdError for PinnedKeyMismatch {}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn mismatch_err(expected: [u8; 32], actual: [u8; 32]) -> Error {
    Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(
        PinnedKeyMismatch { expected, actual },
    ))))
}

/// Parse the end-entity cert, enforce the validity window, return its SPKI hash.
fn checked_spki(end_entity: &CertificateDer<'_>, now: UnixTime) -> Result<[u8; 32], Error> {
    let (_, cert) = x509_parser::parse_x509_certificate(end_entity.as_ref())
        .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
    let now_secs = now.as_secs() as i64;
    let not_before = cert.validity().not_before.timestamp();
    let not_after = cert.validity().not_after.timestamp();
    if now_secs < not_before {
        return Err(Error::InvalidCertificate(CertificateError::NotValidYet));
    }
    if now_secs > not_after {
        return Err(Error::InvalidCertificate(CertificateError::Expired));
    }
    let spki_der: &[u8] = cert.tbs_certificate.subject_pki.raw;
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(spki_der));
    Ok(out)
}

fn tls12_forbidden() -> Error {
    Error::General("TLS 1.2 signatures are not accepted (TLS 1.3 only)".into())
}

/// Server certificate verifier pinning exactly one SPKI hash.
pub struct PinnedServerVerifier {
    pub pinned: [u8; 32],
    pub provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedServerVerifier")
            .field("pinned", &hex(&self.pinned))
            .finish()
    }
}

impl PinnedServerVerifier {
    pub fn new(pinned: [u8; 32], provider: Arc<CryptoProvider>) -> Self {
        Self { pinned, provider }
    }
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let actual = checked_spki(end_entity, now)?;
        if actual != self.pinned {
            return Err(mismatch_err(self.pinned, actual));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(tls12_forbidden())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto_verify_tls13(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Client certificate verifier trusting a set of SPKI hashes; client auth mandatory.
pub struct PinnedClientVerifier {
    pub trusted: Vec<[u8; 32]>,
    pub provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedClientVerifier")
            .field("trusted_count", &self.trusted.len())
            .finish()
    }
}

impl PinnedClientVerifier {
    pub fn new(trusted: Vec<[u8; 32]>, provider: Arc<CryptoProvider>) -> Self {
        Self { trusted, provider }
    }
}

impl ClientCertVerifier for PinnedClientVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let actual = checked_spki(end_entity, now)?;
        if !self.trusted.contains(&actual) {
            // expected is unknown here; report the first trust entry as reference
            let expected = self.trusted.first().copied().unwrap_or([0u8; 32]);
            return Err(mismatch_err(expected, actual));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(tls12_forbidden())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto_verify_tls13(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub const ALPN_WSH: &[u8] = b"wsh/1";

fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// TLS1.3-only client config with mutual auth and a pinned server SPKI.
pub fn client_config(
    my_cert: Vec<CertificateDer<'static>>,
    my_key: PrivateKeyDer<'static>,
    pinned: [u8; 32],
) -> Result<ClientConfig, Error> {
    let provider = ring_provider();
    let verifier = Arc::new(PinnedServerVerifier::new(pinned, provider.clone()));
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::General(format!("protocol versions: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(my_cert, my_key)?;
    cfg.alpn_protocols = vec![ALPN_WSH.to_vec()];
    Ok(cfg)
}

/// TLS1.3-only server config with mandatory pinned-SPKI client auth.
pub fn server_config(
    my_cert: Vec<CertificateDer<'static>>,
    my_key: PrivateKeyDer<'static>,
    trusted: Vec<[u8; 32]>,
) -> Result<ServerConfig, Error> {
    let provider = ring_provider();
    let verifier = Arc::new(PinnedClientVerifier::new(trusted, provider.clone()));
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::General(format!("protocol versions: {e}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(my_cert, my_key)?;
    cfg.alpn_protocols = vec![ALPN_WSH.to_vec()];
    Ok(cfg)
}

/// Identity of an authenticated peer: SHA-256 of its end-entity SPKI.
pub trait PeerCertificates {
    fn peer_certs(&self) -> Option<Vec<CertificateDer<'static>>>;
}

impl PeerCertificates for rustls::ClientConnection {
    fn peer_certs(&self) -> Option<Vec<CertificateDer<'static>>> {
        self.peer_certificates().map(|c| c.to_vec())
    }
}

impl PeerCertificates for rustls::ServerConnection {
    fn peer_certs(&self) -> Option<Vec<CertificateDer<'static>>> {
        self.peer_certificates().map(|c| c.to_vec())
    }
}

pub fn peer_id<C: PeerCertificates>(conn: &C) -> Result<[u8; 32], anyhow::Error> {
    let certs = conn
        .peer_certs()
        .ok_or_else(|| anyhow::anyhow!("peer presented no certificate"))?;
    let first = certs
        .first()
        .ok_or_else(|| anyhow::anyhow!("peer certificate chain empty"))?;
    spki_sha256(first.as_ref())
}
