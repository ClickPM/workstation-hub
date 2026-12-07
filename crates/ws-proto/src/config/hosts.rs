//! `hosts.toml` Schema。

use super::{ConfigError, invalid, parse_and_validate};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::collections::HashSet;
use std::net::SocketAddr;

/// SPKI SHA-256 指纹，TOML 中使用 64 位小写 hex。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpkiSha256([u8; 32]);

impl SpkiSha256 {
    /// 从 32 字节指纹创建。
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// 返回指纹字节。
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for SpkiSha256 {
    fn from(value: [u8; 32]) -> Self {
        Self(value)
    }
}

/// SPKI hex 解析错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("SPKI fingerprint must be 64 lowercase hex characters")]
pub struct SpkiHexError;

impl core::str::FromStr for SpkiSha256 {
    type Err = SpkiHexError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 64
            || !text
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(SpkiHexError);
        }
        let mut out = [0u8; 32];
        let (chunks, _) = text.as_bytes().as_chunks::<2>();
        for (i, chunk) in chunks.iter().enumerate() {
            let hex = core::str::from_utf8(chunk).expect("ascii hex");
            out[i] = u8::from_str_radix(hex, 16).map_err(|_| SpkiHexError)?;
        }
        Ok(Self(out))
    }
}

impl core::fmt::Debug for SpkiSha256 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SpkiSha256({self})")
    }
}

impl core::fmt::Display for SpkiSha256 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for SpkiSha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SpkiSha256 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<SpkiSha256>().map_err(de::Error::custom)
    }
}

/// 端点链路类型提示；运行时分类以本机出口网卡为准。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// USB4 / Thunderbolt 联网。
    Usb4Tb,
    /// 有线网络。
    Wired,
    /// Wi-Fi。
    Wifi,
    /// 其他或无法分类的链路。
    Other,
}

/// 主机操作系统。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    /// macOS。
    Macos,
    /// Linux。
    Linux,
    /// Windows。
    Windows,
}

/// 一个主机端点。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EndpointConfig {
    /// host 内唯一端点 id。
    pub id: String,
    /// host 内唯一优先级，数值越小越优。
    pub priority: u32,
    /// 显式 `IP:port` 监听/连接地址。
    pub addr: SocketAddr,
    /// 链路类型提示。
    pub kind_hint: LinkKind,
    /// 可选依赖中转主机 id。
    #[serde(default)]
    pub via_host: Option<String>,
    /// 可选本机绑定地址。
    #[serde(default)]
    pub bind_local_ip: Option<std::net::IpAddr>,
}

/// 单台 macOS 主机的剪贴板同步选项。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct HostClipboardConfig {
    /// 是否启用同步；默认关闭。
    pub enabled: bool,
    /// 是否同步文本；默认开启。
    pub text: bool,
    /// 是否同步图片；默认开启。
    pub image: bool,
    /// 是否自动拉取小文件；默认关闭，仅 macOS 主机可启用。
    pub auto_fetch_files: bool,
    /// 自动拉取单项与总量上限（1..=8 MiB）。
    pub auto_fetch_max_bytes: u64,
}

impl Default for HostClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            text: true,
            image: true,
            auto_fetch_files: false,
            auto_fetch_max_bytes: 8_388_608,
        }
    }
}

impl HostClipboardConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// 单台主机的默认串流画质。
///
/// 对应 `hosts.toml` 中的 `[hosts.stream]`。仅填充 `stream.start` 未显式提供的参数；
/// CLI / UI 的显式参数始终优先。
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct HostStreamConfig {
    /// 默认分辨率，格式为 `<宽>x<高>`，例如 `"3840x2160"`。
    pub resolution: Option<String>,
    /// 默认帧率（Hz）。
    pub fps: Option<u32>,
    /// 默认码率（Kbps）。
    pub bitrate_kbps: Option<u32>,
    /// 是否默认启用远程桌面绝对鼠标模式（未配置时默认开启，鼠标可自由进出串流窗口边界）。
    pub absolute_mouse: Option<bool>,
}

impl HostStreamConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn validate(&self, path: &str) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        if let Some(resolution) = &self.resolution {
            let valid = resolution
                .split_once('x')
                .and_then(|(w, h)| {
                    if w.is_empty() || h.is_empty() || h.contains('x') {
                        return None;
                    }
                    let width = w.parse::<u32>().ok()?;
                    let height = h.parse::<u32>().ok()?;
                    (width > 0 && height > 0).then_some(())
                })
                .is_some();
            if !valid {
                errors.push(invalid(
                    format!("{path}.resolution"),
                    "must be a positive <width>x<height> string",
                ));
            }
        }
        if self.fps == Some(0) {
            errors.push(invalid(format!("{path}.fps"), "must be greater than zero"));
        }
        if self.bitrate_kbps == Some(0) {
            errors.push(invalid(
                format!("{path}.bitrate_kbps"),
                "must be greater than zero",
            ));
        }
        errors
    }
}

