//! Windows 后台进程 `ws-agent` 入口（规则 2 / 6 / 7 / 8 / 12）。
//!
//! 关键约束：
//! - 顶部 `#![forbid(unsafe_code)]`：全部 Win32 不安全调用均封装在 `ws_agent::win32`。
//! - Tokio 多线程运行时固定 `worker_threads(2)`，全部通道有界，空闲零高频轮询（规则 12）。
//! - 支持可选 `run`（默认）、`--root <dir>`（隔离路径）、`--pipe-suffix <suffix>`（隔离管道）。
//! - 非 Windows 平台以退出码 2 干净退出，保持跨三平台 `cargo build --workspace` 通过。
#![forbid(unsafe_code)]

use std::path::PathBuf;

const USAGE: &str = "usage:
  ws-agent [run] [--root <dir>] [--pipe-suffix <suffix>]
";

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentCli {
    root: Option<PathBuf>,
    pipe_suffix: Option<String>,
    show_help: bool,
}

fn parse_args(args: &[String]) -> Result<AgentCli, String> {
    let mut cli = AgentCli {
        root: None,
        pipe_suffix: None,
        show_help: false,
    };
    let mut i = 0usize;
    if args.first().map(String::as_str) == Some("run") {
        i = 1;
    }
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                cli.show_help = true;
                return Ok(cli);
            }
            "--root" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("--root requires a directory path\n{USAGE}"))?;
                cli.root = Some(PathBuf::from(val));
                i += 2;
            }
            "--pipe-suffix" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| {
                        !s.is_empty()
                            && s.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                            })
                    })
                    .ok_or_else(|| {
                        format!("--pipe-suffix requires a non-empty [A-Za-z0-9._-] suffix\n{USAGE}")
                    })?;
                cli.pipe_suffix = Some(val.clone());
                i += 2;
            }
            other => {
                return Err(format!("unknown argument: {other}\n{USAGE}"));
            }
        }
    }
    Ok(cli)
}

#[cfg(windows)]
mod daemon {
    use super::AgentCli;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::sync::mpsc;
    use ws_agent::bootstrap::{BootstrapManager, BootstrapOptions};
    use ws_agent::check::CheckOptions;
    use ws_agent::display::{
        DisplayCoordinator, DisplayCoordinatorConfig, RegistryRemoteDisplay, Win32DdcBackend,
    };
    use ws_agent::local_ipc::{
        BoxFuture, LocalIpcConfig, LocalIpcServer, LocalService, SnapshotProvider, StateBroadcaster,
    };
    use ws_agent::paths::AgentPaths;
    use ws_agent::policy::{LivePolicyExecutor, PolicyEngine};
    use ws_agent::registry::{HostRegistry, RegistryConfig, RegistryNotification, ReloadOutcome};
    use ws_agent::win32::crash::{CrashConfig, install_crash_handlers};
    use ws_agent::win32::dpapi::load_or_create_identity;
    use ws_agent::win32::egress::Win32NetEnvironment;
    use ws_agent::win32::ipc::{
        current_user_sid_string, default_pipe_name, test_pipe_name_for_sid,
    };
    use ws_agent::win32::sensors::{SensorConfig, SensorEvent, SensorHub};
    use ws_agent::win32::watch::{ConfigDirWatcher, SelfWriteSuppressor, WatchConfig};
    use ws_core::channel::ChannelParams;
    use ws_proto::config::displays::DisplaysFile;
    use ws_proto::error_code::ErrorCode;
    use ws_proto::local::{
        DeltaOp, DeltaOpKind, LocalCancelBootstrapParams, LocalCancelBootstrapResult,
        LocalChannelForceParams, LocalChannelForceResult, LocalDisplayEnsureCaptureTargetParams,
        LocalDisplayListParams, LocalDisplayListResult, LocalDisplayReadVcpParams,
        LocalDisplaySetVcpParams, LocalDisplaySetVcpResult, LocalHealthEntry,
        LocalHostsBootstrapParams, LocalHostsBootstrapResult, LocalHostsCheckParams,
        LocalHostsCheckResult, LocalHostsListResult, LocalHostsPutParams, LocalHostsPutResult,
        LocalHostsRemoveParams, LocalHostsRemoveResult, LocalLeaseState, LocalPolicyListResult,
        LocalPolicyReloadResult, LocalTrustListResult, LocalTrustRemoveParams,
        LocalTrustRemoveResult, SnapshotHealth, SnapshotTransfers, StateDelta, StateSnapshot,
        Topic, encode_raw,
    };
    use ws_proto::wire::Capability;
    use ws_proto::wire::event::HealthStatus;
    use ws_proto::wire::rpc::{EnsureCaptureTargetResult, VcpValue, WireError};

