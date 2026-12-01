//! Sunshine 本机 HTTPS 管理 API 客户端。只连接 127.0.0.1:47990。

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, ServerName};
use serde_json::{Map, Value};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::sunshine::creds::AdminCredentials;
use crate::sunshine::pairing::{PairingId, PendingPairing, Pin};

/// 唯一允许连接的 Sunshine 管理地址。
pub const ADMIN_ADDR: SocketAddr = SocketAddr::new(
    std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)),
    47990,
);

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("connect error: {0}")]
    Connect(#[source] io::Error),
    #[error("TLS error")]
    Tls(String),
    #[error("HTTP transport error: {0}")]
    Transport(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("decode error")]
    Decode(String),
    #[error("request timed out")]
    Timeout,
    #[error("response body too large")]
    BodyTooLarge,
}

/// 校验 daemon.toml 将来的 admin_url：只接受 https://127.0.0.1:47990（末尾 / 可选）。
pub fn validate_admin_url(url: &str) -> Result<SocketAddr, ApiError> {
    let normalized = url.strip_suffix('/').unwrap_or(url);
    if normalized == "https://127.0.0.1:47990" {
        Ok(ADMIN_ADDR)
    } else {
        Err(ApiError::Decode(
            "admin_url must be https://127.0.0.1:47990".to_owned(),
        ))
    }
}

/// pinned-cert HTTPS API 客户端。
#[derive(Clone)]
pub struct SunshineApi {
    tls: Arc<rustls::ClientConfig>,
    auth: hyper::header::HeaderValue,
    timeout: Duration,
    addr: SocketAddr,
}

