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
}
