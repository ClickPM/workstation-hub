//! `daemon.toml` 加载与 ws-daemon 自有校验（02 §3.4；ws-proto Schema 之上的平台规则）。

use std::path::{Path, PathBuf};

use ws_proto::config::daemon::DaemonConfig;

pub const DAEMON_CONFIG_FILE: &str = "daemon.toml";

/// daemon.toml 路径：`paths::ws_state_dir()/daemon.toml`。
pub fn daemon_config_path() -> Option<PathBuf> {
    Some(crate::paths::ws_state_dir()?.join(DAEMON_CONFIG_FILE))
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonConfigError {
    #[error("daemon config not found: {0}")]
    NotFound(PathBuf),
    #[error("failed to read daemon config {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Invalid(#[from] ws_proto::config::ConfigError),
    #[error("unsupported daemon config at {path}: {reason}")]
    Unsupported { path: String, reason: String },
}

fn unsupported(path: impl Into<String>, reason: impl Into<String>) -> DaemonConfigError {
    DaemonConfigError::Unsupported {
        path: path.into(),
        reason: reason.into(),
    }
}

/// 解析并校验 TOML 文本：先 ws-proto Schema/语义校验，再 ws-daemon 平台规则。
pub fn parse_daemon_config(text: &str) -> Result<DaemonConfig, DaemonConfigError> {
    let cfg = DaemonConfig::from_toml_str(text)?;
    check_daemon_rules(&cfg)?;
    Ok(cfg)
}

/// 从文件加载；ENOENT 映射为 NotFound。文件缺失/非法时 daemon 拒绝启动（02 §3.4）。
pub fn load_daemon_config(path: &Path) -> Result<DaemonConfig, DaemonConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            DaemonConfigError::NotFound(path.to_path_buf())
        } else {
            DaemonConfigError::Io {
                path: path.to_path_buf(),
                source: e,
            }
        }
    })?;
    parse_daemon_config(&text)
}

fn is_unspecified_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_unspecified(),
        std::net::IpAddr::V6(v6) => {
            v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_unspecified())
        }
    }
}

/// ws-daemon 自有守护规则；返回第一处违规。
pub fn check_daemon_rules(cfg: &DaemonConfig) -> Result<(), DaemonConfigError> {
    // 规则 2 防御纵深：ws-proto 已检查未指定地址，这里独立再查一次。
    for (i, addr) in cfg.network.listen.iter().enumerate() {
        if is_unspecified_ip(addr.ip()) {
            return Err(unsupported(
                format!("network.listen[{i}]"),
                "unspecified listen address is not allowed",
            ));
        }
    }
    if cfg.sunshine.manage
        && crate::sunshine::api::validate_admin_url(&cfg.sunshine.admin_url).is_err()
    {
        return Err(unsupported(
            "sunshine.admin_url",
            "must be exactly https://127.0.0.1:47990 (optional trailing /)",
        ));
    }
    if let Some(team_id) = &cfg.sunshine.expected_team_id {
        let pinned = crate::sunshine::install::pinned().map_err(|e| {
            unsupported(
                "sunshine.expected_team_id",
                format!("pins unavailable: {e}"),
            )
        })?;
        if *team_id != pinned.macos_team_id {
            return Err(unsupported(
                "sunshine.expected_team_id",
                format!("must match pinned Team ID {}", pinned.macos_team_id),
            ));
        }
    }
    let channel = crate::sunshine::install::pinned()
        .map_err(|e| unsupported("sunshine.release_channel", format!("pins unavailable: {e}")))?
        .channel;
    let configured = match cfg.sunshine.release_channel {
        ws_proto::config::daemon::ReleaseChannel::Prerelease => "prerelease",
        ws_proto::config::daemon::ReleaseChannel::Stable => "stable",
    };
    if configured != channel {
        return Err(unsupported(
            "sunshine.release_channel",
            format!("must match pinned channel {channel}"),
        ));
    }
    #[cfg(target_os = "linux")]
    if cfg.display.virtual_display.is_some() {
        return Err(unsupported(
            "display.virtual",
            "virtual capture target is macOS-only",
        ));
    }
    #[cfg(target_os = "macos")]
    if let Some(v) = &cfg.display.virtual_display
        && (v.width == 0 || v.height == 0 || v.hz == 0)
    {
        return Err(unsupported(
            "display.virtual",
            "width, height and hz must be greater than zero",
        ));
    }
    #[cfg(target_os = "linux")]
    if cfg.clipboard.enabled {
        return Err(unsupported(
            "clipboard.enabled",
            "clipboard sync is macOS-only (D4)",
        ));
    }
    Ok(())
}