    fn wire_err(code: ErrorCode, msg: impl Into<String>) -> WireError {
        WireError {
            code,
            message: msg.into(),
        }
    }

    struct HealthTracker {
        agent_alert: Option<String>,
        host_active: HashMap<String, bool>,
    }

    struct AgentLocalService {
        registry: Arc<HostRegistry>,
        display: Arc<DisplayCoordinator>,
        policy: Arc<PolicyEngine>,
        bootstrap: Arc<BootstrapManager>,
        broadcaster: StateBroadcaster,
        seq: Arc<AtomicU64>,
        health: Arc<StdMutex<HealthTracker>>,
    }

    impl AgentLocalService {
        fn next_seq(&self) -> u64 {
            self.seq.fetch_add(1, Ordering::Relaxed) + 1
        }

        fn emit_topic_upsert(&self, topic: Topic, key: String, value: Option<ws_proto::RawCbor>) {
            let seq = self.next_seq();
            self.broadcaster.broadcast_delta(StateDelta {
                seq,
                ops: vec![DeltaOp {
                    topic,
                    op: DeltaOpKind::Upsert,
                    key,
                    value,
                }],
            });
        }

        fn emit_topic_remove(&self, topic: Topic, key: String) {
            let seq = self.next_seq();
            self.broadcaster.broadcast_delta(StateDelta {
                seq,
                ops: vec![DeltaOp {
                    topic,
                    op: DeltaOpKind::Remove,
                    key,
                    value: None,
                }],
            });
        }

        fn build_health_snapshot(&self) -> SnapshotHealth {
            let guard = self.health.lock().expect("health tracker");
            let mut items = Vec::with_capacity(1 + guard.host_active.len());
            items.push(LocalHealthEntry {
                id: "agent".into(),
                status: if guard.agent_alert.is_some() {
                    HealthStatus::Degraded
                } else {
                    HealthStatus::Healthy
                },
                message: guard.agent_alert.clone(),
                lease: None,
            });
            for (host_id, active) in &guard.host_active {
                items.push(LocalHealthEntry {
                    id: host_id.clone(),
                    status: if *active {
                        HealthStatus::Healthy
                    } else {
                        HealthStatus::Degraded
                    },
                    message: None,
                    lease: Some(if *active {
                        LocalLeaseState::Active
                    } else {
                        LocalLeaseState::None
                    }),
                });
            }
            SnapshotHealth { items }
        }
    }

