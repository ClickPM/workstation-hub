//! 加固版 SSH 远程引导流水线（04 § 1.1、E15、规则 7 / 8 / 9）。
//!
//! 安全不变量：
//! 1. 严禁 `StrictHostKeyChecking=no` / `accept-new`；始终固定传递
//!    `-o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -- <target> <固定命令>`。
//! 2. 输入校验严格拒绝以 `-` 开头的目标（防 `-oProxyCommand=…` 参数注入）与所有控制字符/shell 元字符。
//! 3. 未知主机密钥采用两段式非阻塞确认：先返回 `HostKeyConfirmationRequired` + `SHA256:...` 指纹，
//!    人工核对后带 `confirm_host_key` 重调并核验单行合法性与指纹一致，才原子追加至 `known_hosts`。
//! 4. 远端安装脚本 `extras/install.sh` 内嵌并强制规范化为 LF，参数只经 stdin JSON 传递，不拼接 shell 字符串。
//! 5. 任何阶段失败或被 `cancel` 中止，均终止 `ssh.exe`/`scp.exe` 子进程、尽力触发远端回滚并清理 `0700` staging 目录。

use crate::check::{CheckOptions, check_host_endpoints};
use crate::registry::{HostRegistry, RegistryEnvironment};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::sync::{Mutex as TokioMutex, mpsc, watch};
use ws_core::HostId;
use ws_core::channel::{Egress, NetEnvironment};
use ws_core::client::{ConnectOptions, connect_control};
use ws_core::identity::Identity;
use ws_proto::config::hosts::{EndpointConfig, HostConfig, LinkKind, Os, SpkiSha256};
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{
    LocalBootstrapProgress, LocalBootstrapStatus, LocalCancelBootstrapResult, LocalCheckStatus,
    LocalEndpointSpec, LocalHostKeyConfirmation, LocalHostsBootstrapParams,
    LocalHostsBootstrapResult, LocalLinkKind, LocalOs,
};
use ws_proto::wire::ids::RequestId;
use ws_proto::wire::rpc::{
    Delivery, HostPrivacyStatusParams, HostPrivacyStatusResult, PermissionStatus, RpcCall,
    RpcResult,
};

/// 内嵌远端原子安装脚本正本（`extras/install.sh`）。
const INSTALL_SH_RAW: &str = include_str!("../../../extras/install.sh");

/// 返回严格 LF（`\n`）行尾的 `install.sh` 文本，规避 Windows `core.autocrlf=true` 污染 Linux/macOS。
pub fn normalized_install_sh() -> String {
    INSTALL_SH_RAW.replace("\r\n", "\n")
}

/// 引导阶段错误。
#[derive(Debug, Error)]
pub enum BootstrapError {
    /// 目标或参数非法（含 `-oProxyCommand=` 注入拒绝）。
    #[error("invalid bootstrap parameter: {0}")]
    InvalidParams(String),
    /// 主机密钥确认载荷与探测结果或指纹不一致。
    #[error("host key verification failed: {0}")]
    HostKeyValidation(String),
    /// SSH / SCP / 远端执行失败。
    #[error("SSH bootstrap failed: {0}")]
    Remote(String),
    /// 本地 I/O 或构件错误。
    #[error("local bootstrap I/O error: {0}")]
    Io(String),
    /// 部署引导构件不可用。
    #[error("deployment bootstrap artifact unavailable")]
    ArtifactUnavailable,
    /// 引导已被用户取消。
    #[error("bootstrap cancelled")]
    Cancelled,
}

impl BootstrapError {
    /// 映射为协议错误码。
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::InvalidParams(_) | Self::HostKeyValidation(_) => ErrorCode::InvalidParams,
            Self::ArtifactUnavailable => ErrorCode::NotSupported,
            Self::Remote(_) | Self::Io(_) | Self::Cancelled => ErrorCode::Internal,
        }
    }

    /// 可展示给 opt-in UI 的固定错误摘要；绝不携带远端 stdout/stderr、路径或目标。
    pub fn public_summary(&self) -> &'static str {
        match self {
            Self::InvalidParams(_) => "invalid SSH target or bootstrap configuration",
            Self::HostKeyValidation(_) => "SSH host key confirmation did not match",
            Self::Remote(_) => "SSH operation failed",
            Self::Io(_) => "bootstrap local I/O failed",
            Self::ArtifactUnavailable => "deployment bootstrap artifact unavailable",
            Self::Cancelled => "bootstrap cancelled",
        }
    }
}

/// `hosts.bootstrap` opt-in 进度与取消观察者。
///
/// `request_id` 必须与原请求 wire bytes 完全一致；`steps` 只接收固定阶段号，
/// `cancel` 用于同连接取消或断连后的普通取消/回滚。
#[derive(Clone)]
pub struct BootstrapObserver {
    /// 原始 `hosts.bootstrap` 请求 id。
    pub request_id: RequestId,
    /// 有界进度发送端（8 个阶段帧足够覆盖全部进度）。
    pub steps: mpsc::Sender<LocalBootstrapProgress>,
    /// 该连接 / 该任务的取消信号。
    pub cancel: watch::Sender<bool>,
}

/// 经严格校验的 SSH 引导目标（`04 § 1.1` 第 0 步）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapTarget {
    /// 原始校验后的目标字符串（持久化入 `hosts.toml.ssh_bootstrap_target`）。
    pub raw: String,
    /// 可选用户名（`^[a-z_][a-z0-9_.-]*$`）。
    pub user: Option<String>,
    /// 主机名、IP 或 `~/.ssh/config` 别名（IPv6 不含方括号）。
    pub host: String,
    /// 是否为 IPv6 字面量。
    pub is_ipv6: bool,
    /// 可选显式 SSH 端口（`1..=65535`）。
    pub port: Option<u16>,
}

impl BootstrapTarget {
    /// 解析并严格校验 `ssh://[user@]host[:port]` 或 `~/.ssh/config` 别名。
    pub fn parse(input: &str) -> Result<Self, BootstrapError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(BootstrapError::InvalidParams(
                "ssh_target must not be empty".into(),
            ));
        }
        if trimmed.starts_with('-') {
            return Err(BootstrapError::InvalidParams(
                "ssh_target must not start with '-'".into(),
            ));
        }
        if trimmed
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
        {
            return Err(BootstrapError::InvalidParams(
                "ssh_target contains whitespace or control characters".into(),
            ));
        }
        if trimmed.bytes().any(|b| {
            matches!(
                b,
                b';' | b'|'
                    | b'&'
                    | b'$'
                    | b'`'
                    | b'<'
                    | b'>'
                    | b'('
                    | b')'
                    | b'\''
                    | b'"'
                    | b'\\'
                    | b'*'
                    | b'?'
                    | b'!'
                    | b'~'
                    | b'#'
            )
        }) {
            return Err(BootstrapError::InvalidParams(
                "ssh_target contains forbidden shell metacharacters".into(),
            ));
        }

        if let Some(rest) = trimmed.strip_prefix("ssh://") {
            if rest.is_empty() || rest.contains('/') {
                return Err(BootstrapError::InvalidParams(
                    "ssh:// URI must not contain path segments or be empty".into(),
                ));
            }
            let (user, host_port) = match rest.split_once('@') {
                Some((u, hp)) => {
                    validate_ssh_user(u)?;
                    (Some(u.to_owned()), hp)
                }
                None => (None, rest),
            };
            let (host, is_ipv6, port) = parse_host_and_port(host_port)?;
            Ok(Self {
                raw: trimmed.to_owned(),
                user,
                host,
                is_ipv6,
                port,
            })
        } else {
            if trimmed.contains("://") || trimmed.contains('/') || trimmed.contains('@') {
                return Err(BootstrapError::InvalidParams(
                    "plain ssh_target must be an ~/.ssh/config alias or use ssh://[user@]host[:port]"
                        .into(),
                ));
            }
            let (host, is_ipv6, port) = parse_host_and_port(trimmed)?;
            if port.is_some() {
                return Err(BootstrapError::InvalidParams(
                    "port requires ssh://host:port syntax".into(),
                ));
            }
            Ok(Self {
                raw: trimmed.to_owned(),
                user: None,
                host,
                is_ipv6,
                port: None,
            })
        }
    }

    /// 供 `ssh.exe -- <dest>` 使用的目标字符串。
    pub fn ssh_dest(&self) -> String {
        match &self.user {
            Some(u) => format!("{u}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// 供 `scp.exe -- <local> <dest>` 使用的远端路径写法（IPv6 自动带方括号）。
    pub fn scp_dest(&self, remote_path: &str) -> String {
        let host_part = if self.is_ipv6 {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match &self.user {
            Some(u) => format!("{u}@{host_part}:{remote_path}"),
            None => format!("{host_part}:{remote_path}"),
        }
    }
}

fn validate_ssh_user(user: &str) -> Result<(), BootstrapError> {
    let mut bytes = user.bytes();
    let Some(first) = bytes.next() else {
        return Err(BootstrapError::InvalidParams(
            "ssh user must not be empty".into(),
        ));
    };
    if !(first.is_ascii_lowercase() || first == b'_') {
        return Err(BootstrapError::InvalidParams(format!(
            "invalid ssh user '{user}': must start with [a-z_]"
        )));
    }
    if !bytes
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(BootstrapError::InvalidParams(format!(
            "invalid ssh user '{user}': illegal character"
        )));
    }
    Ok(())
}

fn parse_host_and_port(host_port: &str) -> Result<(String, bool, Option<u16>), BootstrapError> {
    if host_port.is_empty() {
        return Err(BootstrapError::InvalidParams("ssh host is empty".into()));
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let Some((ip_str, rest)) = after_open.split_once(']') else {
            return Err(BootstrapError::InvalidParams(
                "unclosed IPv6 bracket in ssh_target".into(),
            ));
        };
        if ip_str.parse::<Ipv6Addr>().is_err() {
            return Err(BootstrapError::InvalidParams(format!(
                "invalid IPv6 literal in ssh_target: {ip_str}"
            )));
        }
        let port = if rest.is_empty() {
            None
        } else if let Some(port_str) = rest.strip_prefix(':') {
            Some(parse_port(port_str)?)
        } else {
            return Err(BootstrapError::InvalidParams(
                "unexpected characters after IPv6 bracket".into(),
            ));
        };
        return Ok((ip_str.to_owned(), true, port));
    }

    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h, Some(parse_port(p)?)),
        None => (host_port, None),
    };
    if host.is_empty() || host.starts_with('-') {
        return Err(BootstrapError::InvalidParams(
            "ssh host must be non-empty and must not start with '-'".into(),
        ));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(BootstrapError::InvalidParams(format!(
            "invalid ssh host '{host}': only [A-Za-z0-9._-] allowed"
        )));
    }
    Ok((host.to_owned(), false, port))
}

