//! ws-local UDS 服务：只提供 trust.* 方法。
//!
//! 信封说明（R1 gap #12）：`ws_proto::local::LocalMethod` 目录还没有 trust.*，
//! 未知文本只能解码为 Unknown 且无法再编码，因此这里使用与 LocalRequest/LocalResponse
//! 相同线形的内部信封；R1 落地 TrustAddClient 后换回 ws_proto 类型。

use minicbor::Decode as _;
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

// ---- 内部信封（与 LocalRequest/LocalResponse 线形一致） ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdsRequest {
    pub request_id: [u8; 16],
    pub method: String,
    pub params: Option<ws_proto::RawCbor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UdsResponseBody {
    Result(ws_proto::RawCbor),
    Error {
        code: ws_proto::error_code::ErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdsResponse {
    pub request_id: [u8; 16],
    pub method: String,
    pub body: UdsResponseBody,
}

impl minicbor::Encode<()> for UdsRequest {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.map(if self.params.is_some() { 4 } else { 3 })?;
        e.str("type")?.str("request")?;
        e.str("request_id")?.bytes(&self.request_id)?;
        e.str("method")?.str(&self.method)?;
        if let Some(params) = &self.params {
            e.str("params")?;
            params.encode(e, _ctx)?;
        }
        Ok(())
    }
}

impl<'b> minicbor::Decode<'b, ()> for UdsRequest {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut (),
    ) -> Result<Self, minicbor::decode::Error> {
        let mut request_id = None;
        let mut method = None;
        let mut params = None;
        let mut type_seen = false;
        let len = d
            .map()?
            .ok_or_else(|| minicbor::decode::Error::message("indefinite map"))?;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "type" => {
                    if d.str()? != "request" {
                        return Err(minicbor::decode::Error::message("not a request"));
                    }
                    type_seen = true;
                }
                "request_id" => {
                    let bytes = d.bytes()?;
                    if bytes.len() != 16 {
                        return Err(minicbor::decode::Error::message(
                            "request_id must be 16 bytes",
                        ));
                    }
                    let mut id = [0u8; 16];
                    id.copy_from_slice(bytes);
                    request_id = Some(id);
                }
                "method" => method = Some(d.str()?.to_owned()),
                "params" => params = Some(ws_proto::RawCbor::decode(d, _ctx)?),
                _ => {
                    d.skip()?;
                }
            }
        }
        if !type_seen {
            return Err(minicbor::decode::Error::message("missing type"));
        }
        Ok(Self {
            request_id: request_id
                .ok_or_else(|| minicbor::decode::Error::message("missing request_id"))?,
            method: method.ok_or_else(|| minicbor::decode::Error::message("missing method"))?,
            params,
        })
    }
}

impl minicbor::Encode<()> for UdsResponse {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.map(4)?;
        e.str("type")?.str("response")?;
        e.str("request_id")?.bytes(&self.request_id)?;
        e.str("method")?.str(&self.method)?;
        match &self.body {
            UdsResponseBody::Result(raw) => {
                e.str("result")?;
                raw.encode(e, _ctx)?;
            }
            UdsResponseBody::Error { code, message } => {
                e.str("error")?;
                ws_proto::wire::rpc::WireError {
                    code: *code,
                    message: message.clone(),
                }
                .encode(e, _ctx)?;
            }
        }
        Ok(())
    }
}

