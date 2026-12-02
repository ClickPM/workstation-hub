//! ws-core 控制连接开发客户端；顺序执行 argv 里的步骤。

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod imp {
    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use std::time::Duration;
    use ws_core::HostId;
    use ws_core::client::{ConnectOptions, Stream1Message, connect_control};
    use ws_core::identity::Identity;
    use ws_proto::wire::hello::Resume;
    use ws_proto::wire::ids::{EdidHash, RequestId, SessionId};
    use ws_proto::wire::rpc::*;

    fn opt_value(args: &[String], name: &str) -> Option<String> {
        args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
    }

    fn load(path: &str) -> Identity {
        Identity::load_or_create(std::path::Path::new(path)).expect("identity load_or_create")
    }

    fn pair_pin_from_env() -> String {
        match std::env::var("WS_PAIR_PIN") {
            Ok(pin) if pin.len() == 4 && pin.chars().all(|c| c.is_ascii_digit()) => pin,
            _ => {
                eprintln!("WS_PAIR_PIN must be set to a 4-digit PIN");
                std::process::exit(2);
            }
        }
    }

    fn call_for_step(step: &str, peer: &HostId) -> Option<(RpcCall, Delivery)> {
        let parts: Vec<&str> = step.split(':').collect();
        Some(match parts[0] {
            "info" => (RpcCall::HostInfo(HostInfoParams {}), Delivery::AtLeastOnce),
            "net" => (
                RpcCall::HostNetworkInterfaces(HostNetworkInterfacesParams {}),
                Delivery::AtLeastOnce,
            ),
            "privacy" => (
                RpcCall::HostPrivacyStatus(HostPrivacyStatusParams {}),
                Delivery::AtLeastOnce,
            ),
            "displays" => (
                RpcCall::DisplayList(DisplayListParams {}),
                Delivery::AtLeastOnce,
            ),
            "sunshine-status" => (
                RpcCall::SunshineStatus(SunshineStatusParams {}),
                Delivery::AtLeastOnce,
            ),
            "read-vcp" => (
                RpcCall::DisplayReadVcp(ReadVcpParams {
                    edid_hash: EdidHash::new(parts.get(1).copied().unwrap_or("")),
                    code: parts.get(2).and_then(|v| parse_hex_or_dec(v)).unwrap_or(0) as u8,
                }),
                Delivery::AtLeastOnce,
            ),
            "set-vcp" => (
                RpcCall::DisplaySetVcp(SetVcpParams {
                    edid_hash: EdidHash::new(parts.get(1).copied().unwrap_or("")),
                    code: parts.get(2).and_then(|v| parse_hex_or_dec(v)).unwrap_or(0) as u8,
                    value: parts.get(3).and_then(|v| v.parse().ok()).unwrap_or(0),
                    expected_owner: match parts.get(4).copied().unwrap_or("self") {
                        "self" => peer.to_string(),
                        other => other.to_owned(),
                    },
                    switch_cooldown_s: parts.get(5).and_then(|v| v.parse().ok()),
                }),
                Delivery::AtLeastOnce,
            ),
            "capture" => (
                RpcCall::DisplayEnsureCaptureTarget(EnsureCaptureTargetParams {
                    target: match parts.get(1).copied().unwrap_or("physical") {
                        "virtual" => CaptureTarget::Virtual,
                        _ => CaptureTarget::Physical,
                    },
                }),
                Delivery::AtLeastOnce,
            ),
            "master" => (
                RpcCall::PolicyReportMasterState(ReportMasterStateParams {
                    state: match parts.get(1).copied().unwrap_or("awake") {
                        "idle" => MasterState::Idle,
                        "sleeping" => MasterState::Sleeping,
                        "lid_closed" => MasterState::LidClosed,
                        _ => MasterState::Awake,
                    },
                }),
                Delivery::AtLeastOnce,
            ),
            "exec" => {
                let action = match parts.get(1).copied().unwrap_or("") {
                    "display_sleep" => PowerAction::DisplaySleep,
                    "display_wake" => PowerAction::DisplayWake,
                    "custom_hook" => PowerAction::CustomHook,
                    other => {
                        eprintln!("unknown exec action {other}");
                        std::process::exit(2);
                    }
                };
                let hook_name = if action == PowerAction::CustomHook {
                    Some(parts.get(2).copied().unwrap_or("hook").to_owned())
                } else {
                    None
                };
                let delivery = if action == PowerAction::CustomHook {
                    Delivery::AtMostOnce
                } else {
                    Delivery::AtLeastOnce
                };
                (
                    RpcCall::PolicyExecAction(ExecActionParams { action, hook_name }),
                    delivery,
                )
            }
            "pair-begin" => {
                let pin = pair_pin_from_env();
                (
                    RpcCall::SunshinePairBegin(PairBeginParams {
                        pin: PairPin::new(pin),
                        client_name: parts.get(1).copied().unwrap_or("wsc-dev").to_owned(),
                        timeout_s: parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(10),
                    }),
                    Delivery::AtLeastOnce,
                )
            }
            "pair-cancel" => (
                RpcCall::SunshinePairCancel(PairCancelParams {}),
                Delivery::AtLeastOnce,
            ),
            "end-session" => (
                RpcCall::SunshineEndSession(EndSessionParams {}),
                Delivery::AtLeastOnce,
            ),
            "raw" => (
                RpcCall::Unknown {
                    method: parts.get(1).copied().unwrap_or("bogus").to_owned(),
                    params: None,
                },
                Delivery::AtLeastOnce,
            ),
            _ => return None,
        })
    }

    fn parse_hex_or_dec(v: &str) -> Option<u32> {
        if let Some(hex) = v.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).ok()
        } else {
            v.parse().ok()
        }
    }

    async fn print_response(step: &str, result: Result<RpcResult, ws_core::client::CallError>) {
        match result {
            Ok(result) => println!("step {step}: ok {result:?}"),
            Err(ws_core::client::CallError::Remote(w)) => {
                println!("step {step}: error {} {}", w.code.as_str(), w.message)
            }
            Err(e) => println!("step {step}: local-error {e}"),
        }
    }

    fn decode_snapshot(bytes: &[u8]) -> String {
        let mut d = minicbor::Decoder::new(bytes);
        let mut keys = Vec::new();
        let mut health = String::new();
        let mut lease = String::new();
        let mut master = String::new();
        let mut displays = -1i64;
        if let Ok(Some(len)) = d.map() {
            for _ in 0..len {
                let Ok(key) = d.str() else { break };
                keys.push(key.to_owned());
                match key {
                    "displays" => {
                        if let Ok(Some(n)) = d.array() {
                            displays = n as i64;
                            for _ in 0..n {
                                let _ = d.skip();
                            }
                        } else {
                            let _ = d.skip();
                        }
                    }
                    "health" => {
                        if let Ok(Some(hlen)) = d.map() {
                            for _ in 0..hlen {
                                if let Ok(hk) = d.str() {
                                    if hk == "status" {
                                        health = d.str().unwrap_or("?").to_owned();
                                    } else {
                                        let _ = d.skip();
                                    }
                                }
                            }
                        } else {
                            let _ = d.skip();
                        }
                    }
                    "lease" => lease = d.str().unwrap_or("?").to_owned(),
                    "master_state" => master = d.str().unwrap_or("?").to_owned(),
                    _ => {
                        let _ = d.skip();
                    }
                }
            }
        }
        format!(
            "keys={keys:?} displays={displays} health={health} lease={lease} master_state={master}"
        )
    }

    pub async fn run() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("--keygen") {
            let file = opt_value(&args, "--keygen")
                .or_else(|| opt_value(&args, "--identity"))
                .expect("--keygen <file>");
            let id = load(&file);
            println!("{}", id.host_id());
            return;
        }
        let file = opt_value(&args, "--identity").expect("--identity");
        let addr: SocketAddr = opt_value(&args, "--addr")
            .expect("--addr")
            .parse()
            .expect("addr");
        let peer: HostId = opt_value(&args, "--peer")
            .expect("--peer")
            .parse()
            .expect("peer hex");
        let identity = load(&file);
        println!("client host_id={}", identity.host_id());
        let mut opts = ConnectOptions::new(addr, identity, peer);
        if let Some(bind) = opt_value(&args, "--bind") {
            opts.bind = Some(bind.parse::<IpAddr>().expect("bind"));
        }
        if let Some(resume) = opt_value(&args, "--resume") {
            let mut parts = resume.splitn(2, ':');
            let session_hex = parts.next().unwrap_or("");
            let seq: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut bytes = [0u8; 16];
            for (i, chunk) in session_hex.as_bytes().chunks(2).enumerate().take(16) {
                bytes[i] =
                    u8::from_str_radix(std::str::from_utf8(chunk).unwrap_or("0"), 16).unwrap_or(0);
            }
            opts.resume = Some(Resume {
                session_id: SessionId::from(bytes),
                last_event_seq: seq,
            });
        }
        let flag_names = ["--identity", "--addr", "--peer", "--bind", "--resume"];
        let mut steps = Vec::new();
        let mut skip = false;
        for (i, arg) in args.iter().enumerate() {
            if skip {
                skip = false;
                continue;
            }
            if flag_names.contains(&arg.as_str()) {
                skip = true;
                continue;
            }
            if arg.starts_with("--") {
                continue;
            }
            let _ = i;
            steps.push(arg.clone());
        }
        let client = match connect_control(opts).await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("connect error {:?} {e}", e.code());
                std::process::exit(1);
            }
        };
        let hello = client.server_hello();
        let session_hex: String = hello
            .session_id
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        println!(
            "connected revision={} min_revision={} resume={:?} session={} capabilities={:?}",
            hello.api_revision,
            hello.api_min_revision,
            hello.resume_result,
            session_hex,
            hello.capabilities
        );
        // 后台持续打印 Stream 1。
        let client = Arc::new(client);
        let reader = client.clone();
        // 连接断开立即打印；events/sleep 步骤据此提前结束。
        let closed_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let client3 = client.clone();
            let flag = closed_flag.clone();
            let connect_instant = std::time::Instant::now();
            tokio::spawn(async move {
                client3.closed().await;
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                println!(
                    "connection closed after {}ms",
                    connect_instant.elapsed().as_millis()
                );
            });
        }
        let stream_task = tokio::spawn(async move {
            let mut rx = reader.take_stream1().await;
            let mut last_seq = 0u64;
            if let Some(rx) = rx.as_mut() {
                while let Some(msg) = rx.recv().await {
                    match msg {
                        Stream1Message::Event(event) => {
                            last_seq = event.seq;
                            println!("event seq={} {:?}", event.seq, event.body);
                        }
                        Stream1Message::Snapshot(snap) => {
                            last_seq = snap.seq;
                            println!(
                                "snapshot seq={} {}",
                                snap.seq,
                                decode_snapshot(snap.state.as_bytes())
                            );
                        }
                    }
                }
            }
            last_seq
        });
        for step in &steps {
            let head = step.split(':').next().unwrap_or("");
            match head {
                "events" | "sleep" => {
                    let secs: u64 = step
                        .split(':')
                        .nth(1)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(if head == "events" { 2 } else { 1 });
                    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
                    while std::time::Instant::now() < deadline {
                        if closed_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            println!("step {step}: ended early (connection closed)");
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
                "lease" => {
                    let ms: u64 = step
                        .split(':')
                        .nth(1)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1000);
                    match client.send_lease(Duration::from_millis(ms)).await {
                        Ok(()) => println!("step {step}: lease sent ttl={ms}ms"),
                        Err(e) => println!("step {step}: lease error {e}"),
                    }
                }
                "lease-loop" => {
                    let parts: Vec<&str> = step.split(':').collect();
                    let ttl: u64 = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(1000);
                    let interval: u64 = parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(500);
                    let count: u64 = parts.get(3).and_then(|v| v.parse().ok()).unwrap_or(3);
                    for _ in 0..count {
                        let _ = client.send_lease(Duration::from_millis(ttl)).await;
                        tokio::time::sleep(Duration::from_millis(interval)).await;
                    }
                    println!("step {step}: sent {count} leases");
                }
                "dup" => {
                    // dup:<n>:<rest...> 同一 request_id 只顺序发送 n 次。
                    // 并发同 id 在单个 ws-core client 连接上会互相覆盖 pending 项并可能挂起；
                    // 服务端并发去重已由 tests/dispatch.rs::request_id_dedup 覆盖。
                    let parts: Vec<&str> = step.split(':').collect();
                    let n: usize = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(2);
                    let rest = parts[2..].join(":");
                    let Some((call, delivery)) = call_for_step(&rest, &peer) else {
                        eprintln!("dup: unsupported inner step {rest}");
                        std::process::exit(2);
                    };
                    let request_id = RequestId::from(rand::random::<[u8; 16]>());
                    for i in 0..n {
                        let req = Request {
                            request_id,
                            delivery,
                            call: call.clone(),
                        };
                        match client.send_request(req).await {
                            Ok(resp) => {
                                println!("step {step} seq{i}: {:?}", resp.outcome.map(|_| "ok"))
                            }
                            Err(e) => println!("step {step} seq{i}: error {e}"),
                        }
                    }
                }
                "pair-begin-cancel" => {
                    let parts: Vec<&str> = step.split(':').collect();
                    let name = parts.get(1).copied().unwrap_or("wsc-dev");
                    let timeout_s: u32 = parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(10);
                    let cancel_after: u64 =
                        parts.get(3).and_then(|v| v.parse().ok()).unwrap_or(500);
                    let pin = pair_pin_from_env();
                    let begin = RpcCall::SunshinePairBegin(PairBeginParams {
                        pin: PairPin::new(pin),
                        client_name: name.to_owned(),
                        timeout_s,
                    });
                    let client2 = client.clone();
                    let begin_task =
                        tokio::spawn(
                            async move { client2.call(begin, Delivery::AtLeastOnce).await },
                        );
                    tokio::time::sleep(Duration::from_millis(cancel_after)).await;
                    let cancel = client
                        .call(
                            RpcCall::SunshinePairCancel(PairCancelParams {}),
                            Delivery::AtLeastOnce,
                        )
                        .await;
                    print_response(&format!("{step} cancel"), cancel).await;
                    if let Ok(result) = begin_task.await {
                        print_response(&format!("{step} begin"), result).await;
                    }
                }
                _ => {
                    let Some((call, delivery)) = call_for_step(step, &peer) else {
                        eprintln!("unknown step {step}");
                        std::process::exit(2);
                    };
                    let result = client.call(call, delivery).await;
                    print_response(step, result).await;
                }
            }
        }
        client.close();
        drop(client);
        let last = tokio::time::timeout(Duration::from_millis(500), stream_task).await;
        if let Ok(Ok(seq)) = last {
            println!("last_seq={seq}");
        } else {
            println!("last_seq=unknown");
        }
        std::process::exit(0);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(imp::run());
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("wsc_dev: unsupported operating system");
    std::process::exit(2);
}