fn parse_port(raw: &str) -> Result<u16, BootstrapError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BootstrapError::InvalidParams(format!(
            "invalid ssh port '{raw}'"
        )));
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| BootstrapError::InvalidParams(format!("ssh port out of range: '{raw}'")))?;
    if port == 0 {
        return Err(BootstrapError::InvalidParams(
            "ssh port must be in 1..=65535".into(),
        ));
    }
    Ok(port)
}

/// 引导行为配置（生产默认指向真实 `~/.ssh/known_hosts` / `$HOME` / 7443；隔离测试可注入临时路径与端口）。
#[derive(Clone, Debug)]
pub struct BootstrapOptions {
    /// 覆盖 `known_hosts` 路径；`None` 时使用当前用户 `~/.ssh/known_hosts`。
    pub known_hosts_path: Option<PathBuf>,
    /// 覆盖远端 `install_root`（必须位于远端 `$HOME` 内）；`None` 时安装至远端 `$HOME`。
    pub install_root: Option<String>,
    /// 是否由 `install.sh` 注册 LaunchAgent / systemd user 服务（默认 `true`）。
    pub register_service: bool,
    /// 目标端口（默认 `7443`，隔离测试可用 `17443`）。
    pub listen_port: u16,
    /// 可选覆盖传给 `install.sh` 的 `expected_sha256`（仅用于负向篡改校验测试，生产为 `None`）。
    pub expected_sha256_override: Option<String>,
    /// 单条 SSH 命令超时（默认 30 s）。
    pub ssh_timeout: Duration,
    /// `scp` 上传超时（默认 120 s）。
    pub scp_timeout: Duration,
    /// 收尾 `hosts check` 参数。
    pub check_options: CheckOptions,
    /// 写入远端 `trust.toml` 的主控标签（仅安全字符）。
    pub master_label: String,
    /// 部署时指定的引导构件目录；`None` 表示未配置。
    pub artifact_dir: Option<PathBuf>,
}

fn resolve_artifact_path(
    explicit: Option<&str>,
    dir: Option<&Path>,
    os: Os,
    arch: &str,
) -> Result<PathBuf, BootstrapError> {
    if let Some(path) = explicit {
        return Ok(PathBuf::from(path));
    }
    let dir = dir
        .filter(|path| path.is_absolute())
        .ok_or(BootstrapError::ArtifactUnavailable)?;
    let filename = match (os, arch) {
        (Os::Macos, "arm64" | "aarch64") => "ws-daemon-macos-arm64.tar.gz",
        (Os::Linux, "x86_64") => "ws-daemon-linux-x86_64",
        (Os::Linux, "aarch64") => "ws-daemon-linux-aarch64",
        _ => return Err(BootstrapError::ArtifactUnavailable),
    };
    Ok(dir.join(filename))
}

impl Default for BootstrapOptions {
    fn default() -> Self {
        Self {
            known_hosts_path: None,
            install_root: None,
            register_service: true,
            listen_port: 7443,
            expected_sha256_override: None,
            ssh_timeout: Duration::from_secs(30),
            scp_timeout: Duration::from_secs(120),
            check_options: CheckOptions::default(),
            master_label: default_master_label(),
            artifact_dir: None,
        }
    }
}

fn default_master_label() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "ws-master".into());
    sanitize_label(&raw)
}

fn sanitize_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "ws-master".into()
    } else {
        trimmed.chars().take(48).collect()
    }
}

/// 解析出的单行 OpenSSH 主机公钥。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHostKey {
    /// `known_hosts` 首列主机标记（如 `192.168.100.169` 或 `[host]:2222`）。
    pub host_token: String,
    /// 密钥类型（如 `ssh-ed25519`）。
    pub key_type: String,
    /// Base64 公钥主体。
    pub key_base64: String,
    /// OpenSSH `SHA256:...` 指纹文本。
    pub sha256_fingerprint: String,
    /// 规范单行记录。
    pub canonical_line: String,
}

/// 纯 Rust 标准 Base64 解码与编码（供 OpenSSH `SHA256:...` 指纹计算，零额外依赖）。
fn base64_decode(input: &str) -> Result<Vec<u8>, BootstrapError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Err(BootstrapError::HostKeyValidation(
            "invalid base64 key length".into(),
        ));
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for (ci, chunk) in chunks.iter().enumerate() {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if ci + 1 != chunks.len() || i < 2 {
                    return Err(BootstrapError::HostKeyValidation(
                        "invalid base64 padding".into(),
                    ));
                }
                pad += 1;
                vals[i] = 0;
            } else {
                if pad > 0 {
                    return Err(BootstrapError::HostKeyValidation(
                        "non-trailing base64 padding".into(),
                    ));
                }
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => {
                        return Err(BootstrapError::HostKeyValidation(
                            "invalid base64 character".into(),
                        ));
                    }
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Ok(out)
}

fn base64_encode_no_pad(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if i + 2 < data.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

fn base64_encode_standard(data: &[u8]) -> String {
    let mut out = base64_encode_no_pad(data);
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

/// 按 OpenSSH 规范计算 Base64 公钥的 `SHA256:...` 指纹（无尾随 `=` 填充）。
pub fn openssh_sha256_fingerprint(key_base64: &str) -> Result<String, BootstrapError> {
    let raw = base64_decode(key_base64)?;
    let digest = Sha256::digest(&raw);
    Ok(format!("SHA256:{}", base64_encode_no_pad(&digest)))
}

/// 构造 `known_hosts` 首列主机标记（22 端口直接用主机名，非 22 端口为 `[host]:port`）。
pub fn known_hosts_lookup_token(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

/// 解析并校验单行 `known_hosts` 公钥记录。
pub fn parse_known_hosts_line(line: &str) -> Result<ParsedHostKey, BootstrapError> {
    if line.contains('\n') || line.contains('\r') || line.contains('\0') {
        return Err(BootstrapError::HostKeyValidation(
            "known_hosts line must be a single line without control characters".into(),
        ));
    }
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
        return Err(BootstrapError::HostKeyValidation(
            "known_hosts line must not be empty, comment, or marker".into(),
        ));
    }
    let mut parts = trimmed.split_whitespace();
    let (Some(host_token), Some(key_type), Some(key_base64)) =
        (parts.next(), parts.next(), parts.next())
    else {
        return Err(BootstrapError::HostKeyValidation(
            "known_hosts line must have at least 3 fields".into(),
        ));
    };
    if !matches!(
        key_type,
        "ssh-ed25519"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "ssh-rsa"
    ) {
        return Err(BootstrapError::HostKeyValidation(format!(
            "unsupported SSH host key type: {key_type}"
        )));
    }
    let fp = openssh_sha256_fingerprint(key_base64)?;
    Ok(ParsedHostKey {
        host_token: host_token.to_owned(),
        key_type: key_type.to_owned(),
        key_base64: key_base64.to_owned(),
        sha256_fingerprint: fp,
        canonical_line: format!("{host_token} {key_type} {key_base64}"),
    })
}

/// 严格校验两段式人工确认载荷（目标、端口、单行公钥与 SHA-256 指纹全部一致）。
pub fn validate_host_key_confirmation(
    conf: &LocalHostKeyConfirmation,
    expected_host: &str,
    expected_port: u16,
) -> Result<String, BootstrapError> {
    if conf.host != expected_host || conf.port != expected_port {
        return Err(BootstrapError::HostKeyValidation(format!(
            "confirmation host/port ({}:{}) does not match resolved target ({expected_host}:{expected_port})",
            conf.host, conf.port
        )));
    }
    let parsed = parse_known_hosts_line(&conf.known_hosts_line)?;
    let expected_token = known_hosts_lookup_token(expected_host, expected_port);
    if !parsed
        .host_token
        .split(',')
        .any(|tok| tok.eq_ignore_ascii_case(&expected_token))
    {
        return Err(BootstrapError::HostKeyValidation(format!(
            "known_hosts host token '{}' does not match expected '{expected_token}'",
            parsed.host_token
        )));
    }
    if parsed.key_type != conf.key_type {
        return Err(BootstrapError::HostKeyValidation(format!(
            "key type mismatch: expected '{}', line has '{}'",
            conf.key_type, parsed.key_type
        )));
    }
    if parsed.sha256_fingerprint != conf.sha256_fingerprint {
        return Err(BootstrapError::HostKeyValidation(format!(
            "fingerprint mismatch: confirmation claims '{}', actual key hashes to '{}'",
            conf.sha256_fingerprint, parsed.sha256_fingerprint
        )));
    }
    Ok(parsed.canonical_line)
}

/// 原子追加单条已确认主机密钥记录至 `known_hosts`（防截断或部分写入）。
pub fn append_known_hosts_atomic(path: &Path, canonical_line: &str) -> Result<(), BootstrapError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| BootstrapError::Io(e.to_string()))?;
    }
    let existing = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(BootstrapError::Io(err.to_string())),
    };
    if existing.lines().any(|l| l.trim() == canonical_line) {
        return Ok(());
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(canonical_line);
    updated.push('\n');

    #[cfg(windows)]
    {
        crate::win32::atomic::atomic_write_with_backup(path, updated.as_bytes())
            .map_err(|e| BootstrapError::Io(e.to_string()))
    }
    #[cfg(not(windows))]
    {
        let tmp = path.with_extension(format!(
            "tmp.{}.{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::write(&tmp, updated.as_bytes()).map_err(|e| BootstrapError::Io(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            BootstrapError::Io(e.to_string())
        })
    }
}

/// 远端 `ws-daemon net list --json` 的单接口反序列化模型。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RemoteNetInterface {
    /// 接口名（如 `bridge0`、`en1`、`enp0s20f0u1`、`wlp3s0`）。
    pub name: String,
    /// 接口类别（`bridge` | `wired` | `wifi` | `usb_ethernet` | `thunderbolt` | `virtual` | `other`）。
    pub kind: String,
    /// CIDR 地址列表（如 `10.0.0.2/24`）。
    pub addrs: Vec<String>,
    /// 网桥成员接口列表。
    #[serde(default)]
    pub bridge_members: Vec<String>,
    /// 当前是否监听。
    #[serde(default)]
    pub listening: Option<bool>,
}

/// 远端 `ws-daemon net list --json` 顶层对象。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RemoteNetList {
    /// 接口列表。
    pub interfaces: Vec<RemoteNetInterface>,
}