impl SunshineApi {
    pub fn new(pinned: CertificateDer<'static>, credentials: &AdminCredentials) -> Self {
        let tls = crate::sunshine::tls::client_config(pinned)
            .expect("ring client configuration is valid");
        let auth = credentials
            .basic_auth_value()
            .expect("generated credentials are valid header values");
        Self {
            tls,
            auth,
            timeout: Duration::from_secs(15),
            addr: ADMIN_ADDR,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_addr(mut self, addr: SocketAddr) -> Self {
        self.addr = addr;
        self
    }

    async fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
        use_timeout: bool,
    ) -> Result<Vec<u8>, ApiError> {
        let future = self.exchange_inner(method, path, body);
        if use_timeout {
            tokio::time::timeout(self.timeout, future)
                .await
                .map_err(|_| ApiError::Timeout)?
        } else {
            future.await
        }
    }

    async fn exchange_inner(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
    ) -> Result<Vec<u8>, ApiError> {
        let tcp = TcpStream::connect(self.addr)
            .await
            .map_err(ApiError::Connect)?;
        let connector = TlsConnector::from(Arc::clone(&self.tls));
        let name = ServerName::IpAddress(
            std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)).into(),
        );
        let tls = connector
            .connect(name, tcp)
            .await
            .map_err(|e| ApiError::Tls(e.to_string()))?;
        let io = TokioIo::new(tls);
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|e| ApiError::Transport(e.to_string()))?;

        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "127.0.0.1:47990")
            .header(AUTHORIZATION, self.auth.clone())
            .header(ACCEPT, "application/json");
        if body.is_some() {
            builder = builder.header(CONTENT_TYPE, "application/json");
        }
        let request = builder
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|e| ApiError::Decode(e.to_string()))?;
        let request_half = async move {
            let response = sender
                .send_request(request)
                .await
                .map_err(|e| ApiError::Transport(e.to_string()))?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED {
                return Err(ApiError::Unauthorized);
            }
            if !status.is_success() {
                return Err(ApiError::Status(status.as_u16()));
            }
            collect_body(response.into_body()).await
        };
        tokio::pin!(request_half);
        tokio::pin!(conn);
        tokio::select! {
            biased;
            result = &mut request_half => result,
            result = &mut conn => match result {
                Ok(()) => request_half.await,
                Err(e) => Err(ApiError::Transport(e.to_string())),
            },
        }
    }

    /// POST JSON；错误不含请求体。
    pub(crate) async fn post_json(&self, path: &str, body: String) -> Result<Vec<u8>, ApiError> {
        self.exchange(Method::POST, path, Some(body), true).await
    }

    async fn post_json_no_timeout(&self, path: &str, body: String) -> Result<Vec<u8>, ApiError> {
        self.exchange(Method::POST, path, Some(body), false).await
    }

    async fn delete_json(&self, path: &str, body: String) -> Result<Vec<u8>, ApiError> {
        self.exchange(Method::DELETE, path, Some(body), true).await
    }

    fn decode_json(bytes: &[u8]) -> Result<Value, ApiError> {
        serde_json::from_slice(bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn get_config(&self) -> Result<Map<String, Value>, ApiError> {
        let bytes = self
            .exchange(Method::GET, "/api/config", None, true)
            .await?;
        match Self::decode_json(&bytes)? {
            Value::Object(m) => Ok(m),
            _ => Err(ApiError::Decode("config is not an object".to_owned())),
        }
    }

    pub async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
        let bytes = self.exchange(Method::GET, "/api/pin", None, true).await?;
        let json = Self::decode_json(&bytes)?;
        let Some(items) = json.get("pairings").and_then(Value::as_array) else {
            return Err(ApiError::Decode("missing pairings array".to_owned()));
        };
        let mut out = Vec::new();
        for item in items {
            let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let address = item
                .get("address")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Ok(id) = id.parse::<PairingId>() {
                out.push(PendingPairing { id, name, address });
            }
        }
        Ok(out)
    }

    /// 提交 PIN。 Sunshine 错误 PIN 会阻塞较久，因此此请求自身不设 15 秒超时，
    /// 由 pairing 代码的 select! 与 post_deadline 统一治理。
    pub async fn submit_pin(
        &self,
        id: &PairingId,
        pin: &Pin,
        name: &str,
    ) -> Result<bool, ApiError> {
        let body = serde_json::json!({
            "pairing_id": id.as_str(),
            "pin": pin.as_str(),
            "name": name,
        })
        .to_string();
        let bytes = self.post_json_no_timeout("/api/pin", body).await?;
        Ok(Self::decode_json(&bytes)?
            .get("status")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    pub async fn cancel_pairing(&self, id: &PairingId) -> Result<bool, ApiError> {
        let body = serde_json::json!({ "pairing_id": id.as_str() }).to_string();
        let bytes = self.delete_json("/api/pin", body).await?;
        Ok(Self::decode_json(&bytes)?
            .get("status")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    /// GET /api/clients/list：返回 (name, uuid) 列表。
    pub async fn clients_list(&self) -> Result<Vec<(String, String)>, ApiError> {
        let bytes = self
            .exchange(Method::GET, "/api/clients/list", None, true)
            .await?;
        let json = Self::decode_json(&bytes)?;
        let mut out = Vec::new();
        let items = json
            .get("named_certs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let uuid = item
                .get("uuid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            out.push((name, uuid));
        }
        Ok(out)
    }

    /// POST /api/clients/unpair。
    pub async fn unpair(&self, uuid: &str) -> Result<bool, ApiError> {
        let body = serde_json::json!({ "uuid": uuid }).to_string();
        let bytes = self.post_json("/api/clients/unpair", body).await?;
        Ok(Self::decode_json(&bytes)?
            .get("status")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    pub async fn permissions(&self) -> Result<Vec<SunshinePermission>, ApiError> {
        let bytes = self
            .exchange(Method::GET, "/api/permissions", None, true)
            .await?;
        let json = Self::decode_json(&bytes)?;
        let Some(items) = json.get("permissions").and_then(Value::as_array) else {
            return Err(ApiError::Decode("missing permissions array".to_owned()));
        };
        let mut out = Vec::new();
        for item in items {
            out.push(SunshinePermission {
                id: item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                status: item
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                required: item
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                verifiable: item
                    .get("verifiable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        Ok(out)
    }
}

async fn collect_body(body: Incoming) -> Result<Vec<u8>, ApiError> {
    let limited = Limited::new(body, 1024 * 1024);
    let collected = limited.collect().await;
    match collected {
        Ok(c) => Ok(c.to_bytes().to_vec()),
        Err(e) => {
            if e.downcast_ref::<http_body_util::LengthLimitError>()
                .is_some()
            {
                Err(ApiError::BodyTooLarge)
            } else {
                Err(ApiError::Decode(e.to_string()))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SunshinePermission {
    pub id: String,
    pub status: String,
    pub required: bool,
    pub verifiable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sunshine::creds::AdminCredentials;
    use http_body_util::Full;
    use hyper::service::service_fn;
    use hyper::{Response, StatusCode};
    use rcgen::{CertificateParams, KeyPair};
    use rustls::pki_types::PrivateKeyDer;
    use rustls_pki_types::pem::PemObject;
    use std::sync::{Arc as StdArc, Mutex};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    type Observations = StdArc<Mutex<Vec<String>>>;

    async fn mock_server(
        observations: Observations,
        unauthorized: bool,
    ) -> (SocketAddr, CertificateDer<'static>) {
        let key_pair = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key_pair)
            .unwrap();
        let pinned = cert.der().clone();
        let key = PrivateKeyDer::from_pem_slice(key_pair.serialize_pem().as_bytes()).unwrap();
        let server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let acceptor = acceptor.clone();
                let observations = StdArc::clone(&observations);
                tokio::spawn(async move {
                    let tls = acceptor.accept(stream).await.unwrap();
                    let io = TokioIo::new(tls);
                    let service = service_fn(move |req: Request<Incoming>| {
                        let observations = StdArc::clone(&observations);
                        async move {
                            let method = req.method().clone();
                            let path = req.uri().path().to_owned();
                            assert_eq!(req.headers().get(HOST).unwrap(), "127.0.0.1:47990");
                            assert_eq!(
                                req.headers().get(AUTHORIZATION).unwrap(),
                                "Basic d3MtYWRtaW46dGVzdC1wYXNz"
                            );
                            assert!(req.headers().get(hyper::header::ORIGIN).is_none());
                            assert!(req.headers().get(hyper::header::REFERER).is_none());
                            if matches!(method, Method::POST | Method::DELETE) {
                                assert_eq!(
                                    req.headers().get(CONTENT_TYPE).unwrap(),
                                    "application/json"
                                );
                            }
                            let body = req.into_body().collect().await.unwrap().to_bytes();
                            let body_text = String::from_utf8_lossy(&body).into_owned();
                            observations
                                .lock()
                                .unwrap()
                                .push(format!("{method} {path} {body_text}"));
                            let (status, response) = if unauthorized {
                                (StatusCode::UNAUTHORIZED, "{}".to_owned())
                            } else {
                                match (method.as_str(), path.as_str()) {
                                    ("GET", "/api/config") => (StatusCode::OK, r#"{"version":"2026.1128.53041","platform":"macos"}"#.to_owned()),
                                    ("GET", "/api/pin") => (StatusCode::OK, r#"{"pairings":[{"id":"0123456789abcdef0123456789abcdef","name":"roth","address":"192.0.2.10"}]}"#.to_owned()),
                                    ("POST", "/api/pin") => {
                                        let json: Value = serde_json::from_str(&body_text).unwrap();
                                        assert_eq!(json.get("pairing_id").unwrap(), "0123456789abcdef0123456789abcdef");
                                        assert_eq!(json.get("pin").unwrap(), "1234");
                                        assert_eq!(json.get("name").unwrap(), "client");
                                        (StatusCode::OK, r#"{"status":true}"#.to_owned())
                                    }
                                    ("DELETE", "/api/pin") => {
                                        let json: Value = serde_json::from_str(&body_text).unwrap();
                                        assert_eq!(json.get("pairing_id").unwrap(), "0123456789abcdef0123456789abcdef");
                                        (StatusCode::OK, r#"{"status":true}"#.to_owned())
                                    }
                                    ("GET", "/api/permissions") => (StatusCode::OK, r#"{"permissions":[{"id":"input","status":"granted","required":true,"verifiable":true,"requestable":false}]}"#.to_owned()),
                                    _ => (StatusCode::NOT_FOUND, "{}".to_owned()),
                                }
                            };
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(status)
                                    .header(CONTENT_TYPE, "application/json")
                                    .body(Full::new(Bytes::from(response)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, service)
                        .await;
                });
            }
        });
        (addr, pinned)
    }

    fn client(addr: SocketAddr, pinned: CertificateDer<'static>) -> SunshineApi {
        let creds = AdminCredentials::for_test("ws-admin", "test-pass");
        SunshineApi::new(pinned, &creds)
            .with_addr(addr)
            .with_timeout(Duration::from_secs(5))
    }

    #[tokio::test]
    async fn config_pending_post_delete_and_permissions() {
        let observations = Observations::default();
        let (addr, pinned) = mock_server(StdArc::clone(&observations), false).await;
        let api = client(addr, pinned);
        let config = api.get_config().await.unwrap();
        assert_eq!(config.get("version").unwrap(), "2026.1128.53041");
        let pending = api.pending_pairings().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].name, "roth");
        assert_eq!(pending[0].address, "192.0.2.10");
        let pin = Pin::new("1234").unwrap();
        assert!(
            api.submit_pin(&pending[0].id, &pin, "client")
                .await
                .unwrap()
        );
        assert!(api.cancel_pairing(&pending[0].id).await.unwrap());
        let permissions = api.permissions().await.unwrap();
        assert_eq!(permissions[0].id, "input");
        assert_eq!(permissions[0].status, "granted");
        assert!(permissions[0].required);
        assert!(permissions[0].verifiable);
        let calls = observations.lock().unwrap().clone();
        assert!(calls.iter().any(|x| x.starts_with("GET /api/config")));
        assert!(calls.iter().any(|x| x.starts_with("GET /api/pin ")));
        assert!(calls.iter().any(|x| x.starts_with("POST /api/pin {")));
        assert!(calls.iter().any(|x| x.starts_with("DELETE /api/pin {")));
        assert!(calls.iter().any(|x| x.starts_with("GET /api/permissions")));
    }

    #[tokio::test]
    async fn unauthorized_maps_to_api_error() {
        let observations = Observations::default();
        let (addr, pinned) = mock_server(observations, true).await;
        let api = client(addr, pinned);
        assert!(matches!(
            api.get_config().await,
            Err(ApiError::Unauthorized)
        ));
    }

    #[tokio::test]
    async fn timeout_drops_connection_promptly() {
        let key_pair = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key_pair)
            .unwrap();
        let pinned = cert.der().clone();
        let key = PrivateKeyDer::from_pem_slice(key_pair.serialize_pem().as_bytes()).unwrap();
        let server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(stream).await.unwrap();
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut buf = [0u8; 1024];
                loop {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                let _ = closed_tx.send(());
            });
        });

        let creds = AdminCredentials::for_test("ws-admin", "test-pass");
        let api = SunshineApi::new(pinned, &creds)
            .with_addr(addr)
            .with_timeout(Duration::from_millis(200));
        assert!(matches!(api.get_config().await, Err(ApiError::Timeout)));
        assert!(
            tokio::time::timeout(Duration::from_secs(1), closed_rx)
                .await
                .is_ok(),
            "server did not observe connection close"
        );
    }

    #[tokio::test]
    async fn clean_connection_close_after_complete_response_still_succeeds() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let key_pair = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key_pair)
            .unwrap();
        let pinned = cert.der().clone();
        let key = PrivateKeyDer::from_pem_slice(key_pair.serialize_pem().as_bytes()).unwrap();
        let server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(stream).await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = tls.read(&mut buf).await;
            let body = br#"{"version":"2026.1128.53041","platform":"macos"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            tls.write_all(response.as_bytes()).await.unwrap();
            tls.write_all(body).await.unwrap();
            tls.shutdown().await.unwrap();
        });

        let api = client(addr, pinned);
        let config = api.get_config().await.unwrap();
        assert_eq!(config.get("version").unwrap(), "2026.1128.53041");
    }

    #[test]
    fn validate_admin_url_accepts_only_loopback_literal() {
        assert_eq!(
            validate_admin_url("https://127.0.0.1:47990").unwrap(),
            ADMIN_ADDR
        );
        assert_eq!(
            validate_admin_url("https://127.0.0.1:47990/").unwrap(),
            ADMIN_ADDR
        );
        assert!(validate_admin_url("http://127.0.0.1:47990").is_err());
        assert!(validate_admin_url("https://localhost:47990").is_err());
        assert!(validate_admin_url("https://127.0.0.1:47991").is_err());
        assert!(validate_admin_url("https://0.0.0.0:47990").is_err());
    }
}
