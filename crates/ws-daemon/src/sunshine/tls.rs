//! Sunshine 管理面 TLS 证书固定。
//!
//! Sunshine 的管理证书是无扩展 / 无 SAN 的自签名证书，webpki 的名称与链式语义无法表达
//! “这就是这台机器上 Sunshine 自己的证书”。因此我们不关闭校验，而是把
//! `credentials/cacert.pem` 的 DER 逐字节作为身份固定；TLS 签名仍由 ring 的正常算法表验证。
//! 客户端每次构造时重新读取该文件，所以 Sunshine 重新生成证书后会自然采用新固定值。

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use rustls_pki_types::pem::PemObject;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TlsError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("certificate file must contain exactly one CERTIFICATE PEM block")]
    Pem,
    #[error("TLS configuration error: {0}")]
    Config(String),
}

/// 逐字节固定末端证书的校验器。
#[derive(Debug)]
pub struct PinnedCertVerifier {
    pinned: CertificateDer<'static>,
    provider: Arc<CryptoProvider>,
}

impl PinnedCertVerifier {
    pub fn new(pinned: CertificateDer<'static>, provider: Arc<CryptoProvider>) -> Self {
        Self { pinned, provider }
    }
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if end_entity.as_ref() == self.pinned.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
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

/// ring provider + 自定义证书固定校验器的客户端配置。
pub fn client_config(pinned: CertificateDer<'static>) -> Result<Arc<ClientConfig>, TlsError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertVerifier::new(pinned, Arc::clone(&provider)));
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Config(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

/// 读取恰好一个 CERTIFICATE PEM block。
pub fn load_pinned_cert(path: impl AsRef<Path>) -> Result<CertificateDer<'static>, TlsError> {
    let bytes = fs::read(path)?;
    let mut certs = CertificateDer::pem_slice_iter(&bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TlsError::Pem)?;
    if certs.len() != 1 {
        return Err(TlsError::Pem);
    }
    Ok(certs.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, KeyPair};
    use rustls::pki_types::PrivateKeyDer;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    #[derive(Debug)]
    struct FixedCert(Arc<rustls::sign::CertifiedKey>);

    impl rustls::server::ResolvesServerCert for FixedCert {
        fn resolve(
            &self,
            _hello: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(Arc::clone(&self.0))
        }
    }

    fn key_der(key: &KeyPair) -> PrivateKeyDer<'static> {
        PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap()
    }

    /// 服务端出示 `cert`、用 `signing_key` 签 CertificateVerify（CertifiedKey::new 不校验两者是否匹配）。
    fn server_config(
        cert: CertificateDer<'static>,
        signing_key: &PrivateKeyDer<'static>,
    ) -> rustls::ServerConfig {
        let key = rustls::crypto::ring::sign::any_supported_type(signing_key).unwrap();
        let certified = rustls::sign::CertifiedKey::new(vec![cert], key);
        let mut server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(FixedCert(Arc::new(certified))));
        server.alpn_protocols = vec![b"http/1.1".to_vec()];
        server
    }

    fn self_signed(key: &KeyPair) -> CertificateDer<'static> {
        CertificateParams::new(vec!["test.local".to_owned()])
            .unwrap()
            .self_signed(key)
            .unwrap()
            .der()
            .clone()
    }

    /// 客户端用 `pin` 握手并回显一次；成功为 None，失败为客户端看到的 rustls 错误。
    async fn client_handshake(
        server: rustls::ServerConfig,
        pin: CertificateDer<'static>,
    ) -> Option<rustls::Error> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(mut tls) = acceptor.accept(stream).await {
                let mut buf = [0u8; 4];
                if tls.read_exact(&mut buf).await.is_ok() {
                    let _ = tls.write_all(&buf).await;
                }
            }
        });
        let connector = TlsConnector::from(client_config(pin).unwrap());
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let name = ServerName::try_from("test.local").unwrap().to_owned();
        let outcome = match connector.connect(name, tcp).await {
            Ok(mut tls) => {
                tls.write_all(b"ping").await.unwrap();
                let mut buf = [0u8; 4];
                tls.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"ping");
                None
            }
            Err(e) => Some(
                e.get_ref()
                    .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                    .cloned()
                    .unwrap_or_else(|| panic!("handshake failed without a rustls error: {e}")),
            ),
        };
        let _ = server_task.await;
        outcome
    }

    #[tokio::test]
    async fn pinned_cert_handshake_roundtrip() {
        let key = KeyPair::generate().unwrap();
        let cert = self_signed(&key);
        let err = client_handshake(server_config(cert.clone(), &key_der(&key)), cert).await;
        assert_eq!(err, None);
    }

    #[tokio::test]
    async fn different_cert_fails_even_with_same_subject() {
        let key = KeyPair::generate().unwrap();
        let cert = self_signed(&key);
        let pin = self_signed(&KeyPair::generate().unwrap());
        let err = client_handshake(server_config(cert, &key_der(&key)), pin).await;
        assert_eq!(
            err,
            Some(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure
            ))
        );
    }

    /// 对端出示被固定的证书但不持有它的私钥：握手签名校验必须失败。
    #[tokio::test]
    async fn pinned_cert_with_other_private_key_fails_signature() {
        let key = KeyPair::generate().unwrap();
        let cert = self_signed(&key);
        let other = KeyPair::generate().unwrap();
        let err = client_handshake(server_config(cert.clone(), &key_der(&other)), cert).await;
        assert_eq!(
            err,
            Some(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature
            ))
        );
    }

    #[test]
    fn load_requires_exactly_one_pem() {
        let d = tempfile::tempdir().unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["test.local".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let pem = cert.pem();
        let p = d.path().join("cert.pem");
        fs::write(&p, pem.as_bytes()).unwrap();
        assert!(load_pinned_cert(&p).is_ok());
        fs::write(&p, format!("{pem}{pem}")).unwrap();
        assert!(load_pinned_cert(&p).is_err());
    }
}
