//! Workstation Hub 同构命令行入口 `ws.exe`（04 § 1.3、02 § 4.1、规则 6 / 7 / 裁定门 #8）。
//!
//! 关键约束：
//! - `#![forbid(unsafe_code)]`：通过 `ws-agent`（`default-features = false`）复用
//!   `win32::ipc::connect_verified`（核验服务端 PID 与映像路径），不引入任何 `unsafe` 或 agent 业务依赖。
//! - 手写参数解析（不引入 `clap`）。
//! - `ws-agent` 未启动时以非零退出码退出并打印清晰提示。
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
#[cfg(any(windows, test))]
use ws_proto::local::{
    LocalBootstrapStatus, LocalCheckStatus, LocalHostsBootstrapResult, LocalHostsCheckResult,
    LocalHostsListResult, LocalStreamPairResult, LocalStreamStartResult, LocalStreamStopResult,
    LocalTrustListResult,
};
use ws_proto::local::{LocalEndpointSpec, LocalLinkKind, LocalStreamDisplayMode};

const DEFAULT_CONTROL_PORT: u16 = 7443;

const USAGE: &str = "usage:
  ws [--pipe-suffix <suffix>] [--agent-exe <path>] <command>

commands:
  ws hosts list
  ws hosts check [host_id]
  ws hosts put <id> --endpoint <prio>:<addr>[,kind=<k>][,via=<host>][,bind=<ip>][,id=<ep_id>] ... [--label <label>] [--enabled true|false]
  ws hosts remove <id> [--confirm-streaming]
  ws hosts bootstrap <ssh-target> [--host-id <id>] [--label <label>] [--dry-run] [--no-sunshine-pair] [--artifact <path>] [--confirm-host-key <sha256>]
  ws hosts cancel-bootstrap <bootstrap_id>
  ws trust list
  ws trust remove <spki>
  ws pair open [--ttl <sec>]
  ws pair close
  ws discover [--timeout <250..5000>]
  ws clipboard status [host_id]
  ws clipboard recent [host_id]
  ws clipboard settings <host_id> [--enabled true|false] [--text true|false] [--image true|false] [--auto-fetch-files true|false]
  ws clipboard pull <host_id> <offer_id>
  ws clipboard cancel <host_id>
  ws policy list
  ws policy reload
  ws policy delete <id>
  ws stream pair <host_id> [--timeout <1..30>]
  ws stream start <host_id> [--mode windowed|borderless] [--resolution <WxH>] [--fps <N>] [--bitrate <kbps>] [--absolute-mouse] [--monitor <id>]
  ws stream stop <host_id> [--end-remote]
";

#[derive(Clone, Debug, PartialEq, Eq)]
struct GlobalOpts {
    pipe_suffix: Option<String>,
    agent_exe: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Help,
    HostsList,
    HostsCheck {
        host_id: Option<String>,
    },
    HostsPut {
        id: String,
        endpoints: Vec<LocalEndpointSpec>,
        label: Option<String>,
        enabled: Option<bool>,
    },
    HostsRemove {
        id: String,
        confirm_streaming: Option<bool>,
    },
    HostsBootstrap {
        ssh_target: String,
        host_id: Option<String>,
        label: Option<String>,
        dry_run: bool,
        no_sunshine_pair: bool,
        artifact_path: Option<String>,
        confirm_host_key_fp: Option<String>,
    },
    HostsCancelBootstrap {
        bootstrap_id: String,
    },
    TrustList,
    TrustRemove {
        spki: String,
    },
    PairOpen {
        ttl_s: u32,
    },
    PairClose,
    Discover {
        timeout_ms: Option<u32>,
    },
    ClipboardStatus {
        host_id: Option<String>,
        recent_only: bool,
    },
    ClipboardSettings(ws_proto::local::LocalClipboardSettingsParams),
    ClipboardCancel(ws_proto::local::LocalClipboardCancelParams),
    ClipboardPull(ws_proto::local::LocalClipboardPullParams),
    PolicyList,
    PolicyReload,
    PolicyDelete {
        id: String,
    },
    StreamPair {
        host_id: String,
        timeout_s: Option<u32>,
    },
    StreamStart {
        host_id: String,
        display_mode: Option<LocalStreamDisplayMode>,
        resolution: Option<String>,
        fps: Option<u32>,
        bitrate_kbps: Option<u32>,
        absolute_mouse: Option<bool>,
        monitor_id: Option<String>,
    },
    StreamStop {
        host_id: String,
        end_remote_session: Option<bool>,
    },
}

fn parse_cli(args: &[String]) -> Result<(GlobalOpts, Command), String> {
    let mut globals = GlobalOpts {
        pipe_suffix: None,
        agent_exe: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok((globals, Command::Help)),
            "--pipe-suffix" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| {
                        !s.is_empty()
                            && s.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                            })
                    })
                    .ok_or_else(|| {
                        format!("--pipe-suffix requires a valid [A-Za-z0-9._-] value\n{USAGE}")
                    })?;
                globals.pipe_suffix = Some(val.clone());
                i += 2;
            }
            "--agent-exe" => {
                let val = args
                    .get(i + 1)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("--agent-exe requires a path\n{USAGE}"))?;
                globals.agent_exe = Some(PathBuf::from(val));
                i += 2;
            }
            _ => break,
        }
    }

    let rest = &args[i..];
    let Some(group) = rest.first().map(String::as_str) else {
        return Err(USAGE.to_owned());
    };
    let cmd = match group {
        "hosts" => parse_hosts(&rest[1..])?,
        "trust" => parse_trust(&rest[1..])?,
        "pair" => parse_pair(&rest[1..])?,
        "clipboard" => parse_clipboard(&rest[1..])?,
        "discover" => parse_discover(&rest[1..])?,
        "policy" => parse_policy(&rest[1..])?,
        "stream" => parse_stream(&rest[1..])?,
        "-h" | "--help" => Command::Help,
        other => return Err(format!("unknown command '{other}'\n{USAGE}")),
    };
    Ok((globals, cmd))
}

fn valid_host_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-')
}

fn decode_offer_id(value: &str) -> Result<[u8; 16], String> {
    if value.len() != 32 {
        return Err("offer_id must be 32 hex characters".into());
    }
    let mut out = [0u8; 16];
    for (index, byte) in out.iter_mut().enumerate() {
        if !value.as_bytes()[index * 2].is_ascii_hexdigit()
            || !value.as_bytes()[index * 2 + 1].is_ascii_hexdigit()
        {
            return Err("offer_id must be 32 hex characters".into());
        }
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| "invalid offer_id".to_owned())?;
    }
    Ok(out)
}

fn parse_bool_flag(flag: &str, val: &str) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "invalid {flag} value '{other}' (expected true|false)"
        )),
    }
}

fn parse_discover(args: &[String]) -> Result<Command, String> {
    match args {
        [] => Ok(Command::Discover { timeout_ms: None }),
        [flag, value] if flag == "--timeout" => {
            let timeout_ms = value
                .parse::<u32>()
                .map_err(|_| "--timeout requires an integer in 250..=5000".to_owned())?;
            if !(250..=5000).contains(&timeout_ms) {
                return Err("--timeout must be in 250..=5000".into());
            }
            Ok(Command::Discover {
                timeout_ms: Some(timeout_ms),
            })
        }
        _ => Err("usage: ws discover [--timeout <250..5000>]".into()),
    }
}

fn parse_policy(args: &[String]) -> Result<Command, String> {
    match args {
        [sub] if sub == "list" => Ok(Command::PolicyList),
        [sub] if sub == "reload" => Ok(Command::PolicyReload),
        [sub, id] if sub == "delete" && valid_host_id(id) => {
            Ok(Command::PolicyDelete { id: id.clone() })
        }
        _ => Err("usage: ws policy list|reload|delete <id>".into()),
    }
}

