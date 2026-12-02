//! Sunshine 托管层。

pub mod api;
pub mod conf;
pub mod creds;
pub mod install;
pub mod log;
pub mod pairing;
pub mod session;
pub mod tls;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use api::SunshineApi;
use conf::SunshineConf;
use creds::CredsLoad;
use install::InstallInfo;
use thiserror::Error;

pub use api::ApiError;
pub use pairing::{PairingCoordinator, PinApi};

/// Sunshine 与 ws-daemon 状态路径集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SunshinePaths {
    pub config_dir: PathBuf,
    pub conf_file: PathBuf,
    pub state_dir: PathBuf,
    pub cred_file: PathBuf,
    pub enforce_record: PathBuf,
    pub output_name_record: PathBuf,
}

impl SunshinePaths {
    /// 当前用户的默认路径。
    pub fn for_current_user() -> Option<Self> {
        Some(Self::with_dirs(
            crate::paths::sunshine_config_dir()?,
            crate::paths::ws_state_dir()?,
        ))
    }

    /// 显式指定配置目录与 ws 状态目录（测试与平台适配用）。
    pub fn with_dirs(config_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            conf_file: config_dir.join("sunshine.conf"),
            cred_file: state_dir.join("sunshine-admin.cred"),
            enforce_record: state_dir.join("sunshine-enforce-original.toml"),
            output_name_record: state_dir.join("sunshine-output-name-owned.toml"),
            config_dir,
            state_dir,
        }
    }

    /// 解析 log_path；相对路径相对 Sunshine 配置目录。
    pub fn log_file(&self, conf: &SunshineConf) -> PathBuf {
        let v = conf.get("log_path").unwrap_or("sunshine.log");
        crate::paths::resolve_in_dir(&self.config_dir, v)
    }

    /// 解析 cert；相对路径相对 Sunshine 配置目录。
    pub fn cert_file(&self, conf: &SunshineConf) -> PathBuf {
        let v = conf.get("cert").unwrap_or("credentials/cacert.pem");
        crate::paths::resolve_in_dir(&self.config_dir, v)
    }
}

/// 平台层提供的 Sunshine 安装与进程操作。
pub trait SunshineHost: Send + Sync + 'static {
    fn verify_install(&self) -> Result<InstallInfo, install::InstallError>;
    /// Sunshine 当前是否正在运行；未运行时不得经凭据轮换间接拉起。
    fn is_running(&self) -> bool {
        true
    }
    fn set_credentials(&self, credentials: &creds::AdminCredentials) -> Result<(), HostError>;
    fn restart(&self) -> Result<(), HostError>;
}

/// 平台进程操作错误；错误文本不得包含凭据。
#[derive(Debug, Error)]
pub enum HostError {
    #[error("command failed: {0}")]
    Command(String),
    #[error("process operation failed: {0}")]
    Process(String),
}