/// 虚拟采集屏参数；`hidpi` 直接取自 `daemon.toml`。
#[cfg(target_os = "macos")]
pub fn virtual_display_spec(
    cfg: &DaemonConfig,
) -> Option<crate::platform::macos::vdisplay::VirtualDisplaySpec> {
    cfg.display.virtual_display.as_ref().map(|v| {
        crate::platform::macos::vdisplay::VirtualDisplaySpec {
            width_px: v.width,
            height_px: v.height,
            hz: v.hz,
            hidpi: v.hidpi,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_example() -> &'static str {
        // 02 §3.4 示例原文（含注释）。
        r#"[network]
listen = ["10.0.0.2:7443", "192.168.100.169:7443"]   # 显式地址，禁止 0.0.0.0；不含 Wi‑Fi en1 所在共享网段
mdns_interfaces = ["bridge0"]                         # M3 启用

[sunshine]
manage = true
release_channel = "prerelease"                        # 官方 GitHub Releases 的预发布版或更新的正式版（D2，2026-12-01 改裁）；拒绝 CI artifact / 第三方构建
admin_url = "https://127.0.0.1:47990"
expected_team_id = "F8XQ7XCN2R"                       # mac：校验官方包签名，禁止重签
enforce = { origin_web_ui_allowed = "pc", lan_encryption_mode = 2, wan_encryption_mode = 2 }

[display]
virtual = { width = 2880, height = 1800, hz = 120 }   # 只在 agent 请求 virtual 采集目标时使用（D1 改裁：默认采集物理屏）；按主控屏实际分辨率填写

[power]
allow_remote_display_sleep = false                    # 开启前须接受“熄屏不锁屏”的物理安全取舍

[clipboard]                                           # 仅 macOS；Linux 版不提供剪贴板同步（D4）
enabled = true
auto_fetch_files = false                              # 文件默认按需拉取（D6）
auto_fetch_max_bytes = 8388608                        # 开启后单项上限 8MB，从不自动拉取文件夹
max_image_pixels = 100000000
"#
    }

    fn minimal(listen: &str) -> String {
        format!("[network]\nlisten = {listen}\n")
    }

    #[test]
    fn rejects_unspecified_listen() {
        // 无端口 → SocketAddr 解析失败 → ws-proto Parse → Invalid。
        for listen in [r#"["0.0.0.0"]"#, r#"["::"]"#] {
            let err = parse_daemon_config(&minimal(listen)).unwrap_err();
            assert!(
                matches!(err, DaemonConfigError::Invalid(_)),
                "{listen}: {err:?}"
            );
        }
        // 有端口 → ws-proto 自身的 unspecified 语义校验 → Invalid。
        for listen in [
            r#"["0.0.0.0:7443"]"#,
            r#"["[::]:7443"]"#,
            r#"["[::ffff:0.0.0.0]:7443"]"#,
        ] {
            let err = parse_daemon_config(&minimal(listen)).unwrap_err();
            assert!(
                matches!(err, DaemonConfigError::Invalid(_)),
                "{listen}: {err:?}"
            );
        }
    }

    #[test]
    fn own_guard_rejects_unspecified_on_struct_built_config() {
        // TOML 路径到不了这里（ws-proto 先拒），直接构造结构体验证 ws-daemon 自己的防线。
        let cfg = DaemonConfig {
            network: ws_proto::config::daemon::NetworkConfig {
                listen: vec!["0.0.0.0:7443".parse().unwrap()],
                mdns_interfaces: Vec::new(),
            },
            sunshine: Default::default(),
            display: Default::default(),
            power: Default::default(),
            clipboard: Default::default(),
        };
        let err = check_daemon_rules(&cfg).unwrap_err();
        assert!(
            matches!(err, DaemonConfigError::Unsupported { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn accepts_explicit_listen_addresses() {
        for listen in [
            r#"["10.0.0.2:7443", "192.168.100.169:7443"]"#,
            r#"["[fd00::2]:7443"]"#,
        ] {
            parse_daemon_config(&minimal(listen))
                .unwrap_or_else(|e| panic!("{listen} should parse: {e}"));
        }
    }

    #[test]
    fn rejects_unknown_fields_and_enum() {
        let unknown_section = format!("{}\n[bogus]\nx = 1\n", minimal(r#"["10.0.0.2:7443"]"#));
        assert!(parse_daemon_config(&unknown_section).is_err());
        let unknown_key = "[network]\nlisten = [\"10.0.0.2:7443\"]\nbogus = 1\n";
        assert!(parse_daemon_config(unknown_key).is_err());
        let bad_enum = "[network]\nlisten = [\"10.0.0.2:7443\"]\n\n[sunshine]\nrelease_channel = \"nightly\"\n";
        assert!(parse_daemon_config(bad_enum).is_err());
    }

    #[test]
    fn rejects_deviating_sunshine_values() {
        let base = "[network]\nlisten = [\"10.0.0.2:7443\"]\n\n[sunshine]\n";
        // manage = false 时不校验 admin_url（02 §3）。
        let v6_unmanaged = format!("{base}manage = false\nadmin_url = \"https://[::1]:47990\"\n");
        parse_daemon_config(&v6_unmanaged).expect("manage = false must skip admin_url check");
        // manage = true 时 ws-proto 与 ws-daemon 都只接受固定端点 https://127.0.0.1:47990。
        let v6_managed = format!("{base}manage = true\nadmin_url = \"https://[::1]:47990\"\n");
        assert!(matches!(
            parse_daemon_config(&v6_managed).unwrap_err(),
            DaemonConfigError::Invalid(_)
        ));
        let team = format!("{base}expected_team_id = \"ABCDE12345\"\n");
        assert!(matches!(
            parse_daemon_config(&team).unwrap_err(),
            DaemonConfigError::Unsupported { .. }
        ));
        let stable = format!("{base}release_channel = \"stable\"\n");
        assert!(matches!(
            parse_daemon_config(&stable).unwrap_err(),
            DaemonConfigError::Unsupported { .. }
        ));
    }

    #[test]
    fn doc_example_per_platform() {
        let result = parse_daemon_config(doc_example());
        #[cfg(target_os = "macos")]
        result.unwrap_or_else(|e| panic!("doc example must parse on macOS: {e}"));
        #[cfg(target_os = "linux")]
        assert!(
            matches!(result, Err(DaemonConfigError::Unsupported { .. })),
            "linux must reject the doc example (virtual + clipboard): {result:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn virtual_display_spec_from_doc_example() {
        let cfg = parse_daemon_config(doc_example()).unwrap();
        let spec = virtual_display_spec(&cfg).unwrap();
        assert_eq!(spec.width_px, 2880);
        assert_eq!(spec.height_px, 1800);
        assert_eq!(spec.hz, 120);
        assert!(spec.hidpi);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_odd_virtual_dimensions() {
        // 奇数尺寸由 ws-proto 在 hidpi = true（缺省）时拒绝。
        let text = "[network]\nlisten = [\"10.0.0.2:7443\"]\n\n[display]\nvirtual = { width = 2881, height = 1800, hz = 60 }\n";
        assert!(matches!(
            parse_daemon_config(text).unwrap_err(),
            DaemonConfigError::Invalid(_)
        ));
    }

    #[test]
    fn missing_file_is_not_found() {
        let path = Path::new("/nonexistent-ws-daemon-test/daemon.toml");
        assert!(matches!(
            load_daemon_config(path).unwrap_err(),
            DaemonConfigError::NotFound(_)
        ));
    }

    #[test]
    fn tempfile_load_ok() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        std::fs::write(&path, minimal(r#"["10.0.0.2:7443"]"#)).unwrap();
        let cfg = load_daemon_config(&path).unwrap();
        assert_eq!(cfg.network.listen.len(), 1);
    }
}
