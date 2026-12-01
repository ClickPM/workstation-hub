//! TLS 1.3 与锚定 SPKI 校验器。

use crate::HostId;
use crate::identity::{Identity, host_id_from_cert};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature as crypto_verify_tls13};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, OtherError,
    ServerConfig, SignatureScheme,
};
use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex, RwLock};

/// 运行期可修改的已信任 host_id 集合。
#[derive(Clone, Default)]
pub struct TrustStore {
    inner: Arc<RwLock<HashSet<HostId>>>,
}

impl TrustStore {
    /// 从初始集合创建。
    pub fn new(iter: impl IntoIterator<Item = HostId>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(iter.into_iter().collect())),
        }
    }
    /// 插入信任项。
    pub fn insert(&self, id: HostId) -> bool {
        self.inner.write().expect("trust lock").insert(id)
    }
    /// 删除信任项。
    pub fn remove(&self, id: &HostId) -> bool {
        self.inner.write().expect("trust lock").remove(id)
    }
    /// 全量替换信任项。
    pub fn replace_all(&self, iter: impl IntoIterator<Item = HostId>) {
        *self.inner.write().expect("trust lock") = iter.into_iter().collect();
    }
    /// 查询信任项。
    pub fn contains(&self, id: &HostId) -> bool {
        self.inner.read().expect("trust lock").contains(id)
    }
    fn snapshot(&self) -> Vec<HostId> {
        self.inner
            .read()
            .expect("trust lock")
            .iter()
            .copied()
            .collect()
    }
}

/// 证书校验失败的类型化原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyFailure {
    /// SPKI 与锚定不符。
    PinnedKeyMismatch { expected: HostId, actual: HostId },
    /// 证书已过期。
    Expired,
    /// 证书尚未生效。
    NotYetValid,
    /// 证书无法解析。
    BadEncoding,
}

#[derive(Debug)]
struct PinnedKeyMismatchError {
    expected: HostId,
    actual: HostId,
}
impl fmt::Display for PinnedKeyMismatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pinned key mismatch: expected {:x?}, actual {:x?}",
            &self.expected.as_bytes()[..8],
            &self.actual.as_bytes()[..8]
        )
    }
}
impl std::error::Error for PinnedKeyMismatchError {}

fn hex8(id: &HostId) -> String {
    id.to_string()[..8].to_owned()
}

fn checked_host_id(cert: &CertificateDer<'_>, now: UnixTime) -> Result<HostId, Error> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
        .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
    let now = now.as_secs() as i64;
    if now < parsed.validity().not_before.timestamp() {
        return Err(Error::InvalidCertificate(CertificateError::NotValidYet));
    }
    if now > parsed.validity().not_after.timestamp() {
        return Err(Error::InvalidCertificate(CertificateError::Expired));
    }
    host_id_from_cert(cert).map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))
}

fn mismatch_error(expected: HostId, actual: HostId) -> Error {
    tracing::warn!(expected = %hex8(&expected), actual = %hex8(&actual), "pinned SPKI mismatch");
    Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(
        PinnedKeyMismatchError { expected, actual },
    ))))
}

fn tls12_error() -> Error {
    Error::General("TLS 1.2 signatures are not accepted".into())
}

/// 客户端侧服务器证书校验器；期望单个 host_id。
pub struct PinnedServerVerifier {
    expected: HostId,
    provider: Arc<CryptoProvider>,
    failure: Arc<Mutex<Option<VerifyFailure>>>,
}

impl fmt::Debug for PinnedServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedServerVerifier")
            .field("expected", &hex8(&self.expected))
            .finish()
    }
}

impl PinnedServerVerifier {
    /// 创建校验器。
    pub fn new(expected: HostId, provider: Arc<CryptoProvider>) -> Self {
        Self {
            expected,
            provider,
            failure: Arc::new(Mutex::new(None)),
        }
    }
    /// 取最近一次类型化失败原因。
    pub fn last_failure(&self) -> Option<VerifyFailure> {
        self.failure.lock().expect("failure lock").clone()
    }
    fn record(&self, failure: VerifyFailure) {
        *self.failure.lock().expect("failure lock") = Some(failure);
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
        let (_, parsed) =
            x509_parser::parse_x509_certificate(end_entity.as_ref()).map_err(|_| {
                self.record(VerifyFailure::BadEncoding);
                Error::InvalidCertificate(CertificateError::BadEncoding)
            })?;
        let now_secs = now.as_secs() as i64;
        if now_secs < parsed.validity().not_before.timestamp() {
            self.record(VerifyFailure::NotYetValid);
            return Err(Error::InvalidCertificate(CertificateError::NotValidYet));
        }
        if now_secs > parsed.validity().not_after.timestamp() {
            self.record(VerifyFailure::Expired);
            return Err(Error::InvalidCertificate(CertificateError::Expired));
        }
        let actual = host_id_from_cert(end_entity)
            .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
        if actual != self.expected {
            self.record(VerifyFailure::PinnedKeyMismatch {
                expected: self.expected,
                actual,
            });
            return Err(mismatch_error(self.expected, actual));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(tls12_error())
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
        vec![SignatureScheme::ED25519]
    }
}

/// 服务端侧客户端证书校验器；查询动态 TrustStore。
pub struct PinnedClientVerifier {
    trust: TrustStore,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedClientVerifier")
            .finish_non_exhaustive()
    }
}

impl PinnedClientVerifier {
    /// 创建校验器。
    pub fn new(trust: TrustStore, provider: Arc<CryptoProvider>) -> Self {
        Self { trust, provider }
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
        let actual = checked_host_id(end_entity, now)?;
        if !self.trust.contains(&actual) {
            let expected = self
                .trust
                .snapshot()
                .first()
                .copied()
                .unwrap_or(HostId::from_bytes([0; 32]));
            return Err(mismatch_error(expected, actual));
        }
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(tls12_error())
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
        vec![SignatureScheme::ED25519]
    }
}

/// ring provider。
pub fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub(crate) fn client_tls_config(
    identity: &Identity,
    verifier: Arc<PinnedServerVerifier>,
    alpn: &[u8],
) -> Result<ClientConfig, Error> {
    let mut cfg = ClientConfig::builder_with_provider(ring_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| Error::General(format!("TLS13 only: {err}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(identity.certificate_chain(), identity.private_key_der())?;
    cfg.alpn_protocols = vec![alpn.to_vec()];
    Ok(cfg)
}

pub(crate) fn server_tls_config(
    identity: &Identity,
    trust: TrustStore,
) -> Result<ServerConfig, Error> {
    let verifier = Arc::new(PinnedClientVerifier::new(trust, ring_provider()));
    let mut cfg = ServerConfig::builder_with_provider(ring_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| Error::General(format!("TLS13 only: {err}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(identity.certificate_chain(), identity.private_key_der())?;
    cfg.alpn_protocols = vec![crate::ALPN_CONTROL.to_vec(), crate::ALPN_DATA.to_vec()];
    Ok(cfg)
}
