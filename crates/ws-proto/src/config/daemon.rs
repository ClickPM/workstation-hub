//! `daemon.toml` Schema。

use super::hosts::SpkiSha256;
use super::{ConfigError, invalid, parse_and_validate};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

fn default_false() -> bool {
    false
}

fn default_true() -> bool {
    true
}

fn default_auto_fetch_max() -> u64 {
    8_388_608
}

fn default_max_image_pixels() -> u64 {
    100_000_000
}

fn default_admin_url() -> String {
    "https://127.0.0.1:47990".to_owned()
}

/// Sunshine 发布通道。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    /// 官方预发布版。
    #[default]
    Prerelease,
    /// 更新的官方正式版。
    Stable,
}

/// 网络监听配置。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    /// 显式监听地址列表；必填、非空，且禁止未指定地址。
    pub listen: Vec<SocketAddr>,
    /// mDNS 发布接口（M3）。
    #[serde(default)]
    pub mdns_interfaces: Vec<String>,
}

/// Sunshine 强制安全项。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SunshineEnforce {
    /// 必须只允许 PC 来源使用 Web UI。
    pub origin_web_ui_allowed: String,
    /// LAN 强制加密模式，必须为 2。
    pub lan_encryption_mode: u8,
    /// WAN 强制加密模式，必须为 2。
    pub wan_encryption_mode: u8,
}

impl Default for SunshineEnforce {
    fn default() -> Self {
        Self {
            origin_web_ui_allowed: "pc".to_owned(),
            lan_encryption_mode: 2,
            wan_encryption_mode: 2,
        }
    }
}

/// Sunshine 托管配置。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SunshineConfig {
    /// 是否由 daemon 托管 Sunshine；默认关闭。
    #[serde(default = "default_false")]
    pub manage: bool,
    /// 发布通道。
    #[serde(default)]
    pub release_channel: ReleaseChannel,
    /// 管理 API URL；`manage = true` 时必须为 `https://127.0.0.1:47990`（末尾 `/` 可选）。
    #[serde(default = "default_admin_url")]
    pub admin_url: String,
    /// macOS 官方包期望 Team ID。
    #[serde(default)]
    pub expected_team_id: Option<String>,
    /// 强制安全项。
    #[serde(default)]
    pub enforce: SunshineEnforce,
}

impl Default for SunshineConfig {
    fn default() -> Self {
        Self {
            manage: false,
            release_channel: ReleaseChannel::Prerelease,
            admin_url: default_admin_url(),
            expected_team_id: None,
            enforce: SunshineEnforce::default(),
        }
    }
}

/// 虚拟采集屏参数。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VirtualDisplay {
    /// 宽度像素。
    pub width: u32,
    /// 高度像素。
    pub height: u32,
    /// 刷新率。
    pub hz: u32,
    /// HiDPI：width / height 为像素、点数取一半；缺省 true。
    #[serde(default = "default_true")]
    pub hidpi: bool,
}

/// 显示配置。
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DisplayConfig {
    /// 虚拟屏参数；缺省不启用。
    #[serde(default, rename = "virtual")]
    pub virtual_display: Option<VirtualDisplay>,
}

/// 电源配置。
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PowerConfig {
    /// 是否允许远端熄灭显示器；默认关闭。
    #[serde(default = "default_false")]
    pub allow_remote_display_sleep: bool,
}

/// 剪贴板配置。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClipboardConfig {
    /// 是否启用；默认关闭。
    #[serde(default = "default_false")]
    pub enabled: bool,
    /// 指定唯一 Windows 对端；缺省不发布也不接受剪贴板。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_spki_sha256: Option<SpkiSha256>,
    /// 是否自动拉取小文件；默认关闭，仅 macOS daemon 可启用。
    #[serde(default = "default_false")]
    pub auto_fetch_files: bool,
    /// 自动拉取单项上限，最大 8 MiB。
    #[serde(default = "default_auto_fetch_max")]
    pub auto_fetch_max_bytes: u64,
    /// 图片像素上限。
    #[serde(default = "default_max_image_pixels")]
    pub max_image_pixels: u64,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            peer_spki_sha256: None,
            auto_fetch_files: false,
            auto_fetch_max_bytes: default_auto_fetch_max(),
            max_image_pixels: default_max_image_pixels(),
        }
    }
}

