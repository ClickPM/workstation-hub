//! SSH target parsing and hardening per docs/architecture/04 §1.1.
//! Hand-written validation only (no regex crate).

use std::ffi::OsString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    Empty,
    BadScheme,
    BadUser(String),
    BadHost(String),
    BadPort(String),
    UnexpectedPath,
    Malformed,
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TargetError::Empty => write!(f, "empty target"),
            TargetError::BadScheme => write!(f, "unsupported scheme (only ssh:// or bare alias)"),
            TargetError::BadUser(u) => write!(f, "invalid user: {u:?}"),
            TargetError::BadHost(h) => write!(f, "invalid host: {h:?}"),
            TargetError::BadPort(p) => write!(f, "invalid port: {p:?}"),
            TargetError::UnexpectedPath => write!(f, "target must not contain a path"),
            TargetError::Malformed => write!(f, "malformed target"),
        }
    }
}

impl std::error::Error for TargetError {}

fn valid_host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'
}

/// host: ^[A-Za-z0-9._-]+$ or bracketed IPv6 [hexdigits-and-colons], no '%' zone,
/// and never starting with '-'.
pub fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.starts_with('-') {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        if inner.is_empty() {
            return false;
        }
        return inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
    }
    if host.starts_with('[') || host.ends_with(']') {
        return false;
    }
    host.chars().all(valid_host_char)
}

/// user: ^[a-z_][a-z0-9_.-]*$  (POSIX-ish login name, lowercase only)
pub fn valid_user(user: &str) -> bool {
    let mut chars = user.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.' || c == '-')
}

fn split_host_port(rest: &str) -> Result<(String, Option<u16>), TargetError> {
    if let Some(bracket_end) = rest.strip_prefix('[').and_then(|_| rest.find(']')) {
        let host = &rest[..=bracket_end];
        let tail = &rest[bracket_end + 1..];
        if tail.is_empty() {
            return Ok((host.to_string(), None));
        }
        if let Some(port_str) = tail.strip_prefix(':') {
            return Ok((host.to_string(), Some(parse_port(port_str)?)));
        }
        return Err(TargetError::Malformed);
    }
    match rest.rsplit_once(':') {
        // a bare IPv6-less host with a port; note unbracketed IPv6 is rejected by valid_host
        Some((host, port_str)) if !host.contains(':') => {
            Ok((host.to_string(), Some(parse_port(port_str)?)))
        }
        Some(_) => Err(TargetError::Malformed),
        None => Ok((rest.to_string(), None)),
    }
}

fn parse_port(s: &str) -> Result<u16, TargetError> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        return Err(TargetError::BadPort(s.to_string()));
    }
    match s.parse::<u32>() {
        Ok(n) if (1..=65535).contains(&n) => Ok(n as u16),
        _ => Err(TargetError::BadPort(s.to_string())),
    }
}

/// Parse `ssh://[user@]host[:port]` or a bare ssh-config alias.
pub fn parse_target(s: &str) -> Result<SshTarget, TargetError> {
    if s.is_empty() {
        return Err(TargetError::Empty);
    }
    let body = if let Some(rest) = s.strip_prefix("ssh://") {
        rest.to_string()
    } else if s.contains("://") {
        return Err(TargetError::BadScheme);
    } else {
        s.to_string()
    };
    if body.is_empty() {
        return Err(TargetError::Empty);
    }
    if body.contains('/') {
        return Err(TargetError::UnexpectedPath);
    }
    if body.matches('@').count() > 1 {
        return Err(TargetError::Malformed);
    }
    let (user, hostport) = match body.split_once('@') {
        Some((u, hp)) => {
            if !valid_user(u) {
                return Err(TargetError::BadUser(u.to_string()));
            }
            if hp.is_empty() {
                return Err(TargetError::BadHost(String::new()));
            }
            (Some(u.to_string()), hp.to_string())
        }
        None => (None, body),
    };
    if hostport.is_empty() {
        return Err(TargetError::BadHost(String::new()));
    }
    let (host, port) = split_host_port(&hostport)?;
    if !valid_host(&host) {
        return Err(TargetError::BadHost(host));
    }
    Ok(SshTarget { user, host, port })
}

/// ssh argument vector: fixed options, `--` barrier before the destination,
/// fixed command passed as separate args (never a joined shell string).
pub fn ssh_args(t: &SshTarget, fixed_cmd: &[&str]) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
    ];
    if let Some(port) = t.port {
        args.push("-p".into());
        args.push(port.to_string().into());
    }
    args.push("--".into());
    let dest = match &t.user {
        Some(u) => format!("{u}@{}", t.host),
        None => t.host.clone(),
    };
    args.push(dest.into());
    for c in fixed_cmd {
        args.push((*c).into());
    }
    args
}
