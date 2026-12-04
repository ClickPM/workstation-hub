//! TLS 1.3 与锚定 SPKI 校验器。

use crate::HostId;
use crate::cpace::PairWindowManager;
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
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};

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
    if now >= parsed.validity().not_after.timestamp() {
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
        if now_secs >= parsed.validity().not_after.timestamp() {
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
            tracing::warn!(actual = %hex8(&actual), "client SPKI not in trust store");
            return Err(mismatch_error(HostId::from_bytes([0; 32]), actual));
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

/// 配对专用客户端校验器：允许未信任自签证书，但强制 SPKI 前缀、有效期与 TLS 1.3 签名。
pub struct PairServerCertVerifier {
    expected_prefix: [u8; 8],
    provider: Arc<CryptoProvider>,
    authenticated: Arc<Mutex<Option<HostId>>>,
    prefix_mismatched: Arc<AtomicBool>,
}

impl fmt::Debug for PairServerCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairServerCertVerifier")
            .field(
                "expected_prefix",
                &format_args!("{:02x?}", self.expected_prefix),
            )
            .finish_non_exhaustive()
    }
}

impl PairServerCertVerifier {
    /// 创建校验器。
    pub fn new(expected_prefix: [u8; 8], provider: Arc<CryptoProvider>) -> Self {
        Self {
            expected_prefix,
            provider,
            authenticated: Arc::new(Mutex::new(None)),
            prefix_mismatched: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 返回最近一次通过证书校验的真实对端 host_id。
    pub fn authenticated_peer(&self) -> Option<HostId> {
        *self.authenticated.lock().expect("pair auth lock")
    }

    /// 是否已校验证书身份但其 SPKI 前缀与发现值不符。
    pub fn prefix_mismatched(&self) -> bool {
        self.prefix_mismatched.load(Ordering::Acquire)
    }
}

impl ServerCertVerifier for PairServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let actual = checked_host_id(end_entity, now)?;
        if actual.as_bytes()[..8] != self.expected_prefix {
            self.prefix_mismatched.store(true, Ordering::Release);
            return Err(Error::InvalidCertificate(CertificateError::Other(
                OtherError(Arc::new(PinnedKeyMismatchError {
                    expected: HostId::from_bytes({
                        let mut bytes = [0u8; 32];
                        bytes[..8].copy_from_slice(&self.expected_prefix);
                        bytes
                    }),
                    actual,
                })),
            )));
        }
        *self.authenticated.lock().expect("pair auth lock") = Some(actual);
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

/// 配对 / 控制 / 数据连接共用的证书校验器。
///
/// 常态（配对窗口关闭）必须在 TLS 1.3 握手阶段拒绝不在 TrustStore 中的证书。
/// 仅本机 UDS 显式打开配对窗口的短时间内允许未信任证书完成握手；控制与
/// 数据连接随后仍会在读取任何应用流前由服务端复核 TrustStore。
pub struct AlpnClientCertVerifier {
    provider: Arc<CryptoProvider>,
    trust: TrustStore,
    pair_windows: Arc<PairWindowManager>,
}

impl fmt::Debug for AlpnClientCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlpnClientCertVerifier")
            .finish_non_exhaustive()
    }
}

impl AlpnClientCertVerifier {
    /// 创建校验器。
    pub fn new(
        provider: Arc<CryptoProvider>,
        trust: TrustStore,
        pair_windows: Arc<PairWindowManager>,
    ) -> Self {
        Self {
            provider,
            trust,
            pair_windows,
        }
    }
}

impl ClientCertVerifier for AlpnClientCertVerifier {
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
        if !self.trust.contains(&actual) && !self.pair_windows.is_open() {
            tracing::warn!(actual = %hex8(&actual), "client SPKI not in trust store");
            return Err(mismatch_error(HostId::from_bytes([0; 32]), actual));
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

/// 配对专用服务端校验器：允许未信任自签证书，但强制有效期与 TLS 1.3 签名。
pub struct PairClientCertVerifier {
    provider: Arc<CryptoProvider>,
    authenticated: Arc<Mutex<Option<HostId>>>,
}

impl fmt::Debug for PairClientCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairClientCertVerifier")
            .finish_non_exhaustive()
    }
}

impl PairClientCertVerifier {
    /// 创建校验器。
    pub fn new(provider: Arc<CryptoProvider>) -> Self {
        Self {
            provider,
            authenticated: Arc::new(Mutex::new(None)),
        }
    }

    /// 返回最近一次通过证书校验的真实对端 host_id。
    pub fn authenticated_peer(&self) -> Option<HostId> {
        *self.authenticated.lock().expect("pair auth lock")
    }
}

