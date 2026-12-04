//! ws-daemon 子命令解析与执行（hand-parsed，不用 clap）。

use std::io::Read;
use std::path::PathBuf;
use ws_proto::frame::decode_payload;

const USAGE: &str = "usage:
  ws-daemon run
  ws-daemon identity show
  ws-daemon trust add-client --label <name>     (spki hex from stdin)
  ws-daemon trust list
  ws-daemon trust remove <spki>
  ws-daemon pair open [--ttl <sec>]
  ws-daemon pair close
  ws-daemon net list --json
";

#[derive(PartialEq, Eq)]
pub enum Command {
    Run,
    IdentityShow,
    TrustAddClient { label: String },
    TrustList,
    TrustRemove { spki: String },
    PairOpen { ttl_s: u32 },
    PairClose,
    NetListJson,
}

pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut rest = args.iter().map(String::as_str).collect::<Vec<_>>();
    let Some(cmd) = rest.first().copied() else {
        return Err(USAGE.to_owned());
    };
    rest.remove(0);
    match cmd {
        "run" if rest.is_empty() => Ok(Command::Run),
        "identity" if rest.first() == Some(&"show") && rest.len() == 1 => Ok(Command::IdentityShow),
        "trust" => parse_trust(&rest),
        "pair" => parse_pair(&rest),
        "net" if rest == ["list", "--json"] => Ok(Command::NetListJson),
        _ => Err(USAGE.to_owned()),
    }
}

fn parse_trust(args: &[&str]) -> Result<Command, String> {
    let mut rest = args.to_vec();
    let Some(sub) = rest.first().copied() else {
        return Err(USAGE.to_owned());
    };
    rest.remove(0);
    match sub {
        "add-client" => {
            let mut label = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--label" if i + 1 < rest.len() => {
                        label = Some(rest[i + 1].to_owned());
                        i += 2;
                    }
                    _ => return Err(USAGE.to_owned()),
                }
            }
            match label {
                Some(label) if !label.trim().is_empty() => Ok(Command::TrustAddClient { label }),
                _ => Err(USAGE.to_owned()),
            }
        }
        "list" if rest.is_empty() => Ok(Command::TrustList),
        "remove" if rest.len() == 1 => Ok(Command::TrustRemove {
            spki: rest[0].to_owned(),
        }),
        _ => Err(USAGE.to_owned()),
    }
}

fn parse_pair(args: &[&str]) -> Result<Command, String> {
    match args {
        ["open"] => Ok(Command::PairOpen { ttl_s: 120 }),
        ["open", "--ttl", ttl] => {
            let ttl_s: u32 = ttl
                .parse()
                .map_err(|_| format!("invalid --ttl value '{ttl}'"))?;
            if !(10..=300).contains(&ttl_s) {
                return Err("--ttl must be in 10..=300".to_owned());
            }
            Ok(Command::PairOpen { ttl_s })
        }
        ["close"] => Ok(Command::PairClose),
        _ => Err(USAGE.to_owned()),
    }
}

fn resolve_paths() -> Result<(PathBuf, PathBuf, Option<PathBuf>), String> {
    let trust = crate::paths::trust_path().ok_or("cannot resolve trust.toml path")?;
    let lock = crate::paths::trust_lock_path().ok_or("cannot resolve trust lock path")?;
    let uds = crate::paths::uds_path();
    Ok((trust, lock, uds))
}

pub fn identity_show() -> i32 {
    let Some(path) = crate::paths::identity_path() else {
        eprintln!("ws-daemon: cannot resolve identity path");
        return 1;
    };
    if let Some(parent) = path.parent() {
        let _ = crate::fsutil::ensure_private_dir(parent);
    }
    match ws_core::identity::Identity::load_or_create(&path) {
        Ok(identity) => {
            println!("spki_sha256 {}", identity.host_id());
            println!("path {}", path.display());
            0
        }
        Err(e) => {
            eprintln!("ws-daemon: identity: {e}");
            1
        }
    }
}