/// 根据远端 `net list --json`、本机运行时出口分类与既有主机表，推导按优先级排序的
/// `suggested_endpoints` 与默认排除 Wi-Fi 共享网段的 `suggested_listen`（`04 § 1.1` 第 6 步）。
pub fn suggest_endpoints_and_listen(
    interfaces: &[RemoteNetInterface],
    listen_port: u16,
    env: &dyn NetEnvironment,
    existing_hosts: &[HostConfig],
    new_host_id: &str,
) -> (Vec<LocalEndpointSpec>, Vec<String>) {
    struct Candidate {
        addr: SocketAddr,
        runtime_kind: LinkKind,
        is_wifi_iface: bool,
        reachable: bool,
        via_host: Option<String>,
        bind_local_ip: Option<String>,
    }

    let mut seen_ips: HashSet<IpAddr> = HashSet::new();
    let mut suggested_listen: Vec<String> = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();

    for iface in interfaces {
        let iface_kind = iface.kind.to_ascii_lowercase();
        if iface_kind == "virtual" || is_virtual_container_bridge(iface, &iface_kind) {
            continue;
        }
        let is_wifi_iface = iface_kind == "wifi";

        for cidr in &iface.addrs {
            let ip_str = cidr.split('/').next().unwrap_or(cidr).trim();
            let Ok(ip) = ip_str.parse::<IpAddr>() else {
                continue;
            };
            if !is_routable_candidate_ip(ip) || !seen_ips.insert(ip) {
                continue;
            }
            let sock = SocketAddr::new(ip, listen_port);

            // `04 § 1.1` 第 6 步：daemon.toml listen 建议默认排除 Wi-Fi 共享网段（如 Mac en1 / Arch wlp3s0）。
            if !is_wifi_iface {
                suggested_listen.push(sock.to_string());
            }

            let (reachable, runtime_kind) = match env.egress(sock) {
                Egress::Interface { kind, .. } => (true, kind),
                Egress::NotReachableFromHere => {
                    let fallback = match iface_kind.as_str() {
                        "thunderbolt" => LinkKind::Usb4Tb,
                        "bridge" | "wired" | "usb_ethernet" => LinkKind::Wired,
                        "wifi" => LinkKind::Wifi,
                        _ => LinkKind::Other,
                    };
                    (false, fallback)
                }
            };

            // 识别雷电桥接依赖：若该 IPv4 与既有受信任主机（非网桥宿主自身）的 Usb4Tb 端点同属 /24 网段，
            // 且当前接口不是 bridge 本身，则自动建议 `via_host` 与 `bind_local_ip`（如 Arch 10.0.0.3 经 Mac）。
            let (via_host, bind_local_ip) = if iface_kind != "bridge" {
                infer_bridge_via_host(ip, existing_hosts, new_host_id)
            } else {
                (None, None)
            };

            candidates.push(Candidate {
                addr: sock,
                runtime_kind,
                is_wifi_iface,
                reachable,
                via_host,
                bind_local_ip,
            });
        }
    }

    // 排序优先级：usb4_tb > wired > other > wifi；同类别内可达优先、非 Wi-Fi 接口优先、IPv4 优先。
    candidates.sort_by_key(|c| {
        let kind_rank: u8 = match c.runtime_kind {
            LinkKind::Usb4Tb => 0,
            LinkKind::Wired => 1,
            LinkKind::Other => 2,
            LinkKind::Wifi => 3,
        };
        (
            kind_rank,
            u8::from(c.is_wifi_iface),
            u8::from(!c.reachable),
            u8::from(c.addr.is_ipv6()),
            c.addr.to_string(),
        )
    });

    let mut used_ids: HashSet<String> = HashSet::new();
    let mut endpoints = Vec::with_capacity(candidates.len());
    for (idx, c) in candidates.into_iter().enumerate() {
        let base_id = if c.runtime_kind == LinkKind::Usb4Tb {
            "tb"
        } else if c.is_wifi_iface || c.runtime_kind == LinkKind::Wifi {
            "wifi"
        } else if c.runtime_kind == LinkKind::Wired {
            "lan"
        } else {
            "ep"
        };
        let ep_id = unique_endpoint_id(base_id, &mut used_ids);
        endpoints.push(LocalEndpointSpec {
            id: ep_id,
            priority: (idx + 1) as u32,
            addr: c.addr.to_string(),
            kind_hint: LocalLinkKind::from(c.runtime_kind),
            via_host: c.via_host,
            bind_local_ip: c.bind_local_ip,
        });
    }

    (endpoints, suggested_listen)
}

fn is_virtual_container_bridge(iface: &RemoteNetInterface, iface_kind: &str) -> bool {
    if iface_kind != "bridge" {
        return false;
    }
    let lower = iface.name.to_ascii_lowercase();
    if lower.starts_with("docker")
        || lower.starts_with("br-")
        || lower.starts_with("virbr")
        || lower.starts_with("cni")
        || lower.starts_with("podman")
        || lower.starts_with("lxcbr")
    {
        return true;
    }
    !iface.bridge_members.is_empty()
        && iface
            .bridge_members
            .iter()
            .all(|m| m.to_ascii_lowercase().starts_with("veth"))
}

fn is_routable_candidate_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_loopback()
                && !v4.is_unspecified()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            !v6.is_loopback() && !v6.is_unspecified() && !v6.is_multicast() && !is_link_local
        }
    }
}

fn same_ipv4_slash24(a: Ipv4Addr, b: Ipv4Addr) -> bool {
    let ao = a.octets();
    let bo = b.octets();
    ao[0] == bo[0] && ao[1] == bo[1] && ao[2] == bo[2]
}

fn infer_bridge_via_host(
    candidate_ip: IpAddr,
    existing_hosts: &[HostConfig],
    new_host_id: &str,
) -> (Option<String>, Option<String>) {
    let IpAddr::V4(cand_v4) = candidate_ip else {
        return (None, None);
    };
    for host in existing_hosts {
        if host.id == new_host_id {
            continue;
        }
        for ep in &host.endpoints {
            if ep.via_host.is_some() {
                continue;
            }
            if let IpAddr::V4(ep_v4) = ep.addr.ip()
                && ep.kind_hint == LinkKind::Usb4Tb
                && same_ipv4_slash24(cand_v4, ep_v4)
                && ep_v4 != cand_v4
            {
                return (
                    Some(host.id.clone()),
                    ep.bind_local_ip.map(|ip| ip.to_string()),
                );
            }
        }
    }
    (None, None)
}

fn unique_endpoint_id(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

/// 根据远端 OS、`host.privacy_status` 返回与 `install.sh` 的 `todo:` 提示拼装现场一次性清单（`04 § 1.1`）。
pub fn build_onsite_checklist(
    os: LocalOs,
    privacy: Option<&HostPrivacyStatusResult>,
    install_todos: &[String],
) -> Vec<String> {
    let mut items: Vec<String> = install_todos.to_vec();

    match os {
        LocalOs::Macos => {
            let mac = privacy.and_then(|p| p.mac.as_ref());
            let sr_ok = mac
                .and_then(|m| m.sunshine_screen_recording)
                .is_some_and(|s| s == PermissionStatus::Granted);
            let ax_ok = mac
                .and_then(|m| m.sunshine_accessibility)
                .is_some_and(|s| s == PermissionStatus::Granted);
            if !sr_ok || !ax_ok {
                items.push(
                    "macOS TCC: 在本机为 Sunshine 授予“屏幕录制”和“辅助功能”权限；授予屏幕录制后需重启 Sunshine"
                        .into(),
                );
            }
            let clip_policy = mac.and_then(|m| m.clipboard_access_policy.as_deref());
            if !matches!(clip_policy, Some("always_allow")) {
                items.push(
                    "macOS 剪贴板权限: 若提示剪贴板弹窗，在“隐私与安全性 -> 从其他 App 粘贴”将 WorkStationDaemon 设为“始终允许”"
                        .into(),
                );
            }
            items.push(
                "macOS Sunshine 签名核验: 确认使用官方签名包（Team ID F8XQ7XCN2R），切勿重签 Sunshine.app"
                    .into(),
            );
        }
        LocalOs::Linux => {
            let lin = privacy.and_then(|p| p.linux.as_ref());
            items.push(
                "Arch/Linux 电源: 检查 /etc/systemd/logind.conf 将 HandleLidSwitch 设为 ignore"
                    .into(),
            );
            items.push("Arch/Linux 显示: 如无物理显示器，内核参数配置强制 EDID".into());
            if lin.and_then(|l| l.gdm_autologin_enabled) != Some(true) {
                items.push("Arch/Linux GDM: 按需启用 GDM 自动登录".into());
            }
            if lin.and_then(|l| l.gsd_power_suspend_user) != Some(false)
                || lin.and_then(|l| l.gsd_power_suspend_gdm) != Some(false)
            {
                items.push(
                    "Arch/Linux 休眠: 关闭当前用户与 gdm 会话的 gsd-power 自动挂起（sleep-inactive-*-type = nothing）"
                        .into(),
                );
            }
            if lin.and_then(|l| l.i2c_permission) != Some(true) {
                items.push("Arch/Linux DDC: 将当前用户加入 i2c 组并确保 /dev/i2c-* 可读写".into());
            }
            if lin.and_then(|l| l.sunshine_setcap) != Some(true) {
                items.push(
                    "Arch/Linux Sunshine: 安装 Sunshine 并配置维持 cap_sys_admin 的 pacman hook"
                        .into(),
                );
            }
        }
        LocalOs::Windows | LocalOs::Unknown => {}
    }

    items
}

#[derive(Serialize)]
struct InstallJsonPayload<'a> {
    action: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_sha256: Option<&'a str>,
    staging_dir: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_root: Option<&'a str>,
    register_service: bool,
    listen_port: u16,
}

const BOOTSTRAP_STEP_SUMMARIES: [&str; 8] = [
    "step 0: parse SSH target",
    "step 1: verify SSH host key",
    "step 2: probe remote platform",
    "step 3: prepare and transfer installer",
    "step 4: install and register service",
    "step 5: exchange trust anchors",
    "step 6: prepare endpoint suggestions",
    "step 7: check endpoints and privacy",
];

fn enter_step(
    bootstrap_id: &str,
    observer: Option<&BootstrapObserver>,
    steps: &mut Vec<String>,
    step: u8,
) {
    steps.push(BOOTSTRAP_STEP_SUMMARIES[usize::from(step)].into());
    if let Some(observer) = observer {
        let _ = observer.steps.try_send(LocalBootstrapProgress {
            request_id: observer.request_id,
            bootstrap_id: bootstrap_id.to_owned(),
            step,
        });
    }
}

struct ActiveJob {
    cancel_tx: watch::Sender<bool>,
}

/// SSH 远程引导管理器，支持并发追踪与 `hosts.cancel_bootstrap` 中止回滚。
pub struct BootstrapManager {
    identity: Identity,
    registry: Arc<HostRegistry>,
    env: Arc<dyn RegistryEnvironment>,
    default_options: BootstrapOptions,
    active: Arc<TokioMutex<HashMap<String, ActiveJob>>>,
}

impl BootstrapManager {
    /// 创建引导管理器。
    pub fn new(
        identity: Identity,
        registry: Arc<HostRegistry>,
        env: Arc<dyn RegistryEnvironment>,
        default_options: BootstrapOptions,
    ) -> Self {
        Self {
            identity,
            registry,
            env,
            default_options,
            active: Arc::new(TokioMutex::new(HashMap::new())),
        }
    }

