//! 当前用户相关路径解析。

use std::path::{Path, PathBuf};

fn absolute(path: PathBuf) -> Option<PathBuf> {
    path.is_absolute().then_some(path)
}

pub(crate) fn home_dir_from_env(home: Option<&str>) -> Option<PathBuf> {
    home.and_then(|v| absolute(PathBuf::from(v)))
}

/// 当前用户 HOME；必须存在且为绝对路径。
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from_env(std::env::var("HOME").ok().as_deref())
}

pub(crate) fn ws_state_dir_from_env(
    home: Option<&str>,
    xdg_config_home: Option<&str>,
) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_config_home;
        Some(home_dir_from_env(home)?.join("Library/Application Support/WorkstationHub"))
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = xdg_config_home.and_then(|v| absolute(PathBuf::from(v))) {
            return Some(xdg.join("workstation-hub"));
        }
        Some(home_dir_from_env(home)?.join(".config/workstation-hub"))
    }
}

/// ws-daemon 自己的状态目录（macOS / Linux 按平台约定）。
pub fn ws_state_dir() -> Option<PathBuf> {
    ws_state_dir_from_env(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
    )
}

pub(crate) fn sunshine_config_dir_from_env(
    home: Option<&str>,
    xdg_config_home: Option<&str>,
) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_config_home;
        Some(home_dir_from_env(home)?.join(".config/sunshine"))
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = xdg_config_home.and_then(|v| absolute(PathBuf::from(v))) {
            return Some(xdg.join("sunshine"));
        }
        Some(home_dir_from_env(home)?.join(".config/sunshine"))
    }
}

/// Sunshine 的配置目录。
pub fn sunshine_config_dir() -> Option<PathBuf> {
    sunshine_config_dir_from_env(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
    )
}

/// 本机身份私钥路径。
pub fn identity_path() -> Option<PathBuf> {
    Some(ws_state_dir()?.join("identity.pem"))
}

/// trust.toml 路径。
pub fn trust_path() -> Option<PathBuf> {
    Some(ws_state_dir()?.join("trust.toml"))
}

/// trust.toml 单实例锁路径。
pub fn trust_lock_path() -> Option<PathBuf> {
    Some(ws_state_dir()?.join("trust.toml.lock"))
}

pub(crate) fn uds_path_from_env(
    home: Option<&str>,
    xdg_config_home: Option<&str>,
    xdg_runtime_dir: Option<&str>,
) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_runtime_dir;
        Some(ws_state_dir_from_env(home, xdg_config_home)?.join("ws.sock"))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (home, xdg_config_home);
        let runtime = xdg_runtime_dir.and_then(|v| absolute(PathBuf::from(v)))?;
        Some(runtime.join("workstation-hub/ws.sock"))
    }
}

/// ws-local UDS 套接字路径；macOS 在状态目录，Linux 在 XDG_RUNTIME_DIR（无 /tmp 回退）。
pub fn uds_path() -> Option<PathBuf> {
    uds_path_from_env(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
    )
}

/// 文件剪贴板缓存根目录。
pub fn clipboard_cache_dir() -> Option<PathBuf> {
    Some(ws_state_dir()?.join("clip-cache"))
}

/// UDS 套接字的父目录。
pub fn uds_parent_dir() -> Option<PathBuf> {
    uds_path()?.parent().map(Path::to_path_buf)
}

pub(crate) fn resolve_in_dir(dir: &Path, value: &str) -> PathBuf {
    let p = Path::new(value);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_require_absolute_home() {
        assert!(home_dir_from_env(Some("/home/u")).is_some());
        assert!(home_dir_from_env(Some("relative")).is_none());
        assert!(home_dir_from_env(None).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_relative_xdg_is_ignored() {
        let p = ws_state_dir_from_env(Some("/home/u"), Some("relative")).unwrap();
        assert_eq!(p, PathBuf::from("/home/u/.config/workstation-hub"));
        let p = ws_state_dir_from_env(Some("/home/u"), Some("/xdg")).unwrap();
        assert_eq!(p, PathBuf::from("/xdg/workstation-hub"));
        let s = sunshine_config_dir_from_env(Some("/home/u"), Some("relative")).unwrap();
        assert_eq!(s, PathBuf::from("/home/u/.config/sunshine"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_paths() {
        let p = ws_state_dir_from_env(Some("/Users/u"), Some("relative")).unwrap();
        assert_eq!(
            p,
            PathBuf::from("/Users/u/Library/Application Support/WorkstationHub")
        );
        let s = sunshine_config_dir_from_env(Some("/Users/u"), Some("/xdg")).unwrap();
        assert_eq!(s, PathBuf::from("/Users/u/.config/sunshine"));
    }

    #[test]
    fn uds_path_env_injection() {
        #[cfg(target_os = "macos")]
        {
            let p = uds_path_from_env(Some("/Users/u"), None, None).unwrap();
            assert_eq!(
                p,
                PathBuf::from("/Users/u/Library/Application Support/WorkstationHub/ws.sock")
            );
        }
        #[cfg(target_os = "linux")]
        {
            let p = uds_path_from_env(Some("/home/u"), None, Some("/run/user/1000")).unwrap();
            assert_eq!(p, PathBuf::from("/run/user/1000/workstation-hub/ws.sock"));
            assert!(uds_path_from_env(Some("/home/u"), None, None).is_none());
            assert!(uds_path_from_env(Some("/home/u"), None, Some("relative")).is_none());
        }
    }
}
