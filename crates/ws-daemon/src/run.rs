//! `ws-daemon run` 启动序列。

use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use ws_core::server::serve_with_pair_windows;
use ws_proto::wire::Capability;

use crate::rpc::display::DisplayService;
use crate::service::{DaemonService, HandleSlot, TrustManager};
use crate::sunshine::Sunshine;
use crate::sunshine::pairing::PairingCoordinator;

pub fn init_logging() {
    let level = match std::env::var("WS_DAEMON_LOG").as_deref() {
        Ok("error") => tracing::Level::ERROR,
        Ok("warn") => tracing::Level::WARN,
        Ok("debug") => tracing::Level::DEBUG,
        Ok("trace") => tracing::Level::TRACE,
        _ => tracing::Level::INFO,
    };
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .try_init();
}

async fn run_inner() -> i32 {
    // 1. 状态目录。
    let Some(state_dir) = crate::paths::ws_state_dir() else {
        eprintln!("ws-daemon: cannot resolve state directory (HOME missing or not absolute)");
        return 2;
    };
    if let Err(e) = crate::fsutil::ensure_private_dir(&state_dir) {
        eprintln!("ws-daemon: state dir {}: {e}", state_dir.display());
        return 2;
    }

    // 2. 配置；任何错误在绑定任何东西之前退出。
    let Some(config_path) = crate::config::daemon_config_path() else {
        eprintln!("ws-daemon: cannot resolve daemon config path");
        return 2;
    };
    let cfg = match crate::config::load_daemon_config(&config_path) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 2;
        }
    };
    if let Err(error) = crate::mdns::validate_network(&cfg.network) {
        eprintln!("ws-daemon: {error}");
        return 2;
    }

    // 3. 单实例锁。
    let Some(lock_path) = crate::paths::trust_lock_path() else {
        eprintln!("ws-daemon: cannot resolve trust lock path");
        return 2;
    };
    let _lock = match crate::trust::TrustLock::try_lock(&lock_path) {
        Ok(lock) => lock,
        Err(crate::trust::LockError::WouldBlock) => {
            eprintln!("ws-daemon already running");
            return 1;
        }
        Err(e) => {
            eprintln!("ws-daemon: trust lock {}: {e}", lock_path.display());
            return 1;
        }
    };

    // 4. 身份。
    let Some(identity_path) = crate::paths::identity_path() else {
        eprintln!("ws-daemon: cannot resolve identity path");
        return 2;
    };
    let identity = match ws_core::identity::Identity::load_or_create(&identity_path) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("ws-daemon: identity {}: {e}", identity_path.display());
            return 1;
        }
    };
    let own_host = identity.host_id();

    // 5. trust.toml → TLS TrustStore。
    let Some(trust_path) = crate::paths::trust_path() else {
        eprintln!("ws-daemon: cannot resolve trust path");
        return 2;
    };
    let trust_store = match crate::trust::TrustStore::load(&trust_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 1;
        }
    };
    let tls_trust = ws_core::tls::TrustStore::new(trust_store.host_ids());

    // 6. Sunshine 托管；失败只警告不中止。
    let host = Arc::new(crate::platform::sunshine_host());
    let sunshine_paths = match crate::sunshine::SunshinePaths::for_current_user() {
        Some(p) => p,
        None => {
            warn!("cannot resolve sunshine paths; sunshine RPCs will fail");
            crate::sunshine::SunshinePaths::with_dirs(
                state_dir.join("sunshine-config-unavailable"),
                state_dir.join("sunshine-state-unavailable"),
            )
        }
    };
    let sunshine = Arc::new(Sunshine::new(sunshine_paths, host));
    let managed = cfg.sunshine.manage
        && match sunshine.ensure_managed().await {
            Ok(()) => {
                info!("sunshine managed: enforce confirmed live");
                true
            }
            Err(e) => {
                warn!(error = %e, "sunshine manage chain failed; capture control unavailable");
                false
            }
        };

    #[cfg(not(target_os = "macos"))]
    let _ = managed;
    #[cfg(target_os = "macos")]
    let capture =
        managed.then(|| Arc::new(crate::capture::CaptureController::new(sunshine.clone())));

    #[cfg(target_os = "macos")]
    if managed {
        // 只清本项目写入、且对应虚拟屏已不在线的 output_name；用户自选的值不动（规则 9）。
        let current = crate::sunshine::conf::read_output_name(&sunshine.paths)
            .ok()
            .flatten();
        let recorded = crate::sunshine::conf::owned_output_name(&sunshine.paths)
            .ok()
            .flatten();
        if crate::capture::stale_owned_output_name(
            current.as_deref(),
            recorded.as_deref(),
            crate::platform::macos::vdisplay::display_is_online,
        ) {
            if let Some(expected) = recorded.as_deref() {
                match crate::sunshine::conf::remove_owned_output_name(&sunshine.paths, expected) {
                    Ok(true) => {
                        let _ = crate::sunshine::conf::clear_owned_output_name(&sunshine.paths);
                        match sunshine.restart_and_wait().await {
                            Ok(_) => {
                                info!("cleared stale owned output_name from previous process")
                            }
                            Err(e) => warn!(
                                error = %e,
                                "cleared stale owned output_name but sunshine restart failed"
                            ),
                        }
                    }
                    Ok(false) => {
                        let _ = crate::sunshine::conf::clear_owned_output_name(&sunshine.paths);
                    }
                    Err(e) => warn!(error = %e, "failed to clear stale owned output_name"),
                }
            }
        } else {
            if current.is_some() {
                info!("output_name not written by ws-daemon (or still online); left untouched");
            }
            if recorded.is_some() && recorded != current {
                let _ = crate::sunshine::conf::clear_owned_output_name(&sunshine.paths);
            }
        }
    }

    let handle_slot = HandleSlot::new();
    let trust_manager = Arc::new(TrustManager::new(
        trust_store,
        tls_trust.clone(),
        handle_slot.clone(),
    ));

    #[cfg(target_os = "macos")]
    let ddc: Arc<dyn crate::display::DdcBackend> =
        Arc::new(crate::platform::macos::ddc::MacDdc::new());
    #[cfg(target_os = "linux")]
    let ddc: Arc<dyn crate::display::DdcBackend> =
        Arc::new(crate::platform::linux::ddc::LinuxDdc::new());
    let displays = Arc::new(DisplayService::new(ddc, own_host.to_string()));

    #[cfg(target_os = "macos")]
    let power: Arc<dyn crate::service::PowerControl> = Arc::new(crate::service::MacPower);
    #[cfg(target_os = "linux")]
    let power: Arc<dyn crate::service::PowerControl> = Arc::new(crate::service::LinuxPower);

    // pairing 协调器：post_grace 从 conf 读。
    let post_grace = crate::sunshine::conf::SunshineConf::read(&sunshine.paths.conf_file)
        .map(|conf| PairingCoordinator::post_grace_from_conf(&conf))
        .unwrap_or(Duration::from_secs(12));
    let pairing = PairingCoordinator::new(post_grace);

    #[cfg(target_os = "macos")]
    let capture_control = capture.is_some();
    let service = Arc::new(DaemonService::new(
        displays,
        power,
        sunshine,
        #[cfg(target_os = "macos")]
        capture,
        cfg.clone(),
        own_host,
        handle_slot.clone(),
        trust_manager.clone(),
        pairing,
    ));

    // 7. UDS 绑定。
    // UDS 必须绑定成功：daemon 持有锁期间 CLI 只能走 UDS，没有文件路径可回退。
    let uds_server = match crate::paths::uds_path() {
        Some(path) => match crate::local::UdsServer::bind(&path) {
            Ok(server) => {
                info!(path = %server.path().display(), "uds bound");
                server
            }
            Err(e) => {
                eprintln!("ws-daemon: uds bind {}: {e}", path.display());
                return 1;
            }
        },
        None => {
            eprintln!("ws-daemon: no uds path available (XDG_RUNTIME_DIR missing or not absolute)");
            return 1;
        }
    };

    // 7.5 显示器基线先于 QUIC accept：首份快照必须有 displays（或省略）。
    // macOS 先订阅再初扫，初扫期间的变化由监听循环补一次刷新。
    #[cfg(target_os = "macos")]
    let display_rx = {
        let mut rx = crate::platform::macos::mainloop::display_changes();
        rx.borrow_and_update();
        rx
    };
    service.prime_display_cache().await;

    // 8. QUIC server。
    #[allow(unused_mut)]
    let mut capabilities = vec![
        Capability::Ddc,
        Capability::PowerDisplay,
        Capability::Sunshine,
    ];
    #[cfg(target_os = "macos")]
    if capture_control {
        capabilities.push(Capability::VirtualDisplay);
    }
    #[cfg(target_os = "macos")]
    if crate::clipboard::ClipboardService::advertises(&cfg.clipboard) {
        capabilities.push(Capability::Clipboard);
    }
    let server_cfg = ws_core::server::ServerConfig {
        listen: cfg.network.listen.clone(),
        identity,
        trust: tls_trust,
        capabilities,
        session: Default::default(),
        limits: Default::default(),
    };
    let server =
        match serve_with_pair_windows(server_cfg, service.clone(), trust_manager.pair_windows())
            .await
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ws-daemon: serve failed: {e}");
                return 1;
            }
        };
    let server = Arc::new(server);
    handle_slot.set(server.clone());
    info!(listen = ?server.local_addrs(), "listening");
    let spki_prefix: [u8; 8] = own_host.as_bytes()[..8]
        .try_into()
        .expect("SPKI prefix length");
    let mut mdns_responders = match crate::mdns::start_responders(&cfg.network, spki_prefix) {
        Ok(responders) => responders,
        Err(error) => {
            eprintln!("ws-daemon: {error}");
            server.shutdown().await;
            return 1;
        }
    };
    if !mdns_responders.is_empty() {
        info!("mDNS responder started on allowlisted interfaces");
    }
    drop(server);

    // 9. UDS accept loop；剪贴板轮询在 HandleSlot 安装后才启动。
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    #[cfg(target_os = "macos")]
    if let Some(clipboard) = service.clipboard() {
        clipboard.maintain_cache().await;
    }
    #[cfg(target_os = "macos")]
    let clipboard_task = service
        .clipboard()
        .map(|clipboard| tokio::spawn(clipboard.poll(stop_rx.clone())));
    #[cfg(target_os = "macos")]
    let input_fixer_task =
        tokio::spawn(crate::platform::macos::input::run_managed(stop_rx.clone()));
    let uds_task = tokio::spawn(uds_server.run(trust_manager.clone(), stop_rx));

    // 10. macOS 热插拔监听（事件驱动，无轮询）。不丢当前值：初扫期间的变化也要补刷新。
    #[cfg(target_os = "macos")]
    {
        let service2 = service.clone();
        tokio::spawn(async move {
            let mut rx = display_rx;
            loop {
                if rx.changed().await.is_err() {
                    return;
                }
                // 去抖 500ms：聚合一次插拔触发的多个回调。
                tokio::time::sleep(Duration::from_millis(500)).await;
                while tokio::time::timeout(Duration::from_millis(100), rx.changed())
                    .await
                    .is_ok()
                {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let _ = service2.refresh_displays().await;
            }
        });
    }
    // Linux 本轮没有热插拔事件源：只在 display.list RPC 时刷新。

    // 12. 等待信号。
    let mut sigterm = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        Ok(s) => s,
        Err(_) => return 1,
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
    info!("shutting down");
    // 先停本地 UDS 并等待在途写入完成，再关闭配对窗口与 mDNS，最后关闭 QUIC。
    let _ = stop_tx.send(true);
    if let Err(e) = uds_task.await {
        warn!(error = %e, "uds server task join error during shutdown");
    }
    trust_manager.close_pair_window();
    for responder in &mut mdns_responders {
        responder.shutdown().await;
    }
    #[cfg(target_os = "macos")]
    if let Some(mut task) = clipboard_task
        && tokio::time::timeout(Duration::from_secs(1), &mut task)
            .await
            .is_err()
    {
        warn!("clipboard polling task did not stop within 1s; aborting");
        task.abort();
    }
    #[cfg(target_os = "macos")]
    {
        let mut task = input_fixer_task;
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            warn!("macOS input fixer task did not stop within 2s; aborting");
            task.abort();
        }
    }
    if let Some(server) = handle_slot.take() {
        server.shutdown().await;
    }
    drop(_lock);
    0
}

#[cfg(target_os = "linux")]
pub fn run() -> i32 {
    init_logging();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build();
    match runtime {
        Ok(rt) => rt.block_on(run_inner()),
        Err(e) => {
            eprintln!("ws-daemon: runtime: {e}");
            1
        }
    }
}

#[cfg(target_os = "macos")]
pub fn run() -> i32 {
    init_logging();
    // AppKit 主循环占住主线程；tokio runtime 在 worker 线程上跑（on_main 与 CG 回调依赖主线程 loop）。
    crate::platform::macos::mainloop::run_app(|| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        match runtime {
            Ok(rt) => rt.block_on(run_inner()),
            Err(e) => {
                eprintln!("ws-daemon: runtime: {e}");
                1
            }
        }
    })
}
