mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::server_config;
use ws_core::HostId;
use ws_core::client::{ConnectOptions, connect_data};
use ws_core::clipboard::{
    ClipPayload, ClipboardError, confirm_sent, read_header, receive_payload, send_applied,
    send_payload, wait_applied, write_header,
};
use ws_core::identity::Identity;
use ws_core::server::{PeerInfo, ServiceHandler, serve};
use ws_proto::RawCbor;
use ws_proto::clipboard::{ClipboardTicket, MAX_CHUNK_BYTES, MAX_IMAGE_PIXELS};
use ws_proto::wire::rpc::{ClipboardKind, ClipboardOrigin, RpcCall, RpcResult, WireError};

const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000020000000108020000007b40e8dd0000000f49444154789c6360e7e0e4e2e6010000bd003a9c01066f0000000049454e44ae426082";

fn png_bytes() -> Vec<u8> {
    PNG_HEX
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

fn payload() -> ClipPayload {
    ClipPayload::new(ClipboardKind::Image, png_bytes(), MAX_IMAGE_PIXELS).unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Receive,
    Send,
}

struct ClipHandler {
    mode: Mode,
    fixture: ClipPayload,
    received: Mutex<Vec<ClipPayload>>,
    errors: Mutex<Vec<ClipboardError>>,
    conns: Mutex<Vec<quinn::Connection>>,
}

impl ClipHandler {
    fn with_fixture(mode: Mode, fixture: ClipPayload) -> Self {
        Self {
            mode,
            fixture,
            received: Mutex::new(Vec::new()),
            errors: Mutex::new(Vec::new()),
            conns: Mutex::new(Vec::new()),
        }
    }
}

impl ServiceHandler for ClipHandler {
    async fn handle(&self, _peer: &PeerInfo, _call: RpcCall) -> Result<RpcResult, WireError> {
        Err(WireError {
            code: ws_proto::error_code::ErrorCode::NotSupported,
            message: "not supported".into(),
        })
    }

    async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
        RawCbor::from_bytes(vec![0xf6]).unwrap()
    }

    async fn on_data_connection(
        &self,
        _host_id: HostId,
        _remote_addr: SocketAddr,
        conn: quinn::Connection,
    ) {
        self.conns.lock().unwrap().push(conn.clone());
        let Ok((mut send, mut recv)) = conn.accept_bi().await else {
            return;
        };
        if read_header(&mut recv).await.is_err() {
            return;
        }
        let body = self.fixture.clone();
        let offer = body.offer(ClipboardOrigin::Windows, 1);
        match self.mode {
            Mode::Receive => match receive_payload(&mut recv, &offer, MAX_IMAGE_PIXELS).await {
                Ok(got) => {
                    self.received.lock().unwrap().push(got);
                    if send_applied(&mut send).await.is_ok() {
                        let _ = confirm_sent(&mut send).await;
                    }
                }
                Err(e) => self.errors.lock().unwrap().push(e),
            },
            Mode::Send => {
                if send_payload(&mut send, &body).await.is_ok() {
                    let _ = wait_applied(&mut recv).await;
                }
            }
        }
    }
}

async fn start_clip_server(
    mode: Mode,
) -> (
    ws_core::server::ServerHandle,
    Arc<ClipHandler>,
    Identity,
    Identity,
) {
    start_clip_server_fixture(mode, payload()).await
}

async fn start_clip_server_fixture(
    mode: Mode,
    fixture: ClipPayload,
) -> (
    ws_core::server::ServerHandle,
    Arc<ClipHandler>,
    Identity,
    Identity,
) {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let handler = Arc::new(ClipHandler::with_fixture(mode, fixture));
    let cfg = server_config(
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
        server_id.clone(),
        client_id.host_id(),
    );
    let server = serve(cfg, handler.clone()).await.unwrap();
    (server, handler, server_id, client_id)
}