fn read_stdin_spki() -> Result<String, String> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("read stdin: {e}"))?;
    buf.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "no spki hex on stdin".to_owned())
}

enum TrustRoute {
    /// 拿到锁：daemon 未运行，直接文件操作。
    File(crate::trust::TrustLock),
    /// 锁被持有：走 UDS。
    Uds(PathBuf),
}

fn route() -> Result<TrustRoute, String> {
    let (_trust, lock_path, uds) = resolve_paths()?;
    if let Some(parent) = lock_path.parent() {
        let _ = crate::fsutil::ensure_private_dir(parent);
    }
    match crate::trust::TrustLock::try_lock(&lock_path) {
        Ok(lock) => Ok(TrustRoute::File(lock)),
        Err(crate::trust::LockError::WouldBlock) => {
            let uds = uds.ok_or("daemon is running but no UDS path is available")?;
            Ok(TrustRoute::Uds(uds))
        }
        Err(e) => Err(format!("trust lock: {e}")),
    }
}

async fn uds_call(
    path: &std::path::Path,
    method: ws_proto::local::LocalMethod,
    params: Option<ws_proto::RawCbor>,
) -> Result<ws_proto::RawCbor, String> {
    let request = ws_proto::local::LocalRequest {
        request_id: ws_proto::wire::ids::RequestId::from(rand::random::<[u8; 16]>()),
        delivery: ws_proto::wire::rpc::Delivery::AtLeastOnce,
        method,
        params,
    };
    let response = crate::local::call_once(path, &request).await?;
    match response.outcome {
        Ok(raw) => Ok(raw),
        Err(e) => Err(format!("{}: {}", e.code.as_str(), e.message)),
    }
}

fn encode_spki_label(spki: &str, label: &str) -> ws_proto::RawCbor {
    crate::local::encode_text_map(&[("spki_sha256", spki), ("label", label)])
}

fn encode_spki(spki: &str) -> ws_proto::RawCbor {
    crate::local::encode_text_map(&[("spki_sha256", spki)])
}

fn run_uds<Fut>(f: impl FnOnce() -> Fut) -> i32
where
    Fut: std::future::Future<Output = i32>,
{
    // trust/identity 子命令不启动 AppKit；用 current_thread runtime 就够。
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("ws-daemon: runtime: {e}");
            return 1;
        }
    };
    runtime.block_on(f())
}

