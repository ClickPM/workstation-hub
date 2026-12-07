//! 串流编排子系统：Moonlight 隔离便携配置、自动配对、独立顶层窗口启动、
//! 信道 `/resume` 切流与 D1 显示器 owner 联动（01 § 4.3、02 § 4.1、E4 / E5 / E6、规则 2 / 7 / 8 / 9）。
//!
//! 关键安全与架构不变量：
//! 1. **零 OS 路由修改（规则 7）**：每台主机在 `ws-agent` 私有目录下拥有独立便携工作目录
//!    （`.ws-agent-managed` + `portable.dat` + 单主机 `Moonlight Game Streaming Project\Moonlight.ini`），每次 `stream`
//!    启动与切流前均原子写入 `mdns=false` 与 `localaddress = manualaddress = <target_ip>`，
//!    清空 `remoteaddress` / `ipv6address` 并保留已配对 `srvcert`/`uuid`，确保 moonlight-qt 6.2.0
//!    严格连向选定端点而不依赖路由表，也不触碰用户自身 `Moonlight.ini` 或注册表（规则 9）。
//! 2. **凭据与 PIN 零明文日志（规则 8）**：4 位配对 PIN 仅包装在 [`PairPin`] 中传递，
//!    客户端私钥与已配对主机记录在 Windows 上以当前用户范围 DPAPI 密文持久化；
//!    所有敏感结构体实现脱敏 `Debug`，PIN、`key`、`srvcert`、`pairing_id` 绝不进入日志与错误消息。
//! 3. **禁止切流调用 `/api/apps/close`（规则 2 / E4）**：信道切换与 D1 显示器切走路径
//!    仅按精确 PID 终止本地 `Moonlight.exe` 并在新端点/切回时重新 `stream`（内部 `/resume`）；
//!    `sunshine.end_session` 仅在用户显式 `stream.stop { end_remote_session: true }` 时调用。
//! 4. **零跨进程窗口 owner/parent（规则 2 / E6）**：目标屏放置仅调用
//!    `win32::window::place_window_on_monitor` 执行一次性 `SetWindowPos(NOSIZE|NOZORDER|NOACTIVATE)`。

use crate::display::DisplayCoordinator;
use crate::registry::HostRegistry;
use crate::win32::window::place_window_on_monitor;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Mutex as TokioMutex;
use ws_core::client::CallError;
use ws_proto::config::hosts::HostStreamConfig;
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{
    LocalOs, LocalStreamDisplayMode, LocalStreamPairParams, LocalStreamPairResult,
    LocalStreamStartParams, LocalStreamStartResult, LocalStreamState, LocalStreamStopParams,
    LocalStreamStopResult, LocalStreamSummary,
};
use ws_proto::wire::rpc::{
    CaptureTarget, Delivery, EndSessionParams, EnsureCaptureTargetParams,
    EnsureCaptureTargetResult, PairBeginParams, PairCancelParams, PairPin, RpcCall, RpcResult,
};

/// Sunshine / GameStream 默认 HTTP 端口（用于 `Moonlight.ini` 的 `localport`/`manualport`）。
pub const DEFAULT_GAMESTREAM_PORT: u16 = 47989;
/// Moonlight 串流应用名（桌面会话）。
pub const DEFAULT_STREAM_APP: &str = "Desktop";
/// Moonlight 顶层 SDL 窗口类名（E6 实测）。
pub const MOONLIGHT_WINDOW_CLASS: &str = "SDL_app";
/// 一次性窗口放置的最大轮询次数（30 × 150 ms = 4.5 s，找到即停，绝不常驻轮询）。
const WINDOW_PLACE_MAX_ATTEMPTS: usize = 30;
const WINDOW_PLACE_POLL_INTERVAL: Duration = Duration::from_millis(150);
/// `pair_begin` 完成后等待 `Moonlight.exe pair` 写盘退出的上限。
const PAIR_EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// agent 专属便携目录归属标记；批量清理绝不把它与通用 `portable.dat` 混为一谈。
const MANAGED_PORTABLE_MARKER_FILE: &str = ".ws-agent-managed";
const MANAGED_PORTABLE_MARKER_CONTENT: &[u8] = b"workstation-hub-managed-portable-v1\n";
const MANAGED_STAGING_ROOT_DIR: &str = "staging";
const MANAGED_STAGING_DIR_PREFIX: &str = "init-";

/// 异步 Future 别名。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 串流编排错误。
#[derive(Debug, Error)]
pub enum StreamError {
    /// 参数非法或主机未找到 / 未配对。
    #[error("invalid stream params: {0}")]
    InvalidParams(String),
    /// 未找到本地 moonlight-qt 可执行文件或平台不支持。
    #[error("moonlight-qt not available: {0}")]
    NotSupported(String),
    /// 目标主机当前没有活跃/可达端点。
    #[error("host has no active endpoint: {0}")]
    NotReachable(String),
    /// 远端 Sunshine 配对或会话错误（保留协议错误码）。
    #[error("remote stream error ({code:?}): {message}")]
    Remote {
        /// 远端协议错误码。
        code: ErrorCode,
        /// 脱敏后的错误说明。
        message: String,
    },
    /// 超时。
    #[error("stream operation timed out: {0}")]
    Timeout(String),
    /// 本地进程、存储或 I/O 内部错误。
    #[error("stream internal error: {0}")]
    Internal(String),
}

impl StreamError {
    /// 映射为 `ws-local` 错误码。
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::InvalidParams(_) => ErrorCode::InvalidParams,
            Self::NotSupported(_) => ErrorCode::NotSupported,
            Self::NotReachable(_) => ErrorCode::NotReachableFromHere,
            Self::Remote { code, .. } => *code,
            Self::Timeout(_) => ErrorCode::Timeout,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }
}

/// 托管的 Moonlight 客户端身份（规则 8：`Debug` 永远脱敏，绝不输出私钥/证书/ID）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoonlightClientIdentity {
    /// `Moonlight.ini` `[General]` 的 `certificate` 原始行值。
    pub certificate: String,
    /// `Moonlight.ini` `[General]` 的 `key` 原始行值。
    pub key: String,
    /// `Moonlight.ini` `[General]` 的 `uniqueid` 原始行值。
    pub uniqueid: String,
}

impl fmt::Debug for MoonlightClientIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MoonlightClientIdentity")
            .field("certificate_len", &self.certificate.len())
            .field("key", &"***")
            .field("uniqueid_len", &self.uniqueid.len())
            .finish()
    }
}

/// 单台已配对远端主机的 Moonlight 持久化记录（规则 8：`Debug` 脱敏 `srvcert` 与 `mac`）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedHostRecord {
    /// `hosts.toml` 主机 id。
    pub host_id: String,
    /// Sunshine 上报的主机名。
    pub hostname: String,
    /// Sunshine 主机 UUID。
    pub uuid: String,
    /// 主机 MAC（可能为空）。
    pub mac: String,
    /// `Moonlight.ini` `[hosts]` 的 `srvcert` 原始行值。
    pub srvcert: String,
    /// `nvidiasw` 标记（Sunshine 恒为 `false`）。
    pub nvidiasw: bool,
    /// 配对时向 Sunshine 登记的客户端名称。
    pub client_name: String,
}

impl fmt::Debug for PairedHostRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairedHostRecord")
            .field("host_id", &self.host_id)
            .field("hostname", &self.hostname)
            .field("uuid", &self.uuid)
            .field("mac", &"***")
            .field("srvcert_len", &self.srvcert.len())
            .field("client_name", &self.client_name)
            .finish()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PersistedMoonlightState {
    client: Option<MoonlightClientIdentity>,
    hosts: HashMap<String, PairedHostRecord>,
}

/// 将 `host_id` 净化为安全的单层目录名（杜绝路径穿越）。
pub fn sanitize_host_dir_name(host_id: &str) -> String {
    let mut out = String::with_capacity(host_id.len());
    for ch in host_id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out == "." || out == ".." {
        "host".into()
    } else {
        out
    }
}

/// 渲染按单主机隔离且严格锁定目标 IP 的便携 `Moonlight.ini`（E4 核心机制，零路由修改）。
///
/// 始终写入 `[General] mdns=false`，并将 `[hosts]` 中目标主机的 `localaddress` 与
/// `manualaddress` 同步设为 `target_ip`，清空 `remoteaddress` / `ipv6address`。
pub fn render_pinned_moonlight_ini(
    client: Option<&MoonlightClientIdentity>,
    host: Option<&PairedHostRecord>,
    target_ip: IpAddr,
    target_port: u16,
) -> String {
    let mut out = String::new();
    out.push_str("[General]\n");
    if let Some(c) = client {
        out.push_str(&format!("certificate={}\n", c.certificate));
        out.push_str(&format!("key={}\n", c.key));
        out.push_str(&format!("uniqueid={}\n", c.uniqueid));
    }
    out.push_str("latestsupportedversion-v1=99.99.99.99\n");
    out.push_str("mdns=false\n\n");
    out.push_str("[hosts]\n");
    if let Some(h) = host {
        out.push_str("size=1\n");
        out.push_str(&format!("1\\hostname={}\n", h.hostname));
        out.push_str("1\\customname=false\n");
        out.push_str(&format!("1\\uuid={}\n", h.uuid));
        out.push_str(&format!("1\\mac={}\n", h.mac));
        out.push_str(&format!("1\\localaddress={target_ip}\n"));
        out.push_str(&format!("1\\localport={target_port}\n"));
        out.push_str("1\\remoteaddress=\n");
        out.push_str("1\\remoteport=0\n");
        out.push_str("1\\ipv6address=\n");
        out.push_str("1\\ipv6port=0\n");
        out.push_str(&format!("1\\manualaddress={target_ip}\n"));
        out.push_str(&format!("1\\manualport={target_port}\n"));
        out.push_str(&format!("1\\srvcert={}\n", h.srvcert));
        out.push_str(&format!(
            "1\\nvidiasw={}\n",
            if h.nvidiasw { "true" } else { "false" }
        ));
    } else {
        out.push_str("size=0\n");
    }
    out
}

/// 从 `Moonlight.ini` 解析出的主机条目（用于提取配对产生的 `srvcert` 与 `uuid`）。
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedIniHost {
    /// 主机名。
    pub hostname: String,
    /// UUID。
    pub uuid: String,
    /// MAC。
    pub mac: String,
    /// 服务端配对证书（原始 INI 值）。
    pub srvcert: String,
    /// `nvidiasw` 标记。
    pub nvidiasw: bool,
}

impl fmt::Debug for ParsedIniHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedIniHost")
            .field("hostname", &self.hostname)
            .field("uuid", &self.uuid)
            .field("srvcert_len", &self.srvcert.len())
            .finish()
    }
}

/// 判断 Qt `QSettings::IniFormat` 写出的证书/密钥字段是否为空或空 PEM 占位符。
///
/// 实测（moonlight-qt 6.2.0）：未配对主机在配对完成前即会被写入
/// `1\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n)`（空 `QSslCertificate::toPem()`）；
/// 必须将其视为未配对，避免提前终止 `Moonlight.exe pair` 或持久化无效占位符。
fn is_empty_moonlight_pem_value(raw: &str) -> bool {
    let mut inner = raw.trim();
    if inner.len() >= 2 && inner.starts_with('"') && inner.ends_with('"') {
        inner = &inner[1..inner.len() - 1];
    }
    if let Some(rest) = inner
        .strip_prefix("@ByteArray(")
        .and_then(|s| s.strip_suffix(')'))
    {
        inner = rest;
    }
    let normalized = inner.replace("\\r", "").replace("\\n", "");
    let compact: String = normalized.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return true;
    }
    if let Some(after_begin_prefix) = compact.strip_prefix("-----BEGIN") {
        let Some(begin_end_idx) = after_begin_prefix.find("-----") else {
            return true;
        };
        let after_header = &after_begin_prefix[begin_end_idx + 5..];
        let Some(end_idx) = after_header.find("-----END") else {
            return true;
        };
        let body = &after_header[..end_idx];
        return body.is_empty();
    }
    false
}

/// 解析 Qt `QSettings::IniFormat` 写出的 `Moonlight.ini`，提取客户端身份与 `[hosts]` 已配对条目。
pub fn parse_moonlight_ini(content: &str) -> (Option<MoonlightClientIdentity>, Vec<ParsedIniHost>) {
    let mut section = String::new();
    let mut cert = None;
    let mut key = None;
    let mut uniqueid = None;
    let mut hosts_map: HashMap<u32, HashMap<String, String>> = HashMap::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_owned();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if section.eq_ignore_ascii_case("General") {
            match k {
                "certificate" => cert = Some(v.to_owned()),
                "key" => key = Some(v.to_owned()),
                "uniqueid" => uniqueid = Some(v.to_owned()),
                _ => {}
            }
        } else if section.eq_ignore_ascii_case("hosts")
            && let Some((idx_str, field)) = k.split_once('\\')
            && let Ok(idx) = idx_str.parse::<u32>()
            && !field.contains('\\')
        {
            hosts_map
                .entry(idx)
                .or_default()
                .insert(field.to_owned(), v.to_owned());
        }
    }

    let client = match (cert, key, uniqueid) {
        (Some(certificate), Some(key), Some(uniqueid))
            if !is_empty_moonlight_pem_value(&certificate)
                && !is_empty_moonlight_pem_value(&key)
                && !uniqueid.is_empty() =>
        {
            Some(MoonlightClientIdentity {
                certificate,
                key,
                uniqueid,
            })
        }
        _ => None,
    };

    let mut indices: Vec<u32> = hosts_map.keys().copied().collect();
    indices.sort_unstable();
    let mut hosts = Vec::new();
    for idx in indices {
        if let Some(fields) = hosts_map.get(&idx) {
            let srvcert = fields.get("srvcert").cloned().unwrap_or_default();
            let uuid = fields.get("uuid").cloned().unwrap_or_default();
            if is_empty_moonlight_pem_value(&srvcert) || uuid.is_empty() {
                continue;
            }
            hosts.push(ParsedIniHost {
                hostname: fields.get("hostname").cloned().unwrap_or_default(),
                uuid,
                mac: fields.get("mac").cloned().unwrap_or_default(),
                srvcert,
                nvidiasw: fields.get("nvidiasw").is_some_and(|s| s == "true"),
            });
        }
    }
    (client, hosts)
}

/// 原子写入文件内容；`Moonlight.ini` 选择不生成明文备份，DPAPI 状态仍使用备份。
fn atomic_write_bytes(path: &Path, bytes: &[u8], backup: bool) -> Result<(), StreamError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| StreamError::Internal(format!("create_dir_all failed: {e}")))?;
    }
    #[cfg(windows)]
    {
        if backup {
            crate::win32::atomic::atomic_write_with_backup(path, bytes)
        } else {
            crate::win32::atomic::atomic_write_without_backup(path, bytes)
        }
        .map_err(|e| StreamError::Internal(format!("atomic write failed: {e}")))
    }
    #[cfg(not(windows))]
    {
        let _ = backup;
        let tmp = path.with_extension(format!(
            "tmp.{}.{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| StreamError::Internal(format!("create temp file failed: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                StreamError::Internal(format!("write temp file failed: {e}"))
            })?;
        drop(f);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            StreamError::Internal(format!("rename temp file failed: {e}"))
        })
    }
}

/// 创建并复核一个托管目录；已存在的符号链接、重解析点或非目录项一律拒绝。
fn ensure_safe_managed_dir(path: &Path) -> Result<(), StreamError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_safe_managed_dir(&meta) => Ok(()),
        Ok(_) => Err(StreamError::Internal(format!(
            "unsafe managed directory: {}",
            path.display()
        ))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::create_dir(path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => {
                    return Err(StreamError::Internal(format!(
                        "create managed directory failed: {err}"
                    )));
                }
            }
            let meta = std::fs::symlink_metadata(path).map_err(|err| {
                StreamError::Internal(format!("inspect managed directory failed: {err}"))
            })?;
            if is_safe_managed_dir(&meta) {
                Ok(())
            } else {
                Err(StreamError::Internal(format!(
                    "unsafe managed directory: {}",
                    path.display()
                )))
            }
        }
        Err(err) => Err(StreamError::Internal(format!(
            "inspect managed directory failed: {err}"
        ))),
    }
}

/// 以独占创建方式写入新的暂存文件，绝不覆盖已有文件。
fn write_new_staging_file(path: &Path, bytes: &[u8]) -> Result<(), StreamError> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|err| {
            StreamError::Internal(format!("create managed staging file failed: {err}"))
        })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|err| {
                StreamError::Internal(format!(
                    "set managed staging file permissions failed: {err}"
                ))
            })?;
    }
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| StreamError::Internal(format!("write managed staging file failed: {err}")))
}

/// 为指定主机准备隔离便携工作目录，并原子写入锁定到 `target_ip` 的 `Moonlight.ini`。
pub fn prepare_host_portable_dir(
    moonlight_dir: &Path,
    host_id: &str,
    client: Option<&MoonlightClientIdentity>,
    host: Option<&PairedHostRecord>,
    target_ip: IpAddr,
    target_port: u16,
) -> Result<PathBuf, StreamError> {
    match std::fs::symlink_metadata(moonlight_dir) {
        Ok(meta) if is_safe_managed_dir(&meta) => {}
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe managed Moonlight root: {}",
                moonlight_dir.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(moonlight_dir).map_err(|err| {
                StreamError::Internal(format!("create managed Moonlight root failed: {err}"))
            })?;
        }
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed Moonlight root failed: {err}"
            )));
        }
    }
    if !verify_managed_moonlight_root(moonlight_dir) {
        return Err(StreamError::Internal(format!(
            "unsafe managed Moonlight root: {}",
            moonlight_dir.display()
        )));
    }
    let root_canonical = std::fs::canonicalize(moonlight_dir).map_err(|err| {
        StreamError::Internal(format!("canonicalize managed Moonlight root failed: {err}"))
    })?;

    let hosts_dir = moonlight_dir.join("hosts");
    ensure_safe_managed_dir(&hosts_dir)?;
    let host_dir = host_portable_dir(moonlight_dir, host_id);
    if host_dir.parent() != Some(hosts_dir.as_path()) {
        return Err(StreamError::Internal(
            "managed host directory escaped hosts directory".into(),
        ));
    }

    match std::fs::symlink_metadata(&host_dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let staging_root = moonlight_dir.join(MANAGED_STAGING_ROOT_DIR);
            ensure_safe_managed_dir(&staging_root)?;
            let staging_root_canonical = std::fs::canonicalize(&staging_root).map_err(|err| {
                StreamError::Internal(format!("canonicalize managed staging root failed: {err}"))
            })?;
            if !staging_root_canonical.starts_with(&root_canonical) {
                return Err(StreamError::Internal(
                    "managed staging root escaped managed Moonlight root".into(),
                ));
            }
            let staging_dir = staging_root.join(format!(
                "{MANAGED_STAGING_DIR_PREFIX}{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir(&staging_dir).map_err(|err| {
                StreamError::Internal(format!(
                    "create managed host staging directory failed: {err}"
                ))
            })?;

            if let Err(err) = write_new_staging_file(
                &staging_dir.join(MANAGED_PORTABLE_MARKER_FILE),
                MANAGED_PORTABLE_MARKER_CONTENT,
            ) {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
            if let Err(err) = write_new_staging_file(&staging_dir.join("portable.dat"), b"1") {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
            if let Err(err) =
                std::fs::create_dir(staging_dir.join("Moonlight Game Streaming Project"))
            {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(StreamError::Internal(format!(
                    "create managed portable subdirectory failed: {err}"
                )));
            }
            if let Err(err) = std::fs::rename(&staging_dir, &host_dir) {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(StreamError::Internal(format!(
                    "publish managed host directory failed: {err}"
                )));
            }
        }
        Ok(meta) if is_safe_managed_dir(&meta) => {}
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe managed host directory: {}",
                host_dir.display()
            )));
        }
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed host directory failed: {err}"
            )));
        }
    }

    let host_meta = std::fs::symlink_metadata(&host_dir).map_err(|err| {
        StreamError::Internal(format!("inspect managed host directory failed: {err}"))
    })?;
    if !is_safe_managed_dir(&host_meta) {
        return Err(StreamError::Internal(format!(
            "unsafe managed host directory: {}",
            host_dir.display()
        )));
    }

    let marker_path = host_dir.join(MANAGED_PORTABLE_MARKER_FILE);
    match std::fs::symlink_metadata(&marker_path) {
        Ok(meta) if is_safe_managed_file(&meta) => {}
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe agent managed marker: {}",
                marker_path.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(StreamError::Internal(format!(
                "host directory is not agent-managed: {}",
                host_dir.display()
            )));
        }
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect agent managed marker failed: {err}"
            )));
        }
    }
    if !is_agent_managed_marker(&marker_path)? {
        return Err(StreamError::Internal(format!(
            "host directory is not agent-managed: {}",
            host_dir.display()
        )));
    }

    let sub_dir = host_dir.join("Moonlight Game Streaming Project");
    match std::fs::symlink_metadata(&sub_dir) {
        Ok(meta) if is_safe_managed_dir(&meta) => {}
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe portable subdirectory: {}",
                sub_dir.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            ensure_safe_managed_dir(&sub_dir)?;
        }
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect portable subdirectory failed: {err}"
            )));
        }
    }
    let sub_canonical = std::fs::canonicalize(&sub_dir).map_err(|err| {
        StreamError::Internal(format!("canonicalize portable subdirectory failed: {err}"))
    })?;
    if !sub_canonical.starts_with(&root_canonical) {
        return Err(StreamError::Internal(
            "portable subdirectory escaped managed Moonlight root".into(),
        ));
    }

    let portable_marker = host_dir.join("portable.dat");
    let ini_path = portable_ini_path(&host_dir);
    let portable_marker_exists = match std::fs::symlink_metadata(&portable_marker) {
        Ok(meta) if is_safe_managed_file(&meta) => true,
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe managed portable marker: {}",
                portable_marker.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed portable marker failed: {err}"
            )));
        }
    };
    match std::fs::symlink_metadata(&ini_path) {
        Ok(meta) if is_safe_managed_file(&meta) => {}
        Ok(_) => {
            return Err(StreamError::Internal(format!(
                "unsafe managed portable INI: {}",
                ini_path.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed portable INI failed: {err}"
            )));
        }
    }
    if !portable_marker_exists {
        atomic_write_bytes(&portable_marker, b"1", false)?;
    }

    let ini_content = render_pinned_moonlight_ini(client, host, target_ip, target_port);
    atomic_write_bytes(&ini_path, ini_content.as_bytes(), false)?;
    Ok(host_dir)
}

fn host_portable_dir(moonlight_dir: &Path, host_id: &str) -> PathBuf {
    let hash = blake3::hash(host_id.as_bytes());
    let prefix = sanitize_host_dir_name(host_id);
    let mut dir_name = String::with_capacity(prefix.len() + 17);
    dir_name.push_str(&prefix);
    dir_name.push('-');
    for byte in &hash.as_bytes()[..8] {
        dir_name.push(char::from_digit((byte >> 4) as u32, 16).expect("hex digit"));
        dir_name.push(char::from_digit((byte & 0x0f) as u32, 16).expect("hex digit"));
    }
    moonlight_dir.join("hosts").join(dir_name)
}

fn portable_ini_path(host_dir: &Path) -> PathBuf {
    host_dir
        .join("Moonlight Game Streaming Project")
        .join("Moonlight.ini")
}