/// 一台远端主机。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    /// 全表唯一主机 id。
    pub id: String,
    /// 显示名。
    pub label: String,
    /// 操作系统。
    pub os: Os,
    /// 是否启用。
    pub enabled: bool,
    /// 锚定的 SPKI SHA-256（即 host_id）。
    pub pinned_spki_sha256: SpkiSha256,
    /// SSH 引导目标；不得以 `-` 开头。
    pub ssh_bootstrap_target: String,
    /// 端点列表。
    #[serde(default)]
    pub endpoints: Vec<EndpointConfig>,
    /// 剪贴板同步选项。
    #[serde(default, skip_serializing_if = "HostClipboardConfig::is_default")]
    pub clipboard: HostClipboardConfig,
    /// 默认串流画质；未配置时保留 Moonlight 自身默认值。
    #[serde(default, skip_serializing_if = "HostStreamConfig::is_default")]
    pub stream: HostStreamConfig,
}

/// `hosts.toml` 顶层结构。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostsFile {
    /// 主机列表。
    #[serde(default)]
    pub hosts: Vec<HostConfig>,
}

impl HostsFile {
    /// 解析并校验 TOML 文本。
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        parse_and_validate(input, Self::validate)
    }

    /// 序列化为 TOML；`ws-agent` 是唯一写者。
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut host_ids = HashSet::new();
        for (hi, host) in self.hosts.iter().enumerate() {
            let hp = format!("hosts[{hi}]");
            if !host_ids.insert(host.id.as_str()) {
                errors.push(invalid(format!("{hp}.id"), "duplicate host id"));
            }
            if host.clipboard.enabled && host.os != Os::Macos {
                errors.push(invalid(
                    format!("{hp}.clipboard.enabled"),
                    "clipboard is macOS-only",
                ));
            }
            if host.clipboard.auto_fetch_files && host.os != Os::Macos {
                errors.push(invalid(
                    format!("{hp}.clipboard.auto_fetch_files"),
                    "automatic file fetch is macOS-only",
                ));
            }
            if !(1..=8_388_608).contains(&host.clipboard.auto_fetch_max_bytes) {
                errors.push(invalid(
                    format!("{hp}.clipboard.auto_fetch_max_bytes"),
                    "must be in 1..=8388608",
                ));
            }
            errors.extend(host.stream.validate(&format!("{hp}.stream")));
            if host.ssh_bootstrap_target.starts_with('-') {
                errors.push(invalid(
                    format!("{hp}.ssh_bootstrap_target"),
                    "must not start with '-'",
                ));
            }
            let mut endpoint_ids = HashSet::new();
            let mut priorities = HashSet::new();
            for (ei, ep) in host.endpoints.iter().enumerate() {
                let ep_path = format!("{hp}.endpoints[{ei}]");
                if !endpoint_ids.insert(ep.id.as_str()) {
                    errors.push(invalid(
                        format!("{ep_path}.id"),
                        "duplicate endpoint id in host",
                    ));
                }
                if !priorities.insert(ep.priority) {
                    errors.push(invalid(
                        format!("{ep_path}.priority"),
                        "duplicate endpoint priority in host",
                    ));
                }
                if ep.addr.port() == 0 {
                    errors.push(invalid(format!("{ep_path}.addr"), "port must not be zero"));
                }
                if ep.addr.ip().is_unspecified() {
                    errors.push(invalid(
                        format!("{ep_path}.addr"),
                        "unspecified address is not allowed",
                    ));
                }
                if let Some(via) = &ep.via_host {
                    if via == &host.id {
                        errors.push(invalid(
                            format!("{ep_path}.via_host"),
                            "must point to another host",
                        ));
                    } else if !self.hosts.iter().any(|h| &h.id == via) {
                        errors.push(invalid(
                            format!("{ep_path}.via_host"),
                            "referenced host does not exist",
                        ));
                    }
                }
            }
        }
        fn visit<'a>(
            file: &'a HostsFile,
            id: &'a str,
            active: &mut HashSet<&'a str>,
            done: &mut HashSet<&'a str>,
            cycle: &mut bool,
        ) {
            if done.contains(id) || *cycle {
                return;
            }
            if !active.insert(id) {
                *cycle = true;
                return;
            }
            if let Some(host) = file.hosts.iter().find(|h| h.id == id) {
                for ep in &host.endpoints {
                    if let Some(via) = &ep.via_host {
                        visit(file, via, active, done, cycle);
                    }
                }
            }
            active.remove(id);
            done.insert(id);
        }
        let mut active = HashSet::new();
        let mut done = HashSet::new();
        let mut cycle = false;
        for host in &self.hosts {
            visit(self, &host.id, &mut active, &mut done, &mut cycle);
        }
        if cycle {
            errors.push(invalid(
                "hosts.endpoints.via_host",
                "dependency cycle detected",
            ));
        }
        errors
    }
}