/// `daemon.toml` 顶层结构。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DaemonConfig {
    /// 网络配置；唯一必填节。
    pub network: NetworkConfig,
    /// Sunshine 配置。
    #[serde(default)]
    pub sunshine: SunshineConfig,
    /// 显示配置。
    #[serde(default)]
    pub display: DisplayConfig,
    /// 电源配置。
    #[serde(default)]
    pub power: PowerConfig,
    /// 剪贴板配置。
    #[serde(default)]
    pub clipboard: ClipboardConfig,
}

fn is_mapped_unspecified(ip: &Ipv6Addr) -> bool {
    let octets = ip.octets();
    octets[0..10] == [0; 10]
        && octets[10] == 0xff
        && octets[11] == 0xff
        && octets[12..] == [0, 0, 0, 0]
}

/// 判断 IP 是否为未指定地址（含 IPv4-mapped `::ffff:0.0.0.0`）。
pub fn is_unspecified_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_unspecified() || is_mapped_unspecified(&v6),
    }
}

fn valid_admin_url(url: &str) -> bool {
    matches!(url, "https://127.0.0.1:47990" | "https://127.0.0.1:47990/")
}

impl DaemonConfig {
    /// 解析并校验 TOML 文本。
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        parse_and_validate(input, Self::validate)
    }

    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        if self.network.listen.is_empty() {
            errors.push(invalid("network.listen", "must not be empty"));
        }
        let mut seen = HashSet::new();
        for (i, addr) in self.network.listen.iter().enumerate() {
            let path = format!("network.listen[{i}]");
            if !seen.insert(*addr) {
                errors.push(invalid(path.clone(), "duplicate listen address"));
            }
            if addr.port() == 0 {
                errors.push(invalid(path.clone(), "port must not be zero"));
            }
            if is_unspecified_ip(addr.ip()) {
                errors.push(invalid(path, "unspecified address is not allowed"));
            }
        }
        let mut mdns_seen = HashSet::new();
        for (i, name) in self.network.mdns_interfaces.iter().enumerate() {
            let path = format!("network.mdns_interfaces[{i}]");
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                errors.push(invalid(path.clone(), "must be a non-empty interface name"));
            }
            if !mdns_seen.insert(name.as_str()) {
                errors.push(invalid(path.clone(), "duplicate mDNS interface"));
            }
        }
        let enforce = &self.sunshine.enforce;
        if enforce.origin_web_ui_allowed != "pc" {
            errors.push(invalid(
                "sunshine.enforce.origin_web_ui_allowed",
                "must be \"pc\"",
            ));
        }
        if enforce.lan_encryption_mode != 2 {
            errors.push(invalid("sunshine.enforce.lan_encryption_mode", "must be 2"));
        }
        if enforce.wan_encryption_mode != 2 {
            errors.push(invalid("sunshine.enforce.wan_encryption_mode", "must be 2"));
        }
        if self.sunshine.manage && !valid_admin_url(&self.sunshine.admin_url) {
            errors.push(invalid(
                "sunshine.admin_url",
                "must be https://127.0.0.1:47990 (optional trailing /)",
            ));
        }
        if let Some(v) = &self.display.virtual_display
            && v.hidpi
            && (v.width % 2 != 0 || v.height % 2 != 0)
        {
            errors.push(invalid(
                "display.virtual",
                "width and height must be even when hidpi = true",
            ));
        }
        if !(1..=crate::clipboard::MAX_IMAGE_PIXELS).contains(&self.clipboard.max_image_pixels) {
            errors.push(invalid(
                "clipboard.max_image_pixels",
                "must be in 1..=100000000",
            ));
        }
        if !(1..=8_388_608).contains(&self.clipboard.auto_fetch_max_bytes) {
            errors.push(invalid(
                "clipboard.auto_fetch_max_bytes",
                "must be in 1..=8388608",
            ));
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_interface_names_must_be_unique_and_non_empty() {
        let base = r#"
[network]
listen = ["10.0.0.2:7443"]
mdns_interfaces = ["bridge0"]
"#;
        assert!(DaemonConfig::from_toml_str(base).is_ok());
        let duplicate = base.replace(
            "mdns_interfaces = [\"bridge0\"]",
            "mdns_interfaces = [\"bridge0\", \"bridge0\"]",
        );
        assert!(DaemonConfig::from_toml_str(&duplicate).is_err());
        let empty = base.replace(
            "mdns_interfaces = [\"bridge0\"]",
            "mdns_interfaces = [\"\"]",
        );
        assert!(DaemonConfig::from_toml_str(&empty).is_err());
    }
}