async fn open_clip_stream(
    server: &ws_core::server::ServerHandle,
    server_id: &Identity,
    client_id: Identity,
) -> (quinn::Connection, quinn::SendStream, quinn::RecvStream) {
    let mut opts = ConnectOptions::new(server.local_addrs()[0], client_id, server_id.host_id());
    opts.stream_receive_window = Some(512 * 1024);
    opts.receive_window = Some(1024 * 1024);
    opts.max_concurrent_bidi_streams = Some(0);
    opts.max_concurrent_uni_streams = Some(0);
    let conn = connect_data(opts).await.unwrap();
    let (send, recv) = conn.open_bi().await.unwrap();
    (conn, send, recv)
}

#[tokio::test]
async fn clipboard_payload_roundtrip_windows_source_ack_once() {
    let (server, handler, server_id, client_id) = start_clip_server(Mode::Receive).await;
    let (_conn, mut send, mut recv) = open_clip_stream(&server, &server_id, client_id).await;
    let body = payload();
    let offer = body.offer(ClipboardOrigin::Windows, 1);
    write_header(
        &mut send,
        offer.offer_id,
        &ClipboardTicket::from_bytes([3; 32]),
    )
    .await
    .unwrap();
    send_payload(&mut send, &body).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), wait_applied(&mut recv))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(handler.received.lock().unwrap().len(), 1);
    assert_eq!(handler.received.lock().unwrap()[0].bytes(), body.bytes());
    server.shutdown().await;
}

