//! ws-local UDS 服务：只提供 trust.* 方法，信封是 ws-proto 的 LocalMessage。

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tracing::warn;
use ws_proto::frame::{MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header};
use ws_proto::version::API_MIN_REVISION;

impl Drop for UdsServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 最大并发 UDS 连接数。
const MAX_CONNECTIONS: usize = 8;
/// 首帧（LocalHello）超时。
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// 空闲超时。
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

// ---- 帧读写 ----

pub async fn read_frame_async(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    let len = parse_frame_header(header, MAX_CONTROL_FRAME_LEN)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    Ok(payload)
}

pub async fn write_frame_async<T: minicbor::Encode<()>>(
    stream: &mut UnixStream,
    value: &T,
) -> io::Result<()> {
    let bytes = encode_frame(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    stream.write_all(&bytes).await?;
    Ok(())
}

// ---- 参数编解码小工具 ----

pub fn encode_text_map(entries: &[(&str, &str)]) -> ws_proto::RawCbor {
    let mut buf = Vec::new();
    let mut enc = minicbor::Encoder::new(&mut buf);
    let _ = enc.map(entries.len() as u64);
    for (k, v) in entries {
        let _ = enc.str(k);
        let _ = enc.str(v);
    }
    ws_proto::RawCbor::from_bytes(buf).expect("text map cbor")
}

fn decode_params_map(
    params: Option<&ws_proto::RawCbor>,
) -> Result<Vec<(String, ParamValue)>, minicbor::decode::Error> {
    let Some(raw) = params else {
        return Ok(Vec::new());
    };
    let mut d = minicbor::Decoder::new(raw.as_bytes());
    let mut out = Vec::new();
    if let Some(len) = d.map()? {
        for _ in 0..len {
            let key = d.str()?.to_owned();
            let value = match d.datatype()? {
                minicbor::data::Type::String => ParamValue::Text(d.str()?.to_owned()),
                minicbor::data::Type::Bool => ParamValue::Bool(d.bool()?),
                _ => {
                    d.skip()?;
                    ParamValue::Skipped
                }
            };
            out.push((key, value));
        }
    }
    Ok(out)
}

#[derive(Debug)]
#[allow(dead_code)]
enum ParamValue {
    Text(String),
    Bool(bool),
    Skipped,
}

fn param_text<'a>(params: &'a [(String, ParamValue)], key: &str) -> Option<&'a str> {
    params.iter().find_map(|(k, v)| {
        if k == key {
            if let ParamValue::Text(t) = v {
                Some(t.as_str())
            } else {
                None
            }
        } else {
            None
        }
    })
}

// ---- 服务端 ----

pub struct UdsServer {
    path: PathBuf,
    listener: UnixListener,
}

impl UdsServer {
    /// 绑定 UDS；调用方必须已持有 TrustLock（删除陈旧 socket 因此安全）。
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            crate::fsutil::ensure_private_dir(parent)?;
        }
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            path: path.to_path_buf(),
            listener,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.path);
    }

    /// accept 循环直到 cancel 通知。
    pub async fn run(
        self,
        trust: Arc<crate::service::TrustManager>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        let semaphore = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            tokio::select! {
                accept = self.listener.accept() => {
                    match accept {
                        Ok((stream, _)) => {
                            let permit = match semaphore.clone().try_acquire_owned() {
                                Ok(p) => p,
                                Err(_) => {
                                    drop(stream);
                                    continue;
                                }
                            };
                            let trust2 = trust.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                handle_connection(stream, trust2).await;
                            });
                        }
                        Err(e) => {
                            warn!(error = %e, "uds accept failed");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
                changed = stop.changed() => {
                    if changed.is_ok() && *stop.borrow() {
                        break;
                    }
                }
            }
        }
        self.cleanup();
    }
}

