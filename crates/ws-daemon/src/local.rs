//! ws-local UDS 服务：只提供 trust.* 方法，信封是 ws-proto 的 LocalMessage。

use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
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
        if !self.cleaned {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 最大并发 UDS 连接数。
const MAX_CONNECTIONS: usize = 8;
/// 首帧（LocalHello）超时。
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// 单条响应的写入超时（02 § 4.1：10 s 内写不完即关闭连接）；单测缩短。
#[cfg(not(test))]
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(test)]
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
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
    listener: Option<UnixListener>,
    cleaned: bool,
}

impl UdsServer {
    /// 绑定 UDS；调用方必须已持有 TrustLock（删除陈旧 socket 因此安全）。
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            crate::fsutil::ensure_private_dir(parent)?;
        }
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(meta) => {
                let is_socket = meta.file_type().is_socket();
                let owned = meta.uid() == crate::platform::current_uid();
                if is_socket && owned {
                    std::fs::remove_file(path)?;
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "{} exists and is not a stale socket owned by this user; refusing to remove",
                            path.display()
                        ),
                    ));
                }
            }
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            path: path.to_path_buf(),
            listener: Some(listener),
            cleaned: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn cleanup(&mut self) {
        if !self.cleaned {
            let _ = std::fs::remove_file(&self.path);
            self.cleaned = true;
        }
    }

    /// accept 循环直到 stop 通知；退出前停止接受新连接、清理 socket 并等待在途写入完成。
    pub async fn run(
        mut self,
        trust: Arc<crate::service::TrustManager>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        let semaphore = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut tasks = tokio::task::JoinSet::new();
        while !*stop.borrow() {
            while tasks.try_join_next().is_some() {}
            let Some(listener) = self.listener.as_ref() else {
                break;
            };
            tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        break;
                    }
                }
                accept = listener.accept() => {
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
                            let stop2 = stop.clone();
                            tasks.spawn(async move {
                                let _permit = permit;
                                handle_connection(stream, trust2, stop2).await;
                            });
                        }
                        Err(e) => {
                            warn!(error = %e, "uds accept failed");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
            }
        }
        drop(self.listener.take());
        self.cleanup();
        while tasks.join_next().await.is_some() {}
    }
}

async fn wait_stop(stop: &mut tokio::sync::watch::Receiver<bool>) {
    if *stop.borrow() {
        return;
    }
    while stop.changed().await.is_ok() {
        if *stop.borrow() {
            return;
        }
    }
}

