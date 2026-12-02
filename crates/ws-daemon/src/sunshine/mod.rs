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
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// ensure_admin_credentials 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredsOutcome {
    pub rotated: bool,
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

    pub fn rollback(&self) -> Result<(), SunshineError> {
        Ok(conf::rollback(&self.paths)?)
    }

    /// 重启 Sunshine，并等待日志进入新一轮启动且主循环出现。
    pub async fn restart_and_wait(&self) -> Result<String, SunshineError> {
        self.restart_and_wait_for(Duration::from_secs(30)).await
    }

    pub async fn restart_and_wait_for(&self, timeout: Duration) -> Result<String, SunshineError> {
        let conf = conf::SunshineConf::read(&self.paths.conf_file).unwrap_or_default();
        let log_file = self.paths.log_file(&conf);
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
        let host = Arc::clone(&self.host);
        tokio::task::spawn_blocking(move || host.restart())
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

    /// 构造只连接 127.0.0.1:47990 的管理 API 客户端。
    pub fn api(&self) -> Result<SunshineApi, SunshineError> {
        let loaded = creds::load(&self.paths.cred_file)?;
        let creds = match loaded {
            CredsLoad::Ok(c) => c,
            CredsLoad::Missing | CredsLoad::Insecure { .. } => {
                return Err(SunshineError::CredentialsUnavailable);
            }
        };
        let conf = SunshineConf::read(&self.paths.conf_file)?;
        let cert = tls::load_pinned_cert(self.paths.cert_file(&conf))?;
        Ok(SunshineApi::new(cert, &creds))
    }

    /// 确保本地持有可用管理凭据；必要时轮换并通过重启让 Sunshine 加载。
    pub async fn ensure_admin_credentials(&self) -> Result<CredsOutcome, SunshineError> {
        match creds::load(&self.paths.cred_file)? {
            CredsLoad::Ok(_) => match self.api()?.get_config().await {
                Ok(_) => return Ok(CredsOutcome { rotated: false }),
                Err(ApiError::Unauthorized) => {}
                Err(ApiError::Connect(_)) | Err(ApiError::Timeout) => {
                    return Err(SunshineError::SunshineUnavailable);
                }
                Err(e) => return Err(e.into()),
            },
            CredsLoad::Missing | CredsLoad::Insecure { .. } => {}
        }

        let credentials = creds::AdminCredentials::generate()?;
        creds::store(&self.paths.cred_file, &credentials)?;
        let host = Arc::clone(&self.host);
        let creds_for_host = credentials.clone();
        tokio::task::spawn_blocking(move || host.set_credentials(&creds_for_host))
            .await
            .map_err(|e| HostError::Process(e.to_string()))??;
        self.restart_and_wait().await?;
        self.api()?.get_config().await?;
        Ok(CredsOutcome { rotated: true })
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
        let conf = SunshineConf::read(&self.paths.conf_file).unwrap_or_default();
        let conf_enforced = conf::ENFORCED.iter().all(|(k, v)| conf.get(k) == Some(*v));
        let output_name = conf.get("output_name").map(str::to_owned);
        let log_file = self.paths.log_file(&conf);
        let log_state = tokio::task::spawn_blocking(move || {
            let run = log::read_current_run(&log_file).ok().flatten();
            let live_enforced = run.as_deref().map(|run| {
                conf::ENFORCED
                    .iter()
                    .all(|(k, v)| log::configured_value(run, k) == Some(*v))
            });
            let encoders = run.as_deref().map(log::found_encoders).unwrap_or_default();
            let capture_backend = run
                .as_deref()
                .map(log::capture_backend)
                .unwrap_or(log::CaptureBackend::Unknown);
            let sessions = run.as_deref().map(log::active_sessions);
            (live_enforced, encoders, capture_backend, sessions)
        })
        .await
        .unwrap_or((None, Vec::new(), log::CaptureBackend::Unknown, None));
        let (live_enforced, encoders, capture_backend, sessions) = log_state;
        let mut version = install.as_ref().ok().map(|i| i.version.clone());
        let mut api_ok = false;
        if let Ok(api) = self.api()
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