#[tokio::test]
async fn clipboard_payload_roundtrip_mac_source_ack_once() {
    let (server, _handler, server_id, client_id) = start_clip_server(Mode::Send).await;
    let (_conn, mut send, mut recv) = open_clip_stream(&server, &server_id, client_id).await;
    let body = payload();
    let offer = body.offer(ClipboardOrigin::Macos, 1);
    write_header(
        &mut send,
        offer.offer_id,
        &ClipboardTicket::from_bytes([4; 32]),
    )
    .await
    .unwrap();
    let got = tokio::time::timeout(
        Duration::from_secs(2),
        receive_payload(&mut recv, &offer, MAX_IMAGE_PIXELS),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(got.bytes(), body.bytes());
    send_applied(&mut send).await.unwrap();
    server.shutdown().await;
}

/// 流控回归：64 KiB 单流窗口（serve 侧 stream_receive_window）下 >64KiB 双向正文
/// 仍须完整通过滑动窗口，验证限速配置未截断大体量传输。
#[tokio::test]
async fn clipboard_large_payload_crosses_64k_window_both_directions() {
    let big = vec![b'x'; 200 * 1024];
    let mk = || ClipPayload::new(ClipboardKind::Text, big.clone(), big.len() as u64).unwrap();

    // client -> server：服务端夹具使用同一份 200KiB text，哈希 / 元数据精确匹配。
    let (server, handler, server_id, client_id) =
        start_clip_server_fixture(Mode::Receive, mk()).await;
    let (_conn, mut send, mut recv) = open_clip_stream(&server, &server_id, client_id).await;
    let big_payload = mk();
    let offer = big_payload.offer(ClipboardOrigin::Windows, 1);
    tokio::time::timeout(
        Duration::from_secs(8),
        write_header(
            &mut send,
            offer.offer_id,
            &ClipboardTicket::from_bytes([5; 32]),
        ),
    )
    .await
    .expect("write header deadline")
    .unwrap();
    tokio::time::timeout(
        Duration::from_secs(8),
        send_payload(&mut send, &big_payload),
    )
    .await
    .expect("send payload deadline")
    .unwrap();
    tokio::time::timeout(Duration::from_secs(8), wait_applied(&mut recv))
        .await
        .expect("wait applied deadline")
        .unwrap();
    assert_eq!(handler.received.lock().unwrap()[0].bytes(), big.as_slice());
    server.shutdown().await;

    // server -> client：Mac 源，服务端夹具发送同一份 200KiB text。
    let (server, _handler, server_id, client_id) =
        start_clip_server_fixture(Mode::Send, mk()).await;
    let (_conn, mut send, mut recv) = open_clip_stream(&server, &server_id, client_id).await;
    let offer = mk().offer(ClipboardOrigin::Macos, 1);
    tokio::time::timeout(
        Duration::from_secs(8),
        write_header(
            &mut send,
            offer.offer_id,
            &ClipboardTicket::from_bytes([6; 32]),
        ),
    )
    .await
    .expect("write header deadline")
    .unwrap();
    let got = tokio::time::timeout(
        Duration::from_secs(8),
        receive_payload(&mut recv, &offer, MAX_IMAGE_PIXELS),
    )
    .await
    .expect("receive deadline")
    .unwrap();
    assert_eq!(got.bytes(), big.as_slice());
    send_applied(&mut send).await.unwrap();
    server.shutdown().await;
}

async fn write_bad_chunk(
    send: &mut quinn::SendStream,
    len: usize,
    hash: [u8; 32],
    body_len: usize,
) {
    let mut head = [0u8; 36];
    head[..4].copy_from_slice(&(len as u32).to_be_bytes());
    head[4..].copy_from_slice(&hash);
    send.write_all(&head).await.unwrap();
    if body_len > 0 {
        send.write_all(&vec![0u8; body_len]).await.unwrap();
    }
    send.finish().unwrap();
}

#[tokio::test]
async fn clipboard_receiver_rejects_bad_hash_oversize_trailing_and_truncation() {
    let (server, handler, server_id, client_id) = start_clip_server(Mode::Receive).await;
    let body = payload();
    let offer = body.offer(ClipboardOrigin::Windows, 1);
    let total = body.bytes().len();
    let ticket = ClipboardTicket::from_bytes([9; 32]);

    async fn write_ticket(
        send: &mut quinn::SendStream,
        offer: &ws_proto::wire::rpc::ClipOffer,
        ticket: &ClipboardTicket,
    ) {
        write_header(send, offer.offer_id, ticket).await.unwrap();
    }

    // 摘要不匹配。
    let (_c, mut send, _r) = open_clip_stream(&server, &server_id, client_id.clone()).await;
    write_ticket(&mut send, &offer, &ticket).await;
    write_bad_chunk(&mut send, total, [0; 32], total).await;

    // 单片声明超过 256 KiB。
    let (_c, mut send, _r) = open_clip_stream(&server, &server_id, client_id.clone()).await;
    write_ticket(&mut send, &offer, &ticket).await;
    write_bad_chunk(&mut send, MAX_CHUNK_BYTES + 1, [0; 32], 0).await;

    // 完整正文后尾随额外字节。
    let (_c, mut send, _r) = open_clip_stream(&server, &server_id, client_id.clone()).await;
    write_ticket(&mut send, &offer, &ticket).await;
    let digest = blake3::hash(body.bytes());
    let mut head = [0u8; 36];
    head[..4].copy_from_slice(&(total as u32).to_be_bytes());
    head[4..].copy_from_slice(digest.as_bytes());
    send.write_all(&head).await.unwrap();
    send.write_all(body.bytes()).await.unwrap();
    send.write_all(&[0]).await.unwrap();
    send.finish().unwrap();

    // 截断正文。
    let (_c, mut send, _r) = open_clip_stream(&server, &server_id, client_id).await;
    write_ticket(&mut send, &offer, &ticket).await;
    let digest = blake3::hash(body.bytes());
    let mut head = [0u8; 36];
    head[..4].copy_from_slice(&(total as u32).to_be_bytes());
    head[4..].copy_from_slice(digest.as_bytes());
    send.write_all(&head).await.unwrap();
    send.write_all(&body.bytes()[..total - 1]).await.unwrap();
    send.finish().unwrap();

    tokio::time::timeout(Duration::from_secs(3), async {
        while handler.errors.lock().unwrap().len() < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(handler.received.lock().unwrap().is_empty());
    {
        let errors = handler.errors.lock().unwrap();
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ClipboardError::Integrity))
        );
        assert!(errors.iter().any(|e| matches!(e, ClipboardError::Invalid)));
        assert!(errors.iter().any(|e| matches!(e, ClipboardError::Io)));
    }
    server.shutdown().await;
}