impl ClientCertVerifier for PairClientCertVerifier {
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
        *self.authenticated.lock().expect("pair auth lock") = Some(actual);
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

#[doc(hidden)]
pub fn client_tls_config(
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

/// 配对专用客户端 TLS 配置。
#[doc(hidden)]
pub fn pair_client_tls_config(
    identity: &Identity,
    verifier: Arc<PairServerCertVerifier>,
) -> Result<ClientConfig, Error> {
    let mut cfg = ClientConfig::builder_with_provider(ring_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| Error::General(format!("TLS13 only: {err}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(identity.certificate_chain(), identity.private_key_der())?;
    cfg.alpn_protocols = vec![crate::ALPN_PAIR.to_vec()];
    Ok(cfg)
}

/// 配对专用服务端 TLS 配置。
#[doc(hidden)]
pub fn pair_server_tls_config(
    identity: &Identity,
    verifier: Arc<PairClientCertVerifier>,
) -> Result<ServerConfig, Error> {
    let mut cfg = ServerConfig::builder_with_provider(ring_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| Error::General(format!("TLS13 only: {err}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(identity.certificate_chain(), identity.private_key_der())?;
    cfg.alpn_protocols = vec![crate::ALPN_PAIR.to_vec()];
    Ok(cfg)
}

#[doc(hidden)]
pub fn server_tls_config(identity: &Identity, trust: TrustStore) -> Result<ServerConfig, Error> {
    server_tls_config_with_pair_windows(identity, trust, Arc::new(PairWindowManager::default()))
}

#[doc(hidden)]
pub fn server_tls_config_with_pair_windows(
    identity: &Identity,
    trust: TrustStore,
    pair_windows: Arc<PairWindowManager>,
) -> Result<ServerConfig, Error> {
    // ClientCertVerifier 看不到协商后的 ALPN：窗口关闭时在这里完成信任门禁；
    // 窗口打开时允许配对证书握手，但控制 / 数据连接会在 accept 后、任何流之前复核。
    let verifier = Arc::new(AlpnClientCertVerifier::new(
        ring_provider(),
        trust,
        pair_windows,
    ));
    let mut cfg = ServerConfig::builder_with_provider(ring_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| Error::General(format!("TLS13 only: {err}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(identity.certificate_chain(), identity.private_key_der())?;
    cfg.alpn_protocols = vec![
        crate::ALPN_CONTROL.to_vec(),
        crate::ALPN_DATA.to_vec(),
        crate::ALPN_PAIR.to_vec(),
    ];
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, SystemTime};

    fn now() -> UnixTime {
        UnixTime::since_unix_epoch(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap(),
        )
    }

    #[test]
    fn alpn_server_verifier_enforces_trust_unless_pair_window_open_and_rejects_expiry() {
        let identity = Identity::generate().unwrap();
        let pair_windows = Arc::new(PairWindowManager::default());
        let verifier =
            AlpnClientCertVerifier::new(ring_provider(), TrustStore::new([]), pair_windows.clone());
        assert!(
            verifier
                .verify_client_cert(identity.certificate_der(), &[], now())
                .is_err()
        );
        pair_windows.open(10, Instant::now()).unwrap();
        verifier
            .verify_client_cert(identity.certificate_der(), &[], now())
            .unwrap();

        let past = SystemTime::now() - Duration::from_secs(3600);
        let expired = identity
            .with_validity(past - Duration::from_secs(60), past)
            .unwrap();
        assert!(matches!(
            verifier.verify_client_cert(expired.certificate_der(), &[], now()),
            Err(Error::InvalidCertificate(CertificateError::Expired))
        ));
    }

    #[test]
    fn pair_server_verifier_accepts_only_matching_prefix_and_valid_certificate() {
        let identity = Identity::generate().unwrap();
        let prefix: [u8; 8] = identity.host_id().as_bytes()[..8].try_into().unwrap();
        let verifier = PairServerCertVerifier::new(prefix, ring_provider());
        let server_name = ServerName::try_from("localhost").unwrap();
        verifier
            .verify_server_cert(identity.certificate_der(), &[], &server_name, &[], now())
            .unwrap();
        assert_eq!(verifier.authenticated_peer(), Some(identity.host_id()));

        let wrong = PairServerCertVerifier::new([0xaa; 8], ring_provider());
        assert!(
            wrong
                .verify_server_cert(identity.certificate_der(), &[], &server_name, &[], now(),)
                .is_err()
        );
        assert_eq!(wrong.authenticated_peer(), None);
        assert!(wrong.prefix_mismatched());

        let past = SystemTime::now() - Duration::from_secs(3600);
        let expired = identity
            .with_validity(past - Duration::from_secs(60), past)
            .unwrap();
        assert!(matches!(
            verifier.verify_server_cert(expired.certificate_der(), &[], &server_name, &[], now(),),
            Err(Error::InvalidCertificate(CertificateError::Expired))
        ));

        let future = SystemTime::now() + Duration::from_secs(3600);
        let not_yet = identity
            .with_validity(future, future + Duration::from_secs(60))
            .unwrap();
        assert!(matches!(
            verifier.verify_server_cert(not_yet.certificate_der(), &[], &server_name, &[], now(),),
            Err(Error::InvalidCertificate(CertificateError::NotValidYet))
        ));
    }

    #[test]
    fn pair_client_verifier_accepts_untrusted_but_rejects_expired() {
        let identity = Identity::generate().unwrap();
        let verifier = PairClientCertVerifier::new(ring_provider());
        verifier
            .verify_client_cert(identity.certificate_der(), &[], now())
            .unwrap();
        assert_eq!(verifier.authenticated_peer(), Some(identity.host_id()));

        let past = SystemTime::now() - Duration::from_secs(3600);
        let expired = identity
            .with_validity(past - Duration::from_secs(60), past)
            .unwrap();
        assert!(matches!(
            verifier.verify_client_cert(expired.certificate_der(), &[], now()),
            Err(Error::InvalidCertificate(CertificateError::Expired))
        ));
    }
}