/// 仅移除通过完整归属校验的 agent 托管便携 INI 及旧版 `.bak` 残留。
/// 两个路径都只删除常规非符号链接/非重解析点文件，绝不读取或记录内容。
fn remove_managed_portable_ini(moonlight_dir: &Path, host_dir: &Path) -> Result<(), StreamError> {
    if !verify_managed_moonlight_root(moonlight_dir) {
        return Ok(());
    }
    let hosts_dir = moonlight_dir.join("hosts");
    let hosts_meta = match std::fs::symlink_metadata(&hosts_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed hosts dir failed: {err}"
            )));
        }
    };
    if !is_safe_managed_dir(&hosts_meta) {
        return Ok(());
    }
    let root_canonical = match std::fs::canonicalize(moonlight_dir) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "canonicalize managed Moonlight root failed: {err}"
            )));
        }
    };
    if host_dir.parent() != Some(hosts_dir.as_path()) {
        return Ok(());
    }
    let host_meta = match std::fs::symlink_metadata(host_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed host dir failed: {err}"
            )));
        }
    };
    if !is_safe_managed_dir(&host_meta)
        || !is_agent_managed_marker(&host_dir.join(MANAGED_PORTABLE_MARKER_FILE))?
    {
        return Ok(());
    }
    let sub_dir = host_dir.join("Moonlight Game Streaming Project");
    let sub_safe = match std::fs::symlink_metadata(&sub_dir) {
        Ok(meta) => is_safe_managed_dir(&meta),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect portable subdir failed: {err}"
            )));
        }
    };
    if !sub_safe
        || !std::fs::canonicalize(&sub_dir)
            .is_ok_and(|canonical| canonical.starts_with(&root_canonical))
    {
        return Ok(());
    }

    let ini = portable_ini_path(host_dir);
    let bak = crate::win32::atomic::backup_path_for(&ini);
    let mut first_err = None;
    for path in [ini, bak] {
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if is_safe_managed_file(&meta) => {
                if let Err(err) = std::fs::remove_file(&path)
                    && err.kind() != std::io::ErrorKind::NotFound
                    && first_err.is_none()
                {
                    first_err = Some(StreamError::Internal(format!(
                        "remove managed portable INI failed: {err}"
                    )));
                }
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(StreamError::Internal(format!(
                        "inspect managed portable INI failed: {err}"
                    )));
                }
            }
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// 回收只含预期初始化产物的 agent 托管 `init-*` 暂存目录。
/// 任何额外条目、非空子目录、符号链接/重解析点或非 UTF-8 名称都令目录原样保留。
fn remove_managed_staging_dir(moonlight_dir: &Path, staging_dir: &Path) -> Result<(), StreamError> {
    if staging_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_none_or(|name| !name.starts_with(MANAGED_STAGING_DIR_PREFIX))
    {
        return Ok(());
    }
    if !verify_managed_moonlight_root(moonlight_dir) {
        return Ok(());
    }
    let staging_root = moonlight_dir.join(MANAGED_STAGING_ROOT_DIR);
    let staging_root_meta = match std::fs::symlink_metadata(&staging_root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed staging root failed: {err}"
            )));
        }
    };
    if !is_safe_managed_dir(&staging_root_meta) {
        return Ok(());
    }
    let root_canonical = match std::fs::canonicalize(moonlight_dir) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "canonicalize managed Moonlight root failed: {err}"
            )));
        }
    };
    if staging_dir.parent() != Some(staging_root.as_path()) {
        return Ok(());
    }
    let staging_meta = match std::fs::symlink_metadata(staging_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect managed staging dir failed: {err}"
            )));
        }
    };
    if !is_safe_managed_dir(&staging_meta) {
        return Ok(());
    }
    let staging_canonical = match std::fs::canonicalize(staging_dir) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "canonicalize managed staging dir failed: {err}"
            )));
        }
    };
    if !staging_canonical.starts_with(&root_canonical) {
        return Ok(());
    }

    let marker_path = staging_dir.join(MANAGED_PORTABLE_MARKER_FILE);
    if !is_agent_managed_marker(&marker_path)? {
        return Ok(());
    }
    let entries = match std::fs::read_dir(staging_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "read managed staging dir failed: {err}"
            )));
        }
    };
    let mut saw_marker = false;
    let mut has_portable_marker = false;
    let mut has_portable_subdir = false;
    for entry in entries {
        let entry = entry.map_err(|err| {
            StreamError::Internal(format!("read managed staging entry failed: {err}"))
        })?;
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(_) => return Ok(()),
        };
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(StreamError::Internal(format!(
                    "inspect managed staging entry failed: {err}"
                )));
            }
        };
        match name.as_str() {
            MANAGED_PORTABLE_MARKER_FILE => {
                if !is_safe_managed_file(&meta) {
                    return Ok(());
                }
                saw_marker = true;
            }
            "portable.dat" => {
                if !is_safe_managed_file(&meta) {
                    return Ok(());
                }
                has_portable_marker = true;
            }
            "Moonlight Game Streaming Project" => {
                if !is_safe_managed_dir(&meta) {
                    return Ok(());
                }
                let sub_canonical = match std::fs::canonicalize(&path) {
                    Ok(path) => path,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(err) => {
                        return Err(StreamError::Internal(format!(
                            "canonicalize managed portable subdir failed: {err}"
                        )));
                    }
                };
                if !sub_canonical.starts_with(&root_canonical) {
                    return Ok(());
                }
                let mut sub_entries = match std::fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(err) => {
                        return Err(StreamError::Internal(format!(
                            "read managed portable subdir failed: {err}"
                        )));
                    }
                };
                if sub_entries
                    .next()
                    .transpose()
                    .map_err(|err| {
                        StreamError::Internal(format!(
                            "read managed portable subdir entry failed: {err}"
                        ))
                    })?
                    .is_some()
                {
                    return Ok(());
                }
                has_portable_subdir = true;
            }
            _ => return Ok(()),
        }
    }
    if !saw_marker || !is_agent_managed_marker(&marker_path)? {
        return Ok(());
    }

    if has_portable_subdir {
        match std::fs::remove_dir(staging_dir.join("Moonlight Game Streaming Project")) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(StreamError::Internal(format!(
                    "remove managed portable subdir failed: {err}"
                )));
            }
        }
    }
    if has_portable_marker {
        match std::fs::remove_file(staging_dir.join("portable.dat")) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(StreamError::Internal(format!(
                    "remove managed portable marker failed: {err}"
                )));
            }
        }
    }
    match std::fs::remove_file(&marker_path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "remove managed staging marker failed: {err}"
            )));
        }
    }
    match std::fs::remove_dir(staging_dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => {
            if let Err(restore_err) =
                write_new_staging_file(&marker_path, MANAGED_PORTABLE_MARKER_CONTENT)
            {
                return Err(StreamError::Internal(format!(
                    "remove managed staging dir failed: {err}; restore marker failed: {restore_err}"
                )));
            }
            Err(StreamError::Internal(format!(
                "remove managed staging dir failed: {err}"
            )))
        }
    }
}

#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

fn is_safe_managed_dir(meta: &std::fs::Metadata) -> bool {
    meta.is_dir() && !meta.file_type().is_symlink() && !is_reparse_point(meta)
}

fn is_safe_managed_file(meta: &std::fs::Metadata) -> bool {
    meta.is_file() && !meta.file_type().is_symlink() && !is_reparse_point(meta)
}

/// 校验托管根目录自身为真实目录（非符号链接/重解析点），不误拒 macOS `/var` 等系统级符号链接祖先。
fn verify_managed_moonlight_root(moonlight_dir: &Path) -> bool {
    let Ok(root_meta) = std::fs::symlink_metadata(moonlight_dir) else {
        return false;
    };
    is_safe_managed_dir(&root_meta)
}

fn is_agent_managed_marker(path: &Path) -> Result<bool, StreamError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => {
            return Err(StreamError::Internal(format!(
                "inspect agent managed marker failed: {err}"
            )));
        }
    };
    if !is_safe_managed_file(&meta) || meta.len() != MANAGED_PORTABLE_MARKER_CONTENT.len() as u64 {
        return Ok(false);
    }
    let bytes = std::fs::read(path)
        .map_err(|err| StreamError::Internal(format!("read agent managed marker failed: {err}")))?;
    Ok(bytes.as_slice() == MANAGED_PORTABLE_MARKER_CONTENT)
}

/// 仅独占持有托管目录锁的实例可执行批量清理；锁文件本身也必须是真实常规文件。
fn try_acquire_managed_dir_lock(moonlight_dir: &Path) -> Option<std::fs::File> {
    match std::fs::symlink_metadata(moonlight_dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Err(err) = std::fs::create_dir_all(moonlight_dir) {
                tracing::warn!(error = %err, "failed to create managed Moonlight directory");
                return None;
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to inspect managed Moonlight directory");
            return None;
        }
        Ok(_) => {}
    }
    // 创建后仍须复核真实目录属性；已有符号链接/重解析点绝不被覆盖或跟随。
    if !verify_managed_moonlight_root(moonlight_dir) {
        return None;
    }
    let lock_path = moonlight_dir.join(".ws-agent.lock");
    match std::fs::symlink_metadata(&lock_path) {
        Ok(meta) if is_safe_managed_file(&meta) => {}
        Ok(_) => return None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(error = %err, "failed to inspect managed Moonlight directory lock");
            return None;
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !is_safe_managed_file(&meta) {
        return None;
    }
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(err) => {
            tracing::warn!(error = %err, "failed to lock managed Moonlight directory");
            None
        }
    }
}

/// 清理所有带 agent 专属标记的托管便携目录中的明文 INI，并回收只含预期初始化产物的 `init-*` 暂存目录。
/// 只扫描一层目录，且绝不跟随符号链接或重解析点；通用 `portable.dat` 不能证明目录归属，历史无标记目录一律保留。
fn cleanup_all_managed_portable_inis(moonlight_dir: &Path) -> Result<(), StreamError> {
    if !verify_managed_moonlight_root(moonlight_dir) {
        return Ok(());
    }
    let mut first_err = None;

    let scan_hosts = match std::fs::symlink_metadata(moonlight_dir.join("hosts")) {
        Ok(meta) => is_safe_managed_dir(&meta),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            first_err = Some(StreamError::Internal(format!(
                "inspect managed hosts dir failed: {err}"
            )));
            false
        }
    };
    if scan_hosts {
        match std::fs::read_dir(moonlight_dir.join("hosts")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(err) => {
                            if first_err.is_none() {
                                first_err = Some(StreamError::Internal(format!(
                                    "read managed host entry failed: {err}"
                                )));
                            }
                            continue;
                        }
                    };
                    if let Err(err) = remove_managed_portable_ini(moonlight_dir, &entry.path())
                        && first_err.is_none()
                    {
                        first_err = Some(err);
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(StreamError::Internal(format!(
                        "read managed hosts dir failed: {err}"
                    )));
                }
            }
        }
    }

    let staging_root = moonlight_dir.join(MANAGED_STAGING_ROOT_DIR);
    let scan_staging = match std::fs::symlink_metadata(&staging_root) {
        Ok(meta) => is_safe_managed_dir(&meta),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            if first_err.is_none() {
                first_err = Some(StreamError::Internal(format!(
                    "inspect managed staging root failed: {err}"
                )));
            }
            false
        }
    };
    if scan_staging {
        match std::fs::read_dir(&staging_root) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(err) => {
                            if first_err.is_none() {
                                first_err = Some(StreamError::Internal(format!(
                                    "read managed staging entry failed: {err}"
                                )));
                            }
                            continue;
                        }
                    };
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(MANAGED_STAGING_DIR_PREFIX))
                        && let Err(err) = remove_managed_staging_dir(moonlight_dir, &entry.path())
                        && first_err.is_none()
                    {
                        first_err = Some(err);
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(StreamError::Internal(format!(
                        "read managed staging root failed: {err}"
                    )));
                }
            }
        }
    }

    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn state_store_path(moonlight_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        moonlight_dir.join("moonlight.state.dpapi")
    }
    #[cfg(not(windows))]
    {
        moonlight_dir.join("moonlight.state.json")
    }
}

fn load_persisted_state(moonlight_dir: &Path) -> PersistedMoonlightState {
    let path = state_store_path(moonlight_dir);
    let raw = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => return PersistedMoonlightState::default(),
    };
    #[cfg(windows)]
    let plain_bytes = match crate::win32::dpapi::unprotect_current_user(&raw) {
        Ok(z) => z,
        Err(err) => {
            tracing::warn!(error = %err, "failed to decrypt DPAPI moonlight state; starting fresh");
            return PersistedMoonlightState::default();
        }
    };
    #[cfg(windows)]
    let slice = plain_bytes.as_bytes();
    #[cfg(not(windows))]
    let slice = raw.as_slice();

    let mut state: PersistedMoonlightState = serde_json::from_slice(slice).unwrap_or_default();
    if let Some(ref client) = state.client
        && (is_empty_moonlight_pem_value(&client.certificate)
            || is_empty_moonlight_pem_value(&client.key)
            || client.uniqueid.trim().is_empty())
    {
        state.client = None;
    }
    state.hosts.retain(|_, rec| {
        !is_empty_moonlight_pem_value(&rec.srvcert) && !rec.uuid.trim().is_empty()
    });
    state
}

fn save_persisted_state(
    moonlight_dir: &Path,
    state: &PersistedMoonlightState,
) -> Result<(), StreamError> {
    let json = serde_json::to_vec(state)
        .map_err(|e| StreamError::Internal(format!("serialize moonlight state failed: {e}")))?;
    let path = state_store_path(moonlight_dir);
    #[cfg(windows)]
    let payload = crate::win32::dpapi::protect_current_user(&json)
        .map_err(|e| StreamError::Internal(format!("DPAPI protect moonlight state failed: {e}")))?;
    #[cfg(not(windows))]
    let payload = json;
    atomic_write_bytes(&path, &payload, true)
}

/// 定位本地 `Moonlight.exe`（优先 `$LOCALAPPDATA\Programs\Moonlight\6.2.0\Moonlight.exe`，再查 PATH）。
pub fn locate_moonlight_exe(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = override_path
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local_appdata)
            .join("Programs")
            .join("Moonlight");
        let pinned = base.join("6.2.0").join("Moonlight.exe");
        if pinned.is_file() {
            return Some(pinned);
        }
        if let Ok(entries) = std::fs::read_dir(&base) {
            let mut versions: Vec<(String, PathBuf)> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let candidate = e.path().join("Moonlight.exe");
                    if candidate.is_file() {
                        Some((e.file_name().to_string_lossy().into_owned(), candidate))
                    } else {
                        None
                    }
                })
                .collect();
            versions.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, p)) = versions.into_iter().next() {
                return Some(p);
            }
        }
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let candidate = PathBuf::from(pf)
            .join("Moonlight Game Streaming")
            .join("Moonlight.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["Moonlight.exe", "moonlight.exe", "moonlight"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// 从可执行文件路径或其 `--version` 输出检测 moonlight-qt 版本文本。
pub fn detect_moonlight_version(exe: &Path) -> Option<String> {
    // 优先零子进程开销路径：例如 ...\Programs\Moonlight\6.2.0\Moonlight.exe。
    if let Some(parent_name) = exe
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        && looks_like_semver(parent_name)
    {
        return Some(parent_name.to_owned());
    }
    let output = std::process::Command::new(exe)
        .arg("--version")
        .output()
        .ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_moonlight_version_text(&combined)
}

fn looks_like_semver(s: &str) -> bool {
    let trimmed = s.trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let (Some(a), Some(b)) = (parts.next(), parts.next()) else {
        return false;
    };
    !a.is_empty()
        && !b.is_empty()
        && a.bytes().all(|c| c.is_ascii_digit())
        && b.bytes().all(|c| c.is_ascii_digit())
}

/// 从 `Moonlight.exe --version` 输出中提取版本号（例如 `"Moonlight 6.2.0"` → `"6.2.0"`）。
pub fn parse_moonlight_version_text(text: &str) -> Option<String> {
    for line in text.lines() {
        for tok in line.split_whitespace() {
            let cleaned = tok.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '"'));
            if looks_like_semver(cleaned) {
                return Some(cleaned.trim_start_matches('v').to_owned());
            }
        }
    }
    None
}

/// 串流启动参数（供 `MoonlightProcessBackend::spawn_stream` 与切流/D1 恢复复用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamLaunchOpts {
    /// 窗口模式。
    pub display_mode: LocalStreamDisplayMode,
    /// 可选分辨率（`<W>x<H>`）。
    pub resolution: Option<String>,
    /// 可选帧率。
    pub fps: Option<u32>,
    /// 可选码率（Kbps）。
    pub bitrate_kbps: Option<u32>,
    /// 是否传 `--absolute-mouse`（远程桌面绝对鼠标模式，鼠标可自由进出窗口边界，缺省 `true`）。
    pub absolute_mouse: bool,
    /// 可选目标显示器 id（用于 E6 一次性 `SetWindowPos`）。
    pub monitor_id: Option<String>,
}

impl StreamLaunchOpts {
    /// 用 `hosts.toml` 的 `[hosts.stream]` 填充未显式指定的画质参数。
    /// 显式 `stream.start` 参数始终优先。
    fn with_host_defaults(mut self, defaults: HostStreamConfig) -> Self {
        if self.resolution.is_none() {
            self.resolution = defaults.resolution;
        }
        if self.fps.is_none() {
            self.fps = defaults.fps;
        }
        if self.bitrate_kbps.is_none() {
            self.bitrate_kbps = defaults.bitrate_kbps;
        }
        self
    }
}

/// 构造 `Moonlight.exe stream` 命令行参数（纯函数，便于单测校验）。
pub fn build_stream_args(target_ip: IpAddr, opts: &StreamLaunchOpts) -> Vec<String> {
    let mode_str = match opts.display_mode {
        LocalStreamDisplayMode::Borderless => "borderless",
        LocalStreamDisplayMode::Windowed | LocalStreamDisplayMode::Unknown => "windowed",
    };
    let mut args = vec![
        "stream".to_owned(),
        target_ip.to_string(),
        DEFAULT_STREAM_APP.to_owned(),
        "--display-mode".to_owned(),
        mode_str.to_owned(),
        "--capture-system-keys".to_owned(),
        "always".to_owned(),
    ];
    if let Some(ref res) = opts.resolution {
        args.push("--resolution".to_owned());
        args.push(res.clone());
    }
    if let Some(fps) = opts.fps {
        args.push("--fps".to_owned());
        args.push(fps.to_string());
    }
    if let Some(kbps) = opts.bitrate_kbps {
        args.push("--bitrate".to_owned());
        args.push(kbps.to_string());
    }
    if opts.absolute_mouse {
        args.push("--absolute-mouse".to_owned());
    }
    args
}

/// 生成 4 位随机配对 PIN，立即装入脱敏 [`PairPin`]（规则 8）。
pub fn generate_random_pin() -> PairPin {
    let n = rand::random::<u16>() % 10_000;
    PairPin::new(format!("{n:04}"))
}

/// 已启动的单个 `Moonlight.exe` 子进程抽象（只允许按精确 PID 终止）。
pub trait SpawnedProcess: Send {
    /// 精确 OS 进程号。
    fn pid(&self) -> u32;
    /// 等待进程退出并返回退出码。
    fn wait_exit(&mut self) -> BoxFuture<'_, Result<i32, StreamError>>;
    /// 仅按精确 PID 强制结束该子进程（严禁按进程名查杀）。
    fn kill_by_pid(&mut self) -> BoxFuture<'_, Result<(), StreamError>>;
}

/// 串流远端 RPC 与主机/显示器查询抽象（生产实现走 `HostRegistry` + `DisplayCoordinator`）。
pub trait StreamRemoteBackend: Send + Sync {
    /// 目标主机是否存在于注册表。
    fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool>;
    /// 目标主机操作系统。
    fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>>;
    /// 目标主机在 `hosts.toml` 中配置的默认串流画质。
    fn stream_defaults(&self, _host_id: &str) -> BoxFuture<'_, HostStreamConfig> {
        Box::pin(async { HostStreamConfig::default() })
    }
    /// 目标主机当前 Active 端点的 `(endpoint_id, addr)`。
    fn active_endpoint(&self, host_id: &str) -> BoxFuture<'_, Option<(String, SocketAddr)>>;
    /// 调用远端 `sunshine.pair_begin`。
    fn pair_begin(
        &self,
        host_id: &str,
        pin: PairPin,
        client_name: String,
        timeout_s: u32,
    ) -> BoxFuture<'_, Result<(), StreamError>>;
    /// 调用远端 `sunshine.pair_cancel`。
    fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>>;
    /// 调用远端 `sunshine.end_session`（仅用户显式 `end_remote_session = true` 时允许调用）。
    fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>>;
    /// 调用远端 `display.ensure_capture_target`（D1）。
    fn ensure_capture_target(
        &self,
        host_id: &str,
        target: CaptureTarget,
    ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>>;
    /// 判断该主机是否需要虚拟屏采集（仅当 `displays.toml` 中该主机输入标注 `hpd_on_switch_away = "dropped"`）。
    fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool>;
    /// 将 `monitor_id` 解析为 Windows GDI 显示器设备名（供一次性 `SetWindowPos` 定位）。
    fn monitor_device_name(&self, monitor_id: &str) -> BoxFuture<'_, Option<String>>;
}

/// Moonlight 进程执行与窗口放置抽象。
pub trait MoonlightProcessBackend: Send + Sync {
    /// 定位 `Moonlight.exe` 与其版本。
    fn locate_and_version(&self) -> Option<(PathBuf, String)>;
    /// 在指定便携工作目录启动 `Moonlight.exe pair <ip> --pin <PIN>`。
    fn spawn_pair(
        &self,
        exe: &Path,
        cwd: &Path,
        target_ip: IpAddr,
        pin: &PairPin,
    ) -> Result<Box<dyn SpawnedProcess>, StreamError>;
    /// 在指定便携工作目录启动 `Moonlight.exe stream <ip> Desktop ...`。
    fn spawn_stream(
        &self,
        exe: &Path,
        cwd: &Path,
        target_ip: IpAddr,
        opts: &StreamLaunchOpts,
    ) -> Result<Box<dyn SpawnedProcess>, StreamError>;
    /// 执行一次性顶层窗口定位（零 owner/parent 关系）。
    fn place_window(&self, pid: u32, device_name: &str, borderless: bool) -> Result<bool, String>;
}

/// 真实 Windows `tokio::process::Child` 子进程包装。
struct RealSpawnedProcess {
    pid: u32,
    child: tokio::process::Child,
}

impl SpawnedProcess for RealSpawnedProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn wait_exit(&mut self) -> BoxFuture<'_, Result<i32, StreamError>> {
        Box::pin(async move {
            let status =
                self.child.wait().await.map_err(|e| {
                    StreamError::Internal(format!("wait moonlight child failed: {e}"))
                })?;
            Ok(status.code().unwrap_or(-1))
        })
    }

    fn kill_by_pid(&mut self) -> BoxFuture<'_, Result<(), StreamError>> {
        Box::pin(async move {
            // `tokio::process::Child::kill` 直接对精确子进程句柄调用 TerminateProcess，绝不按进程名查杀。
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
            Ok(())
        })
    }
}

/// 真实本地 Moonlight 进程后端。
#[derive(Clone, Debug, Default)]
pub struct RealMoonlightBackend {
    override_exe: Option<PathBuf>,
}

impl RealMoonlightBackend {
    /// 使用默认探测路径构造后端。
    pub fn new(override_exe: Option<PathBuf>) -> Self {
        Self { override_exe }
    }
}

impl MoonlightProcessBackend for RealMoonlightBackend {
    fn locate_and_version(&self) -> Option<(PathBuf, String)> {
        let exe = locate_moonlight_exe(self.override_exe.as_deref())?;
        let ver = detect_moonlight_version(&exe).unwrap_or_else(|| "unknown".into());
        Some((exe, ver))
    }

    fn spawn_pair(
        &self,
        exe: &Path,
        cwd: &Path,
        target_ip: IpAddr,
        pin: &PairPin,
    ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.current_dir(cwd)
            .arg("pair")
            .arg(target_ip.to_string())
            .arg("--pin")
            .arg(pin.as_str())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = cmd
            .spawn()
            .map_err(|e| StreamError::Internal(format!("spawn moonlight pair failed: {e}")))?;
        let pid = child.id().unwrap_or(0);
        Ok(Box::new(RealSpawnedProcess { pid, child }))
    }

    fn spawn_stream(
        &self,
        exe: &Path,
        cwd: &Path,
        target_ip: IpAddr,
        opts: &StreamLaunchOpts,
    ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
        let args = build_stream_args(target_ip, opts);
        let mut cmd = tokio::process::Command::new(exe);
        cmd.current_dir(cwd)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = cmd
            .spawn()
            .map_err(|e| StreamError::Internal(format!("spawn moonlight stream failed: {e}")))?;
        let pid = child.id().unwrap_or(0);
        Ok(Box::new(RealSpawnedProcess { pid, child }))
    }

    fn place_window(&self, pid: u32, device_name: &str, borderless: bool) -> Result<bool, String> {
        place_window_on_monitor(pid, MOONLIGHT_WINDOW_CLASS, device_name, borderless)
    }
}

/// 基于 `HostRegistry` + `DisplayCoordinator` 的真实远端串流后端。
pub struct RegistryStreamRemote {
    registry: Arc<HostRegistry>,
    display: Arc<DisplayCoordinator>,
}

impl RegistryStreamRemote {
    /// 构造远端串流后端。
    pub fn new(registry: Arc<HostRegistry>, display: Arc<DisplayCoordinator>) -> Self {
        Self { registry, display }
    }
}

fn map_call_error(err: CallError) -> StreamError {
    match err {
        CallError::Remote(w) => StreamError::Remote {
            code: w.code,
            message: w.message,
        },
        CallError::Timeout => StreamError::Timeout("remote RPC timed out".into()),
        other => StreamError::Internal(other.to_string()),
    }
}