impl<'b> minicbor::Decode<'b, ()> for UdsResponse {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut (),
    ) -> Result<Self, minicbor::decode::Error> {
        let mut request_id = None;
        let mut method = None;
        let mut result = None;
        let mut error: Option<(ws_proto::error_code::ErrorCode, String)> = None;
        let mut type_seen = false;
        let len = d
            .map()?
            .ok_or_else(|| minicbor::decode::Error::message("indefinite map"))?;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "type" => {
                    if d.str()? != "response" {
                        return Err(minicbor::decode::Error::message("not a response"));
                    }
                    type_seen = true;
                }
                "request_id" => {
                    let bytes = d.bytes()?;
                    if bytes.len() != 16 {
                        return Err(minicbor::decode::Error::message(
                            "request_id must be 16 bytes",
                        ));
                    }
                    let mut id = [0u8; 16];
                    id.copy_from_slice(bytes);
                    request_id = Some(id);
                }
                "method" => method = Some(d.str()?.to_owned()),
                "result" => result = Some(ws_proto::RawCbor::decode(d, _ctx)?),
                "error" => {
                    let wire = ws_proto::wire::rpc::WireError::decode(d, _ctx)?;
                    error = Some((wire.code, wire.message));
                }
                _ => {
                    d.skip()?;
                }
            }
        }
        if !type_seen {
            return Err(minicbor::decode::Error::message("missing type"));
        }
        let body = if let Some((code, message)) = error {
            UdsResponseBody::Error { code, message }
        } else {
            UdsResponseBody::Result(
                result.ok_or_else(|| minicbor::decode::Error::message("missing result"))?,
            )
        };
        Ok(Self {
            request_id: request_id
                .ok_or_else(|| minicbor::decode::Error::message("missing request_id"))?,
            method: method.ok_or_else(|| minicbor::decode::Error::message("missing method"))?,
            body,
        })
    }
}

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
        let Ok(req) = decode_payload::<UdsRequest>(&payload) else {
            return;
        };
        let response = dispatch(&req, &trust).await;
        if write_frame_async(&mut stream, &response).await.is_err() {
            return;
        }
    }
}

fn err_response(
    req: &UdsRequest,
    code: ws_proto::error_code::ErrorCode,
    message: impl Into<String>,
) -> UdsResponse {
    UdsResponse {
        request_id: req.request_id,
        method: req.method.clone(),
        body: UdsResponseBody::Error {
            code,
            message: message.into(),
        },
    }
}