    /// 使用默认生产选项执行 SSH 引导（供 `ws-local` `hosts.bootstrap` 调用）。
    pub async fn bootstrap(
        &self,
        params: LocalHostsBootstrapParams,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        self.bootstrap_inner(params, self.default_options.clone(), None)
            .await
    }

    /// 使用指定 [`BootstrapOptions`] 执行 SSH 引导（隔离测试可注入临时 `known_hosts` / `install_root` / 端口）。
    pub async fn bootstrap_with_options(
        &self,
        params: LocalHostsBootstrapParams,
        opts: BootstrapOptions,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        self.bootstrap_inner(params, opts, None).await
    }

    /// 使用默认选项执行 SSH 引导，并向同连接观察者发送固定阶段进度。
    pub async fn bootstrap_observed(
        &self,
        params: LocalHostsBootstrapParams,
        observer: BootstrapObserver,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        self.bootstrap_inner(params, self.default_options.clone(), Some(observer))
            .await
    }

    async fn bootstrap_inner(
        &self,
        params: LocalHostsBootstrapParams,
        opts: BootstrapOptions,
        observer: Option<BootstrapObserver>,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        let bootstrap_id = format!("bs-{:016x}", rand::random::<u64>());
        let (cancel_tx, cancel_rx) = match &observer {
            Some(o) => (o.cancel.clone(), o.cancel.subscribe()),
            None => watch::channel(false),
        };
        self.active
            .lock()
            .await
            .insert(bootstrap_id.clone(), ActiveJob { cancel_tx });
        let mut steps = Vec::new();
        let outcome = self
            .run_pipeline(
                &bootstrap_id,
                params,
                opts,
                observer.as_ref(),
                &mut steps,
                cancel_rx,
            )
            .await;
        self.active.lock().await.remove(&bootstrap_id);
        match outcome {
            Err(BootstrapError::Cancelled) => Ok(LocalHostsBootstrapResult {
                status: LocalBootstrapStatus::Cancelled,
                bootstrap_id: Some(bootstrap_id),
                host: None,
                port: None,
                key_type: None,
                sha256_fingerprint: None,
                known_hosts_line: None,
                host_id: None,
                pinned_spki_sha256: None,
                os: None,
                suggested_endpoints: None,
                suggested_listen: None,
                checks: None,
                onsite_checklist: None,
                steps: Some(steps.to_vec()),
            }),
            other => other,
        }
    }

    /// 取消显式指定的 SSH 引导任务；`None` 不指向任何跨连接任务。
    pub async fn cancel(&self, bootstrap_id: Option<&str>) -> LocalCancelBootstrapResult {
        let jobs = self.active.lock().await;
        let cancelled = bootstrap_id.and_then(|id| jobs.get(id)).is_some_and(|job| {
            job.cancel_tx.send_replace(true);
            true
        });
        LocalCancelBootstrapResult { cancelled }
    }