async fn handle_connection(mut stream: UnixStream, trust: Arc<crate::service::TrustManager>) {
    // 只接受同 uid 的本机进程。
    let cred = match stream.peer_cred() {
        Ok(c) => c,
        Err(_) => return,
    };
    if cred.uid() != crate::platform::current_uid() {
        return;
    }
    // 首帧必须是 LocalHello 且 api_revision 兼容。
    let hello = tokio::time::timeout(HELLO_TIMEOUT, read_frame_async(&mut stream)).await;
    let Ok(Ok(payload)) = hello else {
        return;
    };
    let Ok(ws_proto::local::LocalMessage::LocalHello(hello)) =
        decode_payload::<ws_proto::local::LocalMessage>(&payload)
    else {
        return;
    };
    if hello.api_revision < API_MIN_REVISION {
        return;
    }
    loop {
        let frame = tokio::time::timeout(IDLE_TIMEOUT, read_frame_async(&mut stream)).await;
        let Ok(Ok(payload)) = frame else {
            return;
        };
        // hello 之后只接受 Request；其它任何帧或解码失败一律关闭连接。
        let Ok(ws_proto::local::LocalMessage::Request(req)) =
            decode_payload::<ws_proto::local::LocalMessage>(&payload)
        else {
            return;
        };
        let response = dispatch(&req, &trust).await;
        let frame_out = ws_proto::local::LocalMessage::Response(response);
        if write_frame_async(&mut stream, &frame_out).await.is_err() {
            return;
        }
    }
}

fn err_response(
    req: &ws_proto::local::LocalRequest,
    code: ws_proto::error_code::ErrorCode,
    message: impl Into<String>,
) -> ws_proto::local::LocalResponse {
    ws_proto::local::LocalResponse {
        request_id: req.request_id,
        method: req.method,
        outcome: Err(ws_proto::wire::rpc::WireError {
            code,
            message: message.into(),
        }),
    }
}

fn ok_response(
    req: &ws_proto::local::LocalRequest,
    raw: ws_proto::RawCbor,
) -> ws_proto::local::LocalResponse {
    ws_proto::local::LocalResponse {
        request_id: req.request_id,
        method: req.method,
        outcome: Ok(raw),
    }
}

fn encode_result_map(entries: &[(&str, ResultValue)]) -> ws_proto::RawCbor {
    let mut buf = Vec::new();
    let mut enc = minicbor::Encoder::new(&mut buf);
    let _ = enc.map(entries.len() as u64);
    for (k, v) in entries {
        let _ = enc.str(k);
        match v {
            ResultValue::Bool(b) => {
                let _ = enc.bool(*b);
            }
            ResultValue::Text(t) => {
                let _ = enc.str(t);
            }
        }
    }
    ws_proto::RawCbor::from_bytes(buf).expect("result map cbor")
}

#[allow(dead_code)]
enum ResultValue {
    Bool(bool),
    Text(String),
}

async fn dispatch(
    req: &ws_proto::local::LocalRequest,
    trust: &Arc<crate::service::TrustManager>,
) -> ws_proto::local::LocalResponse {
    use ws_proto::error_code::ErrorCode;
    use ws_proto::local::LocalMethod;
    // delivery 接受但忽略：UDS 是可靠有序传输。
    let params = match decode_params_map(req.params.as_ref()) {
        Ok(p) => p,
        Err(_) => return err_response(req, ErrorCode::InvalidParams, "invalid params encoding"),
    };
    match req.method {
        LocalMethod::TrustList => {
            let clients = trust.list().await;
            let mut buf = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut buf);
            let _ = enc.map(1);
            let _ = enc.str("clients");
            let _ = enc.array(clients.len() as u64);
            for c in &clients {
                let _ = enc.map(3);
                let _ = enc.str("spki_sha256");
                let _ = enc.str(&c.spki_sha256.to_string());
                let _ = enc.str("label");
                let _ = enc.str(&c.label);
                let _ = enc.str("added_at");
                let _ = enc.str(&c.added_at.to_string());
            }
            ok_response(
                req,
                ws_proto::RawCbor::from_bytes(buf).expect("clients cbor"),
            )
        }
        LocalMethod::TrustAddClient => {
            let (Some(spki), Some(label)) = (
                param_text(&params, "spki_sha256"),
                param_text(&params, "label"),
            ) else {
                return err_response(req, ErrorCode::InvalidParams, "need spki_sha256 and label");
            };
            let normalized = crate::trust::normalize_spki(spki);
            if normalized.parse::<ws_core::HostId>().is_err() {
                return err_response(req, ErrorCode::InvalidParams, "invalid spki_sha256");
            }
            match trust.add_client(&normalized, label).await {
                Ok(created) => ok_response(
                    req,
                    encode_result_map(&[("created", ResultValue::Bool(created))]),
                ),
                Err(crate::trust::TrustError::Invalid { reason, .. }) => {
                    err_response(req, ErrorCode::InvalidParams, reason)
                }
                Err(e) => err_response(req, ErrorCode::Internal, e.to_string()),
            }
        }
        LocalMethod::TrustRemove => {
            let Some(spki) = param_text(&params, "spki_sha256") else {
                return err_response(req, ErrorCode::InvalidParams, "need spki_sha256");
            };
            match trust.remove(spki).await {
                Ok(removed) => ok_response(
                    req,
                    encode_result_map(&[("removed", ResultValue::Bool(removed))]),
                ),
                Err(crate::trust::TrustError::Invalid { reason, .. }) => {
                    err_response(req, ErrorCode::InvalidParams, reason)
                }
                Err(e) => err_response(req, ErrorCode::Internal, e.to_string()),
            }
        }
        LocalMethod::TrustPairOpen => err_response(
            req,
            ErrorCode::NotSupported,
            "trust.pair_open is not supported before R6",
        ),
        LocalMethod::Unknown => err_response(req, ErrorCode::UnknownMethod, "unknown method"),
        _ => err_response(
            req,
            ErrorCode::NotSupported,
            "ws-daemon UDS only serves trust.*",
        ),
    }
}

