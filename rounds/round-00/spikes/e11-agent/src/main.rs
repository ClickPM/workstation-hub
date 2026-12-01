mod client;
mod crash;
mod proto;
mod server;
mod state;
mod winpipe;

use anyhow::Result;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = real_main(&args);
    std::process::exit(code);
}

fn real_main(args: &[String]) -> i32 {
    match args.get(1).map(|s| s.as_str()) {
        None => match server::run() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("server error: {e}");
                1
            }
        },
        Some("squat") => match squat() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("squat error: {e}");
                1
            }
        },
        Some("ctl") => match ctl(&args[2..]) {
            Ok(()) => 0,
            Err(e) => {
                println!("ctl-error={e}");
                2
            }
        },
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            64
        }
    }
}

fn parse_ctl_args(args: &[String]) -> (String, u64, Vec<String>) {
    let mut agent_path = String::new();
    let mut stall_ms = 0u64;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--agent-path" => {
                agent_path = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--stall-ms" => {
                stall_ms = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                i += 2;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }
    (agent_path, stall_ms, rest)
}

fn ctl(args: &[String]) -> Result<()> {
    let (agent_path, stall_ms, rest) = parse_ctl_args(args);
    if agent_path.is_empty() {
        anyhow::bail!("--agent-path required");
    }
    let agent_path = std::fs::canonicalize(&agent_path)
        .map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string())
        .unwrap_or(agent_path);
    match rest.first().map(|s| s.as_str()) {
        Some("sub") => {
            let secs = rest
                .iter()
                .position(|s| s == "--secs")
                .and_then(|i| rest.get(i + 1))
                .and_then(|s| s.parse().ok())
                .unwrap_or(10);
            client::cmd_sub(&agent_path, stall_ms, secs)
        }
        Some("tick") => client::cmd_debug(
            &agent_path,
            "debug.tick",
            rest.get(1).and_then(|s| s.parse().ok()),
            stall_ms,
        ),
        Some("burst") => client::cmd_debug(
            &agent_path,
            "debug.burst",
            rest.get(1).and_then(|s| s.parse().ok()),
            stall_ms,
        ),
        Some("panic") => client::cmd_debug(&agent_path, "debug.panic", None, stall_ms),
        Some("state-hash") => client::cmd_debug(&agent_path, "debug.state_hash", None, stall_ms),
        Some("verify") => {
            let _c = client::Cli::connect(&agent_path, 0)?;
            println!("connected+verified");
            Ok(())
        }
        other => anyhow::bail!("unknown ctl command: {other:?}"),
    }
}

/// Hold the pipe name with a permissive DACL so the real agent must refuse.
fn squat() -> Result<()> {
    let sid = winpipe::current_user_sid_string()?;
    let name = winpipe::pipe_name(&sid);
    // permissive: world-accessible DACL
    let (sa, _sd) = winpipe::make_restricted_sa("D:P(A;;GA;;;WD)")?;
    let h = winpipe::create_pipe_instance(&name, &sa, false)?;
    println!("squatter holding {name}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    loop {
        let _ = winpipe::accept_pipe(h);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