    async fn run_pipeline(
        &self,
        bootstrap_id: &str,
        params: LocalHostsBootstrapParams,
        opts: BootstrapOptions,
        observer: Option<&BootstrapObserver>,
        steps: &mut Vec<String>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        if *cancel_rx.borrow() {
            return Err(BootstrapError::Cancelled);
        }

        // ---- 步骤 0：输入校验 ----
        enter_step(bootstrap_id, observer, steps, 0);
        let target = BootstrapTarget::parse(&params.ssh_target)?;
        if !params.dry_run.unwrap_or(false)
            && params.artifact_path.is_none()
            && !opts
                .artifact_dir
                .as_ref()
                .is_some_and(|dir| dir.is_absolute())
        {
            return Err(BootstrapError::ArtifactUnavailable);
        }

        let known_hosts = match &opts.known_hosts_path {
            Some(p) => p.clone(),
            None => default_known_hosts_path()?,
        };
        if let Some(ref root) = opts.install_root {
            validate_remote_abs_path("install_root", root)?;
        }

        // ---- 步骤 1：解析真实主机/端口 + known_hosts 核对（禁止 StrictHostKeyChecking=no/accept-new）----
        enter_step(bootstrap_id, observer, steps, 1);
        let (resolved_host, resolved_port) =
            resolve_ssh_host_port(&target, opts.ssh_timeout, &mut cancel_rx).await?;
        let lookup_token = known_hosts_lookup_token(&resolved_host, resolved_port);
        let known = check_known_hosts(
            &known_hosts,
            &lookup_token,
            opts.ssh_timeout,
            &mut cancel_rx,
        )
        .await?;

        if !known {
            match &params.confirm_host_key {
                None => {
                    let scanned = scan_host_key(
                        &resolved_host,
                        resolved_port,
                        opts.ssh_timeout,
                        &mut cancel_rx,
                    )
                    .await?;
                    return Ok(LocalHostsBootstrapResult {
                        status: LocalBootstrapStatus::HostKeyConfirmationRequired,
                        bootstrap_id: Some(bootstrap_id.to_owned()),
                        host: Some(resolved_host),
                        port: Some(resolved_port),
                        key_type: Some(scanned.key_type),
                        sha256_fingerprint: Some(scanned.sha256_fingerprint),
                        known_hosts_line: Some(scanned.canonical_line),
                        host_id: None,
                        pinned_spki_sha256: None,
                        os: None,
                        suggested_endpoints: None,
                        suggested_listen: None,
                        checks: None,
                        onsite_checklist: None,
                        steps: Some(steps.to_vec()),
                    });
                }
                Some(conf) => {
                    let canonical =
                        validate_host_key_confirmation(conf, &resolved_host, resolved_port)?;
                    if *cancel_rx.borrow() {
                        return Err(BootstrapError::Cancelled);
                    }
                    let kh_path = known_hosts.clone();
                    let canon = canonical.clone();
                    tokio::task::spawn_blocking(move || {
                        append_known_hosts_atomic(&kh_path, &canon)
                    })
                    .await
                    .map_err(|e| {
                        BootstrapError::Io(format!("known_hosts write join error: {e}"))
                    })??;
                }
            }
        }

        // ---- 步骤 2：固定命令探测 OS / 架构 ----
        enter_step(bootstrap_id, observer, steps, 2);
        let probe_out = run_ssh(
            &target,
            &known_hosts,
            "uname -sm; id -u; sw_vers -productVersion 2>/dev/null || cat /etc/os-release",
            None,
            opts.ssh_timeout,
            &mut cancel_rx,
        )
        .await?;
        let (local_os, cfg_os, arch) = parse_probe_output(&probe_out)?;
        let derived_host_id = params
            .host_id
            .clone()
            .unwrap_or_else(|| sanitize_label(&target.host).to_ascii_lowercase());
        let derived_label = params.label.clone().unwrap_or_else(|| target.host.clone());
        if params.dry_run.unwrap_or(false) {
            return Ok(LocalHostsBootstrapResult {
                status: LocalBootstrapStatus::DryRunOk,
                bootstrap_id: Some(bootstrap_id.to_owned()),
                host: None,
                port: None,
                key_type: None,
                sha256_fingerprint: None,
                known_hosts_line: None,
                host_id: Some(derived_host_id),
                pinned_spki_sha256: None,
                os: Some(local_os),
                suggested_endpoints: None,
                suggested_listen: None,
                checks: None,
                onsite_checklist: None,
                steps: Some(steps.to_vec()),
            });
        }

        // ---- 步骤 3 & 4：0700 staging + scp -- 上传 + stdin JSON 调用 install.sh ----
        enter_step(bootstrap_id, observer, steps, 3);
        let deployed = params.artifact_path.is_none();
        let artifact_path = resolve_artifact_path(
            params.artifact_path.as_deref(),
            opts.artifact_dir.as_deref(),
            cfg_os,
            &arch,
        )?;
        let ap_check = artifact_path.clone();
        let is_file = tokio::task::spawn_blocking(move || ap_check.is_file())
            .await
            .map_err(|e| BootstrapError::Io(format!("artifact check join error: {e}")))?;
        if !is_file {
            if deployed {
                return Err(BootstrapError::ArtifactUnavailable);
            }
            return Err(BootstrapError::InvalidParams(format!(
                "artifact file does not exist: {}",
                artifact_path.display()
            )));
        }
        let artifact_name = artifact_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(sanitize_artifact_name)
            .transpose()?
            .ok_or_else(|| BootstrapError::InvalidParams("invalid artifact filename".into()))?;
        let expected_sha256 = match &opts.expected_sha256_override {
            Some(ov) => ov.clone(),
            None => {
                let ap_hash = artifact_path.clone();
                tokio::task::spawn_blocking(move || sha256_file_hex(&ap_hash))
                    .await
                    .map_err(|e| BootstrapError::Io(format!("sha256 task join error: {e}")))??
            }
        };

        let staging_raw = run_ssh(
            &target,
            &known_hosts,
            r#"umask 077 && base="${XDG_CACHE_HOME:-$HOME/.cache}/workstation-hub-staging" && mkdir -p "$base" && chmod 700 "$base" && mktemp -d "$base/stage.XXXXXX""#,
            None,
            opts.ssh_timeout,
            &mut cancel_rx,
        )
        .await?;
        let staging_dir = staging_raw
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .ok_or_else(|| BootstrapError::Remote("remote mktemp -d returned empty path".into()))?
            .to_owned();
        validate_staging_dir(&staging_dir)?;

        // 从此处开始，任何错误或取消都必须执行远端回滚并清理 staging 目录。
        let stage_res = self
            .run_staged_steps(
                bootstrap_id,
                &target,
                &known_hosts,
                &staging_dir,
                &artifact_path,
                &artifact_name,
                &expected_sha256,
                local_os,
                cfg_os,
                &derived_host_id,
                &derived_label,
                &opts,
                observer,
                steps,
                &mut cancel_rx,
            )
            .await;

        match stage_res {
            Ok(res) => {
                // 正常完成：清理 staging 目录。
                best_effort_cleanup_staging(&target, &known_hosts, &staging_dir).await;
                Ok(res)
            }
            Err(err) => {
                // 失败或取消：先触发远端 install.sh rollback，再兜底清理 staging。
                best_effort_remote_rollback(
                    &target,
                    &known_hosts,
                    &staging_dir,
                    opts.install_root.as_deref(),
                    opts.register_service,
                    opts.listen_port,
                )
                .await;
                best_effort_cleanup_staging(&target, &known_hosts, &staging_dir).await;
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_staged_steps(
        &self,
        bootstrap_id: &str,
        target: &BootstrapTarget,
        known_hosts: &Path,
        staging_dir: &str,
        artifact_path: &Path,
        artifact_name: &str,
        expected_sha256: &str,
        local_os: LocalOs,
        cfg_os: Os,
        host_id: &str,
        label: &str,
        opts: &BootstrapOptions,
        observer: Option<&BootstrapObserver>,
        steps: &mut Vec<String>,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<LocalHostsBootstrapResult, BootstrapError> {
        // 写入规范 LF 行尾的临时 install.sh 并上传。
        let local_install_sh = std::env::temp_dir().join(format!("wsh-install-{bootstrap_id}.sh"));
        let write_path = local_install_sh.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::write(&write_path, normalized_install_sh().as_bytes())
        })
        .await
        .map_err(|e| BootstrapError::Io(format!("install.sh write join error: {e}")))?
        .map_err(|e| BootstrapError::Io(e.to_string()))?;

        let scp_artifact_res = run_scp(
            target,
            known_hosts,
            artifact_path,
            &format!("{staging_dir}/{artifact_name}"),
            opts.scp_timeout,
            cancel_rx,
        )
        .await;
        let scp_script_res = if scp_artifact_res.is_ok() {
            run_scp(
                target,
                known_hosts,
                &local_install_sh,
                &format!("{staging_dir}/install.sh"),
                opts.scp_timeout,
                cancel_rx,
            )
            .await
        } else {
            Ok(())
        };
        let rm_path = local_install_sh;
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(&rm_path)).await;
        scp_artifact_res?;
        scp_script_res?;

        // 通过 stdin JSON 喂参数给远端 install.sh（不在命令行拼接任何参数）。
        let install_payload = InstallJsonPayload {
            action: "install",
            version: Some(env!("CARGO_PKG_VERSION")),
            artifact_name: Some(artifact_name),
            expected_sha256: Some(expected_sha256),
            staging_dir,
            install_root: opts.install_root.as_deref(),
            register_service: opts.register_service,
            listen_port: opts.listen_port,
        };
        let payload_json = serde_json::to_string(&install_payload)
            .map_err(|e| BootstrapError::Io(e.to_string()))?;
        let install_cmd = format!("sh {staging_dir}/install.sh");
        enter_step(bootstrap_id, observer, steps, 4);
        let install_out = run_ssh(
            target,
            known_hosts,
            &install_cmd,
            Some(payload_json.as_bytes()),
            opts.ssh_timeout,
            cancel_rx,
        )
        .await?;

        let mut installed_bin: Option<String> = None;
        let mut install_todos: Vec<String> = Vec::new();
        for line in install_out.lines() {
            let trimmed = line.trim();
            if let Some(bin) = trimmed.strip_prefix("installed_bin=") {
                validate_remote_abs_path("installed_bin", bin)?;
                installed_bin = Some(bin.to_owned());
            } else if let Some(todo) = trimmed.strip_prefix("todo:") {
                install_todos.push(todo.trim().to_owned());
            }
        }
        let installed_bin = installed_bin.ok_or_else(|| {
            BootstrapError::Remote("install.sh succeeded but did not report installed_bin".into())
        })?;
        // ---- 步骤 5：SSH 会话内完成 SPKI 双向信任交换（stdin 传入本机 SPKI）----
        enter_step(bootstrap_id, observer, steps, 5);
        let master_label = sanitize_label(&opts.master_label);
        let env_prefix = match &opts.install_root {
            Some(root) => {
                format!(
                    "env HOME={root} XDG_CONFIG_HOME={root}/.config XDG_RUNTIME_DIR={root}/run "
                )
            }
            None => String::new(),
        };
        let trust_cmd =
            format!("{env_prefix}{installed_bin} trust add-client --label {master_label}");
        let spki_stdin = format!("{}\n", self.identity.host_id());
        let _ = run_ssh(
            target,
            known_hosts,
            &trust_cmd,
            Some(spki_stdin.as_bytes()),
            opts.ssh_timeout,
            cancel_rx,
        )
        .await?;

        let id_cmd = format!("{env_prefix}{installed_bin} identity show");
        let id_out = run_ssh(
            target,
            known_hosts,
            &id_cmd,
            None,
            opts.ssh_timeout,
            cancel_rx,
        )
        .await?;
        let remote_spki = parse_identity_show_spki(&id_out)?;

        // ---- 步骤 6：读取 ws-daemon net list --json 生成端点与 listen 建议 ----
        enter_step(bootstrap_id, observer, steps, 6);
        let net_cmd = format!("{env_prefix}{installed_bin} net list --json");
        let net_out = run_ssh(
            target,
            known_hosts,
            &net_cmd,
            None,
            opts.ssh_timeout,
            cancel_rx,
        )
        .await?;
        let net_list: RemoteNetList = serde_json::from_str(net_out.trim()).map_err(|e| {
            BootstrapError::Remote(format!("failed to parse ws-daemon net list --json: {e}"))
        })?;

        let existing_hosts = self.collect_existing_host_configs().await;
        let (suggested_endpoints, suggested_listen) = suggest_endpoints_and_listen(
            &net_list.interfaces,
            opts.listen_port,
            self.env.as_ref(),
            &existing_hosts,
            host_id,
        );
        // ---- 步骤 7：本地提交前执行并发 hosts check 与 host.privacy_status 拼装现场清单 ----
        let endpoint_configs: Vec<EndpointConfig> = suggested_endpoints
            .iter()
            .filter_map(|e| {
                let addr = e.addr.parse::<SocketAddr>().ok()?;
                let bind_local_ip = e
                    .bind_local_ip
                    .as_deref()
                    .and_then(|s| s.parse::<IpAddr>().ok());
                let kind_hint = match e.kind_hint {
                    LocalLinkKind::Usb4Tb => LinkKind::Usb4Tb,
                    LocalLinkKind::Wired => LinkKind::Wired,
                    LocalLinkKind::Wifi => LinkKind::Wifi,
                    LocalLinkKind::Other | LocalLinkKind::Unknown => LinkKind::Other,
                };
                Some(EndpointConfig {
                    id: e.id.clone(),
                    priority: e.priority,
                    addr,
                    kind_hint,
                    via_host: e.via_host.clone(),
                    bind_local_ip,
                })
            })
            .collect();

        let host_cfg = HostConfig {
            id: host_id.to_owned(),
            label: label.to_owned(),
            os: cfg_os,
            enabled: true,
            pinned_spki_sha256: remote_spki,
            ssh_bootstrap_target: target.raw.clone(),
            endpoints: endpoint_configs.clone(),
            clipboard: Default::default(),
            stream: Default::default(),
        };
        // 本地配置尚未提交前，收尾网络探测可随时取消；提交后不再声称能回滚已安装主机。
        enter_step(bootstrap_id, observer, steps, 7);
        let peer_host_id = HostId::from_bytes(*remote_spki.as_bytes());
        let check_res = tokio::select! {
            biased;
            _ = cancel_rx.wait_for(|v| *v) => return Err(BootstrapError::Cancelled),
            res = check_host_endpoints(
                host_id,
                peer_host_id,
                &endpoint_configs,
                &self.identity,
                self.env.clone(),
                &opts.check_options,
            ) => res,
        };

        let privacy = tokio::select! {
            biased;
            _ = cancel_rx.wait_for(|v| *v) => return Err(BootstrapError::Cancelled),
            res = fetch_privacy_status_if_reachable(
                &endpoint_configs,
                &check_res.endpoints,
                &self.identity,
                peer_host_id,
            ) => res,
        };
        if *cancel_rx.borrow() {
            return Err(BootstrapError::Cancelled);
        }
        self.registry
            .upsert_trusted_host(host_cfg)
            .await
            .map_err(|e| BootstrapError::Io(e.to_string()))?;
        let onsite_checklist = build_onsite_checklist(local_os, privacy.as_ref(), &install_todos);

        Ok(LocalHostsBootstrapResult {
            status: LocalBootstrapStatus::Completed,
            bootstrap_id: Some(bootstrap_id.to_owned()),
            host: None,
            port: None,
            key_type: None,
            sha256_fingerprint: None,
            known_hosts_line: None,
            host_id: Some(host_id.to_owned()),
            pinned_spki_sha256: Some(remote_spki.to_string()),
            os: Some(local_os),
            suggested_endpoints: Some(suggested_endpoints),
            suggested_listen: Some(suggested_listen),
            checks: Some(check_res.endpoints),
            onsite_checklist: Some(onsite_checklist),
            steps: Some(steps.clone()),
        })
    }

    async fn collect_existing_host_configs(&self) -> Vec<HostConfig> {
        let summaries = self.registry.list_hosts().await.hosts;
        let mut out = Vec::with_capacity(summaries.len());
        for s in summaries {
            if let Some(cfg) = self.registry.get_host_config(&s.id).await {
                out.push(cfg);
            }
        }
        out
    }
}

async fn fetch_privacy_status_if_reachable(
    endpoints: &[EndpointConfig],
    checks: &[ws_proto::local::LocalEndpointCheck],
    identity: &Identity,
    peer_host_id: HostId,
) -> Option<HostPrivacyStatusResult> {
    let reachable_ep = checks
        .iter()
        .find(|c| c.status == LocalCheckStatus::Reachable)
        .and_then(|c| endpoints.iter().find(|e| e.id == c.endpoint_id))?;
    let mut copts = ConnectOptions::new(reachable_ep.addr, identity.clone(), peer_host_id);
    copts.bind = reachable_ep.bind_local_ip;
    copts.connect_timeout = Duration::from_secs(3);
    let client = connect_control(copts).await.ok()?;
    let res = tokio::time::timeout(
        Duration::from_secs(3),
        client.call(
            RpcCall::HostPrivacyStatus(HostPrivacyStatusParams {}),
            Delivery::AtLeastOnce,
        ),
    )
    .await;
    client.close();
    match res {
        Ok(Ok(RpcResult::HostPrivacyStatus(status))) => Some(status),
        _ => None,
    }
}

// ---- OpenSSH 工具路径与子进程封装 ----

fn ssh_bin() -> &'static str {
    #[cfg(windows)]
    {
        r"C:\Windows\System32\OpenSSH\ssh.exe"
    }
    #[cfg(not(windows))]
    {
        "ssh"
    }
}

fn scp_bin() -> &'static str {
    #[cfg(windows)]
    {
        r"C:\Windows\System32\OpenSSH\scp.exe"
    }
    #[cfg(not(windows))]
    {
        "scp"
    }
}

fn ssh_keygen_bin() -> &'static str {
    #[cfg(windows)]
    {
        r"C:\Windows\System32\OpenSSH\ssh-keygen.exe"
    }
    #[cfg(not(windows))]
    {
        "ssh-keygen"
    }
}

fn ssh_keyscan_bin() -> &'static str {
    #[cfg(windows)]
    {
        r"C:\Windows\System32\OpenSSH\ssh-keyscan.exe"
    }
    #[cfg(not(windows))]
    {
        "ssh-keyscan"
    }
}