fn parse_clipboard(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(format!("missing 'clipboard' subcommand\n{USAGE}"));
    };
    let rest = &args[1..];
    match sub {
        "status" | "recent" => {
            let host_id = match rest {
                [] => None,
                [id] if valid_host_id(id) => Some(id.clone()),
                _ => return Err(format!("usage: ws clipboard {sub} [host_id]\n{USAGE}")),
            };
            Ok(Command::ClipboardStatus {
                host_id,
                recent_only: sub == "recent",
            })
        }
        "settings" => {
            let Some(id) = rest.first().filter(|s| valid_host_id(s)) else {
                return Err(format!(
                    "usage: ws clipboard settings <host_id> [--enabled true|false] [--text true|false] [--image true|false]\n{USAGE}"
                ));
            };
            let mut enabled = None;
            let mut text = None;
            let mut image = None;
            let mut auto_fetch_files = None;
            let mut i = 1usize;
            while i < rest.len() {
                let flag = rest[i].as_str();
                let (slot, name) = match flag {
                    "--enabled" => (&mut enabled, "--enabled"),
                    "--text" => (&mut text, "--text"),
                    "--image" => (&mut image, "--image"),
                    "--auto-fetch-files" => (&mut auto_fetch_files, "--auto-fetch-files"),
                    other => {
                        return Err(format!(
                            "unknown flag for clipboard settings: {other}\n{USAGE}"
                        ));
                    }
                };
                if slot.is_some() {
                    return Err(format!("duplicate {name} flag\n{USAGE}"));
                }
                let val = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("{name} requires true|false\n{USAGE}"))?;
                *slot = Some(parse_bool_flag(name, val)?);
                i += 2;
            }
            if enabled.is_none() && text.is_none() && image.is_none() && auto_fetch_files.is_none()
            {
                return Err(format!(
                    "clipboard settings requires at least one setting flag\n{USAGE}"
                ));
            }
            Ok(Command::ClipboardSettings(
                ws_proto::local::LocalClipboardSettingsParams {
                    host_id: id.clone(),
                    enabled,
                    text,
                    image,
                    auto_fetch_files,
                },
            ))
        }
        "pull" => match rest {
            [host_id, offer_id] if valid_host_id(host_id) && valid_host_id(offer_id) => {
                let offer_id = ws_proto::wire::ids::OfferId::from(decode_offer_id(offer_id)?);
                Ok(Command::ClipboardPull(
                    ws_proto::local::LocalClipboardPullParams {
                        host_id: host_id.clone(),
                        offer_id,
                    },
                ))
            }
            _ => Err("usage: ws clipboard pull <host_id> <offer_id>".into()),
        },
        "cancel" => match rest {
            [id] if valid_host_id(id) => Ok(Command::ClipboardCancel(
                ws_proto::local::LocalClipboardCancelParams {
                    host_id: id.clone(),
                },
            )),
            _ => Err(format!("usage: ws clipboard cancel <host_id>\n{USAGE}")),
        },
        other => Err(format!("unknown 'clipboard' subcommand '{other}'\n{USAGE}")),
    }
}

fn parse_hosts(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(format!("missing 'hosts' subcommand\n{USAGE}"));
    };
    let rest = &args[1..];
    match sub {
        "list" if rest.is_empty() => Ok(Command::HostsList),
        "check" => match rest {
            [] => Ok(Command::HostsCheck { host_id: None }),
            [id] if !id.starts_with('-') => Ok(Command::HostsCheck {
                host_id: Some(id.clone()),
            }),
            _ => Err(format!("usage: ws hosts check [host_id]\n{USAGE}")),
        },
        "put" => parse_hosts_put(rest),
        "remove" => parse_hosts_remove(rest),
        "bootstrap" => parse_hosts_bootstrap(rest),
        "cancel-bootstrap" => match rest {
            [bid] if !bid.starts_with('-') => Ok(Command::HostsCancelBootstrap {
                bootstrap_id: bid.clone(),
            }),
            _ => Err(format!(
                "usage: ws hosts cancel-bootstrap <bootstrap_id>\n{USAGE}"
            )),
        },
        other => Err(format!("unknown 'hosts' subcommand '{other}'\n{USAGE}")),
    }
}

fn parse_hosts_put(args: &[String]) -> Result<Command, String> {
    let Some(id) = args.first().filter(|s| !s.starts_with('-')) else {
        return Err(format!("ws hosts put requires <host_id>\n{USAGE}"));
    };
    let mut endpoints = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut label = None;
    let mut enabled = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--endpoint" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--endpoint requires a value".to_owned())?;
                endpoints.push(parse_endpoint_arg(raw, &mut used_ids)?);
                i += 2;
            }
            "--label" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--label requires a value".to_owned())?;
                label = Some(val.clone());
                i += 2;
            }
            "--enabled" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--enabled requires true|false".to_owned())?;
                enabled = Some(match val.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(format!(
                            "invalid --enabled value '{val}' (expected true|false)"
                        ));
                    }
                });
                i += 2;
            }
            other => return Err(format!("unknown flag for hosts put: {other}\n{USAGE}")),
        }
    }
    if endpoints.is_empty() {
        return Err("ws hosts put requires at least one --endpoint".into());
    }
    Ok(Command::HostsPut {
        id: id.clone(),
        endpoints,
        label,
        enabled,
    })
}

fn parse_endpoint_arg(
    raw: &str,
    used_ids: &mut HashSet<String>,
) -> Result<LocalEndpointSpec, String> {
    let Some((prio_str, remainder)) = raw.split_once(':') else {
        return Err(format!(
            "invalid --endpoint '{raw}': expected <priority>:<addr>[,kind=...][,via=...][,bind=...]"
        ));
    };
    let priority: u32 = prio_str
        .parse()
        .map_err(|_| format!("invalid endpoint priority '{prio_str}'"))?;

    let mut parts = remainder.split(',');
    let addr_raw = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing endpoint address in '{raw}'"))?;
    let addr = normalize_endpoint_addr(addr_raw)?;

    let mut kind_hint = LocalLinkKind::Wired;
    let mut via_host = None;
    let mut bind_local_ip = None;
    let mut explicit_id = None;

    for kv in parts {
        let Some((k, v)) = kv.split_once('=') else {
            return Err(format!(
                "invalid endpoint attribute '{kv}' (expected key=val)"
            ));
        };
        match k.trim() {
            "kind" => {
                kind_hint = match v.trim() {
                    "usb4_tb" => LocalLinkKind::Usb4Tb,
                    "wired" => LocalLinkKind::Wired,
                    "wifi" => LocalLinkKind::Wifi,
                    "other" => LocalLinkKind::Other,
                    other => {
                        return Err(format!(
                            "invalid endpoint kind '{other}' (expected usb4_tb|wired|wifi|other)"
                        ));
                    }
                };
            }
            "via" => {
                let v = v.trim();
                if v.is_empty() {
                    return Err("via= must not be empty".into());
                }
                via_host = Some(v.to_owned());
            }
            "bind" => {
                let ip: IpAddr = v
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid bind IP address '{}'", v.trim()))?;
                bind_local_ip = Some(ip.to_string());
            }
            "id" => {
                let v = v.trim();
                if v.is_empty() {
                    return Err("id= must not be empty".into());
                }
                explicit_id = Some(v.to_owned());
            }
            other => return Err(format!("unknown endpoint attribute '{other}'")),
        }
    }

    let id = match explicit_id {
        Some(custom) => {
            used_ids.insert(custom.clone());
            custom
        }
        None => {
            let base = match kind_hint {
                LocalLinkKind::Usb4Tb => "tb",
                LocalLinkKind::Wifi => "wifi",
                LocalLinkKind::Wired => "lan",
                LocalLinkKind::Other | LocalLinkKind::Unknown => "ep",
            };
            unique_id(base, used_ids)
        }
    };

    Ok(LocalEndpointSpec {
        id,
        priority,
        addr: addr.to_string(),
        kind_hint,
        via_host,
        bind_local_ip,
    })
}

fn unique_id(base: &str, used: &mut HashSet<String>) -> String {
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

/// 规范化端点地址：支持显式 `IP:port` 或裸 IP（自动补全 `:7443`），拒绝域名、端口 0 与未指定地址。
fn normalize_endpoint_addr(raw: &str) -> Result<SocketAddr, String> {
    let trimmed = raw.trim();
    let addr = if let Ok(sa) = trimmed.parse::<SocketAddr>() {
        sa
    } else if let Ok(ip) = trimmed.parse::<IpAddr>() {
        SocketAddr::new(ip, DEFAULT_CONTROL_PORT)
    } else if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<IpAddr>()
    {
        SocketAddr::new(ip, DEFAULT_CONTROL_PORT)
    } else {
        return Err(format!(
            "invalid endpoint address '{trimmed}': expected IP or IP:port"
        ));
    };
    if addr.port() == 0 {
        return Err("endpoint port must not be zero".into());
    }
    if addr.ip().is_unspecified() {
        return Err("unspecified endpoint IP is not allowed".into());
    }
    Ok(addr)
}

fn parse_hosts_remove(args: &[String]) -> Result<Command, String> {
    let Some(id) = args.first().filter(|s| !s.starts_with('-')) else {
        return Err(format!("ws hosts remove requires <host_id>\n{USAGE}"));
    };
    let mut confirm_streaming = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--confirm-streaming" => {
                confirm_streaming = Some(true);
                i += 1;
            }
            other => return Err(format!("unknown flag for hosts remove: {other}\n{USAGE}")),
        }
    }
    Ok(Command::HostsRemove {
        id: id.clone(),
        confirm_streaming,
    })
}

