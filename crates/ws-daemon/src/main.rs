//! macOS / Linux 协作服务端入口。
#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match ws_daemon::cli::parse_args(&args) {
        Ok(cmd) => cmd,
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    };
    let code = match command {
        ws_daemon::cli::Command::Run => ws_daemon::run::run(),
        ws_daemon::cli::Command::IdentityShow => ws_daemon::cli::identity_show(),
        ws_daemon::cli::Command::TrustAddClient { label } => {
            ws_daemon::cli::trust_add_client(&label)
        }
        ws_daemon::cli::Command::TrustList => ws_daemon::cli::trust_list(),
        ws_daemon::cli::Command::TrustRemove { spki } => ws_daemon::cli::trust_remove(&spki),
        ws_daemon::cli::Command::PairOpen { ttl_s } => ws_daemon::cli::pair_open(ttl_s),
        ws_daemon::cli::Command::PairClose => ws_daemon::cli::pair_close(),
        ws_daemon::cli::Command::NetListJson => ws_daemon::cli::net_list_json(),
    };
    std::process::exit(code);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("ws-daemon: unsupported operating system");
    std::process::exit(2);
}