impl StreamRemoteBackend for RegistryStreamRemote {
    fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
        let id = host_id.to_owned();
        Box::pin(async move {
            self.registry
                .get_host_config(&id)
                .await
                .is_some_and(|h| h.enabled)
        })
    }

    fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
        let id = host_id.to_owned();
        Box::pin(async move {
            self.registry
                .get_host_config(&id)
                .await
                .map(|h| LocalOs::from(h.os))
        })
    }

    fn stream_defaults(&self, host_id: &str) -> BoxFuture<'_, HostStreamConfig> {
        let id = host_id.to_owned();
        Box::pin(async move {
            self.registry
                .get_host_config(&id)
                .await
                .map(|h| h.stream)
                .unwrap_or_default()
        })
    }

    fn active_endpoint(&self, host_id: &str) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
        let id = host_id.to_owned();
        Box::pin(async move { self.registry.active_endpoint(&id).await })
    }

    fn pair_begin(
        &self,
        host_id: &str,
        pin: PairPin,
        client_name: String,
        timeout_s: u32,
    ) -> BoxFuture<'_, Result<(), StreamError>> {
        let id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&id)
                .await
                .ok_or_else(|| StreamError::NotReachable(id.clone()))?;
            let res = handle
                .call(
                    RpcCall::SunshinePairBegin(PairBeginParams {
                        pin,
                        client_name,
                        timeout_s,
                    }),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::SunshinePairBegin(_) => Ok(()),
                other => Err(StreamError::Internal(format!(
                    "unexpected sunshine.pair_begin result: {other:?}"
                ))),
            }
        })
    }

    fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
        let id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&id)
                .await
                .ok_or_else(|| StreamError::NotReachable(id.clone()))?;
            let res = handle
                .call(
                    RpcCall::SunshinePairCancel(PairCancelParams {}),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::SunshinePairCancel(_) => Ok(()),
                other => Err(StreamError::Internal(format!(
                    "unexpected sunshine.pair_cancel result: {other:?}"
                ))),
            }
        })
    }

    fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
        let id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&id)
                .await
                .ok_or_else(|| StreamError::NotReachable(id.clone()))?;
            let res = handle
                .call(
                    RpcCall::SunshineEndSession(EndSessionParams {}),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::SunshineEndSession(_) => Ok(()),
                other => Err(StreamError::Internal(format!(
                    "unexpected sunshine.end_session result: {other:?}"
                ))),
            }
        })
    }

    fn ensure_capture_target(
        &self,
        host_id: &str,
        target: CaptureTarget,
    ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
        let id = host_id.to_owned();
        Box::pin(async move {
            let handle = self
                .registry
                .active_channel_handle(&id)
                .await
                .ok_or_else(|| StreamError::NotReachable(id.clone()))?;
            let res = handle
                .call(
                    RpcCall::DisplayEnsureCaptureTarget(EnsureCaptureTargetParams { target }),
                    Delivery::AtLeastOnce,
                )
                .await
                .map_err(map_call_error)?;
            match res {
                RpcResult::DisplayEnsureCaptureTarget(out) => Ok(out),
                other => Err(StreamError::Internal(format!(
                    "unexpected display.ensure_capture_target result: {other:?}"
                ))),
            }
        })
    }

    fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool> {
        let id = host_id.to_owned();
        Box::pin(async move { self.display.requires_virtual_capture(&id).await })
    }

    fn monitor_device_name(&self, monitor_id: &str) -> BoxFuture<'_, Option<String>> {
        let id = monitor_id.to_owned();
        Box::pin(async move { self.display.local_device_name_for_monitor(&id).await })
    }
}

struct HostStreamSession {
    generation: u64,
    state: LocalStreamState,
    opts: Option<StreamLaunchOpts>,
    endpoint_id: Option<String>,
    addr: Option<IpAddr>,
    pid: Option<u32>,
    process: Option<Arc<TokioMutex<Box<dyn SpawnedProcess>>>>,
    pair_cancel: Option<Arc<tokio::sync::Notify>>,
    exit_task: Option<tokio::task::JoinHandle<()>>,
    place_task: Option<tokio::task::JoinHandle<()>>,
    paused_by_display_owner: Option<String>,
    error: Option<String>,
}

impl Default for HostStreamSession {
    fn default() -> Self {
        Self {
            generation: 0,
            state: LocalStreamState::Idle,
            opts: None,
            endpoint_id: None,
            addr: None,
            pid: None,
            process: None,
            pair_cancel: None,
            exit_task: None,
            place_task: None,
            paused_by_display_owner: None,
            error: None,
        }
    }
}

struct ManagerInner {
    persisted: PersistedMoonlightState,
    sessions: HashMap<String, HostStreamSession>,
    display_owners: HashMap<String, String>,
}

#[derive(Default)]
struct CachedMoonlight {
    probed: bool,
    value: Option<(PathBuf, String)>,
}

/// 串流状态变更回调（参数为发生状态变更的 `host_id`）。
pub type StreamChangeCallback = Arc<dyn Fn(String) + Send + Sync>;

/// 串流编排管理器（每主机独立会话与隔离便携配置）。
pub struct StreamManager {
    moonlight_dir: PathBuf,
    client_name: String,
    remote: Arc<dyn StreamRemoteBackend>,
    runner: Arc<dyn MoonlightProcessBackend>,
    on_change: Option<StreamChangeCallback>,
    gen_counter: AtomicU64,
    moonlight_cache: Arc<TokioMutex<CachedMoonlight>>,
    persist_lock: Arc<TokioMutex<()>>,
    first_pair_lock: TokioMutex<()>,
    owner_events: TokioMutex<()>,
    portable_lock: Arc<TokioMutex<()>>,
    dir_lock: Arc<std::sync::Mutex<Option<std::fs::File>>>,
    shutting_down: Arc<AtomicBool>,
    inner: Arc<TokioMutex<ManagerInner>>,
}

impl StreamManager {
    /// 创建串流编排管理器并加载已持久化的 Moonlight 身份与配对记录。
    pub fn new(
        moonlight_dir: PathBuf,
        client_name: String,
        remote: Arc<dyn StreamRemoteBackend>,
        runner: Arc<dyn MoonlightProcessBackend>,
        on_change: Option<StreamChangeCallback>,
    ) -> Self {
        let persisted = load_persisted_state(&moonlight_dir);
        let dir_lock = Arc::new(std::sync::Mutex::new(try_acquire_managed_dir_lock(
            &moonlight_dir,
        )));
        if dir_lock.lock().expect("managed dir lock").is_some()
            && let Err(err) = cleanup_all_managed_portable_inis(&moonlight_dir)
        {
            tracing::warn!(error = %err, "failed to clean managed Moonlight INIs");
        }
        Self {
            moonlight_dir,
            client_name,
            remote,
            runner,
            on_change,
            gen_counter: AtomicU64::new(1),
            moonlight_cache: Arc::new(TokioMutex::new(CachedMoonlight::default())),
            persist_lock: Arc::new(TokioMutex::new(())),
            first_pair_lock: TokioMutex::new(()),
            owner_events: TokioMutex::new(()),
            portable_lock: Arc::new(TokioMutex::new(())),
            dir_lock,
            shutting_down: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(TokioMutex::new(ManagerInner {
                persisted,
                sessions: HashMap::new(),
                display_owners: HashMap::new(),
            })),
        }
    }

    fn emit_change(&self, host_id: &str) {
        if let Some(ref cb) = self.on_change {
            cb(host_id.to_owned());
        }
    }

