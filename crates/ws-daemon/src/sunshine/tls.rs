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

    async fn serve_once(
        listener: TcpListener,
        cert: CertificateDer<'static>,
        key: PrivateKeyDer<'static>,
    ) {
        let mut server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        server.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let (stream, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(stream).await.unwrap();
        let mut buf = [0u8; 4];
        tls.read_exact(&mut buf).await.unwrap();
        tls.write_all(&buf).await.unwrap();
    }

    async fn handshake_case(mismatch_key: bool, pin_other: bool) -> bool {
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new(vec!["test.local".to_owned()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        let cert_der = cert.der().clone();
        let server_key: PrivateKeyDer<'static> = if mismatch_key {
            PrivateKeyDer::from_pem_slice(KeyPair::generate().unwrap().serialize_pem().as_bytes())
                .unwrap()
        } else {
            PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap()
        };
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_once(listener, cert_der.clone(), server_key));
        let pin = if pin_other {
            let other_key = KeyPair::generate().unwrap();
            CertificateParams::new(vec!["test.local".to_owned()])
                .unwrap()
                .self_signed(&other_key)
                .unwrap()
                .der()
                .clone()
        } else {
            cert_der.clone()
        };
        let cfg = client_config(pin).unwrap();
        let connector = TlsConnector::from(cfg);
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let name = ServerName::try_from("test.local").unwrap().to_owned();
        let result = connector.connect(name, tcp).await;
        if mismatch_key {
            server.abort();
            return false;
        }
        match result {
            Ok(mut tls) => {
                tls.write_all(b"ping").await.unwrap();
                let mut buf = [0u8; 4];
                let ok = tls.read_exact(&mut buf).await.is_ok() && &buf == b"ping";
                server.await.unwrap();
                ok
            }
            Err(_) => {
                server.abort();
                false
            }
        }
    }

    #[tokio::test]
    async fn pinned_cert_handshake_roundtrip() {
        assert!(handshake_case(false, false).await);
    }

    #[tokio::test]
    async fn different_cert_fails_even_with_same_subject() {
        assert!(!handshake_case(false, true).await);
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
