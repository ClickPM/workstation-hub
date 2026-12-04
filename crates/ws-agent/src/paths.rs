//! `ws-agent` 配置、凭据、日志与缓存路径解析（02 § 三、规则 8 / 9）。
//!
//! Windows 默认布局：
//! - 配置与状态目录：`%APPDATA%\workstation-hub\`（`hosts.toml`、`policies.toml`、`displays.toml`、`agent.identity.dpapi`）
//! - 缓存与诊断目录：`%LOCALAPPDATA%\workstation-hub\cache\`（`crashes/`、`logs/`）
//! - 文件剪贴板缓存：`%LOCALAPPDATA%\workstation-hub\clip-cache\`（锁屏时清空）
//!
//! 测试可通过 [`AgentPaths::from_root`] 注入隔离临时根目录，避免触碰宿主机用户配置。

use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// 路径解析错误。
#[derive(Debug, Error)]
pub enum PathError {
    /// 缺少必需的用户目录环境变量。
    #[error("required user directory environment variable is missing: {0}")]
    MissingEnv(&'static str),
}

/// `ws-agent` 全部配置文件与运行时数据路径集合。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPaths {
    config_dir: PathBuf,
    cache_dir: PathBuf,
    clip_cache_dir: PathBuf,
}

impl AgentPaths {
    /// 解析当前用户的默认路径。
    pub fn default_paths() -> Result<Self, PathError> {
        #[cfg(windows)]
        {
            let appdata = std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .ok_or(PathError::MissingEnv("APPDATA"))?;
            let local_appdata = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| appdata.clone());
            Ok(Self {
                config_dir: PathBuf::from(appdata).join("workstation-hub"),
                cache_dir: PathBuf::from(local_appdata.clone())
                    .join("workstation-hub")
                    .join("cache"),
                clip_cache_dir: PathBuf::from(local_appdata)
                    .join("workstation-hub")
                    .join("clip-cache"),
            })
        }
        #[cfg(not(windows))]
        {
            let config_base = std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|v| !v.is_empty())
                        .map(|h| PathBuf::from(h).join(".config"))
                })
                .ok_or(PathError::MissingEnv("HOME"))?;
            let cache_base = std::env::var_os("XDG_CACHE_HOME")
                .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|v| !v.is_empty())
                        .map(|h| PathBuf::from(h).join(".cache"))
                })
                .ok_or(PathError::MissingEnv("HOME"))?;
            Ok(Self {
                config_dir: config_base.join("workstation-hub"),
                cache_dir: cache_base.join("workstation-hub"),
                clip_cache_dir: cache_base.join("workstation-hub").join("clip-cache"),
            })
        }
    }

    /// 使用显式配置目录与缓存目录构造路径集合。
    pub fn new(config_dir: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Self {
        let config_dir = config_dir.into();
        let cache_dir = cache_dir.into();
        let clip_cache_dir = cache_dir.parent().unwrap_or(&cache_dir).join("clip-cache");
        Self {
            config_dir,
            cache_dir,
            clip_cache_dir,
        }
    }

    /// 以单个测试根目录构造隔离布局（`<root>/config` 与 `<root>/cache`）。
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config_dir: root.join("config"),
            cache_dir: root.join("cache"),
            clip_cache_dir: root.join("clip-cache"),
        }
    }

    /// 配置目录根路径。
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// 缓存目录根路径。
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// `hosts.toml` 完整路径（唯一写者为 `ws-agent`）。
    pub fn hosts_toml(&self) -> PathBuf {
        self.config_dir.join("hosts.toml")
    }

    /// `policies.toml` 完整路径。
    pub fn policies_toml(&self) -> PathBuf {
        self.config_dir.join("policies.toml")
    }

    /// `displays.toml` 完整路径。
    pub fn displays_toml(&self) -> PathBuf {
        self.config_dir.join("displays.toml")
    }

    /// 主控端 DPAPI 密文 Ed25519 身份文件路径（规则 8：仅存密文，不落明文私钥）。
    pub fn identity_dpapi(&self) -> PathBuf {
        self.config_dir.join("agent.identity.dpapi")
    }

    /// `ws-agent` 托管的 moonlight-qt 隔离便携数据目录（不触碰用户自身 `Moonlight.ini` / 注册表，规则 9）。
    pub fn moonlight_dir(&self) -> PathBuf {
        self.config_dir.join("moonlight")
    }

    /// 崩溃转储与 panic 日志目录。
    pub fn crash_dumps_dir(&self) -> PathBuf {
        self.cache_dir.join("crashes")
    }

    /// 文件剪贴板缓存目录（锁屏时清空）。
    pub fn clipboard_cache_dir(&self) -> PathBuf {
        self.clip_cache_dir.clone()
    }

    /// 运行日志目录。
    pub fn logs_dir(&self) -> PathBuf {
        self.cache_dir.join("logs")
    }

    /// 确保配置目录与全部缓存子目录存在。
    pub fn ensure_dirs(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(self.crash_dumps_dir())?;
        std::fs::create_dir_all(self.clipboard_cache_dir())?;
        #[cfg(windows)]
        crate::win32::atomic::restrict_directory_to_current_user(&self.clipboard_cache_dir())
            .map_err(|error| io::Error::other(error.to_string()))?;
        std::fs::create_dir_all(self.logs_dir())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_root_builds_expected_layout_and_creates_dirs() {
        let root = std::env::temp_dir().join(format!(
            "wsh-paths-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        assert_eq!(paths.hosts_toml(), root.join("config").join("hosts.toml"));
        assert_eq!(
            paths.policies_toml(),
            root.join("config").join("policies.toml")
        );
        assert_eq!(
            paths.displays_toml(),
            root.join("config").join("displays.toml")
        );
        assert_eq!(
            paths.identity_dpapi(),
            root.join("config").join("agent.identity.dpapi")
        );
        assert_eq!(paths.clipboard_cache_dir(), root.join("clip-cache"));
        assert_eq!(paths.crash_dumps_dir(), root.join("cache").join("crashes"));
        paths.ensure_dirs().expect("ensure_dirs");
        assert!(paths.config_dir().is_dir());
        assert!(paths.clipboard_cache_dir().is_dir());
        assert!(paths.crash_dumps_dir().is_dir());
        assert!(paths.logs_dir().is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
