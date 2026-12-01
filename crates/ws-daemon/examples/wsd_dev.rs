//! ws-daemon 开发验收 harness；只做安全的本机 Sunshine 管理操作，不提交 PIN。

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod imp {
    use std::sync::Arc;
    use std::time::Instant;

    use ws_daemon::platform;
    use ws_daemon::sunshine::{Sunshine, SunshinePaths};

    fn sunshine() -> Result<Sunshine<impl ws_daemon::sunshine::SunshineHost>, String> {
        let paths = SunshinePaths::for_current_user().ok_or("HOME / config paths unavailable")?;
        Ok(Sunshine::new(paths, Arc::new(platform::sunshine_host())))
    }

    fn print_usage() {
        eprintln!(
            "usage: wsd_dev sunshine <verify-install|enforce|rollback|ensure-creds|restart|status|permissions|pending>"
        );
    }

    pub async fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        if args.len() != 3 || args.get(1).map(String::as_str) != Some("sunshine") {
            print_usage();
            return 2;
        }
        let command = args[2].as_str();
        let result = match command {
            "verify-install" => sunshine()
                .and_then(|s| s.verify_install().map_err(|e| e.to_string()))
                .map(|info| {
                    println!("version: {}", info.version);
                    println!("path: {}", info.path.display());
                    println!("provenance: {:?}", info.provenance);
                }),
            "enforce" => sunshine()
                .and_then(|s| s.enforce().map_err(|e| e.to_string()))
                .map(|out| {
                    println!("changed: {:?}", out.changed_keys);
                    println!("created_file: {}", out.created_file);
                }),
            "rollback" => sunshine()
                .and_then(|s| s.rollback().map_err(|e| e.to_string()))
                .map(|()| println!("rollback: ok")),
            "ensure-creds" => {
                let s = match sunshine() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                match s.ensure_admin_credentials().await {
                    Ok(outcome) => {
                        let mode = ws_daemon::fsutil::file_mode(&s.paths.cred_file)
                            .map(|m| format!("{m:o}"))
                            .unwrap_or_else(|_| "unknown".to_owned());
                        println!("rotated: {}", outcome.rotated);
                        println!("cred_file_mode: {mode}");
                        Ok(())
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            "restart" => {
                let s = match sunshine() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                let start = Instant::now();
                match s.restart_and_wait().await {
                    Ok(run) => {
                        println!(
                            "version: {}",
                            ws_daemon::sunshine::log::version(&run).unwrap_or("unknown")
                        );
                        println!("elapsed_ms: {}", start.elapsed().as_millis());
                        Ok(())
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            "status" => {
                let s = match sunshine() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                let status = s.status().await;
                println!(
                    "install: {}",
                    match &status.install {
                        Ok(info) => format!("ok {} ({})", info.version, info.path.display()),
                        Err(e) => format!("error {e}"),
                    }
                );
                println!(
                    "version: {}",
                    status.version.as_deref().unwrap_or("unknown")
                );
                println!("api_ok: {}", status.api_ok);
                println!("conf_enforced: {}", status.conf_enforced);
                println!("live_enforced: {:?}", status.live_enforced);
                println!("output_name: {:?}", status.output_name);
                println!("sessions: {:?}", status.sessions);
                println!("encoders: {:?}", status.encoders);
                println!("capture_backend: {:?}", status.capture_backend);
                Ok(())
            }
            "permissions" => {
                let s = match sunshine() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                match s.api().map_err(|e| e.to_string()) {
                    Ok(api) => match api.permissions().await {
                        Ok(items) => {
                            for p in &items {
                                println!(
                                    "{} status={} required={} verifiable={}",
                                    p.id, p.status, p.required, p.verifiable
                                );
                            }
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    },
                    Err(e) => Err(e),
                }
            }
            "pending" => {
                let s = match sunshine() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                match s.api().map_err(|e| e.to_string()) {
                    Ok(api) => match api.pending_pairings().await {
                        Ok(items) => {
                            for p in &items {
                                println!(
                                    "name={} address={} tag={}",
                                    p.name,
                                    p.address,
                                    p.id.tag()
                                );
                            }
                            println!("count: {}", items.len());
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    },
                    Err(e) => Err(e),
                }
            }
            _ => {
                print_usage();
                return 2;
            }
        };
        if let Err(e) = result {
            eprintln!("error: {e}");
            1
        } else {
            0
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::main]
async fn main() {
    std::process::exit(imp::run().await);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("wsd_dev: unsupported operating system");
    std::process::exit(2);
}
