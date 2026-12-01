//! ws-core 握手冒烟工具；R2 的测试客户端基础。

#[cfg(unix)]
use std::net::{IpAddr, SocketAddr};
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use ws_core::HostId;
#[cfg(unix)]
use ws_core::client::CallError;
#[cfg(unix)]
use ws_core::client::{ConnectOptions, connect_control};
#[cfg(unix)]
use ws_core::identity::Identity;
#[cfg(unix)]
use ws_core::server::{PeerInfo, ServiceHandler, serve};
#[cfg(unix)]
use ws_core::tls::TrustStore;
#[cfg(unix)]
use ws_proto::RawCbor;
#[cfg(unix)]
use ws_proto::wire::rpc::{
    DisplayListParams, HostInfoParams, HostInfoResult, HostNetworkInterfacesParams,
    HostPrivacyStatusParams, RpcCall, RpcResult, SunshineStatusParams, WireError,
};

#[cfg(unix)]
fn rpc_call(name: &str) -> Option<RpcCall> {
    Some(match name {
        "host.info" => RpcCall::HostInfo(HostInfoParams {}),
        "host.privacy_status" => RpcCall::HostPrivacyStatus(HostPrivacyStatusParams {}),
        "host.network_interfaces" => RpcCall::HostNetworkInterfaces(HostNetworkInterfacesParams {}),
        "display.list" => RpcCall::DisplayList(DisplayListParams {}),
        "sunshine.status" => RpcCall::SunshineStatus(SunshineStatusParams {}),
        _ => return None,
    })
}

#[cfg(unix)]
struct ExampleHandler;
#[cfg(unix)]
impl ServiceHandler for ExampleHandler {
    async fn handle(&self, _peer: &PeerInfo, call: RpcCall) -> Result<RpcResult, WireError> {
        match call {
            RpcCall::HostInfo(_) => Ok(RpcResult::HostInfo(HostInfoResult {
                os: std::env::consts::OS.into(),
                os_version: std::env::consts::OS.into(),
                arch: std::env::consts::ARCH.into(),
                hostname: "localhost".into(),
                sunshine: None,
            })),
            _ => Err(WireError {
                code: ws_proto::error_code::ErrorCode::NotSupported,
                message: "not supported".into(),
            }),
        }
    }
    async fn state_snapshot(&self, _peer: &PeerInfo) -> RawCbor {
        RawCbor::from_bytes(vec![0xf6]).expect("null CBOR")
    }
    fn on_connected(&self, peer: &PeerInfo) {
        let host = peer.host_id.to_string();
        let session = peer
            .session_id
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        println!(
            "connected peer={} addr={} session={}",
            &host[..8],
            peer.remote_addr,
            &session[..8]
        );
    }
}

#[cfg(unix)]
fn parse_host(text: &str) -> HostId {
    text.parse().expect("invalid hex host id")
}
#[cfg(unix)]
fn opt_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}
#[cfg(unix)]
fn load(path: &str) -> Identity {
    Identity::load_or_create(std::path::Path::new(path)).expect("identity load_or_create")
}
#[cfg(unix)]
fn hold(args: &[String]) -> u64 {
    opt_value(args, "--hold-secs")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("usage: keygen|serve|connect ...");
        std::process::exit(2);
    };
    match cmd {
        "keygen" => {
            let file = opt_value(&args, "--identity").expect("--identity");
            println!("{}", load(&file).host_id());
        }
        "serve" => {
            let file = opt_value(&args, "--identity").expect("--identity");
            let listen = opt_value(&args, "--listen").expect("--listen");
            let trust = opt_value(&args, "--trust").expect("--trust");
            let addrs = listen
                .split(',')
                .map(|v| v.parse::<SocketAddr>().expect("listen addr"))
                .collect();
            let trusted = trust.split(',').map(parse_host).collect::<Vec<_>>();
            let cfg = ws_core::server::ServerConfig {
                listen: addrs,
                identity: load(&file),
                trust: TrustStore::new(trusted),
                capabilities: vec![],
                session: Default::default(),
                limits: Default::default(),
            };
            let server = serve(cfg, Arc::new(ExampleHandler)).await.expect("serve");
            println!("listening {:?}", server.local_addrs());
            tokio::time::sleep(Duration::from_secs(hold(&args).max(1))).await;
            let stats = server.stats();
            println!(
                "stats connections_accepted={} handshakes_rejected={} live_connections={} sessions={}",
                stats.connections_accepted,
                stats.handshakes_rejected,
                stats.live_connections,
                stats.sessions
            );
            server.shutdown().await;
        }
        "connect" => {
            let file = opt_value(&args, "--identity").expect("--identity");
            let addr: SocketAddr = opt_value(&args, "--addr")
                .expect("--addr")
                .parse()
                .expect("addr");
            let pin = parse_host(&opt_value(&args, "--pin").expect("--pin"));
            let call = opt_value(&args, "--call").map(|name| {
                rpc_call(&name).unwrap_or_else(|| {
                    eprintln!(
                        "unknown method {name}; usage: --call host.info|host.privacy_status|host.network_interfaces|display.list|sunshine.status"
                    );
                    std::process::exit(2);
                })
            });
            let mut opts = ConnectOptions::new(addr, load(&file), pin);
            if let Some(bind) = opt_value(&args, "--bind") {
                opts.bind = Some(bind.parse::<IpAddr>().expect("bind"));
            }
            match connect_control(opts).await {
                Ok(client) => {
                    let hello = client.server_hello();
                    let session = hello
                        .session_id
                        .as_bytes()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>();
                    println!(
                        "connected revision={} min_revision={} resume={:?} session={}",
                        hello.api_revision,
                        hello.api_min_revision,
                        hello.resume_result,
                        &session[..8]
                    );
                    if let Some(call) = call {
                        match client.call(call, Default::default()).await {
                            Ok(result) => println!("call result {result:?}"),
                            Err(err) => {
                                let msg = match &err {
                                    CallError::Remote(w) => w.message.clone(),
                                    other => other.to_string(),
                                };
                                eprintln!("call error code={:?} message={msg}", err.code());
                                std::process::exit(1);
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(hold(&args))).await;
                    client.close();
                }
                Err(err) => {
                    eprintln!("connect error code={:?} {err}", err.code());
                    std::process::exit(1);
                }
            }
        }
        _ => std::process::exit(2),
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("handshake example requires a unix host");
    std::process::exit(2);
}
