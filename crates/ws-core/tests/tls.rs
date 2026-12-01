mod support;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use support::*;
use ws_core::client::{ConnectError, ConnectOptions, connect_control, connect_data};
use ws_core::identity::Identity;
use ws_core::server::serve;
use ws_core::tls::TrustStore;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::Capability;
use ws_proto::wire::rpc::{HostInfoParams, RpcCall};

fn ids() -> (Identity, Identity) {
    (Identity::generate().unwrap(), Identity::generate().unwrap())
}

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

async fn start(
    server: Identity,
    client: Identity,
) -> (ws_core::server::ServerHandle, Arc<TestHandler>) {
    let handler = Arc::new(TestHandler::default());
    let cfg = server_config(vec![loopback()], server, client.host_id());
    let handle = serve(cfg, handler.clone()).await.unwrap();
    (handle, handler)
}

#[tokio::test]
async fn handshake_ok_mutual_pins() {
    let (server_id, client_id) = ids();
    let (server, handler) = start(server_id.clone(), client_id.clone()).await;
    let addr = server.local_addrs()[0];
    let mut opts = ConnectOptions::new(addr, client_id, server_id.host_id());
    opts.capabilities = vec![Capability::Ddc];
    let client = connect_control(opts).await.unwrap();
    assert_eq!(client.peer(), server_id.host_id());
    assert_eq!(
        client.server_hello().api_revision,
        ws_proto::version::API_REVISION
    );
    client
        .call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
        .await
        .unwrap();
    wait_until(|| handler.connected.load(std::sync::atomic::Ordering::Relaxed) == 1).await;
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_server_spki_mismatch() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id, client_id.clone()).await;
    let wrong = Identity::generate().unwrap();
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        wrong.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(err, ConnectError::PinnedKeyMismatch { .. }));
    assert_eq!(err.code(), ErrorCode::PinnedKeyMismatch);
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_expired_server_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let server_id = server_id
        .with_validity(
            now - Duration::from_secs(7200),
            now - Duration::from_secs(3600),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::CertExpired | ConnectError::Io(_)
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn client_rejects_not_yet_valid_server_cert() {
    let (server_id, client_id) = ids();
    let now = SystemTime::now();
    let server_id = server_id
        .with_validity(
            now + Duration::from_secs(3600),
            now + Duration::from_secs(7200),
        )
        .unwrap();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::CertNotYetValid | ConnectError::Io(_)
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn server_rejects_unknown_client_spki() {
    let (server_id, trusted_client) = ids();
    let unknown = Identity::generate().unwrap();
    let (server, handler) = start(server_id.clone(), trusted_client).await;
    let err = connect_control(ConnectOptions::new(
        server.local_addrs()[0],
        unknown,
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_) | ConnectError::Tls(_) | ConnectError::Timeout
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        handler.connected.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(server.stats().handshakes_rejected > 0);
    server.shutdown().await;
}

#[tokio::test]
async fn trust_remove_rejects_new_connections() {
    let (server_id, client_id) = ids();
    let trust = TrustStore::new([client_id.host_id()]);
    let handler = Arc::new(TestHandler::default());
    let cfg = ws_core::server::ServerConfig {
        listen: vec![loopback()],
        identity: server_id.clone(),
        trust: trust.clone(),
        capabilities: vec![],
        session: Default::default(),
        limits: Default::default(),
    };
    let server = serve(cfg, handler).await.unwrap();
    let addr = server.local_addrs()[0];
    let c1 = connect_control(ConnectOptions::new(
        addr,
        client_id.clone(),
        server_id.host_id(),
    ))
    .await
    .unwrap();
    assert!(trust.remove(&client_id.host_id()));
    let err = connect_control(ConnectOptions::new(
        addr,
        client_id.clone(),
        server_id.host_id(),
    ))
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        ConnectError::Io(_) | ConnectError::Tls(_) | ConnectError::Timeout
    ));
    assert!(
        c1.call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
            .await
            .is_ok()
    );
    server.disconnect_peer(&client_id.host_id());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        c1.call(RpcCall::HostInfo(HostInfoParams {}), Default::default())
            .await
            .is_err()
    );
    server.shutdown().await;
}

#[tokio::test]
async fn data_alpn_authenticated() {
    let (server_id, client_id) = ids();
    let (server, _) = start(server_id.clone(), client_id.clone()).await;
    let conn = connect_data(ConnectOptions::new(
        server.local_addrs()[0],
        client_id,
        server_id.host_id(),
    ))
    .await
    .unwrap();
    assert_eq!(conn.remote_address(), server.local_addrs()[0]);
    server.shutdown().await;
}

#[tokio::test]
async fn serve_rejects_unspecified_listen() {
    let (server_id, client_id) = ids();
    let cfg = server_config(
        vec![SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))],
        server_id,
        client_id.host_id(),
    );
    assert!(serve(cfg, Arc::new(TestHandler::default())).await.is_err());
}