fn ok_response(req: &UdsRequest, raw: ws_proto::RawCbor) -> UdsResponse {
    UdsResponse {
        request_id: req.request_id,
        method: req.method.clone(),
        body: UdsResponseBody::Result(raw),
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

async fn dispatch(req: &UdsRequest, trust: &Arc<crate::service::TrustManager>) -> UdsResponse {
    use ws_proto::error_code::ErrorCode;
    let params = match decode_params_map(req.params.as_ref()) {
        Ok(p) => p,
        Err(_) => return err_response(req, ErrorCode::InvalidParams, "invalid params encoding"),
    };
    match req.method.as_str() {
        "trust.list" => {
            let clients = trust.list().await;
            let mut buf = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut buf);
            let _ = enc.map(1);
            let _ = enc.str("clients");
            let _ = enc.array(clients.len() as u64);
            for c in &clients {
                let _ = enc.map(3);
                let _ = enc.str("spki_sha256");
                let _ = enc.str(&c.spki_sha256);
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
        "trust.add_client" => {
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
        "trust.remove" => {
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
        "trust.pair_open" => err_response(
            req,
            ErrorCode::NotSupported,
            "ws-daemon UDS only serves trust.*",
        ),
        other => {
            // 目录归属按 LocalMethod 解码判断：把文本编成 CBOR text 再按 LocalMethod 解码，
            // 不是 Unknown 即在目录内 → not_supported。
            let mut buf = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut buf);
            let _ = enc.str(other);
            let mut dec = minicbor::Decoder::new(&buf);
            let method = ws_proto::local::LocalMethod::decode(&mut dec, &mut ())
                .unwrap_or(ws_proto::local::LocalMethod::Unknown);
            if method != ws_proto::local::LocalMethod::Unknown {
                err_response(
                    req,
                    ErrorCode::NotSupported,
                    "ws-daemon UDS only serves trust.*",
                )
            } else {
                err_response(
                    req,
                    ErrorCode::UnknownMethod,
                    format!("unknown method: {other}"),
                )
            }
        }
    }
}

/// CLI 客户端助手：连接、Hello、一个请求、一个响应。
pub async fn call_once(path: &Path, request: &UdsRequest) -> Result<UdsResponse, String> {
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
    write_frame_async(&mut stream, request)
        .await
        .map_err(|e| format!("write request: {e}"))?;
    let payload = tokio::time::timeout(Duration::from_secs(10), read_frame_async(&mut stream))
        .await
        .map_err(|_| "response timeout".to_owned())?
        .map_err(|e| format!("read response: {e}"))?;
    decode_payload::<UdsResponse>(&payload).map_err(|e| format!("decode response: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_roundtrip() {
        let req = UdsRequest {
            request_id: [7u8; 16],
            method: "trust.list".into(),
            params: Some(encode_text_map(&[("k", "v")])),
        };
        let bytes = encode_frame(&req).unwrap();
        let payload = &bytes[4..];
        let decoded: UdsRequest = decode_payload(payload).unwrap();
        assert_eq!(decoded, req);

        let resp = UdsResponse {
            request_id: [7u8; 16],
            method: "trust.list".into(),
            body: UdsResponseBody::Error {
                code: ws_proto::error_code::ErrorCode::UnknownMethod,
                message: "x".into(),
            },
        };
        let bytes = encode_frame(&resp).unwrap();
        let decoded: UdsResponse = decode_payload(&bytes[4..]).unwrap();
        assert_eq!(decoded, resp);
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
            method: &str,
            params: Option<ws_proto::RawCbor>,
        ) -> UdsResponse {
            let req = UdsRequest {
                request_id: [1u8; 16],
                method: method.into(),
                params,
            };
            call_once(sock, &req).await.unwrap()
        }

        // list 空
        let resp = call(&sock, "trust.list", None).await;
        assert!(matches!(resp.body, UdsResponseBody::Result(_)));
        // add
        let spki = "aa".repeat(32);
        let params = encode_text_map(&[("spki_sha256", &spki), ("label", "nodev")]);
        let resp = call(&sock, "trust.add_client", Some(params)).await;
        let UdsResponseBody::Result(raw) = resp.body else {
            panic!("add failed")
        };
        let text = String::from_utf8_lossy(raw.as_bytes()).into_owned();
        assert!(raw.as_bytes().len() < 64, "{text}");
        // remove
        let params = encode_text_map(&[("spki_sha256", &spki)]);
        let resp = call(&sock, "trust.remove", Some(params)).await;
        assert!(matches!(resp.body, UdsResponseBody::Result(_)));
        // pair_open → not_supported
        let resp = call(&sock, "trust.pair_open", None).await;
        assert!(matches!(
            resp.body,
            UdsResponseBody::Error {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                ..
            }
        ));
        // hosts.list（目录内）→ not_supported
        let resp = call(&sock, "hosts.list", None).await;
        assert!(matches!(
            resp.body,
            UdsResponseBody::Error {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                ..
            }
        ));
        // 未知 → unknown_method
        let resp = call(&sock, "bogus.method", None).await;
        assert!(matches!(
            resp.body,
            UdsResponseBody::Error {
                code: ws_proto::error_code::ErrorCode::UnknownMethod,
                ..
            }
        ));
        // bad params → invalid_params
        let resp = call(&sock, "trust.add_client", None).await;
        assert!(matches!(
            resp.body,
            UdsResponseBody::Error {
                code: ws_proto::error_code::ErrorCode::InvalidParams,
                ..
            }
        ));
        // 非 hello 首帧 ⇒ 关闭
        {
            let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
            let req = UdsRequest {
                request_id: [2u8; 16],
                method: "trust.list".into(),
                params: None,
            };
            write_frame_async(&mut stream, &req).await.unwrap();
            let result =
                tokio::time::timeout(Duration::from_secs(2), read_frame_async(&mut stream)).await;
            assert!(result.is_err() || matches!(result, Ok(Err(_))));
        }
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        assert!(!sock.exists(), "socket removed on shutdown");
    }
}