/// Sunshine 托管操作错误。
#[derive(Debug, Error)]
pub enum SunshineError {
    #[error("paths unavailable")]
    PathsUnavailable,
    #[error(transparent)]
    Install(#[from] install::InstallError),
    #[error(transparent)]
    Conf(#[from] conf::ConfError),
    #[error(transparent)]
    Creds(#[from] creds::CredsError),
    #[error(transparent)]
    Tls(#[from] tls::TlsError),
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error("Sunshine admin API unavailable")]
    SunshineUnavailable,
    #[error("Sunshine admin credentials unavailable or insecure")]
    CredentialsUnavailable,
    #[error("restart timed out")]
    RestartTimeout,
    #[error("enforced values not confirmed live: {0:?}")]
    EnforceUnconfirmed(Vec<&'static str>),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// ensure_admin_credentials 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredsOutcome {
    pub rotated: bool,
}

/// 托管重启判定：conf 有改动或已确认运行中取值不符，且本轮没有轮换凭据（轮换已自带重启）时重启。
/// `live_enforced == None` 表示无法读取本次启动日志（无法确认），不得据此重启。
pub fn needs_restart(changed: bool, rotated: bool, live_enforced: Option<bool>) -> bool {
    !rotated && (changed || live_enforced == Some(false))
}

/// 三个强制键里取值与强制值不符（或缺失）的键名。
pub fn enforced_mismatches(get: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    conf::ENFORCED
        .iter()
        .filter_map(|(k, v)| (get(k).as_deref() != Some(*v)).then_some(*k))
        .collect()
}

/// 汇总状态；所有字段尽力而为，不让单点失败使整体失败。
#[derive(Debug, Clone, PartialEq)]
pub struct SunshineStatus {
    pub install: Result<InstallInfo, String>,
    pub version: Option<String>,
    pub api_ok: bool,
    pub conf_enforced: bool,
    pub live_enforced: Option<bool>,
    pub output_name: Option<String>,
    pub sessions: Option<u32>,
    pub encoders: Vec<String>,
    pub capture_backend: log::CaptureBackend,
}

/// 泛型 Sunshine 管理器。
pub struct Sunshine<H: SunshineHost> {
    pub paths: SunshinePaths,
    host: Arc<H>,
}

impl<H: SunshineHost> Sunshine<H> {
    pub fn new(paths: SunshinePaths, host: Arc<H>) -> Self {
        Self { paths, host }
    }

    pub fn verify_install(&self) -> Result<InstallInfo, SunshineError> {
        let installed = self.host.verify_install()?;
        install::check_version(&installed.version, &install::pinned()?)?;
        Ok(installed)
    }

    pub fn enforce(&self) -> Result<conf::EnforceOutcome, SunshineError> {
        Ok(conf::enforce(&self.paths)?)
    }

    pub fn rollback(&self) -> Result<conf::RollbackOutcome, SunshineError> {
        Ok(conf::rollback(&self.paths)?)
    }

    /// 重启 Sunshine，并等待日志进入新一轮启动且主循环出现。
    pub async fn restart_and_wait(&self) -> Result<String, SunshineError> {
        self.restart_and_wait_for(Duration::from_secs(30)).await
    }

    pub async fn restart_and_wait_for(&self, timeout: Duration) -> Result<String, SunshineError> {
        let paths = self.paths.clone();
        let host = Arc::clone(&self.host);
        let (log_file, before) = tokio::task::spawn_blocking(move || {
            let conf = conf::SunshineConf::read(&paths.conf_file).unwrap_or_default();
            let log_file = paths.log_file(&conf);
            let before = std::fs::metadata(&log_file).ok().map(|m| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    (m.dev(), m.ino())
                }
                #[cfg(not(unix))]
                {
                    (0, m.len())
                }
            });
            host.restart()?;
            Ok::<_, SunshineError>((log_file, before))
        })
        .await
        .map_err(|e| HostError::Process(e.to_string()))??;
        let started = tokio::time::Instant::now();
        loop {
            let log_file2 = log_file.clone();
            let poll = tokio::task::spawn_blocking(move || {
                let identity_changed = std::fs::metadata(&log_file2)
                    .ok()
                    .map(|m| {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            Some((m.dev(), m.ino())) != before
                        }
                        #[cfg(not(unix))]
                        {
                            Some((0, m.len())) != before
                        }
                    })
                    .unwrap_or(true);
                let run = log::read_current_run(&log_file2).ok().flatten();
                (identity_changed, run)
            })
            .await
            .map_err(|e| HostError::Process(e.to_string()))?;
            if let (true, Some(run)) = poll
                && log::startup_complete(&run)
            {
                return Ok(run);
            }
            if started.elapsed() >= timeout {
                return Err(SunshineError::RestartTimeout);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// 构造只连接 127.0.0.1:47990 的管理 API 客户端（同步读盘，供 CLI/blocking 上下文用）。
    pub fn api(&self) -> Result<SunshineApi, SunshineError> {
        build_api(&self.paths)
    }

    /// 异步构造管理 API 客户端：把凭据、配置与固定证书的读盘移出 Tokio 工作线程。
    pub async fn api_async(&self) -> Result<SunshineApi, SunshineError> {
        let paths = self.paths.clone();
        tokio::task::spawn_blocking(move || build_api(&paths))
            .await
            .map_err(|e| HostError::Process(e.to_string()))?
    }

    /// 确保本地持有可用管理凭据；必要时轮换并通过重启让 Sunshine 加载。
    pub async fn ensure_admin_credentials(&self) -> Result<CredsOutcome, SunshineError> {
        let cred_file = self.paths.cred_file.clone();
        let loaded = tokio::task::spawn_blocking(move || creds::load(&cred_file))
            .await
            .map_err(|e| HostError::Process(e.to_string()))??;
        match loaded {
            CredsLoad::Ok(_) => match self.api_async().await?.get_config().await {
                Ok(_) => return Ok(CredsOutcome { rotated: false }),
                Err(ApiError::Unauthorized) => {}
                Err(ApiError::Connect(_)) | Err(ApiError::Timeout) => {
                    return Err(SunshineError::SunshineUnavailable);
                }
                Err(e) => return Err(e.into()),
            },
            CredsLoad::Missing | CredsLoad::Insecure { .. } => {}
        }

        // 03 § 4：Sunshine 未运行时不得经凭据轮换 + restart 间接拉起，直接报不可用。
        let host = Arc::clone(&self.host);
        let running = tokio::task::spawn_blocking(move || host.is_running())
            .await
            .map_err(|e| HostError::Process(e.to_string()))?;
        if !running {
            return Err(SunshineError::SunshineUnavailable);
        }

        let credentials = creds::AdminCredentials::generate()?;
        let cred_file = self.paths.cred_file.clone();
        let creds_for_store = credentials.clone();
        tokio::task::spawn_blocking(move || creds::store(&cred_file, &creds_for_store))
            .await
            .map_err(|e| HostError::Process(e.to_string()))??;
        let host = Arc::clone(&self.host);
        let creds_for_host = credentials.clone();
        tokio::task::spawn_blocking(move || host.set_credentials(&creds_for_host))
            .await
            .map_err(|e| HostError::Process(e.to_string()))??;
        self.restart_and_wait().await?;
        self.api_async().await?.get_config().await?;
        Ok(CredsOutcome { rotated: true })
    }

    /// 托管生效链：校验安装 → 强制配置 → 凭据 → 必要时重启 → API 与日志双路读回确认。
    pub async fn ensure_managed(&self) -> Result<(), SunshineError> {
        let host = Arc::clone(&self.host);
        let paths = self.paths.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let installed = host.verify_install()?;
            install::check_version(&installed.version, &install::pinned()?)?;
            Ok::<_, SunshineError>(conf::enforce(&paths)?)
        })
        .await
        .map_err(|e| HostError::Process(e.to_string()))??;
        let creds = self.ensure_admin_credentials().await?;
        let live_enforced = self.live_enforced().await;
        if needs_restart(
            !outcome.changed_keys.is_empty(),
            creds.rotated,
            live_enforced,
        ) {
            self.restart_and_wait().await?;
        }
        let cfg = self.api_async().await?.get_config().await?;
        let mut mismatches =
            enforced_mismatches(|k| cfg.get(k).and_then(|v| v.as_str()).map(str::to_owned));
        let run = self.read_run().await;
        for key in match run.as_deref() {
            Some(run) => enforced_mismatches(|k| log::configured_value(run, k).map(str::to_owned)),
            None => conf::ENFORCED.iter().map(|(k, _)| *k).collect(),
        } {
            if !mismatches.contains(&key) {
                mismatches.push(key);
            }
        }
        if !mismatches.is_empty() {
            return Err(SunshineError::EnforceUnconfirmed(mismatches));
        }
        Ok(())
    }

    /// 当前一次启动日志里三个强制键的运行态：明确有不符值返回 Some(false)，
    /// 三项全齐且相符返回 Some(true)，读不到日志或缺项返回 None（无法确认，不触发重启）。
    async fn live_enforced(&self) -> Option<bool> {
        self.read_run().await.as_deref().and_then(run_live_enforced)
    }

    /// 有界读取当前一次启动日志，移出工作线程。
    pub(crate) async fn read_run(&self) -> Option<String> {
        let paths = self.paths.clone();
        tokio::task::spawn_blocking(move || {
            let conf = conf::SunshineConf::read(&paths.conf_file).unwrap_or_default();
            let log_file = paths.log_file(&conf);
            log::read_current_run(&log_file).ok().flatten()
        })
        .await
        .ok()
        .flatten()
    }

    /// 尽力而为的 Sunshine 状态摘要，永不返回 Err。
    pub async fn status(&self) -> SunshineStatus {
        let host = Arc::clone(&self.host);
        let install = match tokio::task::spawn_blocking(move || {
            let installed = host.verify_install()?;
            install::check_version(&installed.version, &install::pinned()?)?;
            Ok::<_, SunshineError>(installed)
        })
        .await
        {
            Ok(Ok(i)) => Ok(i),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(format!("install verification task failed: {e}")),
        };
        let paths = self.paths.clone();
        let disk_state = tokio::task::spawn_blocking(move || {
            let conf = SunshineConf::read(&paths.conf_file).unwrap_or_default();
            let conf_enforced = conf::ENFORCED.iter().all(|(k, v)| conf.get(k) == Some(*v));
            let output_name = conf.get("output_name").map(str::to_owned);
            let log_file = paths.log_file(&conf);
            let run = log::read_current_run(&log_file).ok().flatten();
            let live_enforced = run.as_deref().and_then(run_live_enforced);
            let encoders = run.as_deref().map(log::found_encoders).unwrap_or_default();
            let capture_backend = run
                .as_deref()
                .map(log::capture_backend)
                .unwrap_or(log::CaptureBackend::Unknown);
            let sessions = run.as_deref().map(log::active_sessions);
            (
                conf_enforced,
                output_name,
                live_enforced,
                encoders,
                capture_backend,
                sessions,
            )
        })
        .await
        .unwrap_or((
            false,
            None,
            None,
            Vec::new(),
            log::CaptureBackend::Unknown,
            None,
        ));
        let (conf_enforced, output_name, live_enforced, encoders, capture_backend, sessions) =
            disk_state;
        let mut version = install.as_ref().ok().map(|i| i.version.clone());
        let mut api_ok = false;
        if let Ok(api) = self.api_async().await
            && let Ok(cfg) = api.get_config().await
        {
            api_ok = true;
            if let Some(v) = cfg.get("version").and_then(|v| v.as_str()) {
                version = Some(v.to_owned());
            }
        }
        SunshineStatus {
            install,
            version,
            api_ok,
            conf_enforced,
            live_enforced,
            output_name,
            sessions,
            encoders,
            capture_backend,
        }
    }
}

fn run_live_enforced(run: &str) -> Option<bool> {
    let mut all_present = true;
    for (k, v) in conf::ENFORCED {
        match log::configured_value(run, k) {
            Some(actual) if actual != v => return Some(false),
            Some(_) => {}
            None => all_present = false,
        }
    }
    all_present.then_some(true)
}

fn build_api(paths: &SunshinePaths) -> Result<SunshineApi, SunshineError> {
    let loaded = creds::load(&paths.cred_file)?;
    let creds = match loaded {
        CredsLoad::Ok(c) => c,
        CredsLoad::Missing | CredsLoad::Insecure { .. } => {
            return Err(SunshineError::CredentialsUnavailable);
        }
    };
    let conf = SunshineConf::read(&paths.conf_file)?;
    let cert = tls::load_pinned_cert(paths.cert_file(&conf))?;
    Ok(SunshineApi::new(cert, &creds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_restart_decision_table() {
        // conf 有改动且没有轮换凭据 → 重启。
        assert!(needs_restart(true, false, Some(true)));
        assert!(needs_restart(true, false, None));
        // 已确认运行中取值不符且没有轮换 → 重启。
        assert!(needs_restart(false, false, Some(false)));
        // 无改动、运行中取值正确 → 不重启。
        assert!(!needs_restart(false, false, Some(true)));
        // (review-2 #8) 无改动、读不到启动日志（无法确认）→ 不得重启。
        assert!(
            !needs_restart(false, false, None),
            "unknown live_enforced must not trigger Sunshine restart"
        );
        // 轮换凭据已自带重启 → 不再重启。
        assert!(!needs_restart(true, true, Some(true)));
        assert!(!needs_restart(false, true, Some(false)));
        assert!(!needs_restart(false, true, None));
    }

    #[test]
    fn enforced_mismatches_reports_wrong_and_missing() {
        let all_ok = |k: &str| {
            conf::ENFORCED
                .iter()
                .find(|(ek, _)| *ek == k)
                .map(|(_, v)| v.to_string())
        };
        assert_eq!(enforced_mismatches(all_ok), Vec::<&'static str>::new());
        let one_wrong = |k: &str| {
            if k == conf::ENFORCED[0].0 {
                Some("0".to_string())
            } else {
                all_ok(k)
            }
        };
        assert_eq!(enforced_mismatches(one_wrong), vec![conf::ENFORCED[0].0]);
        let one_missing = |k: &str| {
            if k == conf::ENFORCED[1].0 {
                None
            } else {
                all_ok(k)
            }
        };
        assert_eq!(enforced_mismatches(one_missing), vec![conf::ENFORCED[1].0]);
    }

    // (review-2 #8) 启动标记超出末尾 1 MiB 窗口时，live_enforced 返回 None 且不触发重启。
    #[tokio::test]
    async fn live_enforced_none_when_startup_marker_outside_window_does_not_restart() {
        struct NoRestartHost;
        impl SunshineHost for NoRestartHost {
            fn verify_install(&self) -> Result<InstallInfo, install::InstallError> {
                unimplemented!()
            }
            fn set_credentials(&self, _: &creds::AdminCredentials) -> Result<(), HostError> {
                unimplemented!()
            }
            fn restart(&self) -> Result<(), HostError> {
                panic!("must not restart when startup log is unreadable");
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let mut text = String::from(
            "[a]: Info: Sunshine version: 2026.1128.53041\n\
             [a]: Info: config: 'origin_web_ui_allowed' = pc\n\
             [a]: Info: config: 'lan_encryption_mode' = 2\n\
             [a]: Info: config: 'wan_encryption_mode' = 2\n\
             [a]: Info: Starting main loop\n",
        );
        while text.len() < (log::LOG_READ_CAP as usize) + 8192 {
            text.push_str("[a]: Info: streaming frame telemetry line padding padding padding\n");
        }
        std::fs::write(sc.join("sunshine.log"), text).unwrap();
        let sunshine = Sunshine::new(SunshinePaths::with_dirs(sc, ss), Arc::new(NoRestartHost));
        let live = sunshine.live_enforced().await;
        assert_eq!(live, None);
        assert!(!needs_restart(false, false, live));
        assert!(matches!(
            sunshine.api_async().await,
            Err(SunshineError::CredentialsUnavailable)
        ));
    }

    // (review-3 #4) 日志保留版本标记但缺少某项强制记录时，live_enforced 必须返回 None（未知，不重启）；
    // 只有明确读到不同值时才返回 Some(false)。
    #[tokio::test]
    async fn live_enforced_missing_key_returns_none_and_mismatch_returns_some_false() {
        struct NoRestartHost;
        impl SunshineHost for NoRestartHost {
            fn verify_install(&self) -> Result<InstallInfo, install::InstallError> {
                unimplemented!()
            }
            fn set_credentials(&self, _: &creds::AdminCredentials) -> Result<(), HostError> {
                unimplemented!()
            }
            fn restart(&self) -> Result<(), HostError> {
                panic!("must not restart when a mandatory key is missing from log");
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let log_path = sc.join("sunshine.log");
        let sunshine = Sunshine::new(SunshinePaths::with_dirs(sc, ss), Arc::new(NoRestartHost));

        // 1. 缺少 wan_encryption_mode，其余两项符合 → None，不触发重启。
        std::fs::write(
            &log_path,
            "[a]: Info: Sunshine version: 2026.1128.53041\n\
             [a]: Info: config: 'origin_web_ui_allowed' = pc\n\
             [a]: Info: config: 'lan_encryption_mode' = 2\n\
             [a]: Info: Starting main loop\n",
        )
        .unwrap();
        let live = sunshine.live_enforced().await;
        assert_eq!(
            live, None,
            "missing mandatory config line must be unknown (None), not mismatch"
        );
        assert!(!needs_restart(false, false, live));

        // 2. 明确读到不符值（即使同时缺另一项）→ Some(false)，触发重启。
        std::fs::write(
            &log_path,
            "[a]: Info: Sunshine version: 2026.1128.53041\n\
             [a]: Info: config: 'origin_web_ui_allowed' = pc\n\
             [a]: Info: config: 'lan_encryption_mode' = 0\n\
             [a]: Info: Starting main loop\n",
        )
        .unwrap();
        let live = sunshine.live_enforced().await;
        assert_eq!(live, Some(false));
        assert!(needs_restart(false, false, live));

        // 3. 三项齐全且全部符合 → Some(true)，不触发重启。
        std::fs::write(
            &log_path,
            "[a]: Info: Sunshine version: 2026.1128.53041\n\
             [a]: Info: config: 'origin_web_ui_allowed' = pc\n\
             [a]: Info: config: 'lan_encryption_mode' = 2\n\
             [a]: Info: config: 'wan_encryption_mode' = 2\n\
             [a]: Info: Starting main loop\n",
        )
        .unwrap();
        let live = sunshine.live_enforced().await;
        assert_eq!(live, Some(true));
        assert!(!needs_restart(false, false, live));
    }

    // (PR review #3) 缺少管理凭据且 Sunshine 未运行时，必须返回 SunshineUnavailable，
    // 不得写凭据文件、不得调用 set_credentials、不得调用 restart 间接拉起 Sunshine。
    #[tokio::test]
    async fn ensure_admin_credentials_returns_unavailable_without_starting_stopped_sunshine() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct StoppedHost {
            set_creds_calls: Arc<AtomicUsize>,
            restart_calls: Arc<AtomicUsize>,
        }
        impl SunshineHost for StoppedHost {
            fn verify_install(&self) -> Result<InstallInfo, install::InstallError> {
                unimplemented!()
            }
            fn is_running(&self) -> bool {
                false
            }
            fn set_credentials(&self, _: &creds::AdminCredentials) -> Result<(), HostError> {
                self.set_creds_calls.fetch_add(1, Ordering::SeqCst);
                Err(HostError::Command("must not be called".to_owned()))
            }
            fn restart(&self) -> Result<(), HostError> {
                self.restart_calls.fetch_add(1, Ordering::SeqCst);
                Err(HostError::Command("must not be called".to_owned()))
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let set_creds_calls = Arc::new(AtomicUsize::new(0));
        let restart_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(StoppedHost {
            set_creds_calls: Arc::clone(&set_creds_calls),
            restart_calls: Arc::clone(&restart_calls),
        });
        let sunshine = Sunshine::new(SunshinePaths::with_dirs(sc, ss), host);

        let err = sunshine
            .ensure_admin_credentials()
            .await
            .expect_err("stopped Sunshine must not rotate credentials or start");
        assert!(
            matches!(err, SunshineError::SunshineUnavailable),
            "expected SunshineUnavailable, got: {err:?}"
        );
        assert!(
            !sunshine.paths.cred_file.exists(),
            "must not write cred_file when Sunshine is not running"
        );
        assert_eq!(set_creds_calls.load(Ordering::SeqCst), 0);
        assert_eq!(restart_calls.load(Ordering::SeqCst), 0);
    }
}