fn parse_hosts_bootstrap(args: &[String]) -> Result<Command, String> {
    let Some(target) = args.first() else {
        return Err(format!("ws hosts bootstrap requires <ssh-target>\n{USAGE}"));
    };
    if target.starts_with('-') {
        return Err(format!(
            "invalid ssh-target '{target}': must not start with '-'"
        ));
    }
    let mut host_id = None;
    let mut label = None;
    let mut dry_run = false;
    let mut no_sunshine_pair = false;
    let mut artifact_path = None;
    let mut confirm_host_key_fp = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--host-id" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "--host-id requires a value".to_owned())?;
                host_id = Some(v.clone());
                i += 2;
            }
            "--label" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "--label requires a value".to_owned())?;
                label = Some(v.clone());
                i += 2;
            }
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            "--no-sunshine-pair" => {
                no_sunshine_pair = true;
                i += 1;
            }
            "--artifact" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "--artifact requires a path".to_owned())?;
                artifact_path = Some(v.clone());
                i += 2;
            }
            "--confirm-host-key" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "--confirm-host-key requires SHA256:...".to_owned())?;
                confirm_host_key_fp = Some(v.clone());
                i += 2;
            }
            other => {
                return Err(format!(
                    "unknown flag for hosts bootstrap: {other}\n{USAGE}"
                ));
            }
        }
    }
    Ok(Command::HostsBootstrap {
        ssh_target: target.clone(),
        host_id,
        label,
        dry_run,
        no_sunshine_pair,
        artifact_path,
        confirm_host_key_fp,
    })
}

fn parse_trust(args: &[String]) -> Result<Command, String> {
    match args {
        [sub] if sub == "list" => Ok(Command::TrustList),
        [sub, spki] if sub == "remove" && !spki.starts_with('-') => {
            Ok(Command::TrustRemove { spki: spki.clone() })
        }
        _ => Err(format!(
            "usage: ws trust list | ws trust remove <spki>\n{USAGE}"
        )),
    }
}

fn parse_pair(args: &[String]) -> Result<Command, String> {
    match args {
        [sub] if sub == "open" => Ok(Command::PairOpen { ttl_s: 120 }),
        [sub, flag, ttl] if sub == "open" && flag == "--ttl" => {
            let ttl_s: u32 = ttl
                .parse()
                .map_err(|_| format!("invalid --ttl value '{ttl}'"))?;
            if !(10..=300).contains(&ttl_s) {
                return Err("--ttl must be in 10..=300".into());
            }
            Ok(Command::PairOpen { ttl_s })
        }
        [sub] if sub == "close" => Ok(Command::PairClose),
        _ => Err(format!(
            "usage: ws pair open [--ttl <sec>] | ws pair close\n{USAGE}"
        )),
    }
}

fn parse_stream(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(format!("missing 'stream' subcommand\n{USAGE}"));
    };
    let rest = &args[1..];
    match sub {
        "pair" => parse_stream_pair(rest),
        "start" => parse_stream_start(rest),
        "stop" => parse_stream_stop(rest),
        other => Err(format!("unknown 'stream' subcommand '{other}'\n{USAGE}")),
    }
}

fn parse_stream_pair(args: &[String]) -> Result<Command, String> {
    let Some(host_id) = args.first().filter(|s| !s.starts_with('-')) else {
        return Err(format!("ws stream pair requires <host_id>\n{USAGE}"));
    };
    let mut timeout_s = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--timeout" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--timeout requires a value in 1..=30".to_owned())?;
                let val: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid --timeout value '{raw}'"))?;
                if val == 0 || val > 30 {
                    return Err("--timeout must be in 1..=30".into());
                }
                timeout_s = Some(val);
                i += 2;
            }
            other => return Err(format!("unknown flag for stream pair: {other}\n{USAGE}")),
        }
    }
    Ok(Command::StreamPair {
        host_id: host_id.clone(),
        timeout_s,
    })
}

fn parse_stream_start(args: &[String]) -> Result<Command, String> {
    let Some(host_id) = args.first().filter(|s| !s.starts_with('-')) else {
        return Err(format!("ws stream start requires <host_id>\n{USAGE}"));
    };
    let mut display_mode = None;
    let mut resolution = None;
    let mut fps = None;
    let mut bitrate_kbps = None;
    let mut absolute_mouse = None;
    let mut monitor_id = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--mode" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--mode requires windowed|borderless".to_owned())?;
                display_mode = Some(match raw.as_str() {
                    "windowed" => LocalStreamDisplayMode::Windowed,
                    "borderless" => LocalStreamDisplayMode::Borderless,
                    _ => {
                        return Err(format!(
                            "invalid --mode '{raw}' (expected windowed|borderless)"
                        ));
                    }
                });
                i += 2;
            }
            "--resolution" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--resolution requires <W>x<H>".to_owned())?;
                let Some((w_s, h_s)) = raw.split_once('x').or_else(|| raw.split_once('X')) else {
                    return Err(format!("invalid --resolution '{raw}' (expected <W>x<H>)"));
                };
                let w: u32 = w_s
                    .parse()
                    .map_err(|_| format!("invalid resolution width '{w_s}'"))?;
                let h: u32 = h_s
                    .parse()
                    .map_err(|_| format!("invalid resolution height '{h_s}'"))?;
                if w == 0 || h == 0 {
                    return Err("--resolution width and height must be > 0".into());
                }
                resolution = Some(format!("{w}x{h}"));
                i += 2;
            }
            "--fps" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--fps requires a positive integer".to_owned())?;
                let val: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid --fps value '{raw}'"))?;
                if val == 0 {
                    return Err("--fps must be > 0".into());
                }
                fps = Some(val);
                i += 2;
            }
            "--bitrate" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--bitrate requires kbps value".to_owned())?;
                let val: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid --bitrate value '{raw}'"))?;
                if val == 0 {
                    return Err("--bitrate must be > 0".into());
                }
                bitrate_kbps = Some(val);
                i += 2;
            }
            "--absolute-mouse" => {
                absolute_mouse = Some(true);
                i += 1;
            }
            "--monitor" => {
                let raw = args
                    .get(i + 1)
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .ok_or_else(|| "--monitor requires a monitor id".to_owned())?;
                monitor_id = Some(raw.clone());
                i += 2;
            }
            other => return Err(format!("unknown flag for stream start: {other}\n{USAGE}")),
        }
    }
    Ok(Command::StreamStart {
        host_id: host_id.clone(),
        display_mode,
        resolution,
        fps,
        bitrate_kbps,
        absolute_mouse,
        monitor_id,
    })
}

fn parse_stream_stop(args: &[String]) -> Result<Command, String> {
    let Some(host_id) = args.first().filter(|s| !s.starts_with('-')) else {
        return Err(format!("ws stream stop requires <host_id>\n{USAGE}"));
    };
    let mut end_remote_session = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--end-remote" => {
                end_remote_session = Some(true);
                i += 1;
            }
            other => return Err(format!("unknown flag for stream stop: {other}\n{USAGE}")),
        }
    }
    Ok(Command::StreamStop {
        host_id: host_id.clone(),
        end_remote_session,
    })
}

// ---- 输出格式化（跨平台纯函数，含单测）----

#[cfg(any(windows, test))]
fn spki_prefix_8bytes(spki: &str) -> &str {
    let end = spki.len().min(16);
    &spki[..end]
}

#[cfg(any(windows, test))]
fn format_hosts_list(res: &LocalHostsListResult) -> String {
    if res.hosts.is_empty() {
        return "No hosts configured.\n".into();
    }
    let mut out = String::new();
    for h in &res.hosts {
        let active = h.active_endpoint_id.as_deref().unwrap_or("-");
        let standby = h.standby_endpoint_id.as_deref().unwrap_or("-");
        let rtt = h
            .rtt_ms
            .map(|v| format!("{v}ms"))
            .unwrap_or_else(|| "-".into());
        let active_egress = h
            .endpoints
            .iter()
            .find(|e| Some(e.id.as_str()) == h.active_endpoint_id.as_deref())
            .and_then(|e| {
                e.runtime_kind
                    .map(|k| format!("{k:?}/{}", e.egress_interface.as_deref().unwrap_or("-")))
            })
            .unwrap_or_else(|| "-".into());
        out.push_str(&format!(
            "{} ({}) os={:?} state={:?} active={} standby={} egress={} rtt={} spki={}\n",
            h.id,
            h.label,
            h.os,
            h.state,
            active,
            standby,
            active_egress,
            rtt,
            spki_prefix_8bytes(&h.pinned_spki_sha256)
        ));
    }
    out
}