fn default_known_hosts_path() -> Result<PathBuf, BootstrapError> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| BootstrapError::Io("USERPROFILE environment variable not set".into()))?;
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME")
        .ok_or_else(|| BootstrapError::Io("HOME environment variable not set".into()))?;
    Ok(PathBuf::from(home).join(".ssh").join("known_hosts"))
}

fn build_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW = 0x0800_0000：禁止控制台弹窗闪现。
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

async fn run_cmd_cancellable(
    mut cmd: Command,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<std::process::Output, BootstrapError> {
    if *cancel_rx.borrow() {
        return Err(BootstrapError::Cancelled);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| BootstrapError::Remote(format!("failed to spawn process: {e}")))?;

    let operation = async move {
        if let Some(mut stdin) = child.stdin.take()
            && let Some(bytes) = stdin_bytes
        {
            if stdin.write_all(bytes).await.is_err() {
                let _ = child.kill().await;
                return Err(BootstrapError::Remote("failed writing child stdin".into()));
            }
            let _ = stdin.shutdown().await;
        }
        child
            .wait_with_output()
            .await
            .map_err(|e| BootstrapError::Remote(format!("child process I/O error: {e}")))
    };
    tokio::pin!(operation);

    tokio::select! {
        biased;
        _ = cancel_rx.wait_for(|v| *v) => {
            Err(BootstrapError::Cancelled)
        }
        res = tokio::time::timeout(timeout, &mut operation) => {
            match res {
                Ok(outcome) => outcome,
                Err(_) => Err(BootstrapError::Remote("SSH command timed out".into())),
            }
        }
    }
}

async fn resolve_ssh_host_port(
    target: &BootstrapTarget,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, u16), BootstrapError> {
    let mut cmd = build_command(ssh_bin());
    cmd.arg("-G");
    if let Some(p) = target.port {
        cmd.arg("-p").arg(p.to_string());
    }
    cmd.arg("--").arg(target.ssh_dest());

    let output = run_cmd_cancellable(cmd, None, timeout, cancel_rx).await?;
    if !output.status.success() {
        return Err(BootstrapError::Remote(format!(
            "ssh -G failed (exit {:?})",
            output.status.code()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut hostname = target.host.clone();
    let mut port = target.port.unwrap_or(22);
    for line in stdout.lines() {
        if let Some(val) = line.strip_prefix("hostname ") {
            let v = val.trim();
            if !v.is_empty() {
                hostname = v.to_owned();
            }
        } else if let Some(val) = line.strip_prefix("port ")
            && let Ok(p) = val.trim().parse::<u16>()
            && p > 0
        {
            port = p;
        }
    }
    Ok((hostname, port))
}

async fn check_known_hosts(
    known_hosts: &Path,
    lookup_token: &str,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<bool, BootstrapError> {
    let kh_check = known_hosts.to_path_buf();
    let exists = tokio::task::spawn_blocking(move || kh_check.exists())
        .await
        .map_err(|e| BootstrapError::Io(format!("known_hosts stat join error: {e}")))?;
    if !exists {
        return Ok(false);
    }
    let mut cmd = build_command(ssh_keygen_bin());
    cmd.arg("-F")
        .arg(lookup_token)
        .arg("-f")
        .arg(known_hosts.as_os_str());
    let output = run_cmd_cancellable(cmd, None, timeout, cancel_rx).await?;
    if !output.status.success() {
        return Ok(false);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let found = stdout.lines().any(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#')
    });
    Ok(found)
}

async fn scan_host_key(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<ParsedHostKey, BootstrapError> {
    for key_types in [Some("ed25519"), None] {
        let mut cmd = build_command(ssh_keyscan_bin());
        cmd.arg("-T").arg("5");
        if let Some(kt) = key_types {
            cmd.arg("-t").arg(kt);
        }
        cmd.arg("-p").arg(port.to_string()).arg("--").arg(host);
        let output = run_cmd_cancellable(cmd, None, timeout, cancel_rx).await?;
        if !output.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Ok(parsed) = parse_known_hosts_line(trimmed) {
                return Ok(parsed);
            }
        }
    }
    // Windows 11 自带 OpenSSH 9.5p2 的 ssh-keyscan.exe 对 OpenSSH 10.x 服务端会因
    // `choose_kex: unsupported KEX method sntrup761x25519-sha512@openssh.com` 失败；
    // 回退到纯 Rust RFC 8731 (curve25519-sha256) 只读公钥读取（不认证、不改 known_hosts）。
    scan_host_key_rfc8731(host, port, timeout, cancel_rx).await
}

fn put_ssh_string(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn encode_ssh_packet(payload: &[u8]) -> Vec<u8> {
    let unpadded = 5 + payload.len();
    let mut pad_len = (8 - (unpadded % 8)) % 8;
    if pad_len < 4 {
        pad_len += 8;
    }
    let packet_len = (1 + payload.len() + pad_len) as u32;
    let mut out = Vec::with_capacity(4 + packet_len as usize);
    out.extend_from_slice(&packet_len.to_be_bytes());
    out.push(pad_len as u8);
    out.extend_from_slice(payload);
    out.resize(out.len() + pad_len, 0u8);
    out
}

async fn read_ssh_packet(stream: &mut TcpStream) -> Result<Vec<u8>, BootstrapError> {
    const MAX_SSH_PACKET: usize = 65_536;
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan read len: {e}")))?;
    let packet_len = u32::from_be_bytes(len_buf) as usize;
    if !(6..=MAX_SSH_PACKET).contains(&packet_len) {
        return Err(BootstrapError::Remote(format!(
            "ssh host-key scan invalid packet length: {packet_len}"
        )));
    }
    let mut body = vec![0u8; packet_len];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan read body: {e}")))?;
    let pad_len = body[0] as usize;
    if pad_len < 4 || 1 + pad_len > body.len() {
        return Err(BootstrapError::Remote(
            "ssh host-key scan invalid packet padding".into(),
        ));
    }
    Ok(body[1..body.len() - pad_len].to_vec())
}

fn extract_host_key_from_ecdh_reply(
    payload: &[u8],
    host: &str,
    port: u16,
) -> Result<ParsedHostKey, BootstrapError> {
    if payload.first() != Some(&31) || payload.len() < 5 {
        return Err(BootstrapError::Remote(
            "ssh host-key scan: invalid KEX_ECDH_REPLY".into(),
        ));
    }
    let ks_len = u32::from_be_bytes([payload[1], payload[2], payload[3], payload[4]]) as usize;
    if ks_len < 4 || 5usize.saturating_add(ks_len) > payload.len() {
        return Err(BootstrapError::Remote(
            "ssh host-key scan: truncated host key blob".into(),
        ));
    }
    let ks = &payload[5..5 + ks_len];
    let kt_len = u32::from_be_bytes([ks[0], ks[1], ks[2], ks[3]]) as usize;
    if kt_len == 0 || 4usize.saturating_add(kt_len) > ks.len() {
        return Err(BootstrapError::Remote(
            "ssh host-key scan: invalid key type in host key blob".into(),
        ));
    }
    let key_type = std::str::from_utf8(&ks[4..4 + kt_len])
        .map_err(|_| BootstrapError::Remote("ssh host-key scan: non-utf8 key type".into()))?;
    let host_token = known_hosts_lookup_token(host, port);
    let key_b64 = base64_encode_standard(ks);
    parse_known_hosts_line(&format!("{host_token} {key_type} {key_b64}"))
}

async fn scan_host_key_rfc8731_inner(
    host: &str,
    port: u16,
) -> Result<ParsedHostKey, BootstrapError> {
    let mut stream = TcpStream::connect((host, port)).await.map_err(|e| {
        BootstrapError::Remote(format!("ssh host-key scan connect {host}:{port}: {e}"))
    })?;

    stream
        .write_all(b"SSH-2.0-WorkstationHub_KeyScan\r\n")
        .await
        .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan write banner: {e}")))?;

    // 读取对端版本标识行（最多 32 行、每行最多 256 字节）。
    let mut saw_banner = false;
    for _ in 0..32 {
        let mut line = Vec::with_capacity(64);
        let mut byte = [0u8; 1];
        loop {
            stream
                .read_exact(&mut byte)
                .await
                .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan banner: {e}")))?;
            if byte[0] == b'\n' {
                break;
            }
            if byte[0] != b'\r' {
                line.push(byte[0]);
            }
            if line.len() > 256 {
                return Err(BootstrapError::Remote(
                    "ssh host-key scan banner line too long".into(),
                ));
            }
        }
        if line.starts_with(b"SSH-2.0-") {
            saw_banner = true;
            break;
        }
    }
    if !saw_banner {
        return Err(BootstrapError::Remote(format!(
            "ssh host-key scan did not receive SSH-2.0 banner from {host}:{port}"
        )));
    }

    // 发送 SSH_MSG_KEXINIT (20)，协商 curve25519-sha256 + 标准主机密钥类型。
    let mut kexinit = Vec::with_capacity(256);
    kexinit.push(20u8);
    kexinit.extend_from_slice(&rand::random::<[u8; 16]>());
    put_ssh_string(
        &mut kexinit,
        b"curve25519-sha256,curve25519-sha256@libssh.org",
    );
    put_ssh_string(
        &mut kexinit,
        b"ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,rsa-sha2-512,rsa-sha2-256,ssh-rsa",
    );
    let ciphers =
        b"chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes128-gcm@openssh.com,aes128-ctr";
    put_ssh_string(&mut kexinit, ciphers);
    put_ssh_string(&mut kexinit, ciphers);
    let macs = b"hmac-sha2-256-etm@openssh.com,hmac-sha2-256";
    put_ssh_string(&mut kexinit, macs);
    put_ssh_string(&mut kexinit, macs);
    put_ssh_string(&mut kexinit, b"none");
    put_ssh_string(&mut kexinit, b"none");
    put_ssh_string(&mut kexinit, b"");
    put_ssh_string(&mut kexinit, b"");
    kexinit.push(0u8); // first_kex_packet_follows = false
    kexinit.extend_from_slice(&0u32.to_be_bytes()); // reserved
    stream
        .write_all(&encode_ssh_packet(&kexinit))
        .await
        .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan write kexinit: {e}")))?;

    let mut saw_server_kexinit = false;
    for _ in 0..16 {
        let pkt = read_ssh_packet(&mut stream).await?;
        if pkt.first() == Some(&20) {
            saw_server_kexinit = true;
            break;
        }
    }
    if !saw_server_kexinit {
        return Err(BootstrapError::Remote(format!(
            "ssh host-key scan did not receive server KEXINIT from {host}:{port}"
        )));
    }

    // 发送 SSH_MSG_KEX_ECDH_INIT (30)，携带标准 X25519 生成元 u=9（仅读取公开主机公钥，不建立会话）。
    let mut ecdh_init = Vec::with_capacity(37);
    ecdh_init.push(30u8);
    let mut qc = [0u8; 32];
    qc[0] = 9;
    put_ssh_string(&mut ecdh_init, &qc);
    stream
        .write_all(&encode_ssh_packet(&ecdh_init))
        .await
        .map_err(|e| BootstrapError::Remote(format!("ssh host-key scan write ecdh_init: {e}")))?;

    for _ in 0..16 {
        let pkt = read_ssh_packet(&mut stream).await?;
        if pkt.first() == Some(&31) {
            return extract_host_key_from_ecdh_reply(&pkt, host, port);
        }
    }
    Err(BootstrapError::Remote(format!(
        "ssh-keyscan and RFC 8731 scan returned no valid host key for {host}:{port}"
    )))
}

async fn scan_host_key_rfc8731(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<ParsedHostKey, BootstrapError> {
    if *cancel_rx.borrow() {
        return Err(BootstrapError::Cancelled);
    }
    let fut = scan_host_key_rfc8731_inner(host, port);
    tokio::select! {
        res = tokio::time::timeout(timeout, fut) => {
            match res {
                Ok(inner) => inner,
                Err(_) => Err(BootstrapError::Remote(format!(
                    "ssh host-key scan timed out after {}s for {host}:{port}",
                    timeout.as_secs()
                ))),
            }
        }
        _ = cancel_rx.wait_for(|v| *v) => Err(BootstrapError::Cancelled),
    }
}

async fn run_ssh(
    target: &BootstrapTarget,
    known_hosts: &Path,
    fixed_command: &str,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String, BootstrapError> {
    let mut cmd = build_command(ssh_bin());
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("ForwardAgent=no")
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", known_hosts.display()));
    if let Some(p) = target.port {
        cmd.arg("-p").arg(p.to_string());
    }
    cmd.arg("--").arg(target.ssh_dest()).arg(fixed_command);

    let output = run_cmd_cancellable(cmd, stdin_bytes, timeout, cancel_rx).await?;
    if !output.status.success() {
        let stderr_clean = sanitize_ssh_stderr(&String::from_utf8_lossy(&output.stderr));
        return Err(BootstrapError::Remote(format!(
            "remote command exited {:?}: {stderr_clean}",
            output.status.code()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn run_scp(
    target: &BootstrapTarget,
    known_hosts: &Path,
    local_path: &Path,
    remote_path: &str,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(), BootstrapError> {
    let mut cmd = build_command(scp_bin());
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("ForwardAgent=no")
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", known_hosts.display()));
    if let Some(p) = target.port {
        cmd.arg("-P").arg(p.to_string());
    }
    cmd.arg("--")
        .arg(local_path.as_os_str())
        .arg(target.scp_dest(remote_path));

    let output = run_cmd_cancellable(cmd, None, timeout, cancel_rx).await?;
    if !output.status.success() {
        let stderr_clean = sanitize_ssh_stderr(&String::from_utf8_lossy(&output.stderr));
        return Err(BootstrapError::Remote(format!(
            "scp failed ({:?}): {stderr_clean}",
            output.status.code()
        )));
    }
    Ok(())
}

async fn best_effort_remote_rollback(
    target: &BootstrapTarget,
    known_hosts: &Path,
    staging_dir: &str,
    install_root: Option<&str>,
    register_service: bool,
    listen_port: u16,
) {
    let payload = InstallJsonPayload {
        action: "rollback",
        version: Some(env!("CARGO_PKG_VERSION")),
        artifact_name: None,
        expected_sha256: None,
        staging_dir,
        install_root,
        register_service,
        listen_port,
    };
    let Ok(json) = serde_json::to_string(&payload) else {
        return;
    };
    let (_tx, mut rx) = watch::channel(false);
    let cmd = format!("sh {staging_dir}/install.sh");
    let _ = run_ssh(
        target,
        known_hosts,
        &cmd,
        Some(json.as_bytes()),
        Duration::from_secs(10),
        &mut rx,
    )
    .await;
}

async fn best_effort_cleanup_staging(
    target: &BootstrapTarget,
    known_hosts: &Path,
    staging_dir: &str,
) {
    if validate_staging_dir(staging_dir).is_err() {
        return;
    }
    let (_tx, mut rx) = watch::channel(false);
    let cmd = format!("rm -rf {staging_dir}");
    let _ = run_ssh(
        target,
        known_hosts,
        &cmd,
        None,
        Duration::from_secs(10),
        &mut rx,
    )
    .await;
}

// ---- 辅助解析与校验 ----

fn validate_remote_abs_path(label: &str, path: &str) -> Result<(), BootstrapError> {
    if !path.starts_with('/')
        || path.split('/').any(|seg| seg == "..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
    {
        return Err(BootstrapError::Remote(format!(
            "remote {label} failed strict path validation"
        )));
    }
    Ok(())
}

fn validate_staging_dir(path: &str) -> Result<(), BootstrapError> {
    validate_remote_abs_path("staging_dir", path)?;
    if !path.contains("workstation-hub-staging/stage.") {
        return Err(BootstrapError::Remote(
            "remote staging_dir missing expected marker".into(),
        ));
    }
    Ok(())
}

fn sanitize_artifact_name(name: &str) -> Result<String, BootstrapError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(BootstrapError::InvalidParams(format!(
            "artifact filename contains illegal characters: {name}"
        )));
    }
    Ok(name.to_owned())
}

fn sha256_file_hex(path: &Path) -> Result<String, BootstrapError> {
    let bytes = std::fs::read(path).map_err(|e| BootstrapError::Io(e.to_string()))?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn parse_probe_output(stdout: &str) -> Result<(LocalOs, Os, String), BootstrapError> {
    let first_line = stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| BootstrapError::Remote("empty probe output".into()))?;
    let mut parts = first_line.split_whitespace();
    let sys = parts.next().unwrap_or("");
    let arch = parts.next().unwrap_or("").to_owned();
    match (sys, arch.as_str()) {
        ("Darwin", "arm64" | "aarch64") => Ok((LocalOs::Macos, Os::Macos, arch)),
        ("Linux", "x86_64" | "aarch64") => Ok((LocalOs::Linux, Os::Linux, arch)),
        _ => Err(BootstrapError::Remote(format!(
            "unsupported remote platform: {sys} {arch}"
        ))),
    }
}

fn parse_identity_show_spki(stdout: &str) -> Result<SpkiSha256, BootstrapError> {
    for line in stdout.lines() {
        if let Some(rest) = line.trim().strip_prefix("spki_sha256") {
            let hex = rest.trim();
            return hex.parse::<SpkiSha256>().map_err(|e| {
                BootstrapError::Remote(format!("invalid spki_sha256 from identity show: {e}"))
            });
        }
    }
    Err(BootstrapError::Remote(
        "ws-daemon identity show did not output spki_sha256".into(),
    ))
}

/// 脱敏 SSH stderr，遵守规则 8 不泄露任何私钥/凭据敏感行。
fn sanitize_ssh_stderr(raw: &str) -> String {
    let mut kept = Vec::new();
    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("private key")
            || lower.contains("begin ")
            || lower.contains("passphrase")
            || lower.contains("password")
            || lower.contains("secret")
            || lower.contains("token")
            || lower.contains("pin=")
        {
            kept.push("[redacted sensitive line]");
        } else if !line.trim().is_empty() {
            kept.push(line.trim());
        }
        if kept.len() >= 4 {
            break;
        }
    }
    kept.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_core::channel::ManualEnvironment;

    #[test]
    fn target_parse_rejects_option_injection_and_metachars_and_accepts_valid() {
        // 拒绝 - 开头与各类注入
        assert!(BootstrapTarget::parse("-oProxyCommand=calc").is_err());
        assert!(BootstrapTarget::parse("--version").is_err());
        assert!(BootstrapTarget::parse("ssh://-badhost").is_err());
        assert!(BootstrapTarget::parse("mac;rm -rf /").is_err());
        assert!(BootstrapTarget::parse("mac | id").is_err());
        assert!(BootstrapTarget::parse("mac\nid").is_err());
        assert!(BootstrapTarget::parse("ssh://root@10.0.0.2/path").is_err());
        assert!(BootstrapTarget::parse("ssh://10.0.0.2:0").is_err());
        assert!(BootstrapTarget::parse("ssh://BadUser@10.0.0.2").is_err());

        // 合法别名、URL、IPv6
        let alias = BootstrapTarget::parse("mac").unwrap();
        assert_eq!(alias.host, "mac");
        assert_eq!(alias.port, None);
        assert_eq!(alias.ssh_dest(), "mac");

        let url = BootstrapTarget::parse("ssh://chenkun@192.168.100.130:2222").unwrap();
        assert_eq!(url.user.as_deref(), Some("chenkun"));
        assert_eq!(url.host, "192.168.100.130");
        assert_eq!(url.port, Some(2222));
        assert_eq!(url.ssh_dest(), "chenkun@192.168.100.130");
        assert_eq!(url.scp_dest("/tmp/a"), "chenkun@192.168.100.130:/tmp/a");

        let v6 = BootstrapTarget::parse("ssh://admin@[fd00::2]:22").unwrap();
        assert!(v6.is_ipv6);
        assert_eq!(v6.host, "fd00::2");
        assert_eq!(v6.port, Some(22));
        assert_eq!(v6.scp_dest("/tmp/a"), "admin@[fd00::2]:/tmp/a");
    }

    #[test]
    fn normalized_install_sh_has_no_crlf() {
        let script = normalized_install_sh();
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(!script.contains('\r'), "install.sh must be pure LF");
    }

    #[test]
    fn artifact_resolution_prefers_explicit_and_selects_platform_filename() {
        let dir = std::env::temp_dir().join("ws-artifacts");
        assert_eq!(
            resolve_artifact_path(Some("custom.bin"), Some(&dir), Os::Linux, "x86_64").unwrap(),
            PathBuf::from("custom.bin"),
            "explicit artifact_path must retain priority"
        );
        assert_eq!(
            resolve_artifact_path(None, Some(&dir), Os::Macos, "arm64").unwrap(),
            dir.join("ws-daemon-macos-arm64.tar.gz")
        );
        assert_eq!(
            resolve_artifact_path(None, Some(&dir), Os::Macos, "aarch64").unwrap(),
            dir.join("ws-daemon-macos-arm64.tar.gz"),
            "Darwin aarch64 alias uses the same macOS arm64 artifact"
        );
        assert_eq!(
            resolve_artifact_path(None, Some(&dir), Os::Linux, "x86_64").unwrap(),
            dir.join("ws-daemon-linux-x86_64")
        );
        assert_eq!(
            resolve_artifact_path(None, Some(&dir), Os::Linux, "aarch64").unwrap(),
            dir.join("ws-daemon-linux-aarch64")
        );
    }

    #[test]
    fn artifact_resolution_rejects_missing_or_relative_dir_as_not_supported() {
        for dir in [None, Some(Path::new("relative-artifacts"))] {
            let err = resolve_artifact_path(None, dir, Os::Linux, "x86_64").unwrap_err();
            assert!(matches!(err, BootstrapError::ArtifactUnavailable));
            assert_eq!(err.error_code(), ErrorCode::NotSupported);
            assert_eq!(
                err.public_summary(),
                "deployment bootstrap artifact unavailable"
            );
        }
        assert!(matches!(
            resolve_artifact_path(None, Some(&std::env::temp_dir()), Os::Windows, "x86_64"),
            Err(BootstrapError::ArtifactUnavailable)
        ));
    }

    #[test]
    fn host_key_confirmation_validates_fingerprint_and_writes_temp_known_hosts() {
        // 标准合法 ed25519 公钥样例（仅测试公钥字节，无私钥）。
        let sample_key = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        let line = format!("192.168.100.169 ssh-ed25519 {sample_key}");
        let parsed = parse_known_hosts_line(&line).expect("parse host key");
        assert!(parsed.sha256_fingerprint.starts_with("SHA256:"));

        // 篡改指纹必须拒绝
        let bad_conf = LocalHostKeyConfirmation {
            host: "192.168.100.169".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            sha256_fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            known_hosts_line: line.clone(),
        };
        assert!(validate_host_key_confirmation(&bad_conf, "192.168.100.169", 22).is_err());

        // 多行注入必须拒绝
        let multiline_conf = LocalHostKeyConfirmation {
            host: "192.168.100.169".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            sha256_fingerprint: parsed.sha256_fingerprint.clone(),
            known_hosts_line: format!("{line}\n* ssh-ed25519 {sample_key}"),
        };
        assert!(validate_host_key_confirmation(&multiline_conf, "192.168.100.169", 22).is_err());

        // 正确确认后原子写入临时 known_hosts，重复写幂等不重复追加。
        let good_conf = LocalHostKeyConfirmation {
            host: "192.168.100.169".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            sha256_fingerprint: parsed.sha256_fingerprint.clone(),
            known_hosts_line: line.clone(),
        };
        let canonical = validate_host_key_confirmation(&good_conf, "192.168.100.169", 22).unwrap();
        let tmp_kh = std::env::temp_dir().join(format!(
            "wsh-kh-test-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        append_known_hosts_atomic(&tmp_kh, &canonical).unwrap();
        append_known_hosts_atomic(&tmp_kh, &canonical).unwrap();
        let content = std::fs::read_to_string(&tmp_kh).unwrap();
        assert_eq!(content.lines().count(), 1);
        assert_eq!(content.trim(), canonical);
        let _ = std::fs::remove_file(&tmp_kh);
        let _ = std::fs::remove_file(crate::win32::atomic::backup_path_for(&tmp_kh));
    }

    #[test]
    fn suggest_endpoints_excludes_wifi_from_listen_and_infers_mac_via_host_for_arch() {
        let env = ManualEnvironment::new();
        env.set_egress(
            "10.0.0.3:7443".parse().unwrap(),
            Egress::Interface {
                name: "以太网 4".into(),
                kind: LinkKind::Usb4Tb,
            },
        );
        env.set_egress(
            "192.168.100.130:7443".parse().unwrap(),
            Egress::Interface {
                name: "WLAN".into(),
                kind: LinkKind::Wifi,
            },
        );

        let existing_mac = HostConfig {
            id: "mac-mini-m4".into(),
            label: "Mac mini M4".into(),
            os: Os::Macos,
            enabled: true,
            pinned_spki_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .parse()
                .unwrap(),
            ssh_bootstrap_target: "mac".into(),
            endpoints: vec![EndpointConfig {
                id: "tb".into(),
                priority: 1,
                addr: "10.0.0.2:7443".parse().unwrap(),
                kind_hint: LinkKind::Usb4Tb,
                via_host: None,
                bind_local_ip: Some("10.0.0.1".parse().unwrap()),
            }],
            clipboard: Default::default(),
            stream: Default::default(),
        };

        let arch_ifaces = vec![
            RemoteNetInterface {
                name: "lo".into(),
                kind: "other".into(),
                addrs: vec!["127.0.0.1/8".into()],
                bridge_members: vec![],
                listening: None,
            },
            RemoteNetInterface {
                name: "docker0".into(),
                kind: "bridge".into(),
                addrs: vec!["172.17.0.1/16".into()],
                bridge_members: vec![],
                listening: None,
            },
            RemoteNetInterface {
                name: "br-52f9fda94f21".into(),
                kind: "bridge".into(),
                addrs: vec!["172.21.0.1/16".into()],
                bridge_members: vec!["veth4c37d9e".into()],
                listening: None,
            },
            RemoteNetInterface {
                name: "enp0s20f0u1".into(),
                kind: "usb_ethernet".into(),
                addrs: vec!["10.0.0.3/24".into()],
                bridge_members: vec![],
                listening: None,
            },
            RemoteNetInterface {
                name: "wlp3s0".into(),
                kind: "wifi".into(),
                addrs: vec!["192.168.100.130/24".into()],
                bridge_members: vec![],
                listening: None,
            },
        ];

        let (eps, listen) =
            suggest_endpoints_and_listen(&arch_ifaces, 7443, &env, &[existing_mac], "arch-130");

        // wlp3s0 (wifi) 必须排除出 listen 建议；仅留 10.0.0.3:7443。
        assert_eq!(listen, vec!["10.0.0.3:7443".to_owned()]);
        assert_eq!(eps.len(), 2);
        // 10.0.0.3 排第一，自动识别经 mac-mini-m4 的 via_host 与 bind_local_ip = 10.0.0.1。
        assert_eq!(eps[0].priority, 1);
        assert_eq!(eps[0].addr, "10.0.0.3:7443");
        assert_eq!(eps[0].kind_hint, LocalLinkKind::Usb4Tb);
        assert_eq!(eps[0].via_host.as_deref(), Some("mac-mini-m4"));
        assert_eq!(eps[0].bind_local_ip.as_deref(), Some("10.0.0.1"));
        assert_eq!(eps[1].addr, "192.168.100.130:7443");
        assert_eq!(eps[1].via_host, None);
    }

    #[tokio::test]
    async fn bootstrap_invalid_target_emits_only_safe_step_zero() {
        let root = std::env::temp_dir().join(format!(
            "wsh-bs-progress-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = crate::paths::AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let identity = Identity::generate().unwrap();
        let env = Arc::new(ManualEnvironment::new());
        let reg = Arc::new(
            HostRegistry::load_and_start(crate::registry::RegistryConfig {
                paths,
                identity: identity.clone(),
                env: env.clone(),
                channel_params: Default::default(),
                capabilities: vec![],
                check_options: Default::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        let mgr = BootstrapManager::new(identity, reg.clone(), env, BootstrapOptions::default());
        let (steps_tx, mut steps_rx) = mpsc::channel(8);
        let (cancel, _) = watch::channel(false);
        let request_id = RequestId::from([0x33; 16]);
        let err = mgr
            .bootstrap_observed(
                LocalHostsBootstrapParams {
                    ssh_target: "-oProxyCommand=untrusted".into(),
                    host_id: None,
                    label: None,
                    dry_run: Some(true),
                    no_sunshine_pair: None,
                    artifact_path: None,
                    confirm_host_key: None,
                    progress: Some(true),
                },
                BootstrapObserver {
                    request_id,
                    steps: steps_tx,
                    cancel,
                },
            )
            .await
            .expect_err("invalid target must fail before any OS command");
        assert!(matches!(err, BootstrapError::InvalidParams(_)));
        let progress = steps_rx.try_recv().expect("step 0 entry must be reported");
        assert_eq!(progress.request_id, request_id);
        assert_eq!(progress.step, 0);
        assert!(progress.bootstrap_id.starts_with("bs-"));
        assert!(!progress.bootstrap_id.contains("untrusted"));
        assert!(steps_rx.try_recv().is_err());

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn bootstrap_cancel_returns_true_for_active_job_and_false_for_unknown() {
        let root = std::env::temp_dir().join(format!(
            "wsh-bs-cancel-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = crate::paths::AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let identity = Identity::generate().unwrap();
        let env = Arc::new(ManualEnvironment::new());
        let reg = Arc::new(
            HostRegistry::load_and_start(crate::registry::RegistryConfig {
                paths,
                identity: identity.clone(),
                env: env.clone(),
                channel_params: Default::default(),
                capabilities: vec![],
                check_options: Default::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        let mgr = BootstrapManager::new(identity, reg.clone(), env, BootstrapOptions::default());

        assert!(!mgr.cancel(Some("nonexistent")).await.cancelled);
        let (tx, mut rx) = watch::channel(false);
        mgr.active
            .lock()
            .await
            .insert("bs-demo".into(), ActiveJob { cancel_tx: tx });
        assert!(!mgr.cancel(None).await.cancelled);
        assert!(!*rx.borrow_and_update());
        assert!(mgr.cancel(Some("bs-demo")).await.cancelled);
        assert!(*rx.borrow_and_update());

        reg.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rfc8731_packet_encoding_and_ecdh_reply_host_key_extraction() {
        let pkt = encode_ssh_packet(&[20, 1, 2, 3]);
        assert!(pkt.len().is_multiple_of(8));
        let pkt_len = u32::from_be_bytes([pkt[0], pkt[1], pkt[2], pkt[3]]) as usize;
        assert_eq!(pkt_len + 4, pkt.len());
        assert!(pkt[4] >= 4);

        // 构造合法的 ssh-ed25519 K_S 公钥块并封装为 SSH_MSG_KEX_ECDH_REPLY (31)
        let mut ks = Vec::new();
        put_ssh_string(&mut ks, b"ssh-ed25519");
        put_ssh_string(&mut ks, &[0x42u8; 32]);
        let mut reply = vec![31u8];
        put_ssh_string(&mut reply, &ks);
        put_ssh_string(&mut reply, &[0u8; 32]); // Q_S
        put_ssh_string(&mut reply, &[0u8; 64]); // sig

        let parsed = extract_host_key_from_ecdh_reply(&reply, "192.168.100.169", 22).unwrap();
        assert_eq!(parsed.host_token, "192.168.100.169");
        assert_eq!(parsed.key_type, "ssh-ed25519");
        assert!(parsed.sha256_fingerprint.starts_with("SHA256:"));
        assert_eq!(
            parsed.canonical_line,
            format!(
                "192.168.100.169 ssh-ed25519 {}",
                base64_encode_standard(&ks)
            )
        );

        let parsed_custom_port =
            extract_host_key_from_ecdh_reply(&reply, "192.168.100.169", 2222).unwrap();
        assert_eq!(parsed_custom_port.host_token, "[192.168.100.169]:2222");
    }
}