pub fn trust_add_client(label: &str) -> i32 {
    let spki = match read_stdin_spki() {
        Ok(s) => crate::trust::normalize_spki(&s),
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 2;
        }
    };
    if spki.parse::<ws_core::HostId>().is_err() {
        eprintln!("ws-daemon: invalid spki_sha256 (need 64 hex chars)");
        return 2;
    }
    let route = match route() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 1;
        }
    };
    match route {
        TrustRoute::File(_lock) => {
            let (trust_path, _, _) = resolve_paths().expect("paths");
            let mut store = match crate::trust::TrustStore::load(&trust_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    return 1;
                }
            };
            match store.add_client(&spki, label) {
                Ok(created) => {
                    println!("created {created}");
                    0
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }
        TrustRoute::Uds(path) => run_uds(|| async move {
            match uds_call(
                &path,
                ws_proto::local::LocalMethod::TrustAddClient,
                Some(encode_spki_label(&spki, label)),
            )
            .await
            {
                Ok(raw) => {
                    println!("created {}", decode_bool_field(&raw, "created"));
                    0
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }),
    }
}

pub fn trust_list() -> i32 {
    let route = match route() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 1;
        }
    };
    match route {
        TrustRoute::File(_lock) => {
            let (trust_path, _, _) = resolve_paths().expect("paths");
            match crate::trust::TrustStore::load(&trust_path) {
                Ok(store) => {
                    for c in store.list() {
                        println!("{} {} {}", c.spki_sha256, c.added_at, c.label);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }
        TrustRoute::Uds(path) => run_uds(|| async move {
            match uds_call(&path, ws_proto::local::LocalMethod::TrustList, None).await {
                Ok(raw) => {
                    print_client_list(&raw);
                    0
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }),
    }
}

fn print_client_list(raw: &ws_proto::RawCbor) {
    let mut d = minicbor::Decoder::new(raw.as_bytes());
    let Ok(Some(len)) = d.map() else {
        return;
    };
    for _ in 0..len {
        let Ok(key) = d.str() else {
            return;
        };
        if key != "clients" {
            let _ = d.skip();
            continue;
        }
        let Ok(Some(count)) = d.array() else {
            return;
        };
        for _ in 0..count {
            let Ok(Some(fields)) = d.map() else {
                return;
            };
            let mut spki = String::new();
            let mut label = String::new();
            let mut added = String::new();
            for _ in 0..fields {
                let Ok(fkey) = d.str() else {
                    break;
                };
                match fkey {
                    "spki_sha256" => spki = d.str().unwrap_or("").to_owned(),
                    "label" => label = d.str().unwrap_or("").to_owned(),
                    "added_at" => added = d.str().unwrap_or("").to_owned(),
                    _ => {
                        let _ = d.skip();
                    }
                }
            }
            println!("{spki} {added} {label}");
        }
    }
}

pub fn trust_remove(spki: &str) -> i32 {
    let spki = crate::trust::normalize_spki(spki);
    let route = match route() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ws-daemon: {e}");
            return 1;
        }
    };
    match route {
        TrustRoute::File(_lock) => {
            let (trust_path, _, _) = resolve_paths().expect("paths");
            let mut store = match crate::trust::TrustStore::load(&trust_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    return 1;
                }
            };
            match store.remove(&spki) {
                Ok(true) => {
                    println!("removed true");
                    0
                }
                Ok(false) => {
                    eprintln!("ws-daemon: no such client");
                    1
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }
        TrustRoute::Uds(path) => run_uds(|| async move {
            match uds_call(
                &path,
                ws_proto::local::LocalMethod::TrustRemove,
                Some(encode_spki(&spki)),
            )
            .await
            {
                Ok(raw) => {
                    let removed = decode_removed(&raw);
                    if removed {
                        println!("removed true");
                        0
                    } else {
                        eprintln!("ws-daemon: no such client");
                        1
                    }
                }
                Err(e) => {
                    eprintln!("ws-daemon: {e}");
                    1
                }
            }
        }),
    }
}

fn format_pair_code(code: &str) -> String {
    if code.len() == 8 && code.is_ascii() {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_owned()
    }
}

pub fn pair_open(ttl_s: u32) -> i32 {
    let Some(path) = crate::paths::uds_path() else {
        eprintln!("ws-daemon: cannot resolve ws.sock path");
        return 1;
    };
    run_uds(|| async move {
        let params =
            crate::local::encode_typed_payload(&ws_proto::local::LocalTrustPairOpenParams {
                ttl_s: Some(ttl_s),
            });
        match uds_call(
            &path,
            ws_proto::local::LocalMethod::TrustPairOpen,
            Some(params),
        )
        .await
        {
            Ok(raw) => {
                let result = match decode_payload::<ws_proto::local::LocalTrustPairOpenResult>(
                    raw.as_bytes(),
                ) {
                    Ok(result) => result,
                    Err(_) => {
                        eprintln!("ws-daemon: invalid pair_open response");
                        return 1;
                    }
                };
                println!("pair code {}", format_pair_code(&result.code));
                println!("expires in {}s", result.ttl_s);
                0
            }
            Err(e) => {
                eprintln!("ws-daemon: pair open failed: {e}");
                eprintln!("ws-daemon: is the daemon running on this machine?");
                1
            }
        }
    })
}

pub fn pair_close() -> i32 {
    let Some(path) = crate::paths::uds_path() else {
        eprintln!("ws-daemon: cannot resolve ws.sock path");
        return 1;
    };
    run_uds(|| async move {
        let params =
            crate::local::encode_typed_payload(&ws_proto::local::LocalTrustPairCloseParams {});
        match uds_call(
            &path,
            ws_proto::local::LocalMethod::TrustPairClose,
            Some(params),
        )
        .await
        {
            Ok(raw) => {
                match decode_payload::<ws_proto::local::LocalTrustPairCloseResult>(raw.as_bytes()) {
                    Ok(result) => {
                        println!("closed {}", result.closed);
                        0
                    }
                    Err(_) => {
                        eprintln!("ws-daemon: invalid pair_close response");
                        1
                    }
                }
            }
            Err(e) => {
                eprintln!("ws-daemon: pair close failed: {e}");
                eprintln!("ws-daemon: is the daemon running on this machine?");
                1
            }
        }
    })
}

fn decode_bool_field(raw: &ws_proto::RawCbor, field: &str) -> bool {
    let mut d = minicbor::Decoder::new(raw.as_bytes());
    let Ok(Some(len)) = d.map() else {
        return false;
    };
    for _ in 0..len {
        let Ok(key) = d.str() else {
            return false;
        };
        if key == field {
            return d.bool().unwrap_or(false);
        }
        let _ = d.skip();
    }
    false
}

fn decode_removed(raw: &ws_proto::RawCbor) -> bool {
    let mut d = minicbor::Decoder::new(raw.as_bytes());
    let Ok(Some(len)) = d.map() else {
        return false;
    };
    for _ in 0..len {
        let Ok(key) = d.str() else {
            return false;
        };
        if key == "removed" {
            return d.bool().unwrap_or(false);
        }
        let _ = d.skip();
    }
    false
}

#[derive(serde::Serialize)]
struct JsonNetList<'a> {
    interfaces: Vec<JsonInterface<'a>>,
}

#[derive(serde::Serialize)]
struct JsonInterface<'a> {
    name: &'a str,
    kind: &'a str,
    addrs: &'a [String],
    bridge_members: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    listening: Option<bool>,
}

pub fn format_net_list_json(
    result: &ws_proto::wire::rpc::HostNetworkInterfacesResult,
) -> Result<String, serde_json::Error> {
    let payload = JsonNetList {
        interfaces: result
            .interfaces
            .iter()
            .map(|iface| JsonInterface {
                name: &iface.name,
                kind: iface.kind.as_str(),
                addrs: &iface.addrs,
                bridge_members: &iface.bridge_members,
                listening: iface.listening,
            })
            .collect(),
    };
    serde_json::to_string(&payload)
}

pub fn net_list_json() -> i32 {
    let listen = crate::config::daemon_config_path()
        .and_then(|p| crate::config::load_daemon_config(&p).ok())
        .map(|cfg| cfg.network.listen)
        .unwrap_or_default();
    match crate::net::network_interfaces(&listen) {
        Ok(result) => match format_net_list_json(&result) {
            Ok(json) => {
                println!("{json}");
                0
            }
            Err(e) => {
                eprintln!("ws-daemon: net list serialize: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("ws-daemon: net list: {}", e.message);
            1
        }
    }
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Command::Run => write!(f, "Run"),
            Command::IdentityShow => write!(f, "IdentityShow"),
            Command::TrustAddClient { label } => write!(f, "TrustAddClient({label})"),
            Command::TrustList => write!(f, "TrustList"),
            Command::TrustRemove { spki } => write!(f, "TrustRemove({spki})"),
            Command::PairOpen { ttl_s } => write!(f, "PairOpen({ttl_s})"),
            Command::PairClose => write!(f, "PairClose"),
            Command::NetListJson => write!(f, "NetListJson"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn parse_run() {
        assert!(matches!(parse_args(&args(&["run"])), Ok(Command::Run)));
        assert!(parse_args(&args(&["run", "extra"])).is_err());
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["bogus"])).is_err());
    }

    #[test]
    fn parse_identity() {
        assert!(matches!(
            parse_args(&args(&["identity", "show"])),
            Ok(Command::IdentityShow)
        ));
        assert!(parse_args(&args(&["identity"])).is_err());
    }

    #[test]
    fn parse_trust() {
        match parse_args(&args(&["trust", "add-client", "--label", "nodev"])) {
            Ok(Command::TrustAddClient { label }) => assert_eq!(label, "nodev"),
            other => panic!("bad parse: {other:?}"),
        }
        assert!(parse_args(&args(&["trust", "add-client"])).is_err());
        assert!(parse_args(&args(&["trust", "add-client", "--label", "  "])).is_err());
        assert!(matches!(
            parse_args(&args(&["trust", "list"])),
            Ok(Command::TrustList)
        ));
        match parse_args(&args(&["trust", "remove", "abcdef"])) {
            Ok(Command::TrustRemove { spki }) => assert_eq!(spki, "abcdef"),
            other => panic!("bad parse: {other:?}"),
        }
        assert!(parse_args(&args(&["trust", "remove"])).is_err());
    }

    #[test]
    fn parse_pair_commands() {
        assert_eq!(
            parse_args(&args(&["pair", "open"])).unwrap(),
            Command::PairOpen { ttl_s: 120 }
        );
        assert_eq!(
            parse_args(&args(&["pair", "open", "--ttl", "300"])).unwrap(),
            Command::PairOpen { ttl_s: 300 }
        );
        assert!(parse_args(&args(&["pair", "open", "--ttl", "9"])).is_err());
        assert!(parse_args(&args(&["pair", "open", "--ttl", "301"])).is_err());
        assert_eq!(
            parse_args(&args(&["pair", "close"])).unwrap(),
            Command::PairClose
        );
    }

    #[test]
    fn parse_net_list_json() {
        assert!(matches!(
            parse_args(&args(&["net", "list", "--json"])),
            Ok(Command::NetListJson)
        ));
        assert!(parse_args(&args(&["net"])).is_err());
        assert!(parse_args(&args(&["net", "list"])).is_err());
        assert!(parse_args(&args(&["net", "list", "--json", "extra"])).is_err());
        assert!(parse_args(&args(&["net", "show", "--json"])).is_err());
    }

    #[test]
    fn net_list_json_output_shape() {
        use std::net::{IpAddr, Ipv4Addr};
        use ws_proto::wire::rpc::InterfaceKind;
        let raw = vec![
            crate::net::RawInterface {
                name: "bridge0".into(),
                kind: InterfaceKind::Bridge,
                addrs: vec![(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 24)],
                bridge_members: vec!["en7".into(), "en0".into()],
                loopback: false,
            },
            crate::net::RawInterface {
                name: "en7".into(),
                kind: InterfaceKind::UsbEthernet,
                addrs: vec![],
                bridge_members: vec![],
                loopback: false,
            },
        ];
        let listen = vec!["10.0.0.2:7443".parse().unwrap()];
        let built = crate::net::build_network_interfaces(raw, &listen);
        let json = format_net_list_json(&built).expect("serialize");
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        let arr = parsed["interfaces"].as_array().expect("interfaces array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "bridge0");
        assert_eq!(arr[0]["kind"], "bridge");
        assert_eq!(arr[0]["addrs"], serde_json::json!(["10.0.0.2/24"]));
        assert_eq!(arr[0]["bridge_members"], serde_json::json!(["en0", "en7"]));
        assert_eq!(arr[0]["listening"], true);
        assert_eq!(arr[1]["name"], "en7");
        assert_eq!(arr[1]["kind"], "usb_ethernet");
        assert_eq!(arr[1]["listening"], false);
    }
}