#[cfg(any(windows, test))]
fn format_hosts_check(res: &LocalHostsCheckResult) -> (String, bool) {
    if res.results.is_empty() {
        return ("No hosts to check.\n".into(), false);
    }
    let mut out = String::new();
    let mut has_mismatch = false;
    for host in &res.results {
        out.push_str(&format!("host {}:\n", host.host_id));
        for ep in &host.endpoints {
            let status_tag = match ep.status {
                LocalCheckStatus::PinnedKeyMismatch => {
                    has_mismatch = true;
                    "PINNED_KEY_MISMATCH [HIGH-RISK ALERT]"
                }
                LocalCheckStatus::Reachable => "reachable",
                LocalCheckStatus::NotReachableFromHere => "not_reachable_from_here",
                LocalCheckStatus::BlockedByDependency => "blocked_by_dependency",
                LocalCheckStatus::Down => "down",
                LocalCheckStatus::Timeout => "timeout",
                LocalCheckStatus::VersionIncompatible => "version_incompatible",
                LocalCheckStatus::Unknown => "unknown",
            };
            let rtt = ep.rtt_ms.map(|v| format!(" rtt={v}ms")).unwrap_or_default();
            let iface = ep
                .egress_interface
                .as_deref()
                .map(|n| format!(" egress={n}({:?})", ep.runtime_kind))
                .unwrap_or_default();
            let rev = ep
                .peer_api_revision
                .map(|r| format!(" api_rev={r}"))
                .unwrap_or_default();
            let via = ep
                .via_host
                .as_deref()
                .map(|v| format!(" via={v}"))
                .unwrap_or_default();
            let msg = ep
                .message
                .as_deref()
                .map(|m| format!(" msg=\"{m}\""))
                .unwrap_or_default();
            out.push_str(&format!(
                "  - {} ({}): {status_tag}{rtt}{iface}{rev}{via}{msg}\n",
                ep.endpoint_id, ep.addr
            ));
        }
    }
    (out, has_mismatch)
}

#[cfg(any(windows, test))]
fn format_bootstrap_result(res: &LocalHostsBootstrapResult) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "bootstrap status={:?} id={}\n",
        res.status,
        res.bootstrap_id.as_deref().unwrap_or("-")
    ));
    if let Some(ref hid) = res.host_id {
        out.push_str(&format!(
            "host_id={hid} os={:?} spki={}\n",
            res.os,
            res.pinned_spki_sha256
                .as_deref()
                .map(spki_prefix_8bytes)
                .unwrap_or("-")
        ));
    }
    if let Some(ref eps) = res.suggested_endpoints {
        out.push_str("suggested endpoints:\n");
        for e in eps {
            out.push_str(&format!(
                "  - [{}] {} {} kind={:?} via={:?} bind={:?}\n",
                e.priority, e.id, e.addr, e.kind_hint, e.via_host, e.bind_local_ip
            ));
        }
    }
    if let Some(ref listen) = res.suggested_listen {
        out.push_str(&format!("suggested daemon listen: {:?}\n", listen));
    }
    if let Some(ref checks) = res.checks {
        out.push_str("checks:\n");
        for c in checks {
            out.push_str(&format!(
                "  - {} ({}): {:?} rtt={:?}\n",
                c.endpoint_id, c.addr, c.status, c.rtt_ms
            ));
        }
    }
    if let Some(ref todos) = res.onsite_checklist
        && !todos.is_empty()
    {
        out.push_str("onsite checklist:\n");
        for item in todos {
            out.push_str(&format!("  * {item}\n"));
        }
    }
    if let Some(ref steps) = res.steps {
        out.push_str("steps:\n");
        for s in steps {
            out.push_str(&format!("  - {s}\n"));
        }
    }
    out
}

#[cfg(any(windows, test))]
fn format_trust_list(res: &LocalTrustListResult) -> String {
    if res.clients.is_empty() {
        return "No trusted hosts/clients.\n".into();
    }
    let mut out = String::new();
    for c in &res.clients {
        out.push_str(&format!(
            "{} ({}) {}\n",
            spki_prefix_8bytes(&c.spki_sha256),
            c.spki_sha256,
            c.label
        ));
    }
    out
}

/// 一行式剪贴板状态 / 最近元数据输出；绝不打印正文、ticket 或完整 hash。
#[cfg(any(windows, test))]
fn format_clipboard_status(
    res: &ws_proto::local::LocalClipboardStatusResult,
    recent_only: bool,
) -> String {
    use ws_proto::local::LocalClipboardEntryKind;
    let mut out = String::new();
    for item in &res.items {
        if !recent_only {
            out.push_str(&format!(
                "{} enabled={} text={} image={} supported={}\n",
                item.host_id, item.enabled, item.text, item.image, item.supported
            ));
        }
        for entry in &item.recent {
            let kind = match entry.kind {
                LocalClipboardEntryKind::Text => "text",
                LocalClipboardEntryKind::Image => "image",
                LocalClipboardEntryKind::File => "file",
                LocalClipboardEntryKind::Unknown => "other",
            };
            let direction = match entry.direction {
                ws_proto::local::ClipboardDirection::Incoming => "incoming",
                ws_proto::local::ClipboardDirection::Outgoing => "outgoing",
                _ => "unknown",
            };
            out.push_str(&format!(
                "{} {} {} time={} bytes={} hash_prefix={}\n",
                item.host_id,
                kind,
                direction,
                entry.timestamp_ms,
                entry.total_bytes,
                entry.hash_prefix.as_deref().unwrap_or("-")
            ));
        }
    }
    out
}

#[cfg(any(windows, test))]
fn format_stream_pair(res: &LocalStreamPairResult) -> String {
    format!(
        "paired={} host={} endpoint={} client={}\n",
        res.paired, res.host_id, res.endpoint_id, res.client_name
    )
}

#[cfg(any(windows, test))]
fn format_stream_start(res: &LocalStreamStartResult) -> String {
    let pid = res.pid.map(|p| format!(" pid={p}")).unwrap_or_default();
    format!(
        "host={} state={} endpoint={} addr={} mode={}{pid}\n",
        res.host_id,
        res.state.as_str(),
        res.endpoint_id,
        res.addr,
        res.display_mode.as_str()
    )
}

#[cfg(any(windows, test))]
fn format_stream_stop(res: &LocalStreamStopResult) -> String {
    format!(
        "host={} stopped={} remote_ended={}\n",
        res.host_id, res.stopped, res.remote_ended
    )
}

#[cfg(unix)]
mod unix_client {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    use ws_proto::frame::{
        MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header,
    };
    use ws_proto::local::{
        ClientKind, LocalHello, LocalMessage, LocalMethod, LocalRequest, LocalResponse,
        LocalTrustPairCloseParams, LocalTrustPairCloseResult, LocalTrustPairOpenParams,
        LocalTrustPairOpenResult, decode_raw, encode_raw,
    };
    use ws_proto::version::API_REVISION;
    use ws_proto::wire::ids::RequestId;
    use ws_proto::wire::rpc::Delivery;