    impl SnapshotProvider for AgentLocalService {
        fn snapshot(&self) -> BoxFuture<'_, StateSnapshot> {
            Box::pin(async move {
                let seq = self.seq.load(Ordering::Relaxed);
                let hosts = self.registry.hosts_snapshot().await;
                let channels = self.registry.channel_snapshots().await;
                let displays = self.display.displays_snapshot().await;
                let transfers = SnapshotTransfers { items: Vec::new() };
                let health = self.build_health_snapshot();

                StateSnapshot {
                    seq,
                    hosts: encode_raw(&hosts).expect("encode hosts snapshot"),
                    channels: encode_raw(&channels).expect("encode channels snapshot"),
                    displays: encode_raw(&displays).expect("encode displays snapshot"),
                    transfers: encode_raw(&transfers).expect("encode transfers snapshot"),
                    health: encode_raw(&health).expect("encode health snapshot"),
                }
            })
        }
    }

    impl LocalService for AgentLocalService {
        fn hosts_list(&self) -> BoxFuture<'_, Result<LocalHostsListResult, WireError>> {
            Box::pin(async move { Ok(self.registry.list_hosts().await) })
        }

        fn hosts_put(
            &self,
            params: LocalHostsPutParams,
        ) -> BoxFuture<'_, Result<LocalHostsPutResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .registry
                    .put_host(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                self.emit_topic_upsert(
                    Topic::Hosts,
                    res.host.id.clone(),
                    encode_raw(&res.host).ok(),
                );
                Ok(res)
            })
        }

        fn hosts_remove(
            &self,
            params: LocalHostsRemoveParams,
        ) -> BoxFuture<'_, Result<LocalHostsRemoveResult, WireError>> {
            Box::pin(async move {
                let id = params.id.clone();
                let res = self
                    .registry
                    .remove_host(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if res.removed {
                    self.health.lock().expect("health").host_active.remove(&id);
                    self.emit_topic_remove(Topic::Hosts, id.clone());
                    self.emit_topic_remove(Topic::Channels, id);
                }
                Ok(res)
            })
        }

        fn hosts_check(
            &self,
            params: LocalHostsCheckParams,
        ) -> BoxFuture<'_, Result<LocalHostsCheckResult, WireError>> {
            Box::pin(async move {
                self.registry
                    .check_hosts(params.host_id.as_deref())
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn hosts_bootstrap(
            &self,
            params: LocalHostsBootstrapParams,
        ) -> BoxFuture<'_, Result<LocalHostsBootstrapResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .bootstrap
                    .bootstrap(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                if let Some(ref host_id) = res.host_id {
                    self.emit_topic_upsert(Topic::Hosts, host_id.clone(), None);
                }
                Ok(res)
            })
        }

        fn hosts_cancel_bootstrap(
            &self,
            params: LocalCancelBootstrapParams,
        ) -> BoxFuture<'_, Result<LocalCancelBootstrapResult, WireError>> {
            Box::pin(async move { Ok(self.bootstrap.cancel(params.bootstrap_id.as_deref()).await) })
        }

        fn channel_force(
            &self,
            params: LocalChannelForceParams,
        ) -> BoxFuture<'_, Result<LocalChannelForceResult, WireError>> {
            Box::pin(async move {
                let res = self
                    .registry
                    .force_channel(&params.host_id, params.endpoint_id)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                self.emit_topic_upsert(Topic::Channels, res.host_id.clone(), None);
                Ok(res)
            })
        }

        fn display_list(
            &self,
            params: LocalDisplayListParams,
        ) -> BoxFuture<'_, Result<LocalDisplayListResult, WireError>> {
            Box::pin(async move {
                self.display
                    .list_displays(params.host_id.as_deref())
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn display_read_vcp(
            &self,
            params: LocalDisplayReadVcpParams,
        ) -> BoxFuture<'_, Result<VcpValue, WireError>> {
            Box::pin(async move {
                self.display
                    .read_vcp(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn display_set_vcp(
            &self,
            params: LocalDisplaySetVcpParams,
        ) -> BoxFuture<'_, Result<LocalDisplaySetVcpResult, WireError>> {
            Box::pin(async move {
                let edid = params.edid_hash.as_str().to_owned();
                let res = self
                    .display
                    .set_vcp(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))?;
                self.emit_topic_upsert(Topic::Displays, edid, None);
                Ok(res)
            })
        }

        fn display_ensure_capture_target(
            &self,
            params: LocalDisplayEnsureCaptureTargetParams,
        ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, WireError>> {
            Box::pin(async move {
                self.display
                    .ensure_capture_target(params)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn policy_list(&self) -> BoxFuture<'_, Result<LocalPolicyListResult, WireError>> {
            Box::pin(async move { Ok(self.policy.list_rules().await) })
        }

        fn policy_reload(&self) -> BoxFuture<'_, Result<LocalPolicyReloadResult, WireError>> {
            Box::pin(async move {
                self.policy
                    .reload_from_disk()
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }

        fn trust_list(&self) -> BoxFuture<'_, Result<LocalTrustListResult, WireError>> {
            Box::pin(async move { Ok(self.registry.trust_list().await) })
        }

        fn trust_remove(
            &self,
            params: LocalTrustRemoveParams,
        ) -> BoxFuture<'_, Result<LocalTrustRemoveResult, WireError>> {
            Box::pin(async move {
                self.registry
                    .trust_remove(&params.spki_sha256)
                    .await
                    .map_err(|e| wire_err(e.error_code(), e.to_string()))
            })
        }
    }

    fn load_displays_file(paths: &AgentPaths) -> DisplaysFile {
        let path = paths.displays_toml();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match DisplaysFile::from_toml_str(&raw) {
                Ok(file) => file,
                Err(err) => {
                    tracing::warn!(error = %err, "invalid displays.toml; starting with empty monitors");
                    DisplaysFile {
                        monitors: Vec::new(),
                    }
                }
            },
            Err(_) => DisplaysFile {
                monitors: Vec::new(),
            },
        }
    }

    pub fn run(cli: AgentCli) -> i32 {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ws-agent-worker")
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                eprintln!("ws-agent: failed to build Tokio runtime: {err}");
                return 1;
            }
        };
        runtime.block_on(async_main(cli))
    }

    async fn async_main(cli: AgentCli) -> i32 {
        let paths = match cli.root {
            Some(root) => AgentPaths::from_root(root),
            None => match AgentPaths::default_paths() {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("ws-agent: failed to resolve default paths: {err}");
                    return 1;
                }
            },
        };
        if let Err(err) = paths.ensure_dirs() {
            eprintln!("ws-agent: failed to initialize directories: {err}");
            return 1;
        }

        let crash_cfg = CrashConfig {
            dump_dir: paths.crash_dumps_dir(),
            log_path: paths.logs_dir().join("ws-agent-panic.log"),
        };
        if let Err(err) = install_crash_handlers(crash_cfg) {
            eprintln!("ws-agent: warning: crash handler install failed: {err}");
        }

        let _ = tracing_subscriber::fmt()
            .with_target(false)
            .with_max_level(tracing::Level::INFO)
            .try_init();

        let identity = match load_or_create_identity(&paths.identity_dpapi()) {
            Ok(id) => id,
            Err(err) => {
                eprintln!("ws-agent: failed to load DPAPI identity: {err}");
                return 1;
            }
        };
        let host_id_prefix: String = identity.host_id().to_string().chars().take(16).collect();
        tracing::info!(spki_prefix = %host_id_prefix, "ws-agent identity ready");

        let env = Arc::new(Win32NetEnvironment::new());
        let suppressor = SelfWriteSuppressor::default();
        let broadcaster = StateBroadcaster::new();
        let (reg_notify_tx, mut reg_notify_rx) = mpsc::channel::<RegistryNotification>(128);

        let registry = match HostRegistry::load_and_start(RegistryConfig {
            paths: paths.clone(),
            identity: identity.clone(),
            env: env.clone(),
            channel_params: ChannelParams::default(),
            capabilities: vec![Capability::Ddc, Capability::PowerDisplay],
            check_options: CheckOptions::default(),
            self_write_suppressor: Some(suppressor.clone()),
            notifications: Some(reg_notify_tx),
        })
        .await
        {
            Ok(reg) => Arc::new(reg),
            Err(err) => {
                eprintln!("ws-agent: failed to load hosts.toml: {err}");
                return 1;
            }
        };

        let displays_file = load_displays_file(&paths);
        let display = Arc::new(DisplayCoordinator::new(
            DisplayCoordinatorConfig::new(identity.host_id().to_string(), displays_file),
            Arc::new(Win32DdcBackend),
            Arc::new(RegistryRemoteDisplay::new(registry.clone())),
        ));

        let policy = match PolicyEngine::load(
            paths.clone(),
            Arc::new(LivePolicyExecutor::new(registry.clone(), display.clone())),
        ) {
            Ok(p) => Arc::new(p),
            Err(err) => {
                eprintln!("ws-agent: failed to load policies.toml: {err}");
                registry.shutdown().await;
                return 1;
            }
        };

        let bootstrap = Arc::new(BootstrapManager::new(
            identity.clone(),
            registry.clone(),
            env.clone(),
            BootstrapOptions::default(),
        ));

        let (sensor_hub, mut sensor_rx) = match SensorHub::start(SensorConfig::default()) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ws-agent: failed to start Win32 SensorHub: {err}");
                policy.shutdown().await;
                registry.shutdown().await;
                return 1;
            }
        };

        let mut watch_cfg = WatchConfig::new(
            paths.config_dir().to_path_buf(),
            vec![
                "hosts.toml".into(),
                "policies.toml".into(),
                "displays.toml".into(),
            ],
        );
        watch_cfg.suppressor = suppressor;
        let (watcher, mut watch_rx) = match ConfigDirWatcher::start(watch_cfg) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ws-agent: failed to start Win32 ConfigDirWatcher: {err}");
                let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                policy.shutdown().await;
                registry.shutdown().await;
                return 1;
            }
        };

        let seq = Arc::new(AtomicU64::new(1));
        let health = Arc::new(StdMutex::new(HealthTracker {
            agent_alert: None,
            host_active: HashMap::new(),
        }));

        let service = Arc::new(AgentLocalService {
            registry: registry.clone(),
            display: display.clone(),
            policy: policy.clone(),
            bootstrap,
            broadcaster: broadcaster.clone(),
            seq: seq.clone(),
            health: health.clone(),
        });

        let pipe_name = match cli.pipe_suffix {
            Some(ref suffix) => match current_user_sid_string() {
                Ok(sid) => test_pipe_name_for_sid(&sid, suffix),
                Err(err) => {
                    eprintln!("ws-agent: failed to query user SID: {err}");
                    let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                    let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                    policy.shutdown().await;
                    registry.shutdown().await;
                    return 1;
                }
            },
            None => match default_pipe_name() {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("ws-agent: failed to build default pipe name: {err}");
                    let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                    let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                    policy.shutdown().await;
                    registry.shutdown().await;
                    return 1;
                }
            },
        };

        let ipc_server = match LocalIpcServer::start(
            pipe_name.clone(),
            service.clone(),
            broadcaster.clone(),
            LocalIpcConfig::default(),
        ) {
            Ok(srv) => srv,
            Err(err) => {
                eprintln!("ws-agent: failed to bind ws-local named pipe '{pipe_name}': {err}");
                let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
                let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
                policy.shutdown().await;
                registry.shutdown().await;
                return 1;
            }
        };

        // 感知事件桥接任务（NetworkChanged → 触发出口重评估；其余 → PolicyEngine）。
        let sensor_env = env.clone();
        let sensor_policy = policy.clone();
        let sensor_task = tokio::spawn(async move {
            while let Some(ev) = sensor_rx.recv().await {
                match ev {
                    SensorEvent::NetworkChanged { initial: false, .. } => {
                        sensor_env.notify_change();
                    }
                    SensorEvent::NetworkChanged { initial: true, .. } => {}
                    other => {
                        sensor_policy.on_sensor_event(other).await;
                    }
                }
            }
        });

        // 配置文件热监视任务（零轮询 ReadDirectoryChangesW 事件驱动）。
        let watch_registry = registry.clone();
        let watch_policy = policy.clone();
        let watch_display = display.clone();
        let watch_paths = paths.clone();
        let watch_bc = broadcaster.clone();
        let watch_seq = seq.clone();
        let watch_health = health.clone();
        let watch_task = tokio::spawn(async move {
            while let Some(ev) = watch_rx.recv().await {
                let lower = ev.file_name.to_ascii_lowercase();
                if lower == "hosts.toml" {
                    match watch_registry.reload_from_disk().await {
                        ReloadOutcome::Applied {
                            added,
                            updated,
                            removed,
                            ..
                        } => {
                            watch_health.lock().expect("health").agent_alert = None;
                            let next_seq = watch_seq.fetch_add(1, Ordering::Relaxed) + 1;
                            let mut ops = Vec::new();
                            for id in added.into_iter().chain(updated) {
                                ops.push(DeltaOp {
                                    topic: Topic::Hosts,
                                    op: DeltaOpKind::Upsert,
                                    key: id,
                                    value: None,
                                });
                            }
                            for id in removed {
                                ops.push(DeltaOp {
                                    topic: Topic::Hosts,
                                    op: DeltaOpKind::Remove,
                                    key: id,
                                    value: None,
                                });
                            }
                            if !ops.is_empty() {
                                watch_bc.broadcast_delta(StateDelta { seq: next_seq, ops });
                            }
                        }
                        ReloadOutcome::RolledBack { reason, .. } => {
                            tracing::warn!(reason = %reason, "hosts.toml hot reload rolled back");
                        }
                    }
                } else if lower == "policies.toml" {
                    if let Err(err) = watch_policy.reload_from_disk().await {
                        tracing::warn!(error = %err, "policies.toml hot reload rejected; keeping previous rules");
                    }
                } else if lower == "displays.toml" {
                    match std::fs::read_to_string(watch_paths.displays_toml())
                        .ok()
                        .and_then(|raw| DisplaysFile::from_toml_str(&raw).ok())
                    {
                        Some(df) => {
                            watch_display.update_config(df).await;
                            let next_seq = watch_seq.fetch_add(1, Ordering::Relaxed) + 1;
                            watch_bc.broadcast_delta(StateDelta {
                                seq: next_seq,
                                ops: vec![DeltaOp {
                                    topic: Topic::Displays,
                                    op: DeltaOpKind::Upsert,
                                    key: "displays".into(),
                                    value: None,
                                }],
                            });
                        }
                        None => {
                            tracing::warn!(
                                "displays.toml hot reload invalid; keeping previous config"
                            );
                        }
                    }
                }
            }
        });

        // 注册表状态/告警通知桥接任务。
        let bridge_bc = broadcaster.clone();
        let bridge_seq = seq.clone();
        let bridge_health = health.clone();
        let bridge_task = tokio::spawn(async move {
            while let Some(note) = reg_notify_rx.recv().await {
                let next_seq = bridge_seq.fetch_add(1, Ordering::Relaxed) + 1;
                match note {
                    RegistryNotification::ChannelStateChanged { host_id, active } => {
                        bridge_health
                            .lock()
                            .expect("health")
                            .host_active
                            .insert(host_id.clone(), active);
                        bridge_bc.broadcast_delta(StateDelta {
                            seq: next_seq,
                            ops: vec![DeltaOp {
                                topic: Topic::Channels,
                                op: DeltaOpKind::Upsert,
                                key: host_id,
                                value: None,
                            }],
                        });
                    }
                    RegistryNotification::ConfigRollbackAlert { file_name, reason } => {
                        bridge_health.lock().expect("health").agent_alert =
                            Some(format!("{file_name}: {reason}"));
                        bridge_bc.broadcast_delta(StateDelta {
                            seq: next_seq,
                            ops: vec![DeltaOp {
                                topic: Topic::Health,
                                op: DeltaOpKind::Upsert,
                                key: "agent".into(),
                                value: None,
                            }],
                        });
                    }
                    RegistryNotification::RemoteEvent { host_id, .. } => {
                        bridge_bc.broadcast_delta(StateDelta {
                            seq: next_seq,
                            ops: vec![DeltaOp {
                                topic: Topic::Health,
                                op: DeltaOpKind::Upsert,
                                key: host_id,
                                value: None,
                            }],
                        });
                    }
                }
            }
        });

        tracing::info!(pipe = %pipe_name, "ws-agent listening");

        // 等待 Ctrl+C 信号并逆序优雅关停全部组件（含尽力 LeaseDisarm）。
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "ctrl_c listener exited");
        }
        tracing::info!("ws-agent shutting down");

        ipc_server.shutdown().await;
        sensor_task.abort();
        watch_task.abort();
        bridge_task.abort();
        let _ = tokio::task::spawn_blocking(move || watcher.shutdown()).await;
        let _ = tokio::task::spawn_blocking(move || sensor_hub.shutdown()).await;
        policy.shutdown().await;
        registry.shutdown().await;
        0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_args(&args) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    if cli.show_help {
        print!("{USAGE}");
        return;
    }

    #[cfg(windows)]
    {
        std::process::exit(daemon::run(cli));
    }
    #[cfg(not(windows))]
    {
        let _ = cli;
        eprintln!("ws-agent: only supported on Windows");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_supports_default_run_root_and_pipe_suffix() {
        assert_eq!(
            parse_args(&[]).unwrap(),
            AgentCli {
                root: None,
                pipe_suffix: None,
                show_help: false,
            }
        );
        let parsed = parse_args(&[
            "run".into(),
            "--root".into(),
            r"D:\tmp\ws".into(),
            "--pipe-suffix".into(),
            "smoke-1".into(),
        ])
        .unwrap();
        assert_eq!(parsed.root, Some(PathBuf::from(r"D:\tmp\ws")));
        assert_eq!(parsed.pipe_suffix.as_deref(), Some("smoke-1"));
        assert!(parse_args(&["--pipe-suffix".into(), "bad/name".into()]).is_err());
        assert!(parse_args(&["--unknown".into()]).is_err());
    }
}