    /// 所有便携 INI 写入、子进程启动与清理的共同前置条件。
    fn ensure_dir_lock_and_open(&self) -> Result<(), StreamError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(StreamError::Internal(
                "stream manager is shutting down".into(),
            ));
        }
        if !self
            .dir_lock
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
        {
            return Err(StreamError::Internal(
                "managed Moonlight directory lock is not held".into(),
            ));
        }
        Ok(())
    }

    /// 获取缓存的 Moonlight 版本（首次探测经 `spawn_blocking` 执行，绝不在 Tokio 工作线程同步执行子进程）。
    async fn cached_moonlight_version(&self) -> Option<String> {
        {
            let cache = self.moonlight_cache.lock().await;
            if cache.probed {
                return cache.value.as_ref().map(|(_, v)| v.clone());
            }
        }
        let runner = self.runner.clone();
        let found = tokio::task::spawn_blocking(move || runner.locate_and_version())
            .await
            .ok()
            .flatten();
        let ver = found.as_ref().map(|(_, v)| v.clone());
        let mut cache = self.moonlight_cache.lock().await;
        cache.probed = true;
        cache.value = found;
        ver
    }

    /// 解析 Moonlight 可执行文件与版本（命中缓存直接返回；未命中时经 `spawn_blocking` 探测并更新缓存）。
    async fn resolve_moonlight_exe(&self) -> Option<(PathBuf, String)> {
        {
            let cache = self.moonlight_cache.lock().await;
            if let Some(ref found) = cache.value {
                return Some(found.clone());
            }
        }
        let runner = self.runner.clone();
        let found = tokio::task::spawn_blocking(move || runner.locate_and_version())
            .await
            .ok()
            .flatten();
        let mut cache = self.moonlight_cache.lock().await;
        cache.probed = true;
        cache.value = found.clone();
        found
    }

    async fn prepare_host_dir_async(
        &self,
        host_id: &str,
        client: Option<MoonlightClientIdentity>,
        host_rec: Option<PairedHostRecord>,
        target_ip: IpAddr,
    ) -> Result<PathBuf, StreamError> {
        let dir = self.moonlight_dir.clone();
        let hid = host_id.to_owned();
        tokio::task::spawn_blocking(move || {
            prepare_host_portable_dir(
                &dir,
                &hid,
                client.as_ref(),
                host_rec.as_ref(),
                target_ip,
                DEFAULT_GAMESTREAM_PORT,
            )
        })
        .await
        .map_err(|e| StreamError::Internal(format!("prepare_host_portable_dir join error: {e}")))?
    }

    async fn read_paired_from_ini(
        ini_path: PathBuf,
        need_client_id: bool,
    ) -> Option<(Option<MoonlightClientIdentity>, ParsedIniHost)> {
        tokio::task::spawn_blocking(move || {
            let text = std::fs::read_to_string(&ini_path).ok()?;
            let (client, hosts) = parse_moonlight_ini(&text);
            if need_client_id && client.is_none() {
                return None;
            }
            let host = hosts.into_iter().next()?;
            Some((client, host))
        })
        .await
        .ok()
        .flatten()
    }

    async fn save_persisted_async(
        &self,
        snapshot: PersistedMoonlightState,
    ) -> Result<(), StreamError> {
        let dir = self.moonlight_dir.clone();
        tokio::task::spawn_blocking(move || save_persisted_state(&dir, &snapshot))
            .await
            .map_err(|e| StreamError::Internal(format!("save_persisted_state join error: {e}")))?
    }

    async fn remove_managed_portable_ini_async(
        moonlight_dir: PathBuf,
        host_dir: PathBuf,
    ) -> Result<(), StreamError> {
        tokio::task::spawn_blocking(move || remove_managed_portable_ini(&moonlight_dir, &host_dir))
            .await
            .map_err(|e| {
                StreamError::Internal(format!("remove_managed_portable_ini join error: {e}"))
            })?
    }

    /// 调用方必须已持有 `portable_lock`；本 helper 只核验代次并执行阻塞删除。
    async fn cleanup_portable_ini_if_gen(
        &self,
        host_id: &str,
        generation: u64,
    ) -> Result<(), StreamError> {
        let owns_generation = {
            let guard = self.inner.lock().await;
            guard
                .sessions
                .get(host_id)
                .is_some_and(|s| s.generation == generation)
        };
        if owns_generation {
            Self::remove_managed_portable_ini_async(
                self.moonlight_dir.clone(),
                host_portable_dir(&self.moonlight_dir, host_id),
            )
            .await?;
        }
        Ok(())
    }

    /// 返回指定主机是否已完成托管 Moonlight 配对。
    pub async fn is_paired(&self, host_id: &str) -> bool {
        self.inner
            .lock()
            .await
            .persisted
            .hosts
            .contains_key(host_id)
    }

    /// 返回指定主机当前是否处于活跃串流 / 配对 / 切流态（供 `hosts.remove` 的 `confirm_streaming` 校验）。
    pub async fn is_streaming(&self, host_id: &str) -> bool {
        let guard = self.inner.lock().await;
        guard.sessions.get(host_id).is_some_and(|s| {
            matches!(
                s.state,
                LocalStreamState::Pairing
                    | LocalStreamState::Starting
                    | LocalStreamState::Streaming
                    | LocalStreamState::Failover
            )
        })
    }

    /// 生成指定主机的 [`LocalStreamSummary`]（供 `state_snapshot` / `state_delta` 嵌入 `LocalHostSummary.stream`）。
    pub async fn stream_summary(&self, host_id: &str) -> LocalStreamSummary {
        let moonlight_version = self.cached_moonlight_version().await;
        let guard = self.inner.lock().await;
        if let Some(s) = guard.sessions.get(host_id) {
            LocalStreamSummary {
                state: s.state,
                display_mode: s.opts.as_ref().map(|o| o.display_mode),
                resolution: s.opts.as_ref().and_then(|o| o.resolution.clone()),
                fps: s.opts.as_ref().and_then(|o| o.fps),
                endpoint_id: s.endpoint_id.clone(),
                addr: s.addr.map(|ip| ip.to_string()),
                moonlight_version,
                error: s.error.clone(),
            }
        } else {
            LocalStreamSummary {
                state: LocalStreamState::Idle,
                display_mode: None,
                resolution: None,
                fps: None,
                endpoint_id: None,
                addr: None,
                moonlight_version,
                error: None,
            }
        }
    }

    /// 执行一次性自动配对（`stream.pair`，E5 + 规则 8）。
    pub async fn pair(
        &self,
        params: LocalStreamPairParams,
    ) -> Result<LocalStreamPairResult, StreamError> {
        params
            .validate()
            .map_err(|m| StreamError::InvalidParams(m.to_owned()))?;
        self.ensure_dir_lock_and_open()?;
        let host_id = params.host_id.clone();
        let timeout_s = params.effective_timeout_s();

        if !self.remote.host_exists(&host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' not found"
            )));
        }
        let (exe, _ver) = self
            .resolve_moonlight_exe()
            .await
            .ok_or_else(|| StreamError::NotSupported("Moonlight.exe not found".into()))?;

        if self
            .inner
            .lock()
            .await
            .sessions
            .get(&host_id)
            .is_some_and(|s| s.state == LocalStreamState::Pairing)
        {
            return Err(StreamError::Remote {
                code: ErrorCode::PairBusy,
                message: format!("pairing already in progress for '{host_id}'"),
            });
        }

        let needs_client = { self.inner.lock().await.persisted.client.is_none() };
        let _first_pair_guard = if needs_client {
            Some(self.first_pair_lock.lock().await)
        } else {
            None
        };
        if !self.remote.host_exists(&host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' not found"
            )));
        }

        let portable_guard = self.portable_lock.lock().await;
        self.ensure_dir_lock_and_open()?;
        if !self.remote.host_exists(&host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' not found"
            )));
        }
        // 排队期间 Active 端点可能已切换；必须拿锁后重新读取，绝不使用入队前地址。
        let (endpoint_id, active_addr) = self
            .remote
            .active_endpoint(&host_id)
            .await
            .ok_or_else(|| StreamError::NotReachable(host_id.clone()))?;
        let target_ip = active_addr.ip();

        let pair_gen = self.gen_counter.fetch_add(1, Ordering::Relaxed);
        let pair_cancel = Arc::new(tokio::sync::Notify::new());
        let existing_client = {
            let mut guard = self.inner.lock().await;
            let sess = guard.sessions.entry(host_id.clone()).or_default();
            if sess.state == LocalStreamState::Pairing {
                return Err(StreamError::Remote {
                    code: ErrorCode::PairBusy,
                    message: format!("pairing already in progress for '{host_id}'"),
                });
            }
            if matches!(
                sess.state,
                LocalStreamState::Starting
                    | LocalStreamState::Streaming
                    | LocalStreamState::Failover
                    | LocalStreamState::Stopping
            ) || sess.process.is_some()
            {
                return Err(StreamError::InvalidParams(
                    "host is currently streaming; stop stream before pairing".into(),
                ));
            }
            sess.generation = pair_gen;
            sess.state = LocalStreamState::Pairing;
            sess.pid = None;
            sess.process = None;
            sess.pair_cancel = Some(pair_cancel.clone());
            sess.paused_by_display_owner = None;
            sess.error = None;
            guard.persisted.client.clone()
        };
        self.emit_change(&host_id);

        let result: Result<LocalStreamPairResult, StreamError> = async {
            let host_cwd = match self
                .prepare_host_dir_async(&host_id, existing_client.clone(), None, target_ip)
                .await
            {
                Ok(dir) => dir,
                Err(err) => {
                    self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                        .await;
                    let _ = self.cleanup_portable_ini_if_gen(&host_id, pair_gen).await;
                    return Err(err);
                }
            };

            if !self.is_pairing_gen_valid(&host_id, pair_gen).await
                || !self.remote.host_exists(&host_id).await
            {
                let msg = format!("pairing cancelled or host '{host_id}' removed");
                self.clear_pair_tracking_if_gen(&host_id, pair_gen).await;
                self.mark_error_if_gen(&host_id, pair_gen, msg.clone())
                    .await;
                return Err(StreamError::Internal(msg));
            }

            // 规则 8：PIN 仅封装在 PairPin 中，绝不写入日志或错误文本。
            if let Err(err) = self.ensure_dir_lock_and_open() {
                self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                    .await;
                let _ = self.cleanup_portable_ini_if_gen(&host_id, pair_gen).await;
                return Err(err);
            }
            let pin = generate_random_pin();
            let pair_proc = match self.runner.spawn_pair(&exe, &host_cwd, target_ip, &pin) {
                Ok(p) => p,
                Err(err) => {
                    self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                        .await;
                    return Err(err);
                }
            };
            let pair_pid = pair_proc.pid();
            let pair_proc_arc = Arc::new(TokioMutex::new(pair_proc));
            let registered = {
                let mut guard = self.inner.lock().await;
                if let Some(sess) = guard.sessions.get_mut(&host_id)
                    && sess.generation == pair_gen
                    && sess.state == LocalStreamState::Pairing
                {
                    sess.pid = Some(pair_pid);
                    sess.process = Some(pair_proc_arc.clone());
                    true
                } else {
                    false
                }
            };
            if !registered {
                let mut p = pair_proc_arc.lock().await;
                let _ = p.kill_by_pid().await;
                drop(portable_guard);
                return Err(StreamError::Internal(format!(
                    "pairing cancelled for host '{host_id}'"
                )));
            }
            drop(portable_guard);

            tracing::info!(
                host_id = %host_id,
                endpoint_id = %endpoint_id,
                pid = pair_pid,
                timeout_s = timeout_s,
                "starting automated Sunshine/Moonlight pairing"
            );

            let cancel_notified = pair_cancel.notified();
            tokio::pin!(cancel_notified);
            cancel_notified.as_mut().enable();
            if !self.is_pairing_gen_valid(&host_id, pair_gen).await {
                let _ = self.remote.pair_cancel(&host_id).await;
                self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen)
                    .await;
                return Err(StreamError::Internal(format!(
                    "pairing cancelled for host '{host_id}'"
                )));
            }

            let rpc_budget = Duration::from_secs(u64::from(timeout_s) + 15);
            let rpc_outcome = tokio::select! {
                biased;
                _ = &mut cancel_notified => {
                    let _ = self.remote.pair_cancel(&host_id).await;
                    self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen).await;
                    return Err(StreamError::Internal(format!(
                        "pairing cancelled for host '{host_id}'"
                    )));
                }
                pair_rpc_res = tokio::time::timeout(
                    rpc_budget,
                    self.remote
                        .pair_begin(&host_id, pin, self.client_name.clone(), timeout_s),
                ) => match pair_rpc_res {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(StreamError::Timeout(format!(
                        "stream.pair timed out after {timeout_s}s"
                    ))),
                }
            };

            if let Err(err) = rpc_outcome {
                let _ = self.remote.pair_cancel(&host_id).await;
                self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen)
                    .await;
                self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                    .await;
                return Err(err);
            }

            // 若在 pair_begin 期间已被 stop_local_only 取消或主机被移除，立即清理并不等待 INI 落盘。
            let still_pairing_after_rpc = self.is_pairing_gen_valid(&host_id, pair_gen).await;
            if !still_pairing_after_rpc || !self.remote.host_exists(&host_id).await {
                let msg = format!("pairing cancelled or host '{host_id}' removed");
                let _ = self.remote.pair_cancel(&host_id).await;
                self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen)
                    .await;
                self.mark_error_if_gen(&host_id, pair_gen, msg.clone())
                    .await;
                return Err(StreamError::Internal(msg));
            }

            // 实测（E5 / ROG↔130）：moonlight-qt 6.2.0 的 `pair` 在 Sunshine 接受 PIN 并把
            // 客户端证书与 `srvcert` 写回便携 `Moonlight.ini` 后，会停留在主 GUI 窗口而不自动退出。
            // 因此在有界窗口内同时等待：① 进程正常退出；② 便携 `Moonlight.ini` 落盘有效配对记录，
            // 一旦落盘即按精确 PID 结束该 GUI 进程并持久化到 DPAPI。
            let ini_path = host_cwd
                .join("Moonlight Game Streaming Project")
                .join("Moonlight.ini");
            let need_client_id = existing_client.is_none();
            let deadline = tokio::time::Instant::now() + PAIR_EXIT_WAIT_TIMEOUT;

            let mut pair_result: Option<(Option<MoonlightClientIdentity>, ParsedIniHost)> = None;
            let mut proc_exited = false;
            let mut cancelled_during_wait = false;
            loop {
                if !self.is_pairing_gen_valid(&host_id, pair_gen).await {
                    cancelled_during_wait = true;
                    break;
                }
                if let Some(found) = Self::read_paired_from_ini(ini_path.clone(), need_client_id).await
                {
                    pair_result = Some(found);
                    break;
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                let step = (deadline - now).min(Duration::from_millis(150));
                tokio::select! {
                    biased;
                    _ = &mut cancel_notified => {
                        cancelled_during_wait = true;
                        break;
                    }
                    exit_res = async { pair_proc_arc.lock().await.wait_exit().await } => {
                        proc_exited = true;
                        match exit_res {
                            Ok(0) => {
                                pair_result = Self::read_paired_from_ini(ini_path.clone(), need_client_id).await;
                                break;
                            }
                            Ok(code) => {
                                self.clear_pair_tracking_if_gen(&host_id, pair_gen).await;
                                let err = StreamError::Internal(format!(
                                    "moonlight pair exited with non-zero code {code}"
                                ));
                                self.mark_error_if_gen(&host_id, pair_gen, err.to_string()).await;
                                return Err(err);
                            }
                            Err(err) => {
                                self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen).await;
                                self.mark_error_if_gen(&host_id, pair_gen, err.to_string()).await;
                                return Err(err);
                            }
                        }
                    }
                    _ = tokio::time::sleep(step) => {}
                }
            }

            if proc_exited {
                self.clear_pair_tracking_if_gen(&host_id, pair_gen).await;
            } else {
                self.kill_and_clear_pair_proc_if_gen(&host_id, pair_gen)
                    .await;
            }

            if cancelled_during_wait {
                let _ = self.remote.pair_cancel(&host_id).await;
                return Err(StreamError::Internal(format!(
                    "pairing cancelled for host '{host_id}'"
                )));
            }

            let Some((parsed_client, parsed_host)) = pair_result else {
                let err = StreamError::Timeout(
                    "moonlight pair did not persist paired host certificate after Sunshine accepted PIN"
                        .into(),
                );
                self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                    .await;
                return Err(err);
            };
            if let (Some(returned), Some(expected)) = (&parsed_client, &existing_client)
                && returned != expected
            {
                let err =
                    StreamError::Internal("moonlight pair returned a different client identity".into());
                self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                    .await;
                return Err(err);
            }

            let record = PairedHostRecord {
                host_id: host_id.clone(),
                hostname: if parsed_host.hostname.is_empty() {
                    host_id.clone()
                } else {
                    parsed_host.hostname
                },
                uuid: parsed_host.uuid,
                mac: parsed_host.mac,
                srvcert: parsed_host.srvcert,
                nvidiasw: parsed_host.nvidiasw,
                client_name: self.client_name.clone(),
            };

            // 持久化前串行加锁并二次核验代次未被取消且主机仍存在。
            // 同时持 portable_lock，确保 shutdown 要么等本次状态落盘后清理，要么先拒绝本次写入。
            let _persist_portable_guard = self.portable_lock.lock().await;
            self.ensure_dir_lock_and_open()?;
            let _persist_guard = self.persist_lock.lock().await;
            self.ensure_dir_lock_and_open()?;
            let host_still_exists = self.remote.host_exists(&host_id).await;
            let next_persisted = {
                let guard = self.inner.lock().await;
                let gen_valid = guard
                    .sessions
                    .get(&host_id)
                    .is_some_and(|s| s.generation == pair_gen && s.state == LocalStreamState::Pairing);
                if !host_still_exists || !gen_valid {
                    None
                } else {
                    let mut next = guard.persisted.clone();
                    if next.client.is_none()
                        && let Some(c) = parsed_client
                    {
                        next.client = Some(c);
                    }
                    next.hosts.insert(host_id.clone(), record);
                    Some(next)
                }
            };

            let Some(next_persisted) = next_persisted else {
                drop(_persist_guard);
                let msg = format!("pairing cancelled or host '{host_id}' removed before persisting");
                let _ = self.remote.pair_cancel(&host_id).await;
                self.mark_error_if_gen(&host_id, pair_gen, msg.clone())
                    .await;
                return Err(StreamError::Internal(msg));
            };

            if let Err(err) = self.save_persisted_async(next_persisted.clone()).await {
                drop(_persist_guard);
                self.mark_error_if_gen(&host_id, pair_gen, err.to_string())
                    .await;
                return Err(err);
            }

            let host_still_exists_after_save = self.remote.host_exists(&host_id).await;
            let rollback_snapshot = {
                let mut guard = self.inner.lock().await;
                let gen_valid = guard
                    .sessions
                    .get(&host_id)
                    .is_some_and(|s| s.generation == pair_gen && s.state == LocalStreamState::Pairing);
                if !host_still_exists_after_save || !gen_valid {
                    Some(guard.persisted.clone())
                } else {
                    guard.persisted = next_persisted;
                    let sess = guard.sessions.entry(host_id.clone()).or_default();
                    sess.state = LocalStreamState::Idle;
                    sess.pid = None;
                    sess.process = None;
                    sess.pair_cancel = None;
                    sess.error = None;
                    None
                }
            };
            if let Some(prev_snapshot) = rollback_snapshot {
                let _ = self.save_persisted_async(prev_snapshot).await;
                drop(_persist_guard);
                let msg = format!("pairing cancelled or host '{host_id}' removed during persist");
                let _ = self.remote.pair_cancel(&host_id).await;
                self.mark_error_if_gen(&host_id, pair_gen, msg.clone())
                    .await;
                return Err(StreamError::Internal(msg));
            }
            drop(_persist_guard);
            drop(_persist_portable_guard);

            Ok(LocalStreamPairResult {
                paired: true,
                host_id: host_id.clone(),
                endpoint_id,
                client_name: self.client_name.clone(),
            })
        }
        .await;

        if self
            .dir_lock
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
        {
            let _portable_guard = self.portable_lock.lock().await;
            // shutdown 会在 portable_lock 内释放目录锁；取得锁后必须再次确认仍属本实例。
            if self
                .dir_lock
                .lock()
                .map(|guard| guard.is_some())
                .unwrap_or(false)
                && let Err(err) = self.cleanup_portable_ini_if_gen(&host_id, pair_gen).await
            {
                tracing::warn!(host_id = %host_id, error = %err, "failed to clean portable Moonlight.ini after pairing");
            }
        }
        if result.is_ok() {
            self.emit_change(&host_id);
        }
        result
    }

    /// 启动独立顶层窗口串流（`stream.start`，E4 + E6 + D1）。
    pub async fn start(
        &self,
        params: LocalStreamStartParams,
    ) -> Result<LocalStreamStartResult, StreamError> {
        let host_id = params.host_id.trim().to_owned();
        if host_id.is_empty() {
            return Err(StreamError::InvalidParams(
                "host_id must not be empty".into(),
            ));
        }
        self.ensure_dir_lock_and_open()?;
        if !self.remote.host_exists(&host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' not found"
            )));
        }

        let display_mode = match params.display_mode {
            Some(LocalStreamDisplayMode::Borderless) => LocalStreamDisplayMode::Borderless,
            Some(LocalStreamDisplayMode::Windowed) | None => LocalStreamDisplayMode::Windowed,
            Some(LocalStreamDisplayMode::Unknown) => {
                return Err(StreamError::InvalidParams(
                    "invalid display_mode (expected windowed|borderless)".into(),
                ));
            }
        };

        let defaults = self.remote.stream_defaults(&host_id).await;
        let absolute_mouse = params
            .absolute_mouse
            .or(defaults.absolute_mouse)
            .unwrap_or(true);
        let opts = StreamLaunchOpts {
            display_mode,
            resolution: params.resolution,
            fps: params.fps,
            bitrate_kbps: params.bitrate_kbps,
            absolute_mouse,
            monitor_id: params.monitor_id,
        }
        .with_host_defaults(defaults);

        {
            let guard = self.inner.lock().await;
            if guard
                .sessions
                .get(&host_id)
                .is_some_and(|s| s.state == LocalStreamState::Pairing)
            {
                return Err(StreamError::Remote {
                    code: ErrorCode::PairBusy,
                    message: format!("pairing already in progress for '{host_id}'"),
                });
            }
        }

        if !self.is_paired(&host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' is not paired with Sunshine yet; run stream.pair first"
            )));
        }

        let (endpoint_id, active_addr) = self
            .remote
            .active_endpoint(&host_id)
            .await
            .ok_or_else(|| StreamError::NotReachable(host_id.clone()))?;

        // 1. D1 采集目标确认（Mac 默认物理屏，仅 hpd_on_switch_away == dropped 时用虚拟屏）。
        if self.remote.host_os(&host_id).await == Some(LocalOs::Macos) {
            let target = if self.remote.requires_virtual_capture(&host_id).await {
                CaptureTarget::Virtual
            } else {
                CaptureTarget::Physical
            };
            match self.remote.ensure_capture_target(&host_id, target).await {
                Ok(_) => {}
                Err(StreamError::Remote {
                    code: ErrorCode::NotSupported,
                    ..
                }) => {
                    tracing::debug!(
                        host_id = %host_id,
                        "display.ensure_capture_target not supported; continuing with host default"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        host_id = %host_id,
                        error = %err,
                        "display.ensure_capture_target failed; continuing with stream launch"
                    );
                }
            }
        }

        self.launch_on_endpoint(&host_id, endpoint_id, active_addr.ip(), opts, false, None)
            .await
    }

    /// 停止本地串流；仅当 `end_remote_session == Some(true)` 时才显式调用远端 `sunshine.end_session`。
    pub async fn stop(
        &self,
        params: LocalStreamStopParams,
    ) -> Result<LocalStreamStopResult, StreamError> {
        let host_id = params.host_id.trim().to_owned();
        if host_id.is_empty() {
            return Err(StreamError::InvalidParams(
                "host_id must not be empty".into(),
            ));
        }
        self.ensure_dir_lock_and_open()?;
        let stopped = self.stop_local_only(&host_id, None, None).await;
        let end_remote = params.end_remote_session.unwrap_or(false);
        let remote_ended = if end_remote {
            self.remote.end_session(&host_id).await?;
            true
        } else {
            false
        };
        Ok(LocalStreamStopResult {
            host_id,
            stopped,
            remote_ended,
        })
    }

    /// 信道 Active 端点变更联动（E4 `/resume` 切流：按精确 PID 结束旧 moonlight，重写 INI 到新 IP 后重启；严禁调用 `end_session`）。
    pub async fn on_active_endpoint_changed(
        &self,
        host_id: &str,
        new_endpoint_id: String,
        new_addr: SocketAddr,
    ) {
        if let Err(err) = self.ensure_dir_lock_and_open() {
            tracing::debug!(host_id = %host_id, error = %err, "ignoring endpoint change while stream manager is unavailable");
            return;
        }
        let new_ip = new_addr.ip();
        let (failover_gen, saved_opts) = {
            let mut guard = self.inner.lock().await;
            let Some(sess) = guard.sessions.get_mut(host_id) else {
                return;
            };
            if !matches!(
                sess.state,
                LocalStreamState::Starting
                    | LocalStreamState::Streaming
                    | LocalStreamState::Failover
            ) {
                return;
            }
            if sess.addr == Some(new_ip) && sess.endpoint_id.as_deref() == Some(&new_endpoint_id) {
                return;
            }
            sess.state = LocalStreamState::Failover;
            (sess.generation, sess.opts.clone())
        };
        self.emit_change(host_id);

        let Some(opts) = saved_opts else {
            self.mark_error_if_gen(
                host_id,
                failover_gen,
                "cannot failover stream: missing previous launch options".into(),
            )
            .await;
            return;
        };
        tracing::info!(
            host_id = %host_id,
            new_endpoint_id = %new_endpoint_id,
            new_ip = %new_ip,
            "active endpoint changed during stream; performing /resume failover without end_session"
        );
        if let Err(err) = self
            .launch_on_endpoint(
                host_id,
                new_endpoint_id,
                new_ip,
                opts,
                true,
                Some(failover_gen),
            )
            .await
        {
            tracing::warn!(host_id = %host_id, error = %err, "stream failover relaunch failed");
            // 仅当会话代次未变更且仍停在 Failover（如 exe 缺失或未配对）时才标 Error，
            // 若已被并发 stop/remove 推高代次，绝不覆写 Idle。
            let still_failover = {
                let guard = self.inner.lock().await;
                guard.sessions.get(host_id).is_some_and(|s| {
                    s.generation == failover_gen && s.state == LocalStreamState::Failover
                })
            };
            if still_failover {
                self.mark_error_if_gen(host_id, failover_gen, err.to_string())
                    .await;
            }
        }
    }

    /// D1 显示器视频源 owner 联动处理：按 `edid_hash` 记忆最近一次可信 owner。
    /// `None` 表示读回不确定，只保留上一状态，不触发暂停或恢复。
    pub async fn on_display_owner_changed(
        &self,
        edid_hash: &str,
        new_owner_config_host_id: Option<&str>,
    ) {
        let Some(owner) = new_owner_config_host_id else {
            return;
        };
        let _owner_events_guard = self.owner_events.lock().await;
        let owner_changed = {
            let mut guard = self.inner.lock().await;
            if guard
                .display_owners
                .get(edid_hash)
                .is_some_and(|old| old == owner)
            {
                false
            } else {
                guard
                    .display_owners
                    .insert(edid_hash.to_owned(), owner.to_owned());
                true
            }
        };
        if !owner_changed {
            return;
        }

        if owner == crate::display::MASTER_HOST_ID {
            let to_resume: Vec<(String, u64, StreamLaunchOpts)> = {
                let mut guard = self.inner.lock().await;
                let mut list = Vec::new();
                for (hid, sess) in guard.sessions.iter_mut() {
                    if sess.paused_by_display_owner.as_deref() == Some(edid_hash) {
                        sess.paused_by_display_owner = None;
                        if let Some(opts) = sess.opts.clone() {
                            list.push((hid.clone(), sess.generation, opts));
                        }
                    }
                }
                list
            };
            for (hid, resume_gen, opts) in to_resume {
                if let Some((ep_id, addr)) = self.remote.active_endpoint(&hid).await {
                    tracing::info!(
                        host_id = %hid,
                        endpoint_id = %ep_id,
                        "display owner returned to master-windows; resuming stream via /resume"
                    );
                    let _ = self
                        .launch_on_endpoint(&hid, ep_id, addr.ip(), opts, false, Some(resume_gen))
                        .await;
                }
            }
        } else {
            let pause_gen = {
                let guard = self.inner.lock().await;
                guard.sessions.get(owner).and_then(|s| {
                    matches!(
                        s.state,
                        LocalStreamState::Starting
                            | LocalStreamState::Streaming
                            | LocalStreamState::Failover
                    )
                    .then_some(s.generation)
                })
            };
            if let Some(generation) = pause_gen {
                tracing::info!(
                    host_id = %owner,
                    edid_hash = %edid_hash,
                    "display owner switched to remote host; stopping local moonlight without end_session (D1)"
                );
                let _ = self
                    .stop_local_only(owner, Some(edid_hash), Some(generation))
                    .await;
            }
        }
    }

    /// 优雅停止全部已启动的本地 moonlight-qt 子进程（仅按精确 PID）。
    pub async fn shutdown(&self) {
        // 先关闭所有新配对/启动/切流入口，再排空已进入 portable_lock 的写入临界区。
        self.shutting_down.store(true, Ordering::SeqCst);
        drop(self.portable_lock.lock().await);

        // 排空后重新枚举，直到所有既有会话均已收束；不能使用关停前的会话快照。
        loop {
            let host_ids: Vec<String> =
                { self.inner.lock().await.sessions.keys().cloned().collect() };
            if host_ids.is_empty() {
                break;
            }
            for hid in host_ids {
                let _ = self.stop_local_only_for_shutdown(&hid, None, None).await;
            }
            let has_active_session = self.inner.lock().await.sessions.values().any(|session| {
                session.process.is_some()
                    || matches!(
                        session.state,
                        LocalStreamState::Pairing
                            | LocalStreamState::Starting
                            | LocalStreamState::Streaming
                            | LocalStreamState::Failover
                    )
            });
            if !has_active_session {
                break;
            }
        }

        let _portable_guard = self.portable_lock.lock().await;
        let has_active_session = self.inner.lock().await.sessions.values().any(|session| {
            session.process.is_some()
                || matches!(
                    session.state,
                    LocalStreamState::Pairing
                        | LocalStreamState::Starting
                        | LocalStreamState::Streaming
                        | LocalStreamState::Failover
                )
        });
        let owns_dir_lock = self.dir_lock.lock().expect("managed dir lock").is_some();
        if has_active_session || !owns_dir_lock {
            return;
        }
        let moonlight_dir = self.moonlight_dir.clone();
        match tokio::task::spawn_blocking(move || cleanup_all_managed_portable_inis(&moonlight_dir))
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "failed to clean managed Moonlight INIs at shutdown");
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to join managed Moonlight INI cleanup at shutdown");
            }
        }
        // 清理必须在 portable_lock 与目录锁都仍持有时完成，之后才允许下一实例接管。
        *self.dir_lock.lock().expect("managed dir lock") = None;
    }

    async fn launch_on_endpoint(
        &self,
        host_id: &str,
        endpoint_id: String,
        target_ip: IpAddr,
        opts: StreamLaunchOpts,
        is_failover: bool,
        expected_gen: Option<u64>,
    ) -> Result<LocalStreamStartResult, StreamError> {
        self.ensure_dir_lock_and_open()?;
        let (exe, _ver) = self
            .resolve_moonlight_exe()
            .await
            .ok_or_else(|| StreamError::NotSupported("Moonlight.exe not found".into()))?;

        // 在 spawn_stream 之前先解析目标显示器设备名，避免子进程已启动后 await 产生竞态窗口。
        let target_device_name = match opts.monitor_id.as_deref() {
            Some(mon_id) => self.remote.monitor_device_name(mon_id).await,
            None => None,
        };

        if !self.remote.host_exists(host_id).await {
            return Err(StreamError::InvalidParams(format!(
                "host '{host_id}' not found"
            )));
        }

        let portable_guard = self.portable_lock.lock().await;
        self.ensure_dir_lock_and_open()?;
        let generation = self.gen_counter.fetch_add(1, Ordering::Relaxed);
        let (client_id, host_rec, old_proc, old_exit, old_place) = {
            let mut guard = self.inner.lock().await;
            let host_rec = guard.persisted.hosts.get(host_id).cloned().ok_or_else(|| {
                StreamError::InvalidParams(format!(
                    "host '{host_id}' is not paired with Sunshine yet; run stream.pair first"
                ))
            })?;
            let client_id = guard.persisted.client.clone();
            let sess = guard.sessions.entry(host_id.to_owned()).or_default();
            if expected_gen.is_some_and(|g| sess.generation != g) {
                return Err(StreamError::Internal(format!(
                    "stream launch for '{host_id}' aborted: session generation changed"
                )));
            }
            if sess.state == LocalStreamState::Pairing {
                return Err(StreamError::Remote {
                    code: ErrorCode::PairBusy,
                    message: format!("pairing already in progress for '{host_id}'"),
                });
            }
            sess.generation = generation;
            sess.state = if is_failover {
                LocalStreamState::Failover
            } else {
                LocalStreamState::Starting
            };
            sess.error = None;
            sess.opts = Some(opts.clone());
            sess.paused_by_display_owner = None;
            let old_proc = sess.process.take();
            let old_exit = sess.exit_task.take();
            let old_place = sess.place_task.take();
            (client_id, host_rec, old_proc, old_exit, old_place)
        };
        self.emit_change(host_id);

        if let Some(t) = old_place {
            t.abort();
        }
        if let Some(t) = old_exit {
            t.abort();
        }
        if let Some(proc_arc) = old_proc {
            let mut p = proc_arc.lock().await;
            let _ = p.kill_by_pid().await;
        }

        // 重写单主机便携 INI（mdns=false, localaddress = manualaddress = target_ip），经 spawn_blocking 卸载磁盘 I/O。
        let host_cwd = match self
            .prepare_host_dir_async(host_id, client_id, Some(host_rec), target_ip)
            .await
        {
            Ok(dir) => dir,
            Err(err) => {
                self.mark_error_if_gen(host_id, generation, err.to_string())
                    .await;
                let _ = self.cleanup_portable_ini_if_gen(host_id, generation).await;
                return Err(err);
            }
        };

        // 准备期间若被 stop/remove 或另一启动取代，绝不复活进程。
        if let Err(err) = self.ensure_dir_lock_and_open() {
            self.mark_error_if_gen(host_id, generation, err.to_string())
                .await;
            let _ = self.cleanup_portable_ini_if_gen(host_id, generation).await;
            return Err(err);
        }
        let still_valid_before_spawn = self.remote.host_exists(host_id).await
            && self
                .inner
                .lock()
                .await
                .sessions
                .get(host_id)
                .is_some_and(|s| s.generation == generation);
        if !still_valid_before_spawn {
            let msg = format!(
                "stream launch for '{host_id}' was superseded or host removed before spawn"
            );
            self.mark_error_if_gen(host_id, generation, msg.clone())
                .await;
            let _ = self.cleanup_portable_ini_if_gen(host_id, generation).await;
            return Err(StreamError::Internal(msg));
        }

        let proc_box = match self.runner.spawn_stream(&exe, &host_cwd, target_ip, &opts) {
            Ok(p) => p,
            Err(err) => {
                self.mark_error_if_gen(host_id, generation, err.to_string())
                    .await;
                let _ = self.cleanup_portable_ini_if_gen(host_id, generation).await;
                return Err(err);
            }
        };
        let pid = proc_box.pid();
        let proc_arc = Arc::new(TokioMutex::new(proc_box));

        // 必须在 spawn exit_task / place_task 之前先提交 generation/Streaming/pid/process 状态，
        // 避免快退子进程早于状态提交执行 exit_task 导致永远停留在 Streaming，或并发 stop 漏杀子进程。
        let committed = {
            let mut guard = self.inner.lock().await;
            let sess = guard.sessions.entry(host_id.to_owned()).or_default();
            if sess.generation != generation {
                false
            } else {
                sess.state = LocalStreamState::Streaming;
                sess.opts = Some(opts.clone());
                sess.endpoint_id = Some(endpoint_id.clone());
                sess.addr = Some(target_ip);
                sess.pid = Some(pid);
                sess.process = Some(proc_arc.clone());
                sess.error = None;
                true
            }
        };
        if !committed {
            let mut p = proc_arc.lock().await;
            let _ = p.kill_by_pid().await;
            return Err(StreamError::Internal(format!(
                "stream launch for '{host_id}' was superseded before commit"
            )));
        }
        self.emit_change(host_id);

        // 零轮询退出监视：仅阻塞等待该子进程句柄退出。
        let exit_inner = self.inner.clone();
        let exit_portable = self.portable_lock.clone();
        let exit_dir_lock = self.dir_lock.clone();
        let exit_shutting_down = self.shutting_down.clone();
        let exit_moonlight_dir = self.moonlight_dir.clone();
        let exit_host_dir = host_portable_dir(&self.moonlight_dir, host_id);
        let exit_proc = proc_arc.clone();
        let exit_host_id = host_id.to_owned();
        let exit_cb = self.on_change.clone();
        let exit_task = tokio::spawn(async move {
            let _ = exit_proc.lock().await.wait_exit().await;
            let _portable_guard = exit_portable.lock().await;
            let valid_exit = {
                let mut guard = exit_inner.lock().await;
                if let Some(sess) = guard.sessions.get_mut(&exit_host_id)
                    && sess.generation == generation
                    && sess.state == LocalStreamState::Streaming
                {
                    sess.pid = None;
                    sess.process = None;
                    sess.place_task = None;
                    true
                } else {
                    false
                }
            };
            if !valid_exit {
                return;
            }
            // shutdown 先标记关停再等待 portable_lock；若锁已释放，绝不能再碰目录。
            if exit_shutting_down.load(Ordering::SeqCst)
                || !exit_dir_lock
                    .lock()
                    .map(|guard| guard.is_some())
                    .unwrap_or(false)
            {
                return;
            }
            let moonlight_dir = exit_moonlight_dir.clone();
            let host_dir = exit_host_dir.clone();
            let cleaned = tokio::task::spawn_blocking(move || {
                remove_managed_portable_ini(&moonlight_dir, &host_dir)
            })
            .await
            .unwrap_or_else(|e| {
                Err(StreamError::Internal(format!(
                    "remove_managed_portable_ini join error: {e}"
                )))
            });
            if let Err(err) = cleaned {
                tracing::warn!(host_id = %exit_host_id, error = %err, "failed to clean portable Moonlight.ini after stream exit");
            }
            let mut changed = false;
            {
                let mut guard = exit_inner.lock().await;
                if let Some(sess) = guard.sessions.get_mut(&exit_host_id)
                    && sess.generation == generation
                    && sess.state == LocalStreamState::Streaming
                {
                    sess.state = LocalStreamState::Idle;
                    changed = true;
                }
            }
            if changed && let Some(cb) = exit_cb {
                cb(exit_host_id);
            }
        });

        // 若指定了 monitor_id，执行有界一次性 SetWindowPos 放置（零跨进程 owner/parent，经 spawn_blocking 执行 Win32 调用）。
        let place_task = if let Some(device_name) = target_device_name {
            let runner = self.runner.clone();
            let borderless = opts.display_mode == LocalStreamDisplayMode::Borderless;
            let inner = self.inner.clone();
            let hid = host_id.to_owned();
            Some(tokio::spawn(async move {
                for _ in 0..WINDOW_PLACE_MAX_ATTEMPTS {
                    let still_same = {
                        let guard = inner.lock().await;
                        guard
                            .sessions
                            .get(&hid)
                            .is_some_and(|s| s.generation == generation && s.pid == Some(pid))
                    };
                    if !still_same {
                        break;
                    }
                    let runner_clone = runner.clone();
                    let dev_clone = device_name.clone();
                    let placed = tokio::task::spawn_blocking(move || {
                        runner_clone.place_window(pid, &dev_clone, borderless)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("place_window join error: {e}")));
                    match placed {
                        Ok(true) => break,
                        Ok(false) => tokio::time::sleep(WINDOW_PLACE_POLL_INTERVAL).await,
                        Err(_) => break,
                    }
                }
            }))
        } else {
            None
        };

        // 写回任务句柄；若 generation 在此间隙已被 stop/relaunch 推进，立即中止刚生成的任务。
        let mut abort_exit = None;
        let mut abort_place = None;
        {
            let mut guard = self.inner.lock().await;
            if let Some(sess) = guard.sessions.get_mut(host_id)
                && sess.generation == generation
            {
                sess.exit_task = Some(exit_task);
                sess.place_task = place_task;
            } else {
                abort_exit = Some(exit_task);
                abort_place = place_task;
            }
        }
        if let Some(t) = abort_place {
            t.abort();
        }
        if let Some(t) = abort_exit {
            t.abort();
        }
        drop(portable_guard);

        Ok(LocalStreamStartResult {
            host_id: host_id.to_owned(),
            state: LocalStreamState::Streaming,
            endpoint_id,
            addr: target_ip.to_string(),
            display_mode: opts.display_mode,
            pid: Some(pid),
        })
    }

    async fn stop_local_only(
        &self,
        host_id: &str,
        paused_by_owner: Option<&str>,
        expected_gen: Option<u64>,
    ) -> bool {
        let _portable_guard = self.portable_lock.lock().await;
        if self.ensure_dir_lock_and_open().is_err() {
            return false;
        }
        self.stop_local_only_locked(host_id, paused_by_owner, expected_gen)
            .await
    }

    /// shutdown 已先标记关停；此变体只用于在仍持有目录锁时收束既有会话。
    async fn stop_local_only_for_shutdown(
        &self,
        host_id: &str,
        paused_by_owner: Option<&str>,
        expected_gen: Option<u64>,
    ) -> bool {
        let _portable_guard = self.portable_lock.lock().await;
        self.stop_local_only_locked(host_id, paused_by_owner, expected_gen)
            .await
    }

    /// 调用方必须持有 `portable_lock`；关停变体还必须仍持有目录锁。
    async fn stop_local_only_locked(
        &self,
        host_id: &str,
        paused_by_owner: Option<&str>,
        expected_gen: Option<u64>,
    ) -> bool {
        let (proc_opt, pair_cancel_opt, exit_opt, place_opt, was_active, stop_gen) = {
            let mut guard = self.inner.lock().await;
            let Some(sess) = guard.sessions.get_mut(host_id) else {
                return false;
            };
            if expected_gen.is_some_and(|g| sess.generation != g) {
                return false;
            }
            if paused_by_owner.is_some()
                && !matches!(
                    sess.state,
                    LocalStreamState::Starting
                        | LocalStreamState::Streaming
                        | LocalStreamState::Failover
                )
            {
                return false;
            }
            let was_active = sess.process.is_some()
                || matches!(
                    sess.state,
                    LocalStreamState::Pairing
                        | LocalStreamState::Starting
                        | LocalStreamState::Streaming
                        | LocalStreamState::Failover
                );
            let stop_gen = self.gen_counter.fetch_add(1, Ordering::Relaxed);
            sess.generation = stop_gen;
            sess.state = LocalStreamState::Idle;
            sess.pid = None;
            sess.paused_by_display_owner = paused_by_owner.map(str::to_owned);
            sess.error = None;
            (
                sess.process.take(),
                sess.pair_cancel.take(),
                sess.exit_task.take(),
                sess.place_task.take(),
                was_active,
                stop_gen,
            )
        };
        if let Some(cancel) = pair_cancel_opt {
            cancel.notify_waiters();
        }
        if let Some(t) = place_opt {
            t.abort();
        }
        if let Some(t) = exit_opt {
            t.abort();
        }
        if let Some(proc_arc) = proc_opt {
            let mut p = proc_arc.lock().await;
            let _ = p.kill_by_pid().await;
        }
        if let Err(err) = self.cleanup_portable_ini_if_gen(host_id, stop_gen).await {
            tracing::warn!(host_id = %host_id, error = %err, "failed to clean portable Moonlight.ini");
        }
        if was_active {
            self.emit_change(host_id);
        }
        was_active
    }

    async fn clear_pair_tracking_if_gen(&self, host_id: &str, pair_gen: u64) {
        let mut guard = self.inner.lock().await;
        if let Some(sess) = guard.sessions.get_mut(host_id)
            && sess.generation == pair_gen
        {
            sess.pid = None;
            sess.process = None;
            sess.pair_cancel = None;
        }
    }

    async fn kill_and_clear_pair_proc_if_gen(&self, host_id: &str, pair_gen: u64) {
        let _portable_guard = self.portable_lock.lock().await;
        let proc_opt = {
            let mut guard = self.inner.lock().await;
            if let Some(sess) = guard.sessions.get_mut(host_id)
                && sess.generation == pair_gen
            {
                sess.pid = None;
                sess.pair_cancel = None;
                sess.process.take()
            } else {
                None
            }
        };
        if let Some(proc_arc) = proc_opt {
            let mut p = proc_arc.lock().await;
            let _ = p.kill_by_pid().await;
        }
    }

    async fn is_pairing_gen_valid(&self, host_id: &str, pair_gen: u64) -> bool {
        let guard = self.inner.lock().await;
        guard
            .sessions
            .get(host_id)
            .is_some_and(|s| s.generation == pair_gen && s.state == LocalStreamState::Pairing)
    }

    async fn mark_error_if_gen(&self, host_id: &str, expected_gen: u64, message: String) {
        let updated = {
            let mut guard = self.inner.lock().await;
            let Some(sess) = guard.sessions.get_mut(host_id) else {
                return;
            };
            if sess.generation != expected_gen {
                false
            } else {
                sess.state = LocalStreamState::Error;
                sess.pid = None;
                sess.process = None;
                sess.pair_cancel = None;
                sess.error = Some(message);
                true
            }
        };
        if updated {
            self.emit_change(host_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::Notify;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "wsh-stream-{tag}-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn portable_ini_pins_target_ip_disables_mdns_and_roundtrips() {
        let client = MoonlightClientIdentity {
            certificate: "\"@ByteArray(CERT)\"".into(),
            key: "\"@ByteArray(SECRET_KEY)\"".into(),
            uniqueid: "0123456789abcdef".into(),
        };
        let host = PairedHostRecord {
            host_id: "mac-mini-m4".into(),
            hostname: "mac-mini-m4".into(),
            uuid: "BBE9347E-769F-4E2C-1A05-443251F05E7A".into(),
            mac: "AA:BB:CC:DD:EE:FF".into(),
            srvcert: "\"@ByteArray(SRVCERT)\"".into(),
            nvidiasw: false,
            client_name: "CKROG14AIR".into(),
        };

        // Debug 脱敏检查（规则 8）。
        let c_dbg = format!("{client:?}");
        assert!(!c_dbg.contains("SECRET_KEY"));
        let h_dbg = format!("{host:?}");
        assert!(!h_dbg.contains("SRVCERT"));
        assert!(!h_dbg.contains("AA:BB:CC"));

        let tb_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
        let ini_tb = render_pinned_moonlight_ini(Some(&client), Some(&host), tb_ip, 47989);
        assert!(ini_tb.contains("mdns=false"));
        assert!(ini_tb.contains("1\\localaddress=10.0.0.2"));
        assert!(ini_tb.contains("1\\manualaddress=10.0.0.2"));
        assert!(ini_tb.contains("1\\remoteaddress=\n"));
        assert!(ini_tb.contains("1\\ipv6address=\n"));

        let (parsed_c, parsed_hosts) = parse_moonlight_ini(&ini_tb);
        assert_eq!(parsed_c, Some(client.clone()));
        assert_eq!(parsed_hosts.len(), 1);
        assert_eq!(parsed_hosts[0].uuid, host.uuid);
        assert_eq!(parsed_hosts[0].srvcert, host.srvcert);

        // 切流重写为 LAN IP：旧 TB 地址必须完全清除。
        let lan_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169));
        let dir = TempDir::new("ini-pin");
        let cwd = prepare_host_portable_dir(
            &dir.0,
            "mac-mini-m4",
            Some(&client),
            Some(&host),
            lan_ip,
            47989,
        )
        .unwrap();
        assert!(cwd.join("portable.dat").is_file());
        assert_eq!(
            std::fs::read(cwd.join(MANAGED_PORTABLE_MARKER_FILE)).unwrap(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );
        let written = std::fs::read_to_string(
            cwd.join("Moonlight Game Streaming Project")
                .join("Moonlight.ini"),
        )
        .unwrap();
        assert!(written.contains("mdns=false"));
        assert!(written.contains("1\\localaddress=192.168.100.169"));
        assert!(written.contains("1\\manualaddress=192.168.100.169"));
        assert!(!written.contains("10.0.0.2"));
    }

    #[test]
    fn parse_moonlight_ini_rejects_empty_pem_placeholder_and_accepts_real_cert() {
        let unpaired_ini = "\
[General]
certificate=\"@ByteArray(-----BEGIN CERTIFICATE-----\\nMIIDTESTCERTBODY==\\n-----END CERTIFICATE-----\\n)\"
key=\"@ByteArray(-----BEGIN PRIVATE KEY-----\\nMIIETESTKEYBODY==\\n-----END PRIVATE KEY-----\\n)\"
uniqueid=0123456789abcdef

[hosts]
size=3
1\\hostname=unpaired-empty-pem
1\\uuid=11111111-1111-1111-1111-111111111111
1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\\n-----END CERTIFICATE-----\\n)
2\\hostname=unpaired-empty-bytes
2\\uuid=22222222-2222-2222-2222-222222222222
2\\srvcert=@ByteArray()
3\\hostname=paired-real
3\\uuid=33333333-3333-3333-3333-333333333333
3\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\\nMIIDREALSRVCERT==\\n-----END CERTIFICATE-----\\n)
";
        let (client, hosts) = parse_moonlight_ini(unpaired_ini);
        assert!(client.is_some());
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].hostname, "paired-real");
        assert_eq!(hosts[0].uuid, "33333333-3333-3333-3333-333333333333");

        assert!(is_empty_moonlight_pem_value(""));
        assert!(is_empty_moonlight_pem_value("@ByteArray()"));
        assert!(is_empty_moonlight_pem_value(
            "\"@ByteArray(-----BEGIN CERTIFICATE-----\\n-----END CERTIFICATE-----\\n)\""
        ));
        assert!(is_empty_moonlight_pem_value(
            "@ByteArray(-----BEGIN CERTIFICATE-----\\n)"
        ));
        assert!(!is_empty_moonlight_pem_value(
            "@ByteArray(-----BEGIN CERTIFICATE-----\\nMIIDREAL==\\n-----END CERTIFICATE-----\\n)"
        ));
    }

    #[test]
    fn load_persisted_state_drops_empty_pem_placeholder_host_records() {
        let dir = TempDir::new("persisted-empty-pem");
        let mut persisted = PersistedMoonlightState {
            client: Some(MoonlightClientIdentity {
                certificate: "\"@ByteArray(-----BEGIN CERTIFICATE-----\\nMIIDCLI==\\n-----END CERTIFICATE-----\\n)\"".into(),
                key: "\"@ByteArray(-----BEGIN PRIVATE KEY-----\\nMIIEKEY==\\n-----END PRIVATE KEY-----\\n)\"".into(),
                uniqueid: "0123456789abcdef".into(),
            }),
            hosts: HashMap::new(),
        };
        persisted.hosts.insert(
            "stale-mac".into(),
            PairedHostRecord {
                host_id: "stale-mac".into(),
                hostname: "mac-mini-m4".into(),
                uuid: "BBE9347E-769F-4E2C-1A05-443251F05E7A".into(),
                mac: "@ByteArray()".into(),
                srvcert: "@ByteArray(-----BEGIN CERTIFICATE-----\\n-----END CERTIFICATE-----\\n)"
                    .into(),
                nvidiasw: false,
                client_name: "CKROG14AIR".into(),
            },
        );
        persisted.hosts.insert(
            "valid-arch".into(),
            PairedHostRecord {
                host_id: "valid-arch".into(),
                hostname: "arch-130".into(),
                uuid: "377B3499-11F5-172B-5E80-80CED53729E7".into(),
                mac: "@ByteArray()".into(),
                srvcert:
                    "@ByteArray(-----BEGIN CERTIFICATE-----\\nMIIDVALID==\\n-----END CERTIFICATE-----\\n)"
                        .into(),
                nvidiasw: false,
                client_name: "CKROG14AIR".into(),
            },
        );
        save_persisted_state(&dir.0, &persisted).unwrap();

        let loaded = load_persisted_state(&dir.0);
        assert!(loaded.client.is_some());
        assert!(!loaded.hosts.contains_key("stale-mac"));
        assert!(loaded.hosts.contains_key("valid-arch"));
    }

    #[test]
    fn host_portable_dirs_do_not_fold_distinct_host_ids() {
        let dir = TempDir::new("portable-dir-collisions");
        assert_ne!(
            host_portable_dir(&dir.0, "desk:a"),
            host_portable_dir(&dir.0, "desk?a")
        );
        assert_ne!(
            host_portable_dir(&dir.0, "HostA"),
            host_portable_dir(&dir.0, "hosta")
        );
    }

    #[tokio::test]
    async fn cleanup_portable_ini_only_touches_its_unique_host_dir() {
        let dir = TempDir::new("portable-cleanup-isolation");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote,
            MockRunner::new(),
            None,
        );
        let ini_a = portable_ini_path(&host_portable_dir(&dir.0, "desk:a"));
        let ini_b = portable_ini_path(&host_portable_dir(&dir.0, "desk?a"));
        for ini in [&ini_a, &ini_b] {
            std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
            std::fs::write(ini, b"managed").unwrap();
            let host_dir = ini.parent().unwrap().parent().unwrap();
            std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
            std::fs::write(
                host_dir.join(MANAGED_PORTABLE_MARKER_FILE),
                MANAGED_PORTABLE_MARKER_CONTENT,
            )
            .unwrap();
        }
        {
            let mut inner = mgr.inner.lock().await;
            let session = HostStreamSession {
                generation: 7,
                ..HostStreamSession::default()
            };
            inner.sessions.insert("desk:a".into(), session);
        }

        mgr.cleanup_portable_ini_if_gen("desk:a", 7).await.unwrap();
        assert!(!ini_a.exists());
        assert!(
            ini_b.exists(),
            "cleaning A must never remove B's managed INI"
        );
    }

    #[tokio::test]
    async fn pair_failure_and_shutdown_preserve_user_ini_when_managed_marker_is_a_directory() {
        let dir = TempDir::new("portable-cleanup-marker-directory");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        let ini = portable_ini_path(&host_dir);
        let bak = crate::win32::atomic::backup_path_for(&ini);
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        std::fs::write(&ini, b"user-owned-ini").unwrap();
        std::fs::write(&bak, b"user-owned-backup").unwrap();
        std::fs::create_dir_all(host_dir.join(MANAGED_PORTABLE_MARKER_FILE)).unwrap();

        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote,
            runner.clone(),
            None,
        );
        assert!(
            mgr.pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: None,
            })
            .await
            .is_err(),
            "pair must fail before rewriting the INI when the marker is not a regular file"
        );
        assert_eq!(std::fs::read(&ini).unwrap().as_slice(), b"user-owned-ini");
        assert_eq!(
            std::fs::read(&bak).unwrap().as_slice(),
            b"user-owned-backup"
        );

        mgr.shutdown().await;
        assert_eq!(std::fs::read(&ini).unwrap().as_slice(), b"user-owned-ini");
        assert_eq!(
            std::fs::read(&bak).unwrap().as_slice(),
            b"user-owned-backup"
        );
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn pair_failure_and_shutdown_preserve_unmanaged_backup_when_ini_path_is_directory() {
        let dir = TempDir::new("portable-unmanaged-ini-directory");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        let ini = portable_ini_path(&host_dir);
        let bak = crate::win32::atomic::backup_path_for(&ini);
        let marker = host_dir.join(MANAGED_PORTABLE_MARKER_FILE);
        std::fs::create_dir_all(&ini).unwrap();
        std::fs::write(&bak, b"user-owned-backup").unwrap();
        assert!(!marker.exists());

        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote,
            runner.clone(),
            None,
        );
        assert!(
            mgr.pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: None,
            })
            .await
            .is_err(),
            "pair must reject an unmanaged INI path before writing any managed marker"
        );
        assert!(
            !marker.exists(),
            "failed preparation must not claim the directory"
        );
        assert!(
            ini.is_dir(),
            "the pre-existing INI directory must remain untouched"
        );
        assert_eq!(
            std::fs::read(&bak).unwrap().as_slice(),
            b"user-owned-backup"
        );

        mgr.shutdown().await;
        assert!(
            !marker.exists(),
            "shutdown must not claim the unmanaged directory"
        );
        assert!(
            ini.is_dir(),
            "shutdown must preserve the pre-existing INI directory"
        );
        assert_eq!(
            std::fs::read(&bak).unwrap().as_slice(),
            b"user-owned-backup"
        );
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn prepare_rejects_preexisting_empty_unmanaged_host_dir() {
        let dir = TempDir::new("portable-unmanaged-empty-host");
        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        std::fs::create_dir_all(&host_dir).unwrap();

        assert!(
            prepare_host_portable_dir(
                &dir.0,
                "mac-mini-m4",
                None,
                None,
                IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
                47989,
            )
            .is_err(),
            "a pre-existing unmanaged host directory must never be claimed"
        );
        assert!(host_dir.is_dir());
        assert!(!host_dir.join(MANAGED_PORTABLE_MARKER_FILE).exists());
        assert!(!host_dir.join("portable.dat").exists());
        assert!(!portable_ini_path(&host_dir).exists());
    }

    #[test]
    fn orphaned_unmarked_staging_dir_does_not_block_prepare_and_is_preserved() {
        let dir = TempDir::new("portable-staging-publish");
        let staging_root = dir.0.join(MANAGED_STAGING_ROOT_DIR);
        let orphaned_staging_dir = staging_root.join("init-orphaned");
        std::fs::create_dir_all(&orphaned_staging_dir).unwrap();
        std::fs::write(orphaned_staging_dir.join("unfinished"), b"stale").unwrap();

        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        let prepared = prepare_host_portable_dir(
            &dir.0,
            "mac-mini-m4",
            None,
            None,
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
            47989,
        )
        .unwrap();
        assert_eq!(prepared, host_dir);
        assert!(host_dir.is_dir());
        assert_eq!(
            std::fs::read(host_dir.join(MANAGED_PORTABLE_MARKER_FILE))
                .unwrap()
                .as_slice(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );
        assert_eq!(
            std::fs::read(host_dir.join("portable.dat"))
                .unwrap()
                .as_slice(),
            b"1"
        );
        assert!(portable_ini_path(&host_dir).is_file());

        let staging_dirs: Vec<_> = std::fs::read_dir(&staging_root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(staging_dirs, vec![orphaned_staging_dir]);

        let prepared_again = prepare_host_portable_dir(
            &dir.0,
            "mac-mini-m4",
            None,
            None,
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3)),
            47989,
        )
        .unwrap();
        assert_eq!(prepared_again, host_dir);
        assert!(portable_ini_path(&host_dir).is_file());
    }

    #[test]
    fn cleanup_reclaims_marked_staging_dir_only_when_contents_are_expected() {
        let dir = TempDir::new("portable-cleanup-staging");
        let staging_root = dir.0.join(MANAGED_STAGING_ROOT_DIR);

        let valid = staging_root.join("init-abandoned-valid");
        std::fs::create_dir_all(valid.join("Moonlight Game Streaming Project")).unwrap();
        std::fs::write(
            valid.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        std::fs::write(valid.join("portable.dat"), b"1").unwrap();

        let backup = staging_root.join("backup");
        std::fs::create_dir_all(backup.join("Moonlight Game Streaming Project")).unwrap();
        std::fs::write(
            backup.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        std::fs::write(backup.join("portable.dat"), b"1").unwrap();

        let unmarked = staging_root.join("init-abandoned-unmarked");
        std::fs::create_dir_all(unmarked.join("Moonlight Game Streaming Project")).unwrap();
        std::fs::write(unmarked.join("portable.dat"), b"1").unwrap();
        std::fs::write(unmarked.join("unfinished"), b"stale").unwrap();

        let unexpected = staging_root.join("init-abandoned-unexpected");
        std::fs::create_dir_all(unexpected.join("Moonlight Game Streaming Project")).unwrap();
        std::fs::write(
            unexpected.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        std::fs::write(unexpected.join("portable.dat"), b"1").unwrap();
        std::fs::write(unexpected.join("user.txt"), b"user-data").unwrap();

        cleanup_all_managed_portable_inis(&dir.0).unwrap();

        assert!(
            !valid.exists(),
            "expected staging contents must be reclaimed"
        );
        assert!(backup.is_dir(), "non-init staging dir must be preserved");
        assert_eq!(
            std::fs::read(backup.join(MANAGED_PORTABLE_MARKER_FILE))
                .unwrap()
                .as_slice(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );
        assert_eq!(
            std::fs::read(backup.join("portable.dat"))
                .unwrap()
                .as_slice(),
            b"1"
        );
        assert!(backup.join("Moonlight Game Streaming Project").is_dir());
        assert_eq!(
            std::fs::read_dir(backup.join("Moonlight Game Streaming Project"))
                .unwrap()
                .count(),
            0
        );
        assert!(unmarked.is_dir(), "unmarked staging dir must be preserved");
        assert!(!unmarked.join(MANAGED_PORTABLE_MARKER_FILE).exists());
        assert_eq!(
            std::fs::read(unmarked.join("portable.dat"))
                .unwrap()
                .as_slice(),
            b"1"
        );
        assert_eq!(
            std::fs::read(unmarked.join("unfinished"))
                .unwrap()
                .as_slice(),
            b"stale"
        );
        assert!(unmarked.join("Moonlight Game Streaming Project").is_dir());

        assert!(
            unexpected.is_dir(),
            "staging dir with unexpected user data must be preserved"
        );
        assert_eq!(
            std::fs::read(unexpected.join(MANAGED_PORTABLE_MARKER_FILE))
                .unwrap()
                .as_slice(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );
        assert_eq!(
            std::fs::read(unexpected.join("portable.dat"))
                .unwrap()
                .as_slice(),
            b"1"
        );
        assert_eq!(
            std::fs::read(unexpected.join("user.txt"))
                .unwrap()
                .as_slice(),
            b"user-data"
        );
        assert!(unexpected.join("Moonlight Game Streaming Project").is_dir());
    }

    #[test]
    fn cleanup_cleans_ini_for_host_id_starting_with_dot_init() {
        let dir = TempDir::new("portable-cleanup-dot-init-host");
        let host_dir = host_portable_dir(&dir.0, ".init-mac");
        prepare_host_portable_dir(
            &dir.0,
            ".init-mac",
            None,
            None,
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
            47989,
        )
        .unwrap();
        let ini = portable_ini_path(&host_dir);
        let marker = host_dir.join(MANAGED_PORTABLE_MARKER_FILE);
        assert!(ini.is_file());

        cleanup_all_managed_portable_inis(&dir.0).unwrap();

        assert!(!ini.exists(), "managed host INI must be cleaned");
        assert_eq!(
            std::fs::read(marker).unwrap().as_slice(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );
    }

    #[test]
    fn cleanup_restores_marker_and_retries_when_staging_remove_dir_fails() {
        let dir = TempDir::new("portable-cleanup-staging-locked");
        let staging_root = dir.0.join(MANAGED_STAGING_ROOT_DIR);
        let staging_dir = staging_root.join("init-locked");
        std::fs::create_dir_all(staging_dir.join("Moonlight Game Streaming Project")).unwrap();
        std::fs::write(
            staging_dir.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        std::fs::write(staging_dir.join("portable.dat"), b"1").unwrap();
        let marker_path = staging_dir.join(MANAGED_PORTABLE_MARKER_FILE);

        #[cfg(windows)]
        let locked_dir = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(0x0200_0000)
                .share_mode(0x3)
                .open(&staging_dir)
                .unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staging_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&staging_root, std::fs::Permissions::from_mode(0o500))
                .unwrap();
        }

        let err = cleanup_all_managed_portable_inis(&dir.0).unwrap_err();
        assert!(
            err.to_string()
                .contains("remove managed staging dir failed"),
            "expected the final staging directory removal to fail: {err}"
        );
        assert!(staging_dir.is_dir());
        assert_eq!(
            std::fs::read(&marker_path).unwrap().as_slice(),
            MANAGED_PORTABLE_MARKER_CONTENT
        );

        #[cfg(windows)]
        drop(locked_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staging_root, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }

        cleanup_all_managed_portable_inis(&dir.0).unwrap();
        assert!(!staging_dir.exists());
    }

    #[test]
    fn prepare_rejects_symlink_or_junction_portable_subdir_without_writing_ini() {
        let dir = TempDir::new("portable-subdir-link");
        let outside = TempDir::new("portable-subdir-link-outside");
        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        let sub_dir = host_dir.join("Moonlight Game Streaming Project");
        std::fs::create_dir_all(&host_dir).unwrap();
        std::fs::write(
            host_dir.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside.0, &sub_dir).unwrap();
        #[cfg(windows)]
        {
            let output = std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(&sub_dir)
                .arg(&outside.0)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "mklink /J failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let err = prepare_host_portable_dir(
            &dir.0,
            "mac-mini-m4",
            None,
            None,
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
            47989,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("unsafe portable subdirectory"),
            "a linked portable subdirectory must be rejected before any INI write: {err}"
        );
        assert!(!outside.0.join("Moonlight.ini").exists());
        assert!(!host_dir.join("portable.dat").exists());

        #[cfg(unix)]
        std::fs::remove_file(&sub_dir).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(&sub_dir).unwrap();
    }

    #[tokio::test]
    async fn startup_and_shutdown_cleanup_only_agent_marked_portable_inis() {
        let dir = TempDir::new("portable-cleanup-agent-marker");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let marked = dir.0.join("hosts").join("marked_host");
        let legacy = dir.0.join("hosts").join("legacy_host");
        let foreign = dir.0.join("hosts").join("foreign_portable");
        let unmanaged = dir.0.join("hosts").join("unmanaged_dir");
        let marked_ini = portable_ini_path(&marked);
        let legacy_ini = portable_ini_path(&legacy);
        let foreign_ini = portable_ini_path(&foreign);
        let unmanaged_ini = portable_ini_path(&unmanaged);
        for host_dir in [&marked, &legacy, &foreign, &unmanaged] {
            let ini = portable_ini_path(host_dir);
            std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
            std::fs::write(&ini, b"managed-or-user").unwrap();
            std::fs::write(crate::win32::atomic::backup_path_for(&ini), b"backup").unwrap();
        }
        std::fs::write(marked.join("portable.dat"), b"1").unwrap();
        std::fs::write(legacy.join("portable.dat"), b"1").unwrap();
        std::fs::write(foreign.join("portable.dat"), b"1").unwrap();
        std::fs::write(
            marked.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        // 即使无标记目录名恰好等于已配对主机的净化名，也不能仅凭 portable.dat 放行。
        save_persisted_state(
            &dir.0,
            &PersistedMoonlightState {
                client: None,
                hosts: HashMap::from([(
                    "legacy_host".into(),
                    PairedHostRecord {
                        host_id: "legacy_host".into(),
                        hostname: "Legacy".into(),
                        uuid: "legacy-uuid".into(),
                        mac: String::new(),
                        srvcert: "legacy-cert".into(),
                        nvidiasw: false,
                        client_name: "CKROG14AIR".into(),
                    },
                )]),
            },
        )
        .unwrap();

        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            MockRunner::new(),
            None,
        );
        assert!(!marked_ini.exists(), "startup must remove marked agent INI");
        assert!(!crate::win32::atomic::backup_path_for(&marked_ini).exists());
        for ini in [&legacy_ini, &foreign_ini, &unmanaged_ini] {
            assert!(ini.exists(), "unmarked INI must remain untouched");
            assert!(crate::win32::atomic::backup_path_for(ini).exists());
        }

        std::fs::create_dir_all(marked_ini.parent().unwrap()).unwrap();
        std::fs::write(&marked_ini, b"managed").unwrap();
        std::fs::write(
            crate::win32::atomic::backup_path_for(&marked_ini),
            b"backup",
        )
        .unwrap();
        mgr.shutdown().await;
        assert!(
            !marked_ini.exists(),
            "shutdown must remove marked agent INI"
        );
        assert!(!crate::win32::atomic::backup_path_for(&marked_ini).exists());
        for ini in [&legacy_ini, &foreign_ini, &unmanaged_ini] {
            assert!(ini.exists());
            assert!(crate::win32::atomic::backup_path_for(ini).exists());
        }
    }

    #[tokio::test]
    async fn first_instance_creates_and_locks_missing_dir_and_rejects_second_instance() {
        let dir = TempDir::new("portable-cleanup-dir-lock");
        let moonlight_dir = dir.0.join("new-config").join("moonlight");
        assert!(!moonlight_dir.exists());
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let first = StreamManager::new(
            moonlight_dir.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        );
        assert!(
            moonlight_dir.is_dir(),
            "first instance must create the managed root"
        );
        assert!(first.dir_lock.lock().unwrap().is_some());

        let host_dir = host_portable_dir(&moonlight_dir, "mac-mini-m4");
        let ini = portable_ini_path(&host_dir);
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
        std::fs::write(
            host_dir.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        std::fs::write(&ini, b"in-use").unwrap();

        let second = StreamManager::new(
            moonlight_dir.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        );
        assert!(second.dir_lock.lock().unwrap().is_none());
        assert!(
            second
                .pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: None,
                })
                .await
                .is_err()
        );
        assert!(
            second
                .start(LocalStreamStartParams {
                    host_id: "mac-mini-m4".into(),
                    display_mode: None,
                    resolution: None,
                    fps: None,
                    bitrate_kbps: None,
                    absolute_mouse: None,
                    monitor_id: None,
                })
                .await
                .is_err()
        );
        second.shutdown().await;
        assert_eq!(
            std::fs::read(&ini).unwrap().as_slice(),
            b"in-use",
            "a rejected second instance must not clean the first instance's INI"
        );
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 0);
        assert!(runner.spawned_streams.lock().unwrap().is_empty());

        first.shutdown().await;
        assert!(!ini.exists(), "the lock owner must clean its managed INI");
        assert!(first.dir_lock.lock().unwrap().is_none());

        let third = StreamManager::new(moonlight_dir, "CKROG14AIR".into(), remote, runner, None);
        assert!(
            third.dir_lock.lock().unwrap().is_some(),
            "shutdown must release the exclusive directory lock"
        );
        third.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_blocks_pair_and_start_before_and_after_completion() {
        let dir = TempDir::new("portable-shutdown-gate");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let mgr = Arc::new(StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote,
            runner.clone(),
            None,
        ));
        let portable_guard = mgr.portable_lock.lock().await;
        let shutdown_mgr = mgr.clone();
        let shutdown = tokio::spawn(async move { shutdown_mgr.shutdown().await });
        for _ in 0..100 {
            if mgr.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(mgr.shutting_down.load(Ordering::SeqCst));

        let pair = LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: None,
        };
        let start = LocalStreamStartParams {
            host_id: "mac-mini-m4".into(),
            display_mode: None,
            resolution: None,
            fps: None,
            bitrate_kbps: None,
            absolute_mouse: None,
            monitor_id: None,
        };
        assert!(mgr.pair(pair.clone()).await.is_err());
        assert!(mgr.start(start.clone()).await.is_err());
        drop(portable_guard);
        tokio::time::timeout(Duration::from_secs(2), shutdown)
            .await
            .expect("shutdown must finish")
            .unwrap();

        assert!(mgr.pair(pair).await.is_err());
        assert!(mgr.start(start).await.is_err());
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 0);
        assert!(runner.spawned_streams.lock().unwrap().is_empty());
        assert!(!portable_ini_path(&host_portable_dir(&dir.0, "mac-mini-m4")).exists());
    }

    #[tokio::test]
    async fn shutdown_drains_pair_holding_portable_lock_before_cleanup() {
        let dir = TempDir::new("portable-shutdown-drain-pair");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let endpoint_started = Arc::new(Notify::new());
        let endpoint_release = Arc::new(Notify::new());
        {
            let mut state = remote.st.lock().unwrap();
            state.active_endpoint_started = Some(endpoint_started.clone());
            state.active_endpoint_release = Some(endpoint_release.clone());
        }
        let runner = MockRunner::new();
        let mgr = Arc::new(StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        ));
        let pair_task = tokio::spawn({
            let mgr = mgr.clone();
            async move {
                mgr.pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(15),
                })
                .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), endpoint_started.notified())
            .await
            .expect("pair must hold portable_lock while waiting for active_endpoint");

        let shutdown_task = tokio::spawn({
            let mgr = mgr.clone();
            async move { mgr.shutdown().await }
        });
        for _ in 0..100 {
            if mgr.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(mgr.shutting_down.load(Ordering::SeqCst));
        assert!(
            !shutdown_task.is_finished(),
            "shutdown must wait for the pair critical section"
        );
        assert!(
            mgr.dir_lock.lock().unwrap().is_some(),
            "directory lock must remain held while the in-flight pair is drained"
        );

        endpoint_release.notify_one();
        let pair_result = tokio::time::timeout(Duration::from_secs(2), pair_task)
            .await
            .expect("pair must finish after active_endpoint is released")
            .unwrap();
        assert!(
            pair_result.is_err(),
            "pair must observe shutdown before spawning Moonlight"
        );
        tokio::time::timeout(Duration::from_secs(2), shutdown_task)
            .await
            .expect("shutdown must finish after draining pair")
            .unwrap();

        {
            let inner = mgr.inner.lock().await;
            assert!(inner.sessions.values().all(|session| {
                session.process.is_none()
                    && !matches!(
                        session.state,
                        LocalStreamState::Pairing
                            | LocalStreamState::Starting
                            | LocalStreamState::Streaming
                            | LocalStreamState::Failover
                    )
            }));
        }
        let ini = portable_ini_path(&host_portable_dir(&dir.0, "mac-mini-m4"));
        assert!(!ini.exists(), "shutdown must leave no paired Moonlight.ini");
        assert!(!crate::win32::atomic::backup_path_for(&ini).exists());
        assert!(mgr.dir_lock.lock().unwrap().is_none());
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 0);

        let next = StreamManager::new(dir.0.clone(), "CKROG14AIR".into(), remote, runner, None);
        assert!(
            next.dir_lock.lock().unwrap().is_some(),
            "directory lock may be reacquired only after shutdown cleanup"
        );
        next.shutdown().await;
    }

    #[test]
    fn cleanup_requires_exact_agent_managed_marker_contents() {
        let dir = TempDir::new("portable-cleanup-marker");
        let markers: [Option<&[u8]>; 5] = [
            None,
            Some(b""),
            Some(b"workstation-hub-managed-portable-v1"),
            Some(b"workstation-hub-managed-portable-v2\n"),
            Some(MANAGED_PORTABLE_MARKER_CONTENT),
        ];
        for (index, marker) in markers.iter().enumerate() {
            let host_dir = dir.0.join("hosts").join(format!("host-{index}"));
            let ini = portable_ini_path(&host_dir);
            std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
            std::fs::write(&ini, b"user-or-unmanaged").unwrap();
            std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
            if let Some(contents) = marker {
                std::fs::write(host_dir.join(MANAGED_PORTABLE_MARKER_FILE), contents).unwrap();
            }
        }

        cleanup_all_managed_portable_inis(&dir.0).unwrap();
        for index in 0..markers.len() {
            let ini = portable_ini_path(&dir.0.join("hosts").join(format!("host-{index}")));
            assert_eq!(
                ini.exists(),
                index + 1 != markers.len(),
                "only the exact agent marker case {index} may be treated as agent-owned"
            );
        }
    }

    #[test]
    fn cleanup_skips_symlinked_managed_ini() {
        let dir = TempDir::new("portable-cleanup-ini-symlink");
        let host_dir = dir.0.join("hosts").join("host");
        let ini = portable_ini_path(&host_dir);
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
        std::fs::write(
            host_dir.join(MANAGED_PORTABLE_MARKER_FILE),
            MANAGED_PORTABLE_MARKER_CONTENT,
        )
        .unwrap();
        let outside = dir.0.join("outside.ini");
        std::fs::write(&outside, b"user-data").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &ini).unwrap();
        #[cfg(windows)]
        match std::os::windows::fs::symlink_file(&outside, &ini) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(err) => panic!("create test symlink failed: {err}"),
        }

        cleanup_all_managed_portable_inis(&dir.0).unwrap();
        assert_eq!(std::fs::read(&outside).unwrap().as_slice(), b"user-data");
        assert!(
            std::fs::symlink_metadata(&ini)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the symlink itself must remain untouched"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_skips_symlinked_moonlight_root() {
        let dir = TempDir::new("portable-cleanup-root-symlink");
        let outside = dir.0.join("outside");
        let host_dir = outside.join("hosts").join("host");
        let ini = portable_ini_path(&host_dir);
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
        std::fs::write(&ini, b"user-data").unwrap();
        let linked_root = dir.0.join("linked-moonlight");
        std::os::unix::fs::symlink(&outside, &linked_root).unwrap();

        cleanup_all_managed_portable_inis(&linked_root).unwrap();
        assert_eq!(std::fs::read(&ini).unwrap().as_slice(), b"user-data");
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_skips_junction_moonlight_root() {
        let dir = TempDir::new("portable-cleanup-root-junction");
        let outside = dir.0.join("outside");
        let host_dir = outside.join("hosts").join("host");
        let ini = portable_ini_path(&host_dir);
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        std::fs::write(host_dir.join("portable.dat"), b"1").unwrap();
        std::fs::write(&ini, b"user-data").unwrap();
        let linked_root = dir.0.join("linked-moonlight");
        let output = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&linked_root)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        cleanup_all_managed_portable_inis(&linked_root).unwrap();
        assert_eq!(std::fs::read(&ini).unwrap().as_slice(), b"user-data");
        std::fs::remove_dir(&linked_root).unwrap();
    }

    #[tokio::test]
    async fn pair_rereads_active_endpoint_after_first_pair_lock() {
        let dir = TempDir::new("pair-queued-active");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let inner_runner = MockRunner::new();
        let (runner, locate_started, locate_release) =
            BlockingLocateRunner::new(inner_runner.clone());
        let mgr = Arc::new(StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner,
            None,
        ));
        let first_pair_guard = mgr.first_pair_lock.lock().await;
        let pair_task = tokio::spawn({
            let mgr = mgr.clone();
            async move {
                mgr.pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(15),
                })
                .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), locate_started.notified())
            .await
            .expect("pair must reach Moonlight lookup before queueing");
        let new_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169)), 7443);
        remote
            .st
            .lock()
            .unwrap()
            .endpoints
            .insert("mac-mini-m4".into(), ("lan".into(), new_addr));
        locate_release.send(()).unwrap();
        drop(first_pair_guard);

        let result = pair_task.await.unwrap().unwrap();
        assert_eq!(result.endpoint_id, "lan");
        assert_eq!(
            inner_runner.spawned_pair_ips.lock().unwrap().as_slice(),
            &[IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169))]
        );
    }

    #[tokio::test]
    async fn pair_returns_not_reachable_when_active_endpoint_disappears_while_queued() {
        let dir = TempDir::new("pair-queued-unreachable");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let inner_runner = MockRunner::new();
        let (runner, locate_started, locate_release) =
            BlockingLocateRunner::new(inner_runner.clone());
        let mgr = Arc::new(StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner,
            None,
        ));
        let first_pair_guard = mgr.first_pair_lock.lock().await;
        let pair_task = tokio::spawn({
            let mgr = mgr.clone();
            async move {
                mgr.pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(15),
                })
                .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), locate_started.notified())
            .await
            .expect("pair must reach Moonlight lookup before queueing");
        remote.st.lock().unwrap().endpoints.clear();
        locate_release.send(()).unwrap();
        drop(first_pair_guard);

        assert!(matches!(
            pair_task.await.unwrap(),
            Err(StreamError::NotReachable(host_id)) if host_id == "mac-mini-m4"
        ));
        assert_eq!(inner_runner.spawned_pair_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn host_stream_defaults_fill_only_missing_quality_params() {
        let defaults = HostStreamConfig {
            resolution: Some("3840x2160".into()),
            fps: Some(60),
            bitrate_kbps: Some(80_000),
            absolute_mouse: Some(false),
        };
        let base = StreamLaunchOpts {
            display_mode: LocalStreamDisplayMode::Windowed,
            resolution: None,
            fps: None,
            bitrate_kbps: None,
            absolute_mouse: true,
            monitor_id: None,
        };
        let effective = base.clone().with_host_defaults(defaults.clone());
        assert_eq!(effective.resolution.as_deref(), Some("3840x2160"));
        assert_eq!(effective.fps, Some(60));
        assert_eq!(effective.bitrate_kbps, Some(80_000));

        let explicit = StreamLaunchOpts {
            resolution: Some("2560x1440".into()),
            fps: Some(120),
            bitrate_kbps: Some(40_000),
            ..base
        }
        .with_host_defaults(defaults);
        assert_eq!(explicit.resolution.as_deref(), Some("2560x1440"));
        assert_eq!(explicit.fps, Some(120));
        assert_eq!(explicit.bitrate_kbps, Some(40_000));
    }

    #[test]
    fn build_stream_args_omits_absolute_mouse_by_default() {
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
        let opts = StreamLaunchOpts {
            display_mode: LocalStreamDisplayMode::Windowed,
            resolution: Some("2880x1800".into()),
            fps: Some(120),
            bitrate_kbps: Some(80_000),
            absolute_mouse: false,
            monitor_id: None,
        };
        let args = build_stream_args(ip, &opts);
        assert_eq!(args[0], "stream");
        assert_eq!(args[1], "10.0.0.2");
        assert_eq!(args[2], "Desktop");
        assert!(args.windows(2).any(|w| w == ["--display-mode", "windowed"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--capture-system-keys", "always"])
        );
        assert!(!args.contains(&"--absolute-mouse".to_owned()));

        let mut abs = opts;
        abs.absolute_mouse = true;
        abs.display_mode = LocalStreamDisplayMode::Borderless;
        let args2 = build_stream_args(ip, &abs);
        assert!(args2.contains(&"--absolute-mouse".to_owned()));
        assert!(
            args2
                .windows(2)
                .any(|w| w == ["--display-mode", "borderless"])
        );
    }

    #[derive(Default)]
    struct MockRemoteState {
        os: HashMap<String, LocalOs>,
        endpoints: HashMap<String, (String, SocketAddr)>,
        virtual_hosts: HashMap<String, bool>,
        monitor_devices: HashMap<String, String>,
        pair_begin_calls: Vec<(String, String, u32)>,
        pair_cancel_calls: Vec<String>,
        end_session_calls: Vec<String>,
        capture_target_calls: Vec<(String, CaptureTarget)>,
        fail_pair_begin: Option<(ErrorCode, String)>,
        pair_begin_release: Option<Arc<Notify>>,
        pair_rpc_started: Option<Arc<Notify>>,
        active_endpoint_started: Option<Arc<Notify>>,
        active_endpoint_release: Option<Arc<Notify>>,
    }

    struct MockRemote {
        st: StdMutex<MockRemoteState>,
    }

    impl MockRemote {
        fn with_mac(ip: Ipv4Addr, virtual_capture: bool) -> Arc<Self> {
            let mut st = MockRemoteState::default();
            st.os.insert("mac-mini-m4".into(), LocalOs::Macos);
            st.endpoints.insert(
                "mac-mini-m4".into(),
                ("tb".into(), SocketAddr::new(IpAddr::V4(ip), 7443)),
            );
            st.virtual_hosts
                .insert("mac-mini-m4".into(), virtual_capture);
            st.monitor_devices
                .insert("main-4k".into(), r"\\.\DISPLAY6".into());
            Arc::new(Self {
                st: StdMutex::new(st),
            })
        }
    }

    impl StreamRemoteBackend for MockRemote {
        fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
            let exists = self.st.lock().unwrap().os.contains_key(host_id);
            Box::pin(async move { exists })
        }

        fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
            let os = self.st.lock().unwrap().os.get(host_id).copied();
            Box::pin(async move { os })
        }

        fn active_endpoint(&self, host_id: &str) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
            let (ep, started, release) = {
                let state = self.st.lock().unwrap();
                (
                    state.endpoints.get(host_id).cloned(),
                    state.active_endpoint_started.clone(),
                    state.active_endpoint_release.clone(),
                )
            };
            Box::pin(async move {
                if let Some(started) = started {
                    started.notify_one();
                }
                if let Some(release) = release {
                    release.notified().await;
                }
                ep
            })
        }

        fn pair_begin(
            &self,
            host_id: &str,
            pin: PairPin,
            client_name: String,
            timeout_s: u32,
        ) -> BoxFuture<'_, Result<(), StreamError>> {
            // 验证 PIN 为 4 位数字且 Debug 已脱敏（规则 8）。
            assert_eq!(pin.as_str().len(), 4);
            assert!(pin.as_str().bytes().all(|b| b.is_ascii_digit()));
            assert_eq!(format!("{pin:?}"), "PairPin(***)");
            let mut g = self.st.lock().unwrap();
            g.pair_begin_calls
                .push((host_id.to_owned(), client_name, timeout_s));
            let err = g.fail_pair_begin.clone();
            let release = g.pair_begin_release.take();
            let started = g.pair_rpc_started.clone();
            drop(g);
            Box::pin(async move {
                if let Some(n) = started {
                    n.notify_one();
                }
                if let Some(n) = release {
                    n.notified().await;
                }
                if let Some((code, message)) = err {
                    Err(StreamError::Remote { code, message })
                } else {
                    Ok(())
                }
            })
        }

        fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
            self.st
                .lock()
                .unwrap()
                .pair_cancel_calls
                .push(host_id.to_owned());
            Box::pin(async { Ok(()) })
        }

        fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
            self.st
                .lock()
                .unwrap()
                .end_session_calls
                .push(host_id.to_owned());
            Box::pin(async { Ok(()) })
        }

        fn ensure_capture_target(
            &self,
            host_id: &str,
            target: CaptureTarget,
        ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
            self.st
                .lock()
                .unwrap()
                .capture_target_calls
                .push((host_id.to_owned(), target));
            Box::pin(async move {
                Ok(EnsureCaptureTargetResult {
                    target,
                    display_id: "12".into(),
                })
            })
        }

        fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool> {
            let v = self
                .st
                .lock()
                .unwrap()
                .virtual_hosts
                .get(host_id)
                .copied()
                .unwrap_or(false);
            Box::pin(async move { v })
        }

        fn monitor_device_name(&self, monitor_id: &str) -> BoxFuture<'_, Option<String>> {
            let v = self
                .st
                .lock()
                .unwrap()
                .monitor_devices
                .get(monitor_id)
                .cloned();
            Box::pin(async move { v })
        }
    }

    struct MockProc {
        pid: u32,
        exit_immediately: bool,
        killed_pids: Arc<StdMutex<Vec<u32>>>,
        notify: Arc<Notify>,
    }

    impl SpawnedProcess for MockProc {
        fn pid(&self) -> u32 {
            self.pid
        }

        fn wait_exit(&mut self) -> BoxFuture<'_, Result<i32, StreamError>> {
            let immediate = self.exit_immediately;
            let notify = self.notify.clone();
            Box::pin(async move {
                if !immediate {
                    notify.notified().await;
                }
                Ok(0)
            })
        }

        fn kill_by_pid(&mut self) -> BoxFuture<'_, Result<(), StreamError>> {
            let pid = self.pid;
            let killed = self.killed_pids.clone();
            let notify = self.notify.clone();
            Box::pin(async move {
                killed.lock().unwrap().push(pid);
                notify.notify_waiters();
                Ok(())
            })
        }
    }

    struct MockRunner {
        next_pid: AtomicU64,
        killed_pids: Arc<StdMutex<Vec<u32>>>,
        spawned_streams: StdMutex<Vec<(u32, IpAddr, PathBuf, StreamLaunchOpts)>>,
        spawned_pair_count: AtomicUsize,
        spawned_pair_ips: StdMutex<Vec<IpAddr>>,
        spawned_pair_uniqueids: StdMutex<Vec<String>>,
        stream_notifications: StdMutex<Vec<Arc<Notify>>>,
        placed_windows: StdMutex<Vec<(u32, String, bool)>>,
    }

    impl MockRunner {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                next_pid: AtomicU64::new(1000),
                killed_pids: Arc::new(StdMutex::new(Vec::new())),
                spawned_streams: StdMutex::new(Vec::new()),
                spawned_pair_count: AtomicUsize::new(0),
                spawned_pair_ips: StdMutex::new(Vec::new()),
                spawned_pair_uniqueids: StdMutex::new(Vec::new()),
                stream_notifications: StdMutex::new(Vec::new()),
                placed_windows: StdMutex::new(Vec::new()),
            })
        }
    }

    impl MoonlightProcessBackend for MockRunner {
        fn locate_and_version(&self) -> Option<(PathBuf, String)> {
            Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
        }

        fn spawn_pair(
            &self,
            _exe: &Path,
            cwd: &Path,
            target_ip: IpAddr,
            _pin: &PairPin,
        ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
            self.spawned_pair_count.fetch_add(1, Ordering::SeqCst);
            self.spawned_pair_ips.lock().unwrap().push(target_ip);
            let pid = self.next_pid.fetch_add(1, Ordering::Relaxed) as u32;
            // 模拟 Moonlight.exe pair 写入配对身份与 srvcert 到便携目录的 Moonlight.ini。
            let ini_path = cwd
                .join("Moonlight Game Streaming Project")
                .join("Moonlight.ini");
            let existing_identity = std::fs::read_to_string(&ini_path)
                .ok()
                .and_then(|text| parse_moonlight_ini(&text).0);
            let (certificate, key, uniqueid) = existing_identity
                .map(|c| (c.certificate, c.key, c.uniqueid))
                .unwrap_or_else(|| {
                    (
                        format!("\"@ByteArray(CLICERT{pid})\""),
                        format!("\"@ByteArray(CLIKEY{pid})\""),
                        format!("{pid:016x}"),
                    )
                });
            self.spawned_pair_uniqueids
                .lock()
                .unwrap()
                .push(uniqueid.clone());
            let ini = format!(
                "[General]\ncertificate={certificate}\nkey={key}\nuniqueid={uniqueid}\nmdns=false\n\n[hosts]\nsize=1\n1\\hostname=mac-mini-m4\n1\\uuid=BBE9347E-769F-4E2C-1A05-443251F05E7A\n1\\mac=AA:BB:CC:DD:EE:FF\n1\\localaddress={target_ip}\n1\\localport=47989\n1\\manualaddress={target_ip}\n1\\manualport=47989\n1\\srvcert=\"@ByteArray(SRVCERT)\"\n1\\nvidiasw=false\n"
            );
            std::fs::write(ini_path, ini).unwrap();
            Ok(Box::new(MockProc {
                pid,
                exit_immediately: true,
                killed_pids: self.killed_pids.clone(),
                notify: Arc::new(Notify::new()),
            }))
        }

        fn spawn_stream(
            &self,
            _exe: &Path,
            cwd: &Path,
            target_ip: IpAddr,
            opts: &StreamLaunchOpts,
        ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
            let pid = self.next_pid.fetch_add(1, Ordering::Relaxed) as u32;
            self.spawned_streams.lock().unwrap().push((
                pid,
                target_ip,
                cwd.to_path_buf(),
                opts.clone(),
            ));
            let notify = Arc::new(Notify::new());
            self.stream_notifications
                .lock()
                .unwrap()
                .push(notify.clone());
            Ok(Box::new(MockProc {
                pid,
                exit_immediately: false,
                killed_pids: self.killed_pids.clone(),
                notify,
            }))
        }

        fn place_window(
            &self,
            pid: u32,
            device_name: &str,
            borderless: bool,
        ) -> Result<bool, String> {
            self.placed_windows
                .lock()
                .unwrap()
                .push((pid, device_name.to_owned(), borderless));
            Ok(true)
        }
    }

    struct BlockingLocateRunner {
        inner: Arc<MockRunner>,
        started: Arc<Notify>,
        release: StdMutex<std::sync::mpsc::Receiver<()>>,
    }

    impl BlockingLocateRunner {
        fn new(inner: Arc<MockRunner>) -> (Arc<Self>, Arc<Notify>, std::sync::mpsc::Sender<()>) {
            let started = Arc::new(Notify::new());
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            (
                Arc::new(Self {
                    inner,
                    started: started.clone(),
                    release: StdMutex::new(release_rx),
                }),
                started,
                release_tx,
            )
        }
    }

    impl MoonlightProcessBackend for BlockingLocateRunner {
        fn locate_and_version(&self) -> Option<(PathBuf, String)> {
            self.started.notify_one();
            let _ = self.release.lock().unwrap().recv();
            self.inner.locate_and_version()
        }

        fn spawn_pair(
            &self,
            exe: &Path,
            cwd: &Path,
            target_ip: IpAddr,
            pin: &PairPin,
        ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
            self.inner.spawn_pair(exe, cwd, target_ip, pin)
        }

        fn spawn_stream(
            &self,
            exe: &Path,
            cwd: &Path,
            target_ip: IpAddr,
            opts: &StreamLaunchOpts,
        ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
            self.inner.spawn_stream(exe, cwd, target_ip, opts)
        }

        fn place_window(
            &self,
            pid: u32,
            device_name: &str,
            borderless: bool,
        ) -> Result<bool, String> {
            self.inner.place_window(pid, device_name, borderless)
        }
    }

    #[tokio::test]
    async fn pair_start_failover_d1_owner_and_stop_end_to_end() {
        let dir = TempDir::new("e2e");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let changes = Arc::new(StdMutex::new(Vec::<String>::new()));
        let changes_cb = changes.clone();
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            Some(Arc::new(move |hid| changes_cb.lock().unwrap().push(hid))),
        );

        assert!(!mgr.is_paired("mac-mini-m4").await);
        // 未配对直接 start 必须被拒绝。
        assert!(
            mgr.start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: None,
                resolution: None,
                fps: None,
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: None,
            })
            .await
            .is_err()
        );

        // 1. stream.pair 成功并持久化身份与配对记录。
        let pair_res = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(20),
            })
            .await
            .expect("pair");
        assert!(pair_res.paired);
        assert_eq!(pair_res.endpoint_id, "tb");
        assert_eq!(pair_res.client_name, "CKROG14AIR");
        assert!(mgr.is_paired("mac-mini-m4").await);

        // 2. stream.start：默认 physical 采集 + 绑定 10.0.0.2 + 一次性窗口放置。
        let start_res = mgr
            .start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Borderless),
                resolution: Some("2880x1800".into()),
                fps: Some(120),
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: Some("main-4k".into()),
            })
            .await
            .expect("start");
        assert_eq!(start_res.state, LocalStreamState::Streaming);
        assert_eq!(start_res.addr, "10.0.0.2");
        assert_eq!(start_res.display_mode, LocalStreamDisplayMode::Borderless);
        let pid1 = start_res.pid.expect("pid1");
        assert!(mgr.is_streaming("mac-mini-m4").await);
        assert_eq!(
            remote.st.lock().unwrap().capture_target_calls,
            vec![("mac-mini-m4".into(), CaptureTarget::Physical)]
        );

        // 等待一次性窗口放置完成。
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            runner.placed_windows.lock().unwrap().as_slice(),
            &[(pid1, r"\\.\DISPLAY6".to_owned(), true)]
        );

        // 3. E4 信道 failover（tb 10.0.0.2 -> lan 192.168.100.169）：
        // 必须按精确 PID 终止旧进程、重写 INI 到 192.168.100.169、重启 stream，且绝不调用 end_session！
        let lan_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169)), 7443);
        remote
            .st
            .lock()
            .unwrap()
            .endpoints
            .insert("mac-mini-m4".into(), ("lan".into(), lan_addr));
        mgr.on_active_endpoint_changed("mac-mini-m4", "lan".into(), lan_addr)
            .await;

        assert!(runner.killed_pids.lock().unwrap().contains(&pid1));
        assert!(
            remote.st.lock().unwrap().end_session_calls.is_empty(),
            "failover MUST NEVER call sunshine.end_session"
        );
        let summary = mgr.stream_summary("mac-mini-m4").await;
        assert_eq!(summary.state, LocalStreamState::Streaming);
        assert_eq!(summary.endpoint_id.as_deref(), Some("lan"));
        assert_eq!(summary.addr.as_deref(), Some("192.168.100.169"));
        assert_eq!(summary.moonlight_version.as_deref(), Some("6.2.0"));

        let cwd = host_portable_dir(&dir.0, "mac-mini-m4");
        let ini_after_failover = std::fs::read_to_string(
            cwd.join("Moonlight Game Streaming Project")
                .join("Moonlight.ini"),
        )
        .unwrap();
        assert!(ini_after_failover.contains("mdns=false"));
        assert!(ini_after_failover.contains("1\\localaddress=192.168.100.169"));
        assert!(ini_after_failover.contains("1\\manualaddress=192.168.100.169"));
        assert!(!ini_after_failover.contains("10.0.0.2"));

        // 4. D1 显示器 owner 切到 mac-mini-m4：停止本地进程但不调用 end_session；切回 master-windows 后自动恢复。
        let edid_main = "edid-main-4k";
        let edid_other = "edid-other-display";
        mgr.on_display_owner_changed(edid_main, Some(crate::display::MASTER_HOST_ID))
            .await;
        mgr.on_display_owner_changed(edid_main, Some("mac-mini-m4"))
            .await;
        assert!(!mgr.is_streaming("mac-mini-m4").await);
        assert!(remote.st.lock().unwrap().end_session_calls.is_empty());

        mgr.on_display_owner_changed(edid_main, Some("mac-mini-m4"))
            .await;
        assert!(!mgr.is_streaming("mac-mini-m4").await);
        mgr.on_display_owner_changed(edid_other, Some(crate::display::MASTER_HOST_ID))
            .await;
        assert!(!mgr.is_streaming("mac-mini-m4").await);
        mgr.on_display_owner_changed(edid_main, None).await;
        assert!(!mgr.is_streaming("mac-mini-m4").await);

        mgr.on_display_owner_changed(edid_main, Some(crate::display::MASTER_HOST_ID))
            .await;
        assert!(mgr.is_streaming("mac-mini-m4").await);
        assert!(remote.st.lock().unwrap().end_session_calls.is_empty());

        // 5. stream.stop 默认仅停本地，不调 end_session；显式 end_remote_session = true 才调。
        let stop_local = mgr
            .stop(LocalStreamStopParams {
                host_id: "mac-mini-m4".into(),
                end_remote_session: None,
            })
            .await
            .expect("stop local");
        assert!(stop_local.stopped);
        assert!(!stop_local.remote_ended);
        assert!(remote.st.lock().unwrap().end_session_calls.is_empty());

        let stop_remote = mgr
            .stop(LocalStreamStopParams {
                host_id: "mac-mini-m4".into(),
                end_remote_session: Some(true),
            })
            .await
            .expect("stop remote");
        assert!(!stop_remote.stopped);
        assert!(stop_remote.remote_ended);
        assert_eq!(
            remote.st.lock().unwrap().end_session_calls,
            vec!["mac-mini-m4".to_owned()]
        );
    }

    #[tokio::test]
    async fn first_pair_is_serialized_and_later_pair_reuses_shared_client_identity() {
        let dir = TempDir::new("first-pair-race");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        remote
            .st
            .lock()
            .unwrap()
            .os
            .insert("mac-second".into(), LocalOs::Macos);
        remote.st.lock().unwrap().endpoints.insert(
            "mac-second".into(),
            (
                "lan".into(),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3)), 7443),
            ),
        );
        let release = Arc::new(Notify::new());
        let started = Arc::new(Notify::new());
        remote.st.lock().unwrap().pair_begin_release = Some(release.clone());
        remote.st.lock().unwrap().pair_rpc_started = Some(started.clone());
        let runner = MockRunner::new();
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        );

        let mgr_a = Arc::new(mgr);
        let mgr_b = mgr_a.clone();
        let mgr_same = mgr_a.clone();
        let pair_a = tokio::spawn(async move {
            mgr_a
                .pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(20),
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("first pair reaches RPC barrier");

        let same_host = tokio::time::timeout(
            Duration::from_secs(2),
            mgr_same.pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(20),
            }),
        )
        .await
        .expect("same-host overlapping pair must not hang");
        assert!(matches!(
            same_host,
            Err(StreamError::Remote {
                code: ErrorCode::PairBusy,
                ..
            })
        ));

        let pair_b = tokio::spawn(async move {
            mgr_b
                .pair(LocalStreamPairParams {
                    host_id: "mac-second".into(),
                    timeout_s: Some(20),
                })
                .await
        });
        // B 必须停在首份身份串行门外：在 A 释放前不得到达第二次 pair_begin。
        assert!(
            tokio::time::timeout(Duration::from_millis(100), started.notified())
                .await
                .is_err()
        );
        assert_eq!(remote.st.lock().unwrap().pair_begin_calls.len(), 1);

        release.notify_one();
        let (res_a, res_b) = tokio::time::timeout(Duration::from_secs(5), async move {
            tokio::join!(pair_a, pair_b)
        })
        .await
        .expect("both pairs bounded");
        res_a.unwrap().expect("pair A");
        res_b.unwrap().expect("pair B");
        assert_eq!(remote.st.lock().unwrap().pair_begin_calls.len(), 2);
        assert_eq!(runner.spawned_pair_count.load(Ordering::SeqCst), 2);
        assert_eq!(
            runner.spawned_pair_uniqueids.lock().unwrap().as_slice(),
            &[format!("{:016x}", 1000), format!("{:016x}", 1000)]
        );

        let persisted = load_persisted_state(&dir.0);
        assert!(persisted.hosts.contains_key("mac-mini-m4"));
        assert!(persisted.hosts.contains_key("mac-second"));
        let client = persisted.client.expect("one shared client identity");
        assert_eq!(client.uniqueid, format!("{:016x}", 1000));
    }

    #[tokio::test]
    async fn pair_failure_cancels_remote_kills_exact_pid_and_never_leaks_pin() {
        let dir = TempDir::new("pair-fail");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), true);
        remote.st.lock().unwrap().fail_pair_begin =
            Some((ErrorCode::PinRejected, "Sunshine rejected PIN".into()));
        let runner = MockRunner::new();
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        );

        let err = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), ErrorCode::PinRejected);
        assert_eq!(
            remote.st.lock().unwrap().pair_cancel_calls,
            vec!["mac-mini-m4".to_owned()]
        );
        assert_eq!(runner.killed_pids.lock().unwrap().len(), 1);
        assert!(!portable_ini_path(&host_portable_dir(&dir.0, "mac-mini-m4")).exists());
        let summary = mgr.stream_summary("mac-mini-m4").await;
        assert_eq!(summary.state, LocalStreamState::Error);
        assert!(summary.error.is_some());
    }

    #[tokio::test]
    async fn pair_succeeds_and_kills_exact_pid_when_moonlight_gui_lingers_after_ini_flush() {
        struct LingeringPairRunner {
            killed: Arc<StdMutex<Vec<u32>>>,
        }
        impl MoonlightProcessBackend for LingeringPairRunner {
            fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
            }
            fn spawn_pair(
                &self,
                _exe: &Path,
                cwd: &Path,
                target_ip: IpAddr,
                _pin: &PairPin,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                let ini_path = cwd
                    .join("Moonlight Game Streaming Project")
                    .join("Moonlight.ini");
                let ini = format!(
                    "[General]\ncertificate=\"@ByteArray(CLICERT)\"\nkey=\"@ByteArray(CLIKEY)\"\nuniqueid=deadbeef01234567\nmdns=false\n\n[hosts]\nsize=1\n1\\hostname=mac-mini-m4\n1\\uuid=BBE9347E-769F-4E2C-1A05-443251F05E7A\n1\\mac=AA:BB:CC:DD:EE:FF\n1\\localaddress={target_ip}\n1\\localport=47989\n1\\manualaddress={target_ip}\n1\\manualport=47989\n1\\srvcert=\"@ByteArray(SRVCERT)\"\n1\\nvidiasw=false\n"
                );
                std::fs::write(ini_path, ini).unwrap();
                // 模拟 moonlight-qt 6.2.0 写盘后停留 GUI 不退出（exit_immediately = false）。
                Ok(Box::new(MockProc {
                    pid: 7777,
                    exit_immediately: false,
                    killed_pids: self.killed.clone(),
                    notify: Arc::new(Notify::new()),
                }))
            }
            fn spawn_stream(
                &self,
                _exe: &Path,
                _cwd: &Path,
                _target_ip: IpAddr,
                _opts: &StreamLaunchOpts,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                unreachable!()
            }
            fn place_window(
                &self,
                _pid: u32,
                _device_name: &str,
                _borderless: bool,
            ) -> Result<bool, String> {
                Ok(true)
            }
        }

        let dir = TempDir::new("pair-linger");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let killed = Arc::new(StdMutex::new(Vec::new()));
        let runner = Arc::new(LingeringPairRunner {
            killed: killed.clone(),
        });
        let mgr = StreamManager::new(dir.0.clone(), "CKROG14AIR".into(), remote, runner, None);

        let res = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .expect("lingering GUI pair must succeed once INI flushes");
        assert!(res.paired);
        assert!(mgr.is_paired("mac-mini-m4").await);
        assert_eq!(killed.lock().unwrap().as_slice(), &[7777]);
    }

    #[tokio::test]
    async fn portable_ini_is_removed_after_pair_exit_stop_restart_and_shutdown_without_touching_user_config()
     {
        let dir = TempDir::new("portable-lifecycle");
        let user_dir = TempDir::new("portable-user");
        let user_ini = user_dir.0.join("Moonlight.ini");
        std::fs::write(&user_ini, b"user-owned").unwrap();
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let changed = Arc::new(Notify::new());
        let changed_cb = changed.clone();
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote,
            runner.clone(),
            Some(Arc::new(move |_| changed_cb.notify_waiters())),
        );
        let host_dir = host_portable_dir(&dir.0, "mac-mini-m4");
        let ini = portable_ini_path(&host_dir);
        let bak = crate::win32::atomic::backup_path_for(&ini);

        mgr.pair(LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(15),
        })
        .await
        .expect("pair");
        assert!(!ini.exists(), "paired INI must be temporary");
        assert!(!bak.exists(), "pair must not leave plaintext .bak");
        assert!(load_persisted_state(&dir.0).client.is_some());

        let start_params = || LocalStreamStartParams {
            host_id: "mac-mini-m4".into(),
            display_mode: None,
            resolution: None,
            fps: None,
            bitrate_kbps: None,
            absolute_mouse: None,
            monitor_id: None,
        };
        mgr.start(start_params()).await.expect("first start");
        assert!(ini.is_file(), "start recreates INI");
        std::fs::write(&bak, b"").unwrap();
        let exit_seen = changed.notified();
        tokio::pin!(exit_seen);
        exit_seen.as_mut().enable();
        runner.stream_notifications.lock().unwrap()[0].notify_one();
        tokio::time::timeout(Duration::from_secs(2), &mut exit_seen)
            .await
            .expect("natural exit change");
        assert!(!ini.exists(), "natural exit removes INI");
        assert!(!bak.exists(), "natural exit removes legacy empty .bak");

        mgr.start(start_params()).await.expect("restart for stop");
        assert!(ini.is_file());
        let stop = mgr
            .stop(LocalStreamStopParams {
                host_id: "mac-mini-m4".into(),
                end_remote_session: None,
            })
            .await
            .expect("explicit stop");
        assert!(stop.stopped);
        assert!(!ini.exists(), "explicit stop removes INI");

        mgr.start(start_params())
            .await
            .expect("restart for shutdown");
        assert!(ini.is_file());
        mgr.shutdown().await;
        assert!(!ini.exists(), "shutdown removes INI");
        assert!(!bak.exists());
        assert_eq!(std::fs::read(&user_ini).unwrap(), b"user-owned");
    }

    #[tokio::test]
    async fn fast_exiting_stream_process_transitions_to_idle_and_resolves_monitor_before_spawn() {
        let events = Arc::new(StdMutex::new(Vec::<&'static str>::new()));

        struct OrderedRemote {
            events: Arc<StdMutex<Vec<&'static str>>>,
            inner: Arc<MockRemote>,
        }
        impl StreamRemoteBackend for OrderedRemote {
            fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
                self.inner.host_exists(host_id)
            }
            fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
                self.inner.host_os(host_id)
            }
            fn active_endpoint(
                &self,
                host_id: &str,
            ) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
                self.inner.active_endpoint(host_id)
            }
            fn pair_begin(
                &self,
                host_id: &str,
                pin: PairPin,
                client_name: String,
                timeout_s: u32,
            ) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.pair_begin(host_id, pin, client_name, timeout_s)
            }
            fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.pair_cancel(host_id)
            }
            fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.end_session(host_id)
            }
            fn ensure_capture_target(
                &self,
                host_id: &str,
                target: CaptureTarget,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
                self.inner.ensure_capture_target(host_id, target)
            }
            fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool> {
                self.inner.requires_virtual_capture(host_id)
            }
            fn monitor_device_name(&self, _monitor_id: &str) -> BoxFuture<'_, Option<String>> {
                let ev = self.events.clone();
                Box::pin(async move {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    ev.lock().unwrap().push("monitor_device_name");
                    Some(r"\\.\DISPLAY1".into())
                })
            }
        }

        struct FastExitRunner {
            events: Arc<StdMutex<Vec<&'static str>>>,
            killed: Arc<StdMutex<Vec<u32>>>,
        }
        impl MoonlightProcessBackend for FastExitRunner {
            fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
            }
            fn spawn_pair(
                &self,
                _exe: &Path,
                cwd: &Path,
                target_ip: IpAddr,
                _pin: &PairPin,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                let ini_path = cwd
                    .join("Moonlight Game Streaming Project")
                    .join("Moonlight.ini");
                let ini = format!(
                    "[General]\ncertificate=\"@ByteArray(C)\"\nkey=\"@ByteArray(K)\"\nuniqueid=1122334455667788\nmdns=false\n\n[hosts]\nsize=1\n1\\hostname=mac-mini-m4\n1\\uuid=BBE9347E-769F-4E2C-1A05-443251F05E7A\n1\\mac=AA:BB:CC:DD:EE:FF\n1\\localaddress={target_ip}\n1\\localport=47989\n1\\manualaddress={target_ip}\n1\\manualport=47989\n1\\srvcert=\"@ByteArray(S)\"\n1\\nvidiasw=false\n"
                );
                std::fs::write(ini_path, ini).unwrap();
                Ok(Box::new(MockProc {
                    pid: 8001,
                    exit_immediately: true,
                    killed_pids: self.killed.clone(),
                    notify: Arc::new(Notify::new()),
                }))
            }
            fn spawn_stream(
                &self,
                _exe: &Path,
                _cwd: &Path,
                _target_ip: IpAddr,
                _opts: &StreamLaunchOpts,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                self.events.lock().unwrap().push("spawn_stream");
                // 进程立即退出：验证 exit_task 绝不会早于 Streaming/generation 提交执行而丢弃退出事件。
                Ok(Box::new(MockProc {
                    pid: 8002,
                    exit_immediately: true,
                    killed_pids: self.killed.clone(),
                    notify: Arc::new(Notify::new()),
                }))
            }
            fn place_window(
                &self,
                _pid: u32,
                _device_name: &str,
                _borderless: bool,
            ) -> Result<bool, String> {
                Ok(true)
            }
        }

        let dir = TempDir::new("fast-exit");
        let base_remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let remote = Arc::new(OrderedRemote {
            events: events.clone(),
            inner: base_remote,
        });
        let runner = Arc::new(FastExitRunner {
            events: events.clone(),
            killed: Arc::new(StdMutex::new(Vec::new())),
        });
        let mgr = StreamManager::new(dir.0.clone(), "CKROG14AIR".into(), remote, runner, None);
        mgr.pair(LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(15),
        })
        .await
        .unwrap();

        let started = mgr
            .start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Windowed),
                resolution: Some("1920x1080".into()),
                fps: Some(60),
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: Some("main-4k".into()),
            })
            .await
            .unwrap();
        assert_eq!(started.state, LocalStreamState::Streaming);
        assert_eq!(
            events.lock().unwrap().as_slice(),
            &["monitor_device_name", "spawn_stream"],
            "monitor_device_name must run BEFORE spawn_stream"
        );

        // 等待 exit_task 运行完毕，确认状态可靠回到 Idle。
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        loop {
            if mgr.stream_summary("mac-mini-m4").await.state == LocalStreamState::Idle {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fast-exiting moonlight process stayed stuck in Streaming"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn pair_prepare_error_cancel_during_pair_and_failover_error_never_stick() {
        // 1. prepare_host_portable_dir 失败必须标 Error，绝不卡在 Pairing。
        let dir = TempDir::new("pair-prepare-error");
        // 根目录锁正常持有，但 hosts 路径被文件占满，确保失败发生在准备便携目录阶段。
        std::fs::write(dir.0.join("hosts"), b"not a directory").unwrap();
        let remote1 = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner1 = MockRunner::new();
        let mgr1 = StreamManager::new(dir.0.clone(), "CKROG14AIR".into(), remote1, runner1, None);
        let err = mgr1
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .unwrap_err();
        assert!(matches!(err, StreamError::Internal(_)));
        assert_eq!(
            mgr1.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Error
        );

        // 2. pair 期间 stop_local_only（或 hosts.remove）取消配对：stop 返回 true、调用 pair_cancel、精确 PID 查杀、且绝不落盘。
        struct GatePairRemote {
            entered_pair: Arc<Notify>,
            release_pair: Arc<Notify>,
            pair_cancel_calls: Arc<StdMutex<Vec<String>>>,
        }
        impl StreamRemoteBackend for GatePairRemote {
            fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
                let ok = host_id == "mac-mini-m4";
                Box::pin(async move { ok })
            }
            fn host_os(&self, _host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
                Box::pin(async { Some(LocalOs::Macos) })
            }
            fn active_endpoint(
                &self,
                _host_id: &str,
            ) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
                Box::pin(async {
                    Some((
                        "tb".into(),
                        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 7443),
                    ))
                })
            }
            fn pair_begin(
                &self,
                _host_id: &str,
                _pin: PairPin,
                _client_name: String,
                _timeout_s: u32,
            ) -> BoxFuture<'_, Result<(), StreamError>> {
                let entered = self.entered_pair.clone();
                let release = self.release_pair.clone();
                Box::pin(async move {
                    entered.notify_one();
                    release.notified().await;
                    Ok(())
                })
            }
            fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                let id = host_id.to_owned();
                let calls = self.pair_cancel_calls.clone();
                Box::pin(async move {
                    calls.lock().unwrap().push(id);
                    Ok(())
                })
            }
            fn end_session(&self, _host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                Box::pin(async { Ok(()) })
            }
            fn ensure_capture_target(
                &self,
                _host_id: &str,
                target: CaptureTarget,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
                Box::pin(async move {
                    Ok(EnsureCaptureTargetResult {
                        target,
                        display_id: "1".into(),
                    })
                })
            }
            fn requires_virtual_capture(&self, _host_id: &str) -> BoxFuture<'_, bool> {
                Box::pin(async { false })
            }
            fn monitor_device_name(&self, _monitor_id: &str) -> BoxFuture<'_, Option<String>> {
                Box::pin(async { None })
            }
        }

        let dir2 = TempDir::new("pair-cancel-inflight");
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let cancel_calls = Arc::new(StdMutex::new(Vec::new()));
        let remote2 = Arc::new(GatePairRemote {
            entered_pair: entered.clone(),
            release_pair: release.clone(),
            pair_cancel_calls: cancel_calls.clone(),
        });
        let runner2 = MockRunner::new();
        let mgr2 = Arc::new(StreamManager::new(
            dir2.0.clone(),
            "CKROG14AIR".into(),
            remote2,
            runner2.clone(),
            None,
        ));
        let mgr2_pair = mgr2.clone();
        let pair_task = tokio::spawn(async move {
            mgr2_pair
                .pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(15),
                })
                .await
        });
        entered.notified().await;

        let stop_res = mgr2
            .stop(LocalStreamStopParams {
                host_id: "mac-mini-m4".into(),
                end_remote_session: None,
            })
            .await
            .unwrap();
        assert!(
            stop_res.stopped,
            "stop during Pairing must report stopped=true"
        );
        assert_eq!(
            mgr2.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Idle
        );

        release.notify_one();
        let pair_res = pair_task.await.unwrap();
        assert!(pair_res.is_err(), "cancelled pairing must not succeed");
        assert!(
            !mgr2.is_paired("mac-mini-m4").await,
            "cancelled pairing must not persist paired host"
        );
        assert_eq!(
            cancel_calls.lock().unwrap().as_slice(),
            &["mac-mini-m4".to_owned()]
        );
        assert_eq!(runner2.killed_pids.lock().unwrap().len(), 1);
        assert!(!portable_ini_path(&host_portable_dir(&dir2.0, "mac-mini-m4")).exists());

        // 3. on_active_endpoint_changed 遇到 opts == None 或 launch 失败必须转 Error，绝不卡在 Failover。
        {
            let mut guard = mgr2.inner.lock().await;
            let sess = guard.sessions.entry("mac-mini-m4".into()).or_default();
            sess.state = LocalStreamState::Streaming;
            sess.opts = None;
            sess.endpoint_id = Some("tb".into());
            sess.addr = Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)));
        }
        mgr2.on_active_endpoint_changed(
            "mac-mini-m4",
            "lan".into(),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169)), 7443),
        )
        .await;
        assert_eq!(
            mgr2.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Error
        );

        // launch 失败（未配对）也必须从 Failover 转到 Error。
        {
            let mut guard = mgr2.inner.lock().await;
            let sess = guard.sessions.entry("mac-mini-m4".into()).or_default();
            sess.state = LocalStreamState::Streaming;
            sess.opts = Some(StreamLaunchOpts {
                display_mode: LocalStreamDisplayMode::Windowed,
                resolution: None,
                fps: None,
                bitrate_kbps: None,
                absolute_mouse: false,
                monitor_id: None,
            });
            sess.endpoint_id = Some("tb".into());
            sess.addr = Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)));
        }
        mgr2.on_active_endpoint_changed(
            "mac-mini-m4",
            "lan".into(),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169)), 7443),
        )
        .await;
        assert_eq!(
            mgr2.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Error
        );
    }

    #[test]
    fn stream_summary_caches_moonlight_version_and_does_not_starve_tokio_worker() {
        use std::sync::atomic::AtomicUsize;

        struct SlowLocateRunner {
            calls: Arc<AtomicUsize>,
        }
        impl MoonlightProcessBackend for SlowLocateRunner {
            fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(120));
                Some((PathBuf::from("Moonlight.exe"), "6.2.0".into()))
            }
            fn spawn_pair(
                &self,
                _exe: &Path,
                _cwd: &Path,
                _target_ip: IpAddr,
                _pin: &PairPin,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                unreachable!()
            }
            fn spawn_stream(
                &self,
                _exe: &Path,
                _cwd: &Path,
                _target_ip: IpAddr,
                _opts: &StreamLaunchOpts,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                unreachable!()
            }
            fn place_window(
                &self,
                _pid: u32,
                _device_name: &str,
                _borderless: bool,
            ) -> Result<bool, String> {
                Ok(true)
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("single-worker runtime");
        rt.block_on(async {
            let dir = TempDir::new("cache-version");
            let calls = Arc::new(AtomicUsize::new(0));
            let mgr = Arc::new(StreamManager::new(
                dir.0.clone(),
                "CKROG14AIR".into(),
                MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false),
                Arc::new(SlowLocateRunner {
                    calls: calls.clone(),
                }),
                None,
            ));

            // 在单线程 Tokio runtime 上触发首次 stream_summary，同时跑 20ms 定时器验证未被阻塞。
            let mgr_bg = mgr.clone();
            let summary_task =
                tokio::spawn(async move { mgr_bg.stream_summary("mac-mini-m4").await });
            tokio::task::yield_now().await;

            let t0 = std::time::Instant::now();
            tokio::time::sleep(Duration::from_millis(20)).await;
            let timer_elapsed = t0.elapsed();
            assert!(
                timer_elapsed < Duration::from_millis(80),
                "20ms Tokio timer starved by locate_and_version ({timer_elapsed:?})"
            );

            let first = summary_task.await.unwrap();
            assert_eq!(first.moonlight_version.as_deref(), Some("6.2.0"));
            for _ in 0..4 {
                let s = mgr.stream_summary("mac-mini-m4").await;
                assert_eq!(s.moonlight_version.as_deref(), Some("6.2.0"));
            }
            assert_eq!(
                calls.load(Ordering::Relaxed),
                1,
                "locate_and_version must be cached across stream_summary calls"
            );
        });
    }

    #[tokio::test]
    async fn review_r2_state_guards_immediate_pair_cancel_and_no_resurrection() {
        use std::sync::atomic::AtomicUsize;

        // 1. [high #1] Streaming 时拒绝 pair（InvalidParams）；Pairing 时拒绝 start（PairBusy）。
        let dir = TempDir::new("r2-guards");
        let remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let runner = MockRunner::new();
        let mgr = Arc::new(StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            remote.clone(),
            runner.clone(),
            None,
        ));
        mgr.pair(LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(15),
        })
        .await
        .unwrap();
        mgr.start(LocalStreamStartParams {
            host_id: "mac-mini-m4".into(),
            display_mode: Some(LocalStreamDisplayMode::Windowed),
            resolution: Some("1920x1080".into()),
            fps: Some(60),
            bitrate_kbps: None,
            absolute_mouse: None,
            monitor_id: None,
        })
        .await
        .unwrap();

        let pair_while_streaming = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .unwrap_err();
        assert_eq!(pair_while_streaming.error_code(), ErrorCode::InvalidParams);
        assert!(
            mgr.is_streaming("mac-mini-m4").await,
            "rejected pair must leave active stream untouched"
        );
        mgr.stop(LocalStreamStopParams {
            host_id: "mac-mini-m4".into(),
            end_remote_session: Some(false),
        })
        .await
        .unwrap();

        // 2. [high #1 + high #2] 挂起的 pair_begin 期间：
        //    - start() 返回 PairBusy
        //    - sess.process / sess.pid / sess.pair_cancel 已登记
        //    - stop() 立即唤醒并取消 pair_begin（无需等待超时），精确查杀 pair_proc，并清空会话字段。
        struct HungPairRemote {
            entered: Arc<Notify>,
            pair_cancel_calls: Arc<StdMutex<Vec<String>>>,
        }
        impl StreamRemoteBackend for HungPairRemote {
            fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
                let ok = host_id == "mac-mini-m4";
                Box::pin(async move { ok })
            }
            fn host_os(&self, _host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
                Box::pin(async { Some(LocalOs::Macos) })
            }
            fn active_endpoint(
                &self,
                _host_id: &str,
            ) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
                Box::pin(async {
                    Some((
                        "tb".into(),
                        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 7443),
                    ))
                })
            }
            fn pair_begin(
                &self,
                _host_id: &str,
                _pin: PairPin,
                _client_name: String,
                _timeout_s: u32,
            ) -> BoxFuture<'_, Result<(), StreamError>> {
                let entered = self.entered.clone();
                Box::pin(async move {
                    entered.notify_one();
                    std::future::pending::<Result<(), StreamError>>().await
                })
            }
            fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                let id = host_id.to_owned();
                let calls = self.pair_cancel_calls.clone();
                Box::pin(async move {
                    calls.lock().unwrap().push(id);
                    Ok(())
                })
            }
            fn end_session(&self, _host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                Box::pin(async { Ok(()) })
            }
            fn ensure_capture_target(
                &self,
                _host_id: &str,
                target: CaptureTarget,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
                Box::pin(async move {
                    Ok(EnsureCaptureTargetResult {
                        target,
                        display_id: "1".into(),
                    })
                })
            }
            fn requires_virtual_capture(&self, _host_id: &str) -> BoxFuture<'_, bool> {
                Box::pin(async { false })
            }
            fn monitor_device_name(&self, _monitor_id: &str) -> BoxFuture<'_, Option<String>> {
                Box::pin(async { None })
            }
        }

        let dir2 = TempDir::new("r2-hung-pair");
        let entered = Arc::new(Notify::new());
        let cancel_calls = Arc::new(StdMutex::new(Vec::new()));
        let runner2 = MockRunner::new();
        let mgr2 = Arc::new(StreamManager::new(
            dir2.0.clone(),
            "CKROG14AIR".into(),
            Arc::new(HungPairRemote {
                entered: entered.clone(),
                pair_cancel_calls: cancel_calls.clone(),
            }),
            runner2.clone(),
            None,
        ));
        let mgr2_pair = mgr2.clone();
        let pair_task = tokio::spawn(async move {
            mgr2_pair
                .pair(LocalStreamPairParams {
                    host_id: "mac-mini-m4".into(),
                    timeout_s: Some(30),
                })
                .await
        });
        entered.notified().await;

        // Pairing 期间 sess.process & sess.pid 已登记，且 start() 被 PairBusy 拒绝。
        {
            let guard = mgr2.inner.lock().await;
            let sess = guard.sessions.get("mac-mini-m4").unwrap();
            assert_eq!(sess.state, LocalStreamState::Pairing);
            assert!(sess.pid.is_some());
            assert!(sess.process.is_some());
            assert!(sess.pair_cancel.is_some());
        }
        let start_while_pairing = mgr2
            .start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Windowed),
                resolution: None,
                fps: None,
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: None,
            })
            .await
            .unwrap_err();
        assert_eq!(start_while_pairing.error_code(), ErrorCode::PairBusy);

        // stop() 必须立即中断挂起 30s 的 pair_begin（< 300ms），查杀 pair_proc 且不落盘。
        let t0 = std::time::Instant::now();
        let stopped = mgr2
            .stop(LocalStreamStopParams {
                host_id: "mac-mini-m4".into(),
                end_remote_session: Some(false),
            })
            .await
            .unwrap();
        assert!(stopped.stopped);
        let pair_out = tokio::time::timeout(Duration::from_millis(300), pair_task)
            .await
            .expect("stop() must cancel pair_begin immediately instead of waiting 30s")
            .unwrap();
        assert!(pair_out.is_err());
        assert!(t0.elapsed() < Duration::from_millis(300));
        assert!(!mgr2.is_paired("mac-mini-m4").await);
        assert_eq!(
            cancel_calls.lock().unwrap().as_slice(),
            &["mac-mini-m4".to_owned()]
        );
        assert_eq!(runner2.killed_pids.lock().unwrap().len(), 1);
        {
            let guard = mgr2.inner.lock().await;
            let sess = guard.sessions.get("mac-mini-m4").unwrap();
            assert_eq!(sess.state, LocalStreamState::Idle);
            assert!(sess.pid.is_none());
            assert!(sess.process.is_none());
            assert!(sess.pair_cancel.is_none());
        }

        // 3. [high #3] failover 与 D1 resume 在等待 monitor_device_name 期间遭遇 stop()，
        //    必须校验 expected_gen 放弃启动，绝不复活已停止的串流。
        struct GatedMonitorRemote {
            inner: Arc<MockRemote>,
            gate_enabled: Arc<std::sync::atomic::AtomicBool>,
            entered: Arc<Notify>,
            release: Arc<Notify>,
        }
        impl StreamRemoteBackend for GatedMonitorRemote {
            fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
                self.inner.host_exists(host_id)
            }
            fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
                self.inner.host_os(host_id)
            }
            fn active_endpoint(
                &self,
                host_id: &str,
            ) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
                self.inner.active_endpoint(host_id)
            }
            fn pair_begin(
                &self,
                host_id: &str,
                pin: PairPin,
                client_name: String,
                timeout_s: u32,
            ) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.pair_begin(host_id, pin, client_name, timeout_s)
            }
            fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.pair_cancel(host_id)
            }
            fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.end_session(host_id)
            }
            fn ensure_capture_target(
                &self,
                host_id: &str,
                target: CaptureTarget,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
                self.inner.ensure_capture_target(host_id, target)
            }
            fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool> {
                self.inner.requires_virtual_capture(host_id)
            }
            fn monitor_device_name(&self, _monitor_id: &str) -> BoxFuture<'_, Option<String>> {
                let gate = self.gate_enabled.load(Ordering::SeqCst);
                let entered = self.entered.clone();
                let release = self.release.clone();
                Box::pin(async move {
                    if gate {
                        entered.notify_one();
                        release.notified().await;
                    }
                    Some(r"\\.\DISPLAY1".into())
                })
            }
        }

        struct CountingRunner {
            inner: Arc<MockRunner>,
            stream_spawns: Arc<AtomicUsize>,
        }
        impl MoonlightProcessBackend for CountingRunner {
            fn locate_and_version(&self) -> Option<(PathBuf, String)> {
                self.inner.locate_and_version()
            }
            fn spawn_pair(
                &self,
                exe: &Path,
                cwd: &Path,
                target_ip: IpAddr,
                pin: &PairPin,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                self.inner.spawn_pair(exe, cwd, target_ip, pin)
            }
            fn spawn_stream(
                &self,
                exe: &Path,
                cwd: &Path,
                target_ip: IpAddr,
                opts: &StreamLaunchOpts,
            ) -> Result<Box<dyn SpawnedProcess>, StreamError> {
                self.stream_spawns.fetch_add(1, Ordering::SeqCst);
                self.inner.spawn_stream(exe, cwd, target_ip, opts)
            }
            fn place_window(
                &self,
                pid: u32,
                device_name: &str,
                borderless: bool,
            ) -> Result<bool, String> {
                self.inner.place_window(pid, device_name, borderless)
            }
        }

        let dir3 = TempDir::new("r2-no-resurrect");
        let gate_enabled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mon_entered = Arc::new(Notify::new());
        let mon_release = Arc::new(Notify::new());
        let stream_spawns = Arc::new(AtomicUsize::new(0));
        let mgr3 = Arc::new(StreamManager::new(
            dir3.0.clone(),
            "CKROG14AIR".into(),
            Arc::new(GatedMonitorRemote {
                inner: MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false),
                gate_enabled: gate_enabled.clone(),
                entered: mon_entered.clone(),
                release: mon_release.clone(),
            }),
            Arc::new(CountingRunner {
                inner: MockRunner::new(),
                stream_spawns: stream_spawns.clone(),
            }),
            None,
        ));
        mgr3.pair(LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(15),
        })
        .await
        .unwrap();
        mgr3.start(LocalStreamStartParams {
            host_id: "mac-mini-m4".into(),
            display_mode: Some(LocalStreamDisplayMode::Windowed),
            resolution: Some("1920x1080".into()),
            fps: Some(60),
            bitrate_kbps: None,
            absolute_mouse: None,
            monitor_id: Some("main-4k".into()),
        })
        .await
        .unwrap();
        assert_eq!(stream_spawns.load(Ordering::SeqCst), 1);

        // 3a. Failover 竞态：在 monitor_device_name 挂起期间 stop()，释放后绝不复活。
        gate_enabled.store(true, Ordering::SeqCst);
        let mgr3_fo = mgr3.clone();
        let fo_task = tokio::spawn(async move {
            mgr3_fo
                .on_active_endpoint_changed(
                    "mac-mini-m4",
                    "lan".into(),
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 100, 169)), 7443),
                )
                .await;
        });
        mon_entered.notified().await;
        mgr3.stop(LocalStreamStopParams {
            host_id: "mac-mini-m4".into(),
            end_remote_session: Some(false),
        })
        .await
        .unwrap();
        mon_release.notify_one();
        fo_task.await.unwrap();
        assert_eq!(
            stream_spawns.load(Ordering::SeqCst),
            1,
            "stopped failover must not resurrect moonlight"
        );
        assert_eq!(
            mgr3.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Idle
        );

        // 3b. D1 resume 竞态：先重新启动 -> D1 切到 mac 挂起 -> D1 切回 master-windows 触发 resume，
        //     在 monitor_device_name 挂起期间 stop()，释放后绝不复活。
        gate_enabled.store(false, Ordering::SeqCst);
        mgr3.start(LocalStreamStartParams {
            host_id: "mac-mini-m4".into(),
            display_mode: Some(LocalStreamDisplayMode::Windowed),
            resolution: Some("1920x1080".into()),
            fps: Some(60),
            bitrate_kbps: None,
            absolute_mouse: None,
            monitor_id: Some("main-4k".into()),
        })
        .await
        .unwrap();
        assert_eq!(stream_spawns.load(Ordering::SeqCst), 2);
        mgr3.on_display_owner_changed("edid-main-4k", Some("mac-mini-m4"))
            .await;
        assert!(!mgr3.is_streaming("mac-mini-m4").await);

        gate_enabled.store(true, Ordering::SeqCst);
        let mgr3_d1 = mgr3.clone();
        let d1_task = tokio::spawn(async move {
            mgr3_d1
                .on_display_owner_changed("edid-main-4k", Some(crate::display::MASTER_HOST_ID))
                .await;
        });
        mon_entered.notified().await;
        mgr3.stop(LocalStreamStopParams {
            host_id: "mac-mini-m4".into(),
            end_remote_session: Some(false),
        })
        .await
        .unwrap();
        mon_release.notify_one();
        d1_task.await.unwrap();
        assert_eq!(
            stream_spawns.load(Ordering::SeqCst),
            2,
            "stopped D1 resume must not resurrect moonlight"
        );
        assert_eq!(
            mgr3.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Idle
        );
    }

    #[tokio::test]
    async fn host_removed_without_stop_does_not_leave_pairing_or_starting_stuck() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        struct FlippingHostRemote {
            inner: Arc<MockRemote>,
            exists: Arc<AtomicBool>,
            flip_false_on_pair_begin: Arc<AtomicBool>,
            flip_false_after_n_exists: Arc<AtomicUsize>,
            exists_calls: Arc<AtomicUsize>,
        }
        impl StreamRemoteBackend for FlippingHostRemote {
            fn host_exists(&self, host_id: &str) -> BoxFuture<'_, bool> {
                let n = self.exists_calls.fetch_add(1, Ordering::SeqCst) + 1;
                let threshold = self.flip_false_after_n_exists.load(Ordering::SeqCst);
                if threshold > 0 && n >= threshold {
                    self.exists.store(false, Ordering::SeqCst);
                }
                let ok = host_id == "mac-mini-m4" && self.exists.load(Ordering::SeqCst);
                Box::pin(async move { ok })
            }
            fn host_os(&self, host_id: &str) -> BoxFuture<'_, Option<LocalOs>> {
                self.inner.host_os(host_id)
            }
            fn active_endpoint(
                &self,
                host_id: &str,
            ) -> BoxFuture<'_, Option<(String, SocketAddr)>> {
                self.inner.active_endpoint(host_id)
            }
            fn pair_begin(
                &self,
                host_id: &str,
                pin: PairPin,
                client_name: String,
                timeout_s: u32,
            ) -> BoxFuture<'_, Result<(), StreamError>> {
                if self.flip_false_on_pair_begin.load(Ordering::SeqCst) {
                    // 模拟 hosts.toml 热重载移除主机：host_exists 变为 false，但未调用 stop_local_only。
                    self.exists.store(false, Ordering::SeqCst);
                }
                self.inner.pair_begin(host_id, pin, client_name, timeout_s)
            }
            fn pair_cancel(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.pair_cancel(host_id)
            }
            fn end_session(&self, host_id: &str) -> BoxFuture<'_, Result<(), StreamError>> {
                self.inner.end_session(host_id)
            }
            fn ensure_capture_target(
                &self,
                host_id: &str,
                target: CaptureTarget,
            ) -> BoxFuture<'_, Result<EnsureCaptureTargetResult, StreamError>> {
                self.inner.ensure_capture_target(host_id, target)
            }
            fn requires_virtual_capture(&self, host_id: &str) -> BoxFuture<'_, bool> {
                self.inner.requires_virtual_capture(host_id)
            }
            fn monitor_device_name(&self, monitor_id: &str) -> BoxFuture<'_, Option<String>> {
                self.inner.monitor_device_name(monitor_id)
            }
        }

        let dir = TempDir::new("r3-host-removed");
        let base_remote = MockRemote::with_mac(Ipv4Addr::new(10, 0, 0, 2), false);
        let exists = Arc::new(AtomicBool::new(true));
        let flip_on_pair_begin = Arc::new(AtomicBool::new(true));
        let flip_after_n = Arc::new(AtomicUsize::new(0));
        let exists_calls = Arc::new(AtomicUsize::new(0));
        let runner = MockRunner::new();
        let mgr = StreamManager::new(
            dir.0.clone(),
            "CKROG14AIR".into(),
            Arc::new(FlippingHostRemote {
                inner: base_remote.clone(),
                exists: exists.clone(),
                flip_false_on_pair_begin: flip_on_pair_begin.clone(),
                flip_false_after_n_exists: flip_after_n.clone(),
                exists_calls: exists_calls.clone(),
            }),
            runner.clone(),
            None,
        );

        // 1. pair 期间 host_exists 翻转为 false（无 stop_local_only）：
        //    必须杀掉 pair_proc、调用 pair_cancel、把状态从 Pairing 复位为 Error（is_streaming == false）。
        let pair_err = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .unwrap_err();
        assert_eq!(pair_err.error_code(), ErrorCode::Internal);
        assert!(!mgr.is_streaming("mac-mini-m4").await);
        assert_eq!(
            mgr.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Error
        );
        assert_eq!(runner.killed_pids.lock().unwrap().len(), 1);
        assert!(!mgr.is_paired("mac-mini-m4").await);

        // 重新加入主机后，再次 pair 必须成功（证明未卡在 Pairing）。
        flip_on_pair_begin.store(false, Ordering::SeqCst);
        exists.store(true, Ordering::SeqCst);
        let paired = mgr
            .pair(LocalStreamPairParams {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(15),
            })
            .await
            .expect("re-added host pair must succeed");
        assert!(paired.paired);

        // 2. start -> launch_on_endpoint 的 prepare_host_dir 之后、spawn_stream 之前
        //    （第 3 次 host_exists 调用：1=start(), 2=launch_on_endpoint() 入口, 3=still_valid_before_spawn）
        //    host_exists 翻转为 false（无 stop_local_only）：
        //    必须把状态从 Starting 复位为 Error（is_streaming == false），且不启动 moonlight。
        exists_calls.store(0, Ordering::SeqCst);
        flip_after_n.store(3, Ordering::SeqCst);
        let start_err = mgr
            .start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Windowed),
                resolution: Some("1920x1080".into()),
                fps: Some(60),
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: None,
            })
            .await
            .unwrap_err();
        assert_eq!(start_err.error_code(), ErrorCode::Internal);
        assert!(!mgr.is_streaming("mac-mini-m4").await);
        assert_eq!(
            mgr.stream_summary("mac-mini-m4").await.state,
            LocalStreamState::Error
        );

        // 重新加入主机后，再次 start 必须成功（证明未卡在 Starting）。
        flip_after_n.store(0, Ordering::SeqCst);
        exists.store(true, Ordering::SeqCst);
        let started = mgr
            .start(LocalStreamStartParams {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Windowed),
                resolution: Some("1920x1080".into()),
                fps: Some(60),
                bitrate_kbps: None,
                absolute_mouse: None,
                monitor_id: None,
            })
            .await
            .expect("re-added host start must succeed");
        assert_eq!(started.state, LocalStreamState::Streaming);
        mgr.shutdown().await;
    }
}