    fn daemon_uds_path() -> Result<PathBuf, String> {
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| "HOME is missing or not absolute".to_owned())?;
            Ok(home.join("Library/Application Support/WorkstationHub/ws.sock"))
        }
        #[cfg(target_os = "linux")]
        {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| "XDG_RUNTIME_DIR is missing or not absolute".to_owned())?;
            Ok(runtime.join("workstation-hub/ws.sock"))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Err("unsupported Unix platform".to_owned())
        }
    }

    fn read_frame(stream: &mut UnixStream) -> Result<Vec<u8>, String> {
        let mut header = [0u8; 4];
        stream
            .read_exact(&mut header)
            .map_err(|error| format!("read ws-local frame header: {error}"))?;
        let len = parse_frame_header(header, MAX_CONTROL_FRAME_LEN)
            .map_err(|error| format!("invalid ws-local frame header: {error}"))?;
        let mut payload = vec![0u8; len];
        stream
            .read_exact(&mut payload)
            .map_err(|error| format!("read ws-local frame body: {error}"))?;
        Ok(payload)
    }

    fn write_frame(stream: &mut UnixStream, value: &LocalMessage) -> Result<(), String> {
        let frame =
            encode_frame(value).map_err(|error| format!("encode ws-local frame: {error}"))?;
        stream
            .write_all(&frame)
            .map_err(|error| format!("write ws-local frame: {error}"))
    }

    fn call_once(
        method: LocalMethod,
        params: Option<ws_proto::RawCbor>,
    ) -> Result<ws_proto::RawCbor, String> {
        let path = daemon_uds_path()?;
        let mut stream = UnixStream::connect(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "ws-daemon is not running (ws.sock not found: {}). Start ws-daemon on this machine.",
                    path.display()
                )
            } else {
                format!("connect {}: {error}", path.display())
            }
        })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| format!("set ws-local read timeout: {error}"))?;
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| format!("set ws-local write timeout: {error}"))?;
        write_frame(
            &mut stream,
            &LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Cli,
                pid: std::process::id(),
            }),
        )?;
        write_frame(
            &mut stream,
            &LocalMessage::Request(LocalRequest {
                request_id: RequestId::from(rand::random::<[u8; 16]>()),
                delivery: Delivery::AtLeastOnce,
                method,
                params,
            }),
        )?;
        let payload = read_frame(&mut stream)?;
        match decode_payload::<LocalMessage>(&payload)
            .map_err(|error| format!("decode ws-local response: {error}"))?
        {
            LocalMessage::Response(LocalResponse { outcome, .. }) => match outcome {
                Ok(raw) => Ok(raw),
                Err(error) => Err(format!("{}: {}", error.code.as_str(), error.message)),
            },
            _ => Err("unexpected ws-local response type".to_owned()),
        }
    }

    fn format_pair_code(code: &str) -> String {
        if code.len() == 9 && code.as_bytes()[4] == b'-' {
            return code.to_owned();
        }
        let normalized = code.replace('-', "");
        if normalized.len() == 8 && normalized.is_ascii() {
            format!("{}-{}", &normalized[..4], &normalized[4..])
        } else {
            "(invalid)".to_owned()
        }
    }

    pub fn execute(globals: &GlobalOpts, cmd: Command) -> i32 {
        let _ = globals;
        match cmd {
            Command::PairOpen { ttl_s } => {
                let params = encode_raw(&LocalTrustPairOpenParams { ttl_s: Some(ttl_s) })
                    .expect("encode pair open params");
                match call_once(LocalMethod::TrustPairOpen, Some(params)).and_then(|raw| {
                    decode_raw::<LocalTrustPairOpenResult>(&raw)
                        .map_err(|error| format!("invalid pair_open response: {error}"))
                }) {
                    Ok(result) => {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                            .min(u128::from(u64::MAX)) as u64;
                        let remaining = result.expires_at_ms.saturating_sub(now_ms) / 1000 + 1;
                        println!("pair code {}", format_pair_code(&result.code));
                        println!("expires in {remaining}s");
                        0
                    }
                    Err(error) => {
                        eprintln!("ws: pair open failed: {error}");
                        1
                    }
                }
            }
            Command::PairClose => {
                let params =
                    encode_raw(&LocalTrustPairCloseParams {}).expect("encode pair close params");
                match call_once(LocalMethod::TrustPairClose, Some(params)).and_then(|raw| {
                    decode_raw::<LocalTrustPairCloseResult>(&raw)
                        .map_err(|error| format!("invalid pair_close response: {error}"))
                }) {
                    Ok(result) => {
                        println!("closed {}", result.closed);
                        0
                    }
                    Err(error) => {
                        eprintln!("ws: pair close failed: {error}");
                        1
                    }
                }
            }
            _ => {
                eprintln!(
                    "ws: on macOS/Linux only 'ws pair open' and 'ws pair close' use the daemon UDS; use ws-daemon CLI for other commands"
                );
                2
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::format_pair_code;

        #[test]
        fn pair_code_display_is_grouped() {
            assert_eq!(format_pair_code("ABCDEFGH"), "ABCD-EFGH");
            assert_eq!(format_pair_code("ABCD-EFGH"), "ABCD-EFGH");
        }
    }
}

#[cfg(windows)]
mod win_client {
    use super::*;
    use std::io::{self, IsTerminal, Write};
    use ws_agent::win32::ipc::{
        IpcError, VerifiedPipeClient, connect_verified, current_user_sid_string, default_pipe_name,
        test_pipe_name_for_sid,
    };
    use ws_proto::RawCbor;
    use ws_proto::local::{
        ClientKind, LocalCancelBootstrapParams, LocalCancelBootstrapResult,
        LocalClipboardStatusParams, LocalClipboardStatusResult, LocalHello,
        LocalHostKeyConfirmation, LocalHostsBootstrapParams, LocalHostsCheckParams,
        LocalHostsPutParams, LocalHostsPutResult, LocalHostsRemoveParams, LocalHostsRemoveResult,
        LocalMessage, LocalMethod, LocalRequest, LocalResponse, LocalStreamPairParams,
        LocalStreamStartParams, LocalStreamStopParams, LocalTrustRemoveParams,
        LocalTrustRemoveResult, decode_raw, encode_raw,
    };
    use ws_proto::version::API_REVISION;
    use ws_proto::wire::ids::RequestId;
    use ws_proto::wire::rpc::Delivery;

    fn resolve_pipe_and_exe(globals: &GlobalOpts) -> Result<(String, PathBuf), String> {
        let pipe_name = match &globals.pipe_suffix {
            Some(suffix) => {
                let sid = current_user_sid_string()
                    .map_err(|e| format!("failed to query current user SID: {e}"))?;
                test_pipe_name_for_sid(&sid, suffix)
            }
            None => default_pipe_name()
                .map_err(|e| format!("failed to resolve ws-local pipe name: {e}"))?,
        };
        let agent_exe = match &globals.agent_exe {
            Some(p) => p.clone(),
            None => std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("ws-agent.exe")))
                .unwrap_or_else(|| PathBuf::from("ws-agent.exe")),
        };
        Ok((pipe_name, agent_exe))
    }

    fn connect_client(globals: &GlobalOpts) -> Result<VerifiedPipeClient, String> {
        let (pipe_name, agent_exe) = resolve_pipe_and_exe(globals)?;
        let mut client = connect_verified(&pipe_name, &agent_exe).map_err(|err| match err {
            IpcError::Os(ref io_err) if io_err.raw_os_error() == Some(2) => format!(
                "ws-agent is not running (named pipe not found: {pipe_name}). Start ws-agent.exe first."
            ),
            IpcError::ServerImageMismatch { expected, actual } => format!(
                "refusing to connect: pipe server image mismatch (expected {}, actual {})",
                expected.display(),
                actual.display()
            ),
            other => format!("failed to connect to ws-agent ({pipe_name}): {other}"),
        })?;
        client
            .write_local_message(&LocalMessage::LocalHello(LocalHello {
                api_revision: API_REVISION,
                client_kind: ClientKind::Cli,
                pid: std::process::id(),
            }))
            .map_err(|e| format!("failed to send LocalHello: {e}"))?;
        Ok(client)
    }

    fn call_once(
        client: &mut VerifiedPipeClient,
        method: LocalMethod,
        params: Option<RawCbor>,
    ) -> Result<LocalResponse, String> {
        let req = LocalRequest {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery: Delivery::AtLeastOnce,
            method,
            params,
        };
        client
            .write_local_message(&LocalMessage::Request(req))
            .map_err(|e| format!("failed to send ws-local request: {e}"))?;
        match client
            .read_local_message()
            .map_err(|e| format!("failed to read ws-local response: {e}"))?
        {
            LocalMessage::Response(resp) => Ok(resp),
            other => Err(format!("unexpected ws-local frame: {other:?}")),
        }
    }

    fn unwrap_outcome(resp: LocalResponse) -> Result<RawCbor, String> {
        match resp.outcome {
            Ok(raw) => Ok(raw),
            Err(err) => Err(format!("{}: {}", err.code.as_str(), err.message)),
        }
    }

    macro_rules! encode_params {
        ($value:expr) => {
            encode_raw($value).map_err(|e| format!("failed to encode request params: {e}"))
        };
    }

    macro_rules! call_decode {
        ($client:expr, $method:expr, $params:expr, $ty:ty) => {{
            call_once($client, $method, $params)
                .and_then(unwrap_outcome)
                .and_then(|raw| {
                    decode_raw::<$ty>(&raw).map_err(|e| format!("invalid response payload: {e}"))
                })
        }};
    }

    pub fn execute(globals: &GlobalOpts, cmd: Command) -> i32 {
        if matches!(&cmd, Command::PairOpen { .. } | Command::PairClose) {
            eprintln!(
                "ws: pair open/close is local-only; run it on the macOS/Linux server with ws-daemon or ws pair"
            );
            return 1;
        }
        let mut client = match connect_client(globals) {
            Ok(c) => c,
            Err(msg) => {
                eprintln!("ws: {msg}");
                return 1;
            }
        };

        match cmd {
            Command::Help => {
                print!("{USAGE}");
                0
            }
            Command::HostsList => {
                match call_decode!(
                    &mut client,
                    LocalMethod::HostsList,
                    None,
                    LocalHostsListResult
                ) {
                    Ok(res) => {
                        print!("{}", format_hosts_list(&res));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::HostsCheck { host_id } => {
                let res = encode_params!(&LocalHostsCheckParams {
                    host_id,
                    candidate_endpoints: None
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsCheck,
                        Some(raw),
                        LocalHostsCheckResult
                    )
                });
                match res {
                    Ok(res) => {
                        let (text, mismatch) = format_hosts_check(&res);
                        print!("{text}");
                        if mismatch { 3 } else { 0 }
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::HostsPut {
                id,
                endpoints,
                label,
                enabled,
            } => {
                let res = encode_params!(&LocalHostsPutParams {
                    id,
                    endpoints,
                    label,
                    enabled,
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsPut,
                        Some(raw),
                        LocalHostsPutResult
                    )
                });
                match res {
                    Ok(res) => {
                        print!(
                            "{}",
                            format_hosts_list(&LocalHostsListResult {
                                hosts: vec![res.host.clone()]
                            })
                        );
                        let (chk, _) = format_hosts_check(&LocalHostsCheckResult {
                            results: vec![ws_proto::local::LocalHostCheckResult {
                                host_id: res.host.id,
                                endpoints: res.checks,
                            }],
                            candidate_checked: None,
                        });
                        print!("{chk}");
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::HostsRemove {
                id,
                confirm_streaming,
            } => {
                let res = encode_params!(&LocalHostsRemoveParams {
                    id: id.clone(),
                    confirm_streaming,
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsRemove,
                        Some(raw),
                        LocalHostsRemoveResult
                    )
                });
                match res {
                    Ok(res) => {
                        println!("removed={} host={id}", res.removed);
                        if res.removed { 0 } else { 1 }
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::HostsBootstrap {
                ssh_target,
                host_id,
                label,
                dry_run,
                no_sunshine_pair,
                artifact_path,
                confirm_host_key_fp,
            } => {
                let first_params = LocalHostsBootstrapParams {
                    ssh_target: ssh_target.clone(),
                    host_id: host_id.clone(),
                    label: label.clone(),
                    dry_run: Some(dry_run),
                    no_sunshine_pair: Some(no_sunshine_pair),
                    artifact_path: artifact_path.clone(),
                    confirm_host_key: None,
                    progress: None,
                };
                let first_res = match encode_params!(&first_params).and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsBootstrap,
                        Some(raw),
                        LocalHostsBootstrapResult
                    )
                }) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("ws: bootstrap failed: {e}");
                        return 1;
                    }
                };

                if first_res.status != LocalBootstrapStatus::HostKeyConfirmationRequired {
                    print!("{}", format_bootstrap_result(&first_res));
                    return 0;
                }

                let (Some(host), Some(port), Some(key_type), Some(fp), Some(line)) = (
                    first_res.host,
                    first_res.port,
                    first_res.key_type,
                    first_res.sha256_fingerprint,
                    first_res.known_hosts_line,
                ) else {
                    eprintln!("ws: incomplete host key confirmation response from ws-agent");
                    return 1;
                };

                println!("Unknown SSH host key for {host}:{port}");
                println!("  key_type:    {key_type}");
                println!("  fingerprint: {fp}");
                println!(
                    "Verify on the target machine with: ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub"
                );

                let confirmed = if let Some(expected_fp) = confirm_host_key_fp {
                    if expected_fp == fp {
                        true
                    } else {
                        eprintln!(
                            "ws: host key fingerprint mismatch! --confirm-host-key={expected_fp}, scanned={fp}"
                        );
                        return 3;
                    }
                } else if io::stdin().is_terminal() {
                    print!("Type 'yes' to trust and save to known_hosts: ");
                    let _ = io::stdout().flush();
                    let mut answer = String::new();
                    if io::stdin().read_line(&mut answer).is_err() {
                        false
                    } else {
                        answer.trim() == "yes"
                    }
                } else {
                    eprintln!(
                        "ws: non-interactive session; host key NOT written to known_hosts. Re-run with --confirm-host-key {fp}"
                    );
                    return 3;
                };

                if !confirmed {
                    eprintln!(
                        "ws: host key rejected by user; aborted without modifying known_hosts."
                    );
                    return 3;
                }

                let second_params = LocalHostsBootstrapParams {
                    ssh_target,
                    host_id,
                    label,
                    dry_run: Some(dry_run),
                    no_sunshine_pair: Some(no_sunshine_pair),
                    artifact_path,
                    progress: None,
                    confirm_host_key: Some(LocalHostKeyConfirmation {
                        host,
                        port,
                        key_type,
                        sha256_fingerprint: fp,
                        known_hosts_line: line,
                    }),
                };
                match encode_params!(&second_params).and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsBootstrap,
                        Some(raw),
                        LocalHostsBootstrapResult
                    )
                }) {
                    Ok(res) => {
                        print!("{}", format_bootstrap_result(&res));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: bootstrap failed: {e}");
                        1
                    }
                }
            }
            Command::HostsCancelBootstrap { bootstrap_id } => {
                let res = encode_params!(&LocalCancelBootstrapParams {
                    bootstrap_id: Some(bootstrap_id.clone()),
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::HostsCancelBootstrap,
                        Some(raw),
                        LocalCancelBootstrapResult
                    )
                });
                match res {
                    Ok(res) => {
                        println!("cancelled={} bootstrap_id={bootstrap_id}", res.cancelled);
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::TrustList => {
                match call_decode!(
                    &mut client,
                    LocalMethod::TrustList,
                    None,
                    LocalTrustListResult
                ) {
                    Ok(res) => {
                        print!("{}", format_trust_list(&res));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::TrustRemove { spki } => {
                let res = encode_params!(&LocalTrustRemoveParams {
                    spki_sha256: spki.clone(),
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::TrustRemove,
                        Some(raw),
                        LocalTrustRemoveResult
                    )
                });
                match res {
                    Ok(res) => {
                        println!("removed={} spki={}", res.removed, spki_prefix_8bytes(&spki));
                        if res.removed { 0 } else { 1 }
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::ClipboardStatus {
                host_id,
                recent_only,
            } => {
                let res = encode_params!(&LocalClipboardStatusParams {
                    host_id: host_id.clone(),
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::ClipboardStatus,
                        Some(raw),
                        LocalClipboardStatusResult
                    )
                });
                match res {
                    Ok(res) => {
                        print!("{}", format_clipboard_status(&res, recent_only));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::ClipboardSettings(params) => {
                let res = encode_params!(&params).and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::ClipboardSettings,
                        Some(raw),
                        ws_proto::local::LocalClipboardState
                    )
                });
                match res {
                    Ok(state) => {
                        println!(
                            "{} enabled={} text={} image={} auto_fetch_files={} supported={}",
                            state.host_id,
                            state.enabled,
                            state.text,
                            state.image,
                            state.auto_fetch_files.unwrap_or(false),
                            state.supported
                        );
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::ClipboardPull(params) => {
                let res = encode_params!(&params).and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::ClipboardPull,
                        Some(raw),
                        ws_proto::local::LocalClipboardPullResult
                    )
                });
                match res {
                    Ok(result) => {
                        println!("offer={:?} status={:?}", result.offer_id, result.status);
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::ClipboardCancel(params) => {
                let res = encode_params!(&params).and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::ClipboardCancel,
                        Some(raw),
                        ws_proto::local::LocalClipboardCancelResult
                    )
                });
                match res {
                    Ok(res) => {
                        println!("cancelled={}", res.cancelled);
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::Discover { timeout_ms } => {
                let res = encode_params!(&ws_proto::local::LocalDiscoverScanParams { timeout_ms })
                    .and_then(|raw| {
                        call_decode!(
                            &mut client,
                            LocalMethod::DiscoverScan,
                            Some(raw),
                            ws_proto::local::LocalDiscoverResult
                        )
                    });
                match res {
                    Ok(result) => {
                        for item in result.items {
                            let bound = item.bound_host_id.as_deref().unwrap_or("unbound");
                            println!("{} bound={bound}", item.spki_prefix);
                            for addr in item.addrs {
                                println!(
                                    "  {} {:?} {}",
                                    addr.addr,
                                    addr.runtime_kind,
                                    addr.egress_interface.unwrap_or_default()
                                );
                            }
                        }
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::PolicyList => {
                match call_decode!(
                    &mut client,
                    LocalMethod::PolicyList,
                    None,
                    ws_proto::local::LocalPolicyListResult
                ) {
                    Ok(result) => {
                        for rule in result.rules {
                            println!(
                                "{} trigger={} enabled={} actions={}",
                                rule.id,
                                rule.trigger,
                                rule.enabled.unwrap_or(false),
                                rule.actions_count
                            );
                        }
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::PolicyReload => {
                match call_decode!(
                    &mut client,
                    LocalMethod::PolicyReload,
                    None,
                    ws_proto::local::LocalPolicyReloadResult
                ) {
                    Ok(result) => {
                        println!("rules_loaded={}", result.rules_loaded);
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::PolicyDelete { id } => {
                let res =
                    encode_params!(&ws_proto::local::LocalPolicyDeleteParams { id: id.clone() })
                        .and_then(|raw| {
                            call_decode!(
                                &mut client,
                                LocalMethod::PolicyDelete,
                                Some(raw),
                                ws_proto::local::LocalPolicyDeleteResult
                            )
                        });
                match res {
                    Ok(result) => {
                        println!("deleted={} id={id}", result.deleted);
                        if result.deleted { 0 } else { 1 }
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::PairOpen { .. } | Command::PairClose => 1,
            Command::StreamPair { host_id, timeout_s } => {
                let res =
                    encode_params!(&LocalStreamPairParams { host_id, timeout_s }).and_then(|raw| {
                        call_decode!(
                            &mut client,
                            LocalMethod::StreamPair,
                            Some(raw),
                            LocalStreamPairResult
                        )
                    });
                match res {
                    Ok(res) => {
                        print!("{}", format_stream_pair(&res));
                        if res.paired { 0 } else { 1 }
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::StreamStart {
                host_id,
                display_mode,
                resolution,
                fps,
                bitrate_kbps,
                absolute_mouse,
                monitor_id,
            } => {
                let res = encode_params!(&LocalStreamStartParams {
                    host_id,
                    display_mode,
                    resolution,
                    fps,
                    bitrate_kbps,
                    absolute_mouse,
                    monitor_id,
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::StreamStart,
                        Some(raw),
                        LocalStreamStartResult
                    )
                });
                match res {
                    Ok(res) => {
                        print!("{}", format_stream_start(&res));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
            Command::StreamStop {
                host_id,
                end_remote_session,
            } => {
                let res = encode_params!(&LocalStreamStopParams {
                    host_id,
                    end_remote_session,
                })
                .and_then(|raw| {
                    call_decode!(
                        &mut client,
                        LocalMethod::StreamStop,
                        Some(raw),
                        LocalStreamStopResult
                    )
                });
                match res {
                    Ok(res) => {
                        print!("{}", format_stream_stop(&res));
                        0
                    }
                    Err(e) => {
                        eprintln!("ws: {e}");
                        1
                    }
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (globals, cmd) = match parse_cli(&args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    if cmd == Command::Help {
        print!("{USAGE}");
        return;
    }

    #[cfg(windows)]
    {
        std::process::exit(win_client::execute(&globals, cmd));
    }
    #[cfg(not(windows))]
    {
        std::process::exit(unix_client::execute(&globals, cmd));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::local::{
        LocalChannelState, LocalEndpointCheck, LocalEndpointSummary, LocalHostCheckResult,
        LocalHostSummary, LocalOs,
    };

    fn args(slice: &[&str]) -> Vec<String> {
        slice.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_cli_covers_all_r3_subcommands_and_bare_ip_normalization() {
        let (g, c) = parse_cli(&args(&["--pipe-suffix", "s1", "hosts", "list"])).unwrap();
        assert_eq!(g.pipe_suffix.as_deref(), Some("s1"));
        assert_eq!(c, Command::HostsList);

        let (_, c) = parse_cli(&args(&["hosts", "check", "mac-mini-m4"])).unwrap();
        assert_eq!(
            c,
            Command::HostsCheck {
                host_id: Some("mac-mini-m4".into())
            }
        );

        let (_, c) = parse_cli(&args(&[
            "hosts",
            "put",
            "arch-130",
            "--endpoint",
            "1:10.0.0.3,kind=usb4_tb,via=mac-mini-m4,bind=10.0.0.1",
            "--endpoint",
            "2:192.168.100.130:7443,kind=wifi",
            "--label",
            "Arch 130",
            "--enabled",
            "true",
        ]))
        .unwrap();
        match c {
            Command::HostsPut {
                id,
                endpoints,
                label,
                enabled,
            } => {
                assert_eq!(id, "arch-130");
                assert_eq!(label.as_deref(), Some("Arch 130"));
                assert_eq!(enabled, Some(true));
                assert_eq!(endpoints.len(), 2);
                assert_eq!(endpoints[0].addr, "10.0.0.3:7443");
                assert_eq!(endpoints[0].via_host.as_deref(), Some("mac-mini-m4"));
                assert_eq!(endpoints[0].bind_local_ip.as_deref(), Some("10.0.0.1"));
                assert_eq!(endpoints[1].addr, "192.168.100.130:7443");
            }
            other => panic!("unexpected {other:?}"),
        }

        let (_, c) = parse_cli(&args(&[
            "hosts",
            "remove",
            "arch-130",
            "--confirm-streaming",
        ]))
        .unwrap();
        assert_eq!(
            c,
            Command::HostsRemove {
                id: "arch-130".into(),
                confirm_streaming: Some(true),
            }
        );

        let (_, c) = parse_cli(&args(&[
            "hosts",
            "bootstrap",
            "mac",
            "--dry-run",
            "--no-sunshine-pair",
            "--confirm-host-key",
            "SHA256:abc",
        ]))
        .unwrap();
        assert!(matches!(
            c,
            Command::HostsBootstrap {
                dry_run: true,
                no_sunshine_pair: true,
                ..
            }
        ));

        let (_, c) = parse_cli(&args(&["hosts", "cancel-bootstrap", "bs-1"])).unwrap();
        assert_eq!(
            c,
            Command::HostsCancelBootstrap {
                bootstrap_id: "bs-1".into()
            }
        );

        assert_eq!(
            parse_cli(&args(&["trust", "list"])).unwrap().1,
            Command::TrustList
        );
        assert_eq!(
            parse_cli(&args(&["trust", "remove", "abcd"])).unwrap().1,
            Command::TrustRemove {
                spki: "abcd".into()
            }
        );
        assert_eq!(
            parse_cli(&args(&["pair", "open"])).unwrap().1,
            Command::PairOpen { ttl_s: 120 }
        );
        assert_eq!(
            parse_cli(&args(&["pair", "open", "--ttl", "120"]))
                .unwrap()
                .1,
            Command::PairOpen { ttl_s: 120 }
        );
        assert_eq!(
            parse_cli(&args(&["pair", "close"])).unwrap().1,
            Command::PairClose
        );
    }

    #[test]
    fn parse_cli_r6_discover_clipboard_and_policy_commands() {
        assert_eq!(
            parse_cli(&args(&["discover"])).unwrap().1,
            Command::Discover { timeout_ms: None }
        );
        assert_eq!(
            parse_cli(&args(&["discover", "--timeout", "250"]))
                .unwrap()
                .1,
            Command::Discover {
                timeout_ms: Some(250)
            }
        );
        assert!(parse_cli(&args(&["discover", "--timeout", "249"])).is_err());
        assert!(parse_cli(&args(&["discover", "--timeout", "5001"])).is_err());
        let offer = "0123456789abcdef0123456789abcdef";
        assert!(matches!(
            parse_cli(&args(&["clipboard", "pull", "mac", offer]))
                .unwrap()
                .1,
            Command::ClipboardPull(_)
        ));
        assert!(parse_cli(&args(&["clipboard", "pull", "mac", "bad"])).is_err());
        assert!(matches!(
            parse_cli(&args(&["clipboard", "settings", "mac", "--auto-fetch-files", "true"])).unwrap().1,
            Command::ClipboardSettings(params) if params.auto_fetch_files == Some(true)
        ));
        assert_eq!(
            parse_cli(&args(&["policy", "list"])).unwrap().1,
            Command::PolicyList
        );
        assert_eq!(
            parse_cli(&args(&["policy", "reload"])).unwrap().1,
            Command::PolicyReload
        );
        assert_eq!(
            parse_cli(&args(&["policy", "delete", "lid-rule"]))
                .unwrap()
                .1,
            Command::PolicyDelete {
                id: "lid-rule".into()
            }
        );
    }

    #[test]
    fn parse_cli_rejects_option_injection_and_bad_endpoints() {
        assert!(parse_cli(&args(&["hosts", "bootstrap", "-oProxyCommand=calc"])).is_err());
        assert!(
            parse_cli(&args(&[
                "hosts",
                "put",
                "h",
                "--endpoint",
                "1:0.0.0.0:7443"
            ]))
            .is_err()
        );
        assert!(parse_cli(&args(&["hosts", "put", "h", "--endpoint", "1:10.0.0.2:0"])).is_err());
        assert!(
            parse_cli(&args(&[
                "hosts",
                "put",
                "h",
                "--endpoint",
                "1:mac.local:7443"
            ]))
            .is_err()
        );
        assert!(parse_cli(&args(&["pair", "open", "--ttl", "0"])).is_err());
        assert!(parse_cli(&args(&["pair", "open", "--ttl", "9"])).is_err());
        assert!(parse_cli(&args(&["pair", "open", "--ttl", "301"])).is_err());
    }

    #[test]
    fn formatters_highlight_spki_prefix_and_pinned_key_mismatch() {
        let list = format_hosts_list(&LocalHostsListResult {
            hosts: vec![LocalHostSummary {
                id: "mac".into(),
                label: "Mac".into(),
                os: LocalOs::Macos,
                enabled: true,
                pinned_spki_sha256:
                    "0123456789abcdef999999999999999999999999999999999999999999999999".into(),
                ssh_bootstrap_target: "mac".into(),
                state: LocalChannelState::Active,
                endpoints: vec![LocalEndpointSummary {
                    id: "tb".into(),
                    priority: 1,
                    addr: "10.0.0.2:7443".into(),
                    kind_hint: LocalLinkKind::Usb4Tb,
                    runtime_kind: Some(LocalLinkKind::Usb4Tb),
                    egress_interface: Some("以太网 4".into()),
                    via_host: None,
                    bind_local_ip: Some("10.0.0.1".into()),
                    role: None,
                    rtt_ms: Some(1),
                }],
                active_endpoint_id: Some("tb".into()),
                standby_endpoint_id: None,
                rtt_ms: Some(1),
                os_version: None,
                sunshine: None,
                stream: None,
            }],
        });
        assert!(list.contains("spki=0123456789abcdef\n"));

        let (chk, mismatch) = format_hosts_check(&LocalHostsCheckResult {
            results: vec![LocalHostCheckResult {
                host_id: "mac".into(),
                endpoints: vec![LocalEndpointCheck {
                    endpoint_id: "lan".into(),
                    addr: "192.168.100.169:7443".into(),
                    status: LocalCheckStatus::PinnedKeyMismatch,
                    rtt_ms: None,
                    runtime_kind: None,
                    egress_interface: None,
                    peer_api_revision: None,
                    via_host: None,
                    message: Some("SPKI mismatch".into()),
                }],
            }],
            candidate_checked: None,
        });
        assert!(mismatch);
        assert!(chk.contains("PINNED_KEY_MISMATCH"));

        let bs = format_bootstrap_result(&LocalHostsBootstrapResult {
            status: LocalBootstrapStatus::DryRunOk,
            bootstrap_id: Some("bs-test".into()),
            host: None,
            port: None,
            key_type: None,
            sha256_fingerprint: None,
            known_hosts_line: None,
            host_id: Some("mac".into()),
            pinned_spki_sha256: Some(
                "0123456789abcdef999999999999999999999999999999999999999999999999".into(),
            ),
            os: Some(LocalOs::Macos),
            suggested_endpoints: None,
            suggested_listen: Some(vec!["10.0.0.2:7443".into()]),
            checks: None,
            onsite_checklist: Some(vec!["check TCC".into()]),
            steps: Some(vec!["step 0".into()]),
        });
        assert!(bs.contains("status=DryRunOk"));
        assert!(bs.contains("spki=0123456789abcdef"));

        let trust = format_trust_list(&LocalTrustListResult {
            clients: vec![ws_proto::local::LocalTrustClient {
                spki_sha256: "0123456789abcdef999999999999999999999999999999999999999999999999"
                    .into(),
                label: "Mac".into(),
                added_at: "2026-12-02T00:00:00Z".into(),
            }],
        });
        assert!(trust.contains("0123456789abcdef (0123456789abcdef"));
    }

    #[test]
    fn clipboard_parse_status_recent_cancel_positive() {
        let (_, cmd) = parse_cli(&args(&["clipboard", "status"])).expect("status");
        assert_eq!(
            cmd,
            Command::ClipboardStatus {
                host_id: None,
                recent_only: false
            }
        );
        let (_, cmd) = parse_cli(&args(&["clipboard", "recent", "mac1"])).expect("recent");
        assert_eq!(
            cmd,
            Command::ClipboardStatus {
                host_id: Some("mac1".into()),
                recent_only: true
            }
        );
        let (_, cmd) = parse_cli(&args(&["clipboard", "cancel", "mac1"])).expect("cancel");
        assert_eq!(
            cmd,
            Command::ClipboardCancel(ws_proto::local::LocalClipboardCancelParams {
                host_id: "mac1".into()
            })
        );
    }

    #[test]
    fn clipboard_parse_settings_positive() {
        let (_, cmd) = parse_cli(&args(&[
            "clipboard",
            "settings",
            "mac1",
            "--enabled",
            "true",
            "--text",
            "false",
        ]))
        .expect("settings");
        assert_eq!(
            cmd,
            Command::ClipboardSettings(ws_proto::local::LocalClipboardSettingsParams {
                host_id: "mac1".into(),
                enabled: Some(true),
                text: Some(false),
                image: None,
                auto_fetch_files: None,
            })
        );
    }

    #[test]
    fn clipboard_parse_rejects_bad_input() {
        for bad in [
            &["clipboard"][..],
            &["clipboard", "status", "-x"][..],
            &["clipboard", "status", "a", "b"][..],
            &["clipboard", "settings"][..],
            &["clipboard", "settings", "-bad"][..],
            &["clipboard", "settings", "mac1"][..],
            &["clipboard", "settings", "mac1", "--enabled"][..],
            &["clipboard", "settings", "mac1", "--enabled", "yes"][..],
            &[
                "clipboard",
                "settings",
                "mac1",
                "--text",
                "true",
                "--text",
                "false",
            ][..],
            &["clipboard", "settings", "mac1", "--bogus", "true"][..],
            &["clipboard", "cancel"][..],
            &["clipboard", "cancel", "-x"][..],
            &["clipboard", "unknown"][..],
        ] {
            let v: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            assert!(parse_cli(&v).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn clipboard_format_status_and_recent_outputs_metadata_only() {
        let res = ws_proto::local::LocalClipboardStatusResult {
            items: vec![ws_proto::local::LocalClipboardState {
                host_id: "mac1".into(),
                enabled: true,
                text: true,
                image: false,
                supported: true,
                recent: vec![ws_proto::local::LocalClipboardEntry {
                    kind: ws_proto::local::LocalClipboardEntryKind::Text,
                    direction: ws_proto::local::ClipboardDirection::Outgoing,
                    timestamp_ms: 1_700_000_000_000,
                    total_bytes: 42,
                    hash_prefix: Some("deadbeef".into()),
                }],
                auto_fetch_files: None,
                pending_files: None,
            }],
        };
        let status_out = format_clipboard_status(&res, false);
        assert!(status_out.contains("mac1 enabled=true text=true image=false supported=true"));
        assert!(
            status_out
                .contains("mac1 text outgoing time=1700000000000 bytes=42 hash_prefix=deadbeef")
        );
        let recent_out = format_clipboard_status(&res, true);
        assert!(!recent_out.contains("enabled="));
        assert!(
            recent_out
                .contains("mac1 text outgoing time=1700000000000 bytes=42 hash_prefix=deadbeef")
        );
    }

    #[test]
    fn parse_cli_covers_r4_stream_commands_and_formatters() {
        let (_, c) =
            parse_cli(&args(&["stream", "pair", "mac-mini-m4", "--timeout", "20"])).unwrap();
        assert_eq!(
            c,
            Command::StreamPair {
                host_id: "mac-mini-m4".into(),
                timeout_s: Some(20),
            }
        );
        assert!(parse_cli(&args(&["stream", "pair", "mac", "--timeout", "0"])).is_err());
        assert!(parse_cli(&args(&["stream", "pair", "mac", "--timeout", "31"])).is_err());

        let (_, c) = parse_cli(&args(&[
            "stream",
            "start",
            "mac-mini-m4",
            "--mode",
            "borderless",
            "--resolution",
            "2880x1800",
            "--fps",
            "120",
            "--bitrate",
            "80000",
            "--absolute-mouse",
            "--monitor",
            "main-4k",
        ]))
        .unwrap();
        assert_eq!(
            c,
            Command::StreamStart {
                host_id: "mac-mini-m4".into(),
                display_mode: Some(LocalStreamDisplayMode::Borderless),
                resolution: Some("2880x1800".into()),
                fps: Some(120),
                bitrate_kbps: Some(80_000),
                absolute_mouse: Some(true),
                monitor_id: Some("main-4k".into()),
            }
        );
        assert!(parse_cli(&args(&["stream", "start", "mac", "--mode", "fullscreen"])).is_err());
        assert!(parse_cli(&args(&["stream", "start", "mac", "--resolution", "bad"])).is_err());

        let (_, c) = parse_cli(&args(&["stream", "stop", "mac-mini-m4"])).unwrap();
        assert_eq!(
            c,
            Command::StreamStop {
                host_id: "mac-mini-m4".into(),
                end_remote_session: None,
            }
        );
        let (_, c) = parse_cli(&args(&["stream", "stop", "mac-mini-m4", "--end-remote"])).unwrap();
        assert_eq!(
            c,
            Command::StreamStop {
                host_id: "mac-mini-m4".into(),
                end_remote_session: Some(true),
            }
        );

        let pair_out = format_stream_pair(&LocalStreamPairResult {
            paired: true,
            host_id: "mac-mini-m4".into(),
            endpoint_id: "tb".into(),
            client_name: "CKROG14AIR".into(),
        });
        assert!(pair_out.contains("paired=true host=mac-mini-m4 endpoint=tb client=CKROG14AIR"));

        let start_out = format_stream_start(&LocalStreamStartResult {
            host_id: "mac-mini-m4".into(),
            state: ws_proto::local::LocalStreamState::Streaming,
            endpoint_id: "tb".into(),
            addr: "10.0.0.2".into(),
            display_mode: LocalStreamDisplayMode::Windowed,
            pid: Some(4242),
        });
        assert!(
            start_out.contains("state=streaming endpoint=tb addr=10.0.0.2 mode=windowed pid=4242")
        );

        let stop_out = format_stream_stop(&LocalStreamStopResult {
            host_id: "mac-mini-m4".into(),
            stopped: true,
            remote_ended: false,
        });
        assert!(stop_out.contains("host=mac-mini-m4 stopped=true remote_ended=false"));
    }
}