/// CLI 客户端助手：连接、Hello、一个请求、一个响应。
pub async fn call_once(
    path: &Path,
    request: &ws_proto::local::LocalRequest,
) -> Result<ws_proto::local::LocalResponse, String> {
    let mut stream = UnixStream::connect(path)
        .await
        .map_err(|e| format!("connect {}: {e}", path.display()))?;
    let hello = ws_proto::local::LocalMessage::LocalHello(ws_proto::local::LocalHello {
        api_revision: ws_proto::version::API_REVISION,
        client_kind: ws_proto::local::ClientKind::Cli,
        pid: std::process::id(),
    });
    write_frame_async(&mut stream, &hello)
        .await
        .map_err(|e| format!("write hello: {e}"))?;
    let frame = ws_proto::local::LocalMessage::Request(request.clone());
    write_frame_async(&mut stream, &frame)
        .await
        .map_err(|e| format!("write request: {e}"))?;
    let payload = tokio::time::timeout(Duration::from_secs(10), read_frame_async(&mut stream))
        .await
        .map_err(|_| "response timeout".to_owned())?
        .map_err(|e| format!("read response: {e}"))?;
    match decode_payload::<ws_proto::local::LocalMessage>(&payload)
        .map_err(|e| format!("decode response: {e}"))?
    {
        ws_proto::local::LocalMessage::Response(resp) => Ok(resp),
        _ => Err("unexpected frame type".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::local::{LocalMethod, LocalRequest};

    fn request(method: LocalMethod, params: Option<ws_proto::RawCbor>) -> LocalRequest {
        LocalRequest {
            request_id: ws_proto::wire::ids::RequestId::from([1u8; 16]),
            delivery: ws_proto::wire::rpc::Delivery::AtLeastOnce,
            method,
            params,
        }
    }

    #[tokio::test]
    async fn uds_server_trust_methods() {
        use crate::service::{HandleSlot, TrustManager};
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("ws.sock");
        let trust_path = tmp.path().join("trust.toml");
        let store = crate::trust::TrustStore::load(&trust_path).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let tm = Arc::new(TrustManager::new(store, tls, HandleSlot::new()));
        let server = UdsServer::bind(&sock).unwrap();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(server.run(tm, stop_rx));

        async fn call(
            sock: &std::path::Path,
            method: LocalMethod,
            params: Option<ws_proto::RawCbor>,
        ) -> ws_proto::local::LocalResponse {
            let req = request(method, params);
            call_once(sock, &req).await.unwrap()
        }

        /// 手工编码一个 method 为任意文本的 request 帧，读取响应。
        async fn call_raw_method(
            sock: &std::path::Path,
            method: &str,
        ) -> ws_proto::local::LocalResponse {
            let mut stream = tokio::net::UnixStream::connect(sock).await.unwrap();
            let hello = ws_proto::local::LocalMessage::LocalHello(ws_proto::local::LocalHello {
                api_revision: ws_proto::version::API_REVISION,
                client_kind: ws_proto::local::ClientKind::Cli,
                pid: std::process::id(),
            });
            write_frame_async(&mut stream, &hello).await.unwrap();
            let mut buf = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut buf);
            let _ = enc.map(4);
            let _ = enc.str("type");
            let _ = enc.str("request");
            let _ = enc.str("request_id");
            let _ = enc.bytes(&[9u8; 16]);
            let _ = enc.str("delivery");
            let _ = enc.str("at_least_once");
            let _ = enc.str("method");
            let _ = enc.str(method);
            let frame = encode_frame(&ws_proto::RawCbor::from_bytes(buf).unwrap()).unwrap();
            use tokio::io::AsyncWriteExt as _;
            stream.write_all(&frame).await.unwrap();
            let payload = read_frame_async(&mut stream).await.unwrap();
            let ws_proto::local::LocalMessage::Response(resp) =
                decode_payload::<ws_proto::local::LocalMessage>(&payload).unwrap()
            else {
                panic!("expected response")
            };
            resp
        }

        // list 空
        let resp = call(&sock, LocalMethod::TrustList, None).await;
        assert!(resp.outcome.is_ok());
        // add
        let spki = "aa".repeat(32);
        let params = encode_text_map(&[("spki_sha256", &spki), ("label", "nodev")]);
        let resp = call(&sock, LocalMethod::TrustAddClient, Some(params)).await;
        let Ok(raw) = resp.outcome else {
            panic!("add failed")
        };
        let text = String::from_utf8_lossy(raw.as_bytes()).into_owned();
        assert!(raw.as_bytes().len() < 64, "{text}");
        // remove
        let params = encode_text_map(&[("spki_sha256", &spki)]);
        let resp = call(&sock, LocalMethod::TrustRemove, Some(params)).await;
        assert!(resp.outcome.is_ok());
        // pair_open → not_supported
        let resp = call(&sock, LocalMethod::TrustPairOpen, None).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::NotSupported
        );
        // hosts.list（目录内）→ not_supported
        let resp = call(&sock, LocalMethod::HostsList, None).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::NotSupported
        );
        // 未知 → unknown_method，响应 method 写 Unknown。
        // 类型化编码器拒绝编码 Unknown，因此手工构造 method 文本落线的请求帧。
        let resp = call_raw_method(&sock, "bogus.method").await;
        let err = resp.outcome.as_ref().unwrap_err();
        assert_eq!(err.code, ws_proto::error_code::ErrorCode::UnknownMethod);
        assert_eq!(resp.method, LocalMethod::Unknown);
        // bad params → invalid_params
        let resp = call(&sock, LocalMethod::TrustAddClient, None).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::InvalidParams
        );
        // 非 hello 首帧 ⇒ 关闭
        {
            let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
            let req = request(LocalMethod::TrustList, None);
            let frame = ws_proto::local::LocalMessage::Request(req);
            write_frame_async(&mut stream, &frame).await.unwrap();
            let result =
                tokio::time::timeout(Duration::from_secs(2), read_frame_async(&mut stream)).await;
            assert!(result.is_err() || matches!(result, Ok(Err(_))));
        }
        // hello 之后的非 Request 帧 ⇒ 关闭
        {
            let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
            let hello = ws_proto::local::LocalMessage::LocalHello(ws_proto::local::LocalHello {
                api_revision: ws_proto::version::API_REVISION,
                client_kind: ws_proto::local::ClientKind::Cli,
                pid: std::process::id(),
            });
            write_frame_async(&mut stream, &hello).await.unwrap();
            let bogus =
                ws_proto::local::LocalMessage::ResyncRequired(ws_proto::local::ResyncRequired {});
            write_frame_async(&mut stream, &bogus).await.unwrap();
            let result =
                tokio::time::timeout(Duration::from_secs(2), read_frame_async(&mut stream)).await;
            assert!(result.is_err() || matches!(result, Ok(Err(_))));
        }
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        assert!(!sock.exists(), "socket removed on shutdown");
    }
}