async fn handle_connection(
    mut stream: UnixStream,
    trust: Arc<crate::service::TrustManager>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    // 只接受同 uid 的本机进程。
    let cred = match stream.peer_cred() {
        Ok(c) => c,
        Err(_) => return,
    };
    if cred.uid() != crate::platform::current_uid() {
        return;
    }
    // 首帧必须是 LocalHello 且 api_revision 兼容。
    let payload = tokio::select! {
        biased;
        _ = wait_stop(&mut stop) => return,
        hello = tokio::time::timeout(HELLO_TIMEOUT, read_frame_async(&mut stream)) => {
            let Ok(Ok(payload)) = hello else {
                return;
            };
            payload
        }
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
        let payload = tokio::select! {
            biased;
            _ = wait_stop(&mut stop) => return,
            frame = tokio::time::timeout(IDLE_TIMEOUT, read_frame_async(&mut stream)) => {
                let Ok(Ok(payload)) = frame else {
                    return;
                };
                payload
            }
        };
        // hello 之后只接受 Request；其它任何帧或解码失败一律关闭连接。
        let Ok(ws_proto::local::LocalMessage::Request(req)) =
            decode_payload::<ws_proto::local::LocalMessage>(&payload)
        else {
            return;
        };
        let response = dispatch(&req, &trust).await;
        let frame_out = ws_proto::local::LocalMessage::Response(response);
        let write = write_frame_async(&mut stream, &frame_out);
        match tokio::time::timeout(WRITE_TIMEOUT, write).await {
            Ok(Ok(())) => {}
            _ => return,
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

pub(crate) fn encode_typed_payload<T: minicbor::Encode<()>>(value: &T) -> ws_proto::RawCbor {
    let mut buf = Vec::new();
    let mut enc = minicbor::Encoder::new(&mut buf);
    value
        .encode(&mut enc, &mut ())
        .expect("typed local payload");
    ws_proto::RawCbor::from_bytes(buf).expect("typed local cbor")
}

async fn dispatch(
    req: &ws_proto::local::LocalRequest,
    trust: &Arc<crate::service::TrustManager>,
) -> ws_proto::local::LocalResponse {
    use ws_proto::error_code::ErrorCode;
    use ws_proto::local::LocalMethod;
    // delivery 接受但忽略：UDS 是可靠有序传输。
    // 先分类方法：未实现与未知方法不看参数；只有实际处理的方法解码参数。
    let decode = || decode_params_map(req.params.as_ref()).ok();
    match req.method {
        LocalMethod::TrustList => {
            let Some(_params) = decode() else {
                return err_response(req, ErrorCode::InvalidParams, "invalid params encoding");
            };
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
            let Some(params) = decode() else {
                return err_response(req, ErrorCode::InvalidParams, "invalid params encoding");
            };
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
            let Some(params) = decode() else {
                return err_response(req, ErrorCode::InvalidParams, "invalid params encoding");
            };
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
        LocalMethod::TrustPairOpen => {
            let ttl_s = match req.params.as_ref() {
                Some(raw) => match decode_payload::<ws_proto::local::LocalTrustPairOpenParams>(
                    raw.as_bytes(),
                ) {
                    Ok(params) => params.ttl_s.unwrap_or(120),
                    Err(_) => {
                        return err_response(
                            req,
                            ErrorCode::InvalidParams,
                            "invalid pair window params",
                        );
                    }
                },
                None => 120,
            };
            let opened = match trust.open_pair_window(ttl_s) {
                Ok(opened) => opened,
                Err(ws_core::cpace::PairWindowError::InvalidTtl) => {
                    return err_response(
                        req,
                        ErrorCode::InvalidParams,
                        "ttl_s must be in 10..=300",
                    );
                }
                Err(ws_core::cpace::PairWindowError::Busy) => {
                    return err_response(req, ErrorCode::PairBusy, "a pair window is already open");
                }
                Err(ws_core::cpace::PairWindowError::Closed) => {
                    return err_response(req, ErrorCode::PairWindowClosed, "pair window is closed");
                }
            };
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let expires_at_ms = now_ms
                .saturating_add(u128::from(opened.ttl_s) * 1000)
                .min(u128::from(u64::MAX)) as u64;
            ok_response(
                req,
                encode_typed_payload(&ws_proto::local::LocalTrustPairOpenResult {
                    code: String::from_utf8(opened.code.as_bytes().to_vec())
                        .expect("pair code is ASCII"),
                    ttl_s: opened.ttl_s,
                    expires_at_ms,
                    max_attempts: ws_core::cpace::PAIR_WINDOW_MAX_ATTEMPTS,
                }),
            )
        }
        LocalMethod::TrustPairClose => {
            if let Some(raw) = req.params.as_ref()
                && decode_payload::<ws_proto::local::LocalTrustPairCloseParams>(raw.as_bytes())
                    .is_err()
            {
                return err_response(req, ErrorCode::InvalidParams, "invalid pair close params");
            }
            let closed = trust.close_pair_window();
            ok_response(
                req,
                encode_typed_payload(&ws_proto::local::LocalTrustPairCloseResult { closed }),
            )
        }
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

    async fn read_closed_without_bytes(stream: &mut UnixStream) -> Result<(), String> {
        let mut byte = [0u8; 1];
        match tokio::time::timeout(Duration::from_secs(2), stream.read(&mut byte)).await {
            Ok(Ok(0)) => Ok(()),
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::UnexpectedEof
                ) =>
            {
                Ok(())
            }
            Ok(Ok(n)) => Err(format!(
                "server sent {n} unexpected byte(s) ({:#x}) instead of closing",
                byte[0]
            )),
            Ok(Err(e)) => Err(format!("unexpected read error: {e}")),
            Err(_) => Err("timed out waiting for server to close connection".to_owned()),
        }
    }

    async fn assert_closed_without_bytes(stream: &mut UnixStream, context: &str) {
        if let Err(msg) = read_closed_without_bytes(stream).await {
            panic!("{context}: {msg}");
        }
    }

    // (review-2 #15) 发送非法 0 长度帧且不关连接时，关闭检查必须判失败。
    #[tokio::test]
    async fn close_check_rejects_invalid_frame_bytes() {
        let (mut server_end, mut client_end) = tokio::net::UnixStream::pair().unwrap();
        server_end.write_all(&[0u8; 4]).await.unwrap();
        // 旧断言 read_frame_async 会因 InvalidData 误判为已关闭；新断言必须判失败。
        assert!(
            read_closed_without_bytes(&mut client_end).await.is_err(),
            "sending bytes without closing must not count as closed"
        );
        drop(server_end);
    }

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
        // pair_open / pair_close：本机 UDS 单窗口语义。
        let resp = call(&sock, LocalMethod::TrustPairOpen, None).await;
        let raw = resp.outcome.expect("pair open");
        let opened =
            decode_payload::<ws_proto::local::LocalTrustPairOpenResult>(raw.as_bytes()).unwrap();
        assert_eq!(opened.ttl_s, 120);
        assert_eq!(opened.max_attempts, 3);
        assert_eq!(opened.code.len(), 8);
        assert!(opened.code.bytes().all(|byte| byte.is_ascii_alphanumeric()));
        assert!(opened.expires_at_ms > 0);
        let busy_params =
            encode_typed_payload(&ws_proto::local::LocalTrustPairOpenParams { ttl_s: Some(30) });
        let resp = call(&sock, LocalMethod::TrustPairOpen, Some(busy_params)).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::PairBusy
        );
        let invalid_params =
            encode_typed_payload(&ws_proto::local::LocalTrustPairOpenParams { ttl_s: Some(9) });
        let resp = call(&sock, LocalMethod::TrustPairOpen, Some(invalid_params)).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::InvalidParams
        );
        let resp = call(&sock, LocalMethod::TrustPairClose, None).await;
        let raw = resp.outcome.expect("pair close");
        let closed =
            decode_payload::<ws_proto::local::LocalTrustPairCloseResult>(raw.as_bytes()).unwrap();
        assert!(closed.closed);
        let resp = call(&sock, LocalMethod::TrustPairClose, None).await;
        let raw = resp.outcome.expect("pair close idempotent");
        let closed =
            decode_payload::<ws_proto::local::LocalTrustPairCloseResult>(raw.as_bytes()).unwrap();
        assert!(!closed.closed);
        // hosts.list（目录内）→ not_supported
        let resp = call(&sock, LocalMethod::HostsList, None).await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::NotSupported
        );
        // hosts.put_endpoints（目录内）→ not_supported，不能误报 unknown_method。
        let resp = call(&sock, LocalMethod::HostsPutEndpoints, None).await;
        assert_eq!(resp.method, LocalMethod::HostsPutEndpoints);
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
        // 非 hello 首帧 ⇒ 关闭（不得发送任何响应字节）
        {
            let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
            let req = request(LocalMethod::TrustList, None);
            let frame = ws_proto::local::LocalMessage::Request(req);
            write_frame_async(&mut stream, &frame).await.unwrap();
            assert_closed_without_bytes(&mut stream, "invalid first frame").await;
        }
        // hello 之后的非 Request 帧 ⇒ 关闭（不得发送任何响应字节）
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
            assert_closed_without_bytes(&mut stream, "non-request frame").await;
        }
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        assert!(!sock.exists(), "socket removed on shutdown");
    }

    /// 手工编码 method 为任意文本、params 为空数组的 request 帧，读取响应。
    async fn call_raw_method_array_params(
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
        let _ = enc.map(5);
        let _ = enc.str("type");
        let _ = enc.str("request");
        let _ = enc.str("request_id");
        let _ = enc.bytes(&[9u8; 16]);
        let _ = enc.str("delivery");
        let _ = enc.str("at_least_once");
        let _ = enc.str("method");
        let _ = enc.str(method);
        let _ = enc.str("params");
        let _ = enc.array(0);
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

    fn encode_array_params() -> ws_proto::RawCbor {
        let mut buf = Vec::new();
        let mut enc = minicbor::Encoder::new(&mut buf);
        let _ = enc.array(0);
        ws_proto::RawCbor::from_bytes(buf).unwrap()
    }

    // (#23) 先分类方法再解参数：未知方法与未实现方法不看参数编码。
    #[tokio::test]
    async fn method_first_dispatch_ignores_params_for_unknown_and_unimplemented() {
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
        // hosts.list 带数组参数 ⇒ not_supported（不是 invalid_params）。
        let resp = call_once(
            &sock,
            &request(LocalMethod::HostsList, Some(encode_array_params())),
        )
        .await
        .unwrap();
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::NotSupported,
            "hosts.list with array params must be not_supported, got {:?}",
            resp.outcome.as_ref().unwrap_err()
        );
        // trust.pair_open（已实现）带数组参数 ⇒ invalid_params。
        let resp = call_once(
            &sock,
            &request(LocalMethod::TrustPairOpen, Some(encode_array_params())),
        )
        .await
        .unwrap();
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::InvalidParams
        );
        // 目录外的方法带数组参数 ⇒ unknown_method，响应 method 写 unknown。
        let resp = call_raw_method_array_params(&sock, "bogus.method").await;
        assert_eq!(
            resp.outcome.as_ref().unwrap_err().code,
            ws_proto::error_code::ErrorCode::UnknownMethod,
            "unknown method with array params must be unknown_method, got {:?}",
            resp.outcome.as_ref().unwrap_err()
        );
        assert_eq!(resp.method, LocalMethod::Unknown);
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    }

    // (#8) 陈旧 socket 清理只限当前用户的 socket 文件。
    #[cfg(unix)]
    #[tokio::test]
    async fn bind_stale_socket_rules() {
        let tmp = tempfile::tempdir().unwrap();
        // 常规文件 ⇒ Err 且内容不动。
        let regular = tmp.path().join("regular.sock");
        std::fs::write(&regular, b"precious").unwrap();
        assert!(UdsServer::bind(&regular).is_err());
        assert_eq!(std::fs::read(&regular).unwrap(), b"precious");
        // 符号链接 ⇒ Err。
        let target = tmp.path().join("target.sock");
        let link = tmp.path().join("link.sock");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(UdsServer::bind(&link).is_err());
        // 陈旧 socket（listener 已 drop）⇒ 删除并绑定成功。
        let stale = tmp.path().join("stale.sock");
        drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
        let server = UdsServer::bind(&stale);
        assert!(server.is_ok(), "stale socket must be replaced");
    }

    // (#19) 永不读取的客户端不能长期占住连接名额：响应写阻塞超时被关闭。
    #[tokio::test]
    async fn stuck_readers_release_connection_slots() {
        use crate::service::{HandleSlot, TrustManager};
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("ws.sock");
        let trust_path = tmp.path().join("trust.toml");
        let store = crate::trust::TrustStore::load(&trust_path).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let tm = Arc::new(TrustManager::new(store, tls, HandleSlot::new()));
        // 让 trust list 响应足够大，更快填满套接字缓冲。
        for i in 0..256u32 {
            let spki = format!("{i:02x}").repeat(32);
            tm.add_client(&spki, &format!("c{i}")).await.unwrap();
        }
        let server = UdsServer::bind(&sock).unwrap();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(server.run(tm, stop_rx));
        tokio::time::sleep(Duration::from_millis(50)).await;
        // 8 个客户端：hello 后持续流水线发送 trust list 请求、永不读取，
        // 直到服务端的响应写入被填满的缓冲阻塞（Linux 的 UDS 缓冲比 macOS 大得多）。
        let mut stuck = Vec::new();
        let mut writers = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
            let hello = ws_proto::local::LocalMessage::LocalHello(ws_proto::local::LocalHello {
                api_revision: ws_proto::version::API_REVISION,
                client_kind: ws_proto::local::ClientKind::Cli,
                pid: std::process::id(),
            });
            write_frame_async(&mut stream, &hello).await.unwrap();
            let (read_half, mut write_half) = stream.into_split();
            writers.push(tokio::spawn(async move {
                let req =
                    ws_proto::local::LocalMessage::Request(request(LocalMethod::TrustList, None));
                let frame = encode_frame(&req).unwrap();
                use tokio::io::AsyncWriteExt as _;
                while write_half.write_all(&frame).await.is_ok() {}
            }));
            stuck.push(read_half);
        }
        // 第 9 个连接必须在写超时关闭旧连接后得到服务。
        let deadline = WRITE_TIMEOUT + Duration::from_secs(3);
        let result = tokio::time::timeout(deadline, async {
            loop {
                match call_once(&sock, &request(LocalMethod::TrustList, None)).await {
                    Ok(resp) if resp.outcome.is_ok() => break,
                    _ => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        })
        .await;
        assert!(
            result.is_ok(),
            "stuck readers must be closed within WRITE_TIMEOUT so slots are released"
        );
        for writer in &writers {
            writer.abort();
        }
        drop(stuck);
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    }

    // (#1) 退出时必须先停止接受请求并等待在途 UDS 写入完成及 socket 清理，再返回（释放 TrustLock）。
    #[tokio::test]
    async fn shutdown_waits_for_inflight_trust_write_and_closes_idle() {
        use crate::service::{HandleSlot, TrustManager};
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("ws.sock");
        let trust_path = tmp.path().join("trust.toml");
        let store = crate::trust::TrustStore::load(&trust_path).unwrap();
        let tls = ws_core::tls::TrustStore::new(vec![]);
        let tm = Arc::new(TrustManager::new(store, tls, HandleSlot::new()));
        let server = UdsServer::bind(&sock).unwrap();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let mut uds_task = tokio::spawn(server.run(tm.clone(), stop_rx));

        // 1. 建立一条空闲连接（只发 hello，不发请求）：关闭时不得卡住 30s IDLE_TIMEOUT。
        let mut idle = tokio::net::UnixStream::connect(&sock).await.unwrap();
        let hello = ws_proto::local::LocalMessage::LocalHello(ws_proto::local::LocalHello {
            api_revision: ws_proto::version::API_REVISION,
            client_kind: ws_proto::local::ClientKind::Cli,
            pid: std::process::id(),
        });
        write_frame_async(&mut idle, &hello).await.unwrap();

        // 2. 持住 store 锁，让第二条连接的 trust.add_client 停在写入路径中。
        let guard = tm.lock_store_for_test().await;
        let spki = "dd".repeat(32);
        let sock2 = sock.clone();
        let spki2 = spki.clone();
        let client_task = tokio::spawn(async move {
            let params = encode_text_map(&[("spki_sha256", &spki2), ("label", "inflight")]);
            call_once(&sock2, &request(LocalMethod::TrustAddClient, Some(params))).await
        });
        // 等待服务端接收并进入 dispatch（阻塞在 store.lock()）。
        tokio::time::sleep(Duration::from_millis(80)).await;

        // 3. 触发退出：在途写尚未结束，uds_task 不得提前返回。
        let _ = stop_tx.send(true);
        let premature = tokio::time::timeout(Duration::from_millis(120), &mut uds_task).await;
        assert!(
            premature.is_err(),
            "UdsServer::run must not return before in-flight trust write finishes"
        );

        // 4. 放开 store 锁后，写入落盘、空闲连接退出、socket 清理，uds_task 迅速返回。
        drop(guard);
        let resp = tokio::time::timeout(Duration::from_secs(2), client_task)
            .await
            .expect("client timed out")
            .unwrap()
            .expect("call_once failed");
        assert!(resp.outcome.is_ok());
        tokio::time::timeout(Duration::from_secs(2), &mut uds_task)
            .await
            .expect("UdsServer::run must finish promptly after in-flight write completes")
            .unwrap();
        assert!(!sock.exists(), "socket must be removed before run returns");
        let reloaded = crate::trust::TrustStore::load(&trust_path).unwrap();
        assert!(
            reloaded
                .list()
                .iter()
                .any(|c| c.spki_sha256.to_string() == spki),
            "trust write must be committed before run returns"
        );
    }
}
