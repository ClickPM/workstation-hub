//! ws-daemon 开发验收 harness；只做安全的本机 Sunshine 管理操作，不提交 PIN。

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod imp {
    use std::sync::Arc;
    #[cfg(target_os = "macos")]
    use std::time::Duration;
    use std::time::Instant;

    use ws_daemon::platform;
    use ws_daemon::sunshine::{Sunshine, SunshinePaths};

    pub fn sunshine() -> Result<Sunshine<impl ws_daemon::sunshine::SunshineHost>, String> {
        let paths = SunshinePaths::for_current_user().ok_or("HOME / config paths unavailable")?;
        Ok(Sunshine::new(paths, Arc::new(platform::sunshine_host())))
    }

    pub fn print_usage() {
        eprintln!(
            "usage: wsd_dev sunshine <verify-install|enforce|rollback|ensure-creds|restart|status|permissions|pending|clients|unpair <uuid>>\n\
             usage: wsd_dev ddc <list|probe-lib|read <edid_hash> <code>|rewrite-same <edid_hash> <code>>\n\
             usage: wsd_dev privacy\n\
             usage: wsd_dev power state                                                        (Linux, read-only)\n\
             usage: wsd_dev capture-cycle [--width PX] [--height PX] [--hz HZ]                  (macOS)\n\
             usage: wsd_dev config check <path>\n\
             usage: wsd_dev rpc <host-info|net [listen...]|privacy|display-list|read-vcp <edid_hash> <code>|sunshine-status>"
        );
    }

    pub async fn sunshine_command(command: &str) -> Result<(), String> {
        match command {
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
                .map(|out| {
                    println!(
                        "rollback: ok restored={} conflicts={}",
                        out.restored.len(),
                        out.conflicts.len()
                    );
                    if !out.conflicts.is_empty() {
                        println!("conflicts (kept user values): {}", out.conflicts.join(", "));
                    }
                }),
            "ensure-creds" => {
                let s = sunshine()?;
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
                let s = sunshine()?;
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
                let s = sunshine()?;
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
                let s = sunshine()?;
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
                let s = sunshine()?;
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
            "clients" => {
                let s = sunshine()?;
                let api = s.api().map_err(|e| e.to_string())?;
                let clients = api.clients_list().await.map_err(|e| e.to_string())?;
                println!("clients: {}", clients.len());
                for (name, uuid) in &clients {
                    println!("  {} {}", name, uuid.chars().take(8).collect::<String>());
                }
                Ok(())
            }
            _ if command.starts_with("unpair") => {
                Err("use: wsd_dev sunshine unpair <uuid>".to_owned())
            }
            _ => Err("unknown sunshine subcommand".to_owned()),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn parse_code(value: &str) -> Result<u8, String> {
        let hex = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .ok_or_else(|| "VCP code must be hex like 0x10".to_owned())?;
        u8::from_str_radix(hex, 16).map_err(|_| "invalid VCP code".to_owned())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn ddc_backend() -> Box<dyn ws_daemon::display::DdcBackend> {
        #[cfg(target_os = "macos")]
        {
            Box::new(ws_daemon::platform::macos::ddc::MacDdc::new())
        }
        #[cfg(target_os = "linux")]
        {
            Box::new(ws_daemon::platform::linux::ddc::LinuxDdc::new())
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn print_displays() -> Result<(), String> {
        let ddc = ddc_backend();
        let displays = ddc.list().map_err(|e| e.to_string())?;
        for d in &displays {
            println!(
                "{} edid_hash={} uuid={} name={} connector={} hpd={} main={} virtual={} ours={} ddc_capable={} ddc_note={}",
                d.platform_id,
                d.edid_hash.as_deref().unwrap_or("-"),
                d.uuid.as_deref().unwrap_or("-"),
                d.name.as_deref().unwrap_or("-"),
                d.connector.as_deref().unwrap_or("-"),
                d.hpd
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                d.is_main
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                d.is_virtual,
                d.ours,
                d.ddc_capable,
                d.ddc_note.as_deref().unwrap_or("-")
            );
        }
        println!("count: {}", displays.len());
        #[cfg(target_os = "linux")]
        println!(
            "libddcutil_probe_attempted: {}",
            ws_daemon::platform::linux::ddc::LinuxDdc::library_probe_attempted()
        );
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn ddc_command(args: &[String]) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if matches!(args, [_, _, command] if command == "probe-lib") {
            let probe = ws_daemon::platform::linux::ddc::LinuxDdc::probe_library()
                .map_err(|e| e.to_string())?;
            println!("version: {}", probe.version);
            println!("valid_displays: {}", probe.valid_displays);
            return Ok(());
        }

        match args {
            [_, _, command] if command == "list" => print_displays(),
            [_, _, command, hash, code] if command == "read" => {
                let code = parse_code(code)?;
                let value = ddc_backend()
                    .read_vcp(hash, code)
                    .map_err(|e| e.to_string())?;
                println!("vcp: {code:#04x}");
                println!("value: {}", value.value);
                println!("max: {}", value.max);
                if let Some(annotation) = ws_daemon::display::vcp_readback_annotation(code) {
                    println!("readback_annotation: {annotation}");
                }
                Ok(())
            }
            [_, _, command, hash, code] if command == "rewrite-same" => {
                let code = parse_code(code)?;
                if ![0x10, 0x12].contains(&code) {
                    return Err(format!(
                        "rewrite-same refuses VCP {code:#04x}; hard allowlist is 0x10/0x12"
                    ));
                }
                let ddc = ddc_backend();
                let before = ddc.read_vcp(hash, code).map_err(|e| e.to_string())?;
                println!("before: value={} max={}", before.value, before.max);
                ddc.write_vcp(hash, code, before.value)
                    .map_err(|e| e.to_string())?;
                let after = ddc.read_vcp(hash, code).map_err(|e| e.to_string())?;
                println!("after: value={} max={}", after.value, after.max);
                if after != before {
                    return Err("rewrite-same changed the monitor value".to_owned());
                }
                println!("unchanged: true");
                Ok(())
            }
            _ => Err("invalid ddc arguments".to_owned()),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub async fn privacy_command() -> Result<(), String> {
        let s = sunshine()?;
        let api = s.api().map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        {
            let privacy = ws_daemon::privacy::mac_privacy(&api).await;
            println!(
                "sunshine_screen_recording: {:?}",
                privacy.sunshine_screen_recording
            );
            println!(
                "sunshine_accessibility: {:?}",
                privacy.sunshine_accessibility
            );
            println!("sunshine_system_audio: {:?}", privacy.sunshine_system_audio);
            println!(
                "pasteboard_access_behavior: {:?}",
                privacy.pasteboard_access_behavior
            );
            for item in &privacy.sunshine_permissions {
                println!(
                    "sunshine_permission: {} status={} required={} verifiable={}",
                    item.id, item.status, item.required, item.verifiable
                );
            }
        }
        #[cfg(target_os = "linux")]
        {
            let privacy = ws_daemon::privacy::linux_privacy(&api).await;
            println!("i2c_dev_nodes: {}", privacy.i2c.dev_nodes.join(","));
            println!("i2c_accessible: {}", privacy.i2c.accessible.join(","));
            println!("i2c_group_exists: {}", privacy.i2c.group_exists);
            println!("i2c_user_in_group_db: {}", privacy.i2c.user_in_group_db);
            println!("i2c_process_in_group: {}", privacy.i2c.process_in_group);
            println!(
                "gsd_power_user_ac: {}",
                privacy.gsd_power_user.ac.as_deref().unwrap_or("-")
            );
            println!(
                "gsd_power_user_battery: {}",
                privacy.gsd_power_user.battery.as_deref().unwrap_or("-")
            );
            println!("gsd_power_user_source: {}", privacy.gsd_power_user.source);
            println!(
                "gsd_power_user_note: {}",
                privacy.gsd_power_user.note.as_deref().unwrap_or("-")
            );
            println!(
                "gsd_power_gdm_ac: {}",
                privacy.gsd_power_gdm.ac.as_deref().unwrap_or("-")
            );
            println!(
                "gsd_power_gdm_battery: {}",
                privacy.gsd_power_gdm.battery.as_deref().unwrap_or("-")
            );
            println!("gsd_power_gdm_source: {}", privacy.gsd_power_gdm.source);
            println!(
                "gsd_power_gdm_note: {}",
                privacy.gsd_power_gdm.note.as_deref().unwrap_or("-")
            );
            println!("gdm_autologin_enabled: {}", privacy.gdm_autologin.enabled);
            println!(
                "gdm_autologin_user: {}",
                privacy.gdm_autologin.user.as_deref().unwrap_or("-")
            );
            println!(
                "gdm_autologin_is_current_user: {}",
                privacy.gdm_autologin.is_current_user
            );
            println!(
                "sunshine_setcap_present: {}",
                privacy.sunshine_setcap.present
            );
            println!(
                "sunshine_setcap_permitted: {}",
                privacy.sunshine_setcap.permitted.join(",")
            );
            println!(
                "sunshine_setcap_inheritable: {}",
                privacy.sunshine_setcap.inheritable.join(",")
            );
            println!(
                "sunshine_setcap_effective: {}",
                privacy.sunshine_setcap.effective
            );
            println!(
                "sunshine_setcap_has_cap_sys_admin: {}",
                privacy.sunshine_setcap.has_cap_sys_admin
            );
            for item in &privacy.sunshine_permissions {
                println!(
                    "sunshine_permission: {} status={} required={} verifiable={}",
                    item.id, item.status, item.required, item.verifiable
                );
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub async fn power_command(args: &[String]) -> Result<(), String> {
        match args {
            [_, _, command] if command == "state" => {
                let power = ws_daemon::platform::linux::power::MutterPower::session()
                    .await
                    .map_err(|e| e.to_string())?;
                let mode = power.power_save_mode().await.map_err(|e| e.to_string())?;
                println!("power_save_mode: {:?}({})", mode, mode.raw());
                Ok(())
            }
            _ => Err("invalid power arguments".to_owned()),
        }
    }

    #[cfg(target_os = "macos")]
    fn log_identity(s: &Sunshine<impl ws_daemon::sunshine::SunshineHost>) -> String {
        use sha2::{Digest, Sha256};
        let conf =
            ws_daemon::sunshine::conf::SunshineConf::read(&s.paths.conf_file).unwrap_or_default();
        let path = s.paths.log_file(&conf);
        let Ok(text) = std::fs::read_to_string(path) else {
            return "no-log".to_owned();
        };
        let run = ws_daemon::sunshine::log::current_run(&text);
        let digest = Sha256::digest(run.as_bytes());
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(target_os = "macos")]
    fn require(condition: bool, message: &str) -> Result<(), String> {
        condition.then_some(()).ok_or_else(|| message.to_owned())
    }

    #[cfg(target_os = "macos")]
    fn virtual_ui_looks_like() -> Result<String, String> {
        let output = std::process::Command::new("/usr/sbin/system_profiler")
            .arg("SPDisplaysDataType")
            .output()
            .map_err(|e| format!("system_profiler failed to start: {e}"))?;
        if !output.status.success() {
            return Err(format!("system_profiler exited with {}", output.status));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let display_pos = text
            .find("Workstation Hub Virtual")
            .ok_or("system_profiler does not list Workstation Hub Virtual")?;
        for line in text[display_pos..].lines().take(20) {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("UI Looks like:") {
                return Ok(rest.trim().to_owned());
            }
        }
        Err("system_profiler virtual display entry has no UI Looks like line".to_owned())
    }

    #[cfg(target_os = "macos")]
    async fn capture_cycle_inner(
        controller: &ws_daemon::capture::CaptureController<impl ws_daemon::sunshine::SunshineHost>,
        spec: ws_daemon::platform::macos::vdisplay::VirtualDisplaySpec,
    ) -> Result<(), String> {
        use objc2_core_graphics::CGMainDisplayID;
        use ws_daemon::capture::CaptureTarget;
        use ws_daemon::display::DdcBackend;
        use ws_daemon::platform::macos::ddc::MacDdc;
        use ws_daemon::platform::macos::{mainloop, vdisplay};
        use ws_daemon::sunshine::conf::read_output_name;

        let generation_start = *mainloop::display_changes().borrow();
        let identity_start = log_identity(&controller.sunshine);
        let conf_sha_before = sha256_file(&controller.sunshine.paths.conf_file);
        let main_before = CGMainDisplayID();
        println!("generation_start: {generation_start}");
        println!("log_identity_start: {identity_start}");
        println!("conf_sha256_before: {conf_sha_before}");
        println!("main_before: {main_before}");

        let start = Instant::now();
        let state = controller
            .ensure(CaptureTarget::Virtual, spec)
            .await
            .map_err(|e| format!("virtual ensure failed: {e}"))?;
        let virtual_ms = start.elapsed().as_millis();
        let id = state.display_id;
        let uuid = vdisplay::uuid_for_display(id).unwrap_or_default();
        let identity_virtual = log_identity(&controller.sunshine);
        println!("virtual_created_id: {id}");
        println!("virtual_uuid: {uuid}");
        println!("virtual_ensure_ms: {virtual_ms}");
        println!("log_identity_virtual: {identity_virtual}");
        require(id != main_before, "virtual display became main")?;
        require(CGMainDisplayID() == main_before, "main display changed")?;
        require(
            identity_virtual != identity_start,
            "virtual ensure did not restart Sunshine",
        )?;
        require(
            read_output_name(&controller.sunshine.paths).map_err(|e| e.to_string())?
                == Some(id.to_string()),
            "output_name does not equal virtual display id",
        )?;
        let mode_deadline = Instant::now() + Duration::from_secs(2);
        let mut mode =
            vdisplay::display_mode_summary(id).ok_or("virtual display has no current mode")?;
        while (mode.width_px != spec.width_px as usize || mode.height_px != spec.height_px as usize)
            && Instant::now() < mode_deadline
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
            mode =
                vdisplay::display_mode_summary(id).ok_or("virtual display has no current mode")?;
        }
        println!(
            "virtual_mode: {}x{}pt {}x{}px refresh={}",
            mode.width_points, mode.height_points, mode.width_px, mode.height_px, mode.refresh_hz
        );
        match virtual_ui_looks_like() {
            Ok(value) => println!("virtual_system_profiler_ui_looks_like: {value}"),
            Err(e) => println!("virtual_system_profiler_ui_looks_like: unavailable ({e})"),
        }
        require(
            mode.width_px == spec.width_px as usize,
            "virtual mode pixel width mismatch",
        )?;
        require(
            mode.height_px == spec.height_px as usize,
            "virtual mode pixel height mismatch",
        )?;
        require(
            (mode.refresh_hz - f64::from(spec.hz)).abs() < 0.5,
            "virtual mode refresh mismatch",
        )?;
        if spec.hidpi {
            require(
                mode.width_points == spec.width_px as usize / 2
                    && mode.height_points == spec.height_px as usize / 2,
                "virtual HiDPI mode is not half-point Retina",
            )?;
        }
        println!("[assert] virtual created, not main, output_name set, restart confirmed");
        println!("[assert] virtual mode matches requested pixels/refresh");

        let displays = MacDdc::new()
            .list()
            .map_err(|e| format!("ddc list during virtual failed: {e}"))?;
        for d in &displays {
            println!(
                "during_virtual_ddc: {} virtual={} ours={} capable={} note={}",
                d.platform_id,
                d.is_virtual,
                d.ours,
                d.ddc_capable,
                d.ddc_note.as_deref().unwrap_or("-")
            );
        }
        let virtual_entry = displays
            .iter()
            .find(|d| d.ours || d.platform_id == format!("cg:{id}"));
        require(
            virtual_entry.is_some_and(|d| !d.ddc_capable && d.ddc_note.is_some()),
            "virtual display is not marked DDC-incapable with a note",
        )?;
        require(
            displays.iter().any(|d| {
                d.edid_hash
                    .as_deref()
                    .is_some_and(|h| h.starts_with("xmi27a1-"))
                    && d.ddc_capable
            }),
            "XMI display lost DDC capability during virtual display",
        )?;
        println!("[assert] ddc list during virtual display is safe and correct");

        let before_second = log_identity(&controller.sunshine);
        let state2 = controller
            .ensure(CaptureTarget::Virtual, spec)
            .await
            .map_err(|e| format!("second virtual ensure failed: {e}"))?;
        require(
            state2.display_id == id,
            "second virtual returned a different id",
        )?;
        require(
            log_identity(&controller.sunshine) == before_second,
            "second virtual restarted Sunshine",
        )?;
        println!("[assert] second virtual is a no-op with the same id");

        let start = Instant::now();
        controller
            .ensure(CaptureTarget::Physical, spec)
            .await
            .map_err(|e| format!("physical ensure failed: {e}"))?;
        let physical_ms = start.elapsed().as_millis();
        println!("physical_ensure_ms: {physical_ms}");
        println!(
            "log_identity_physical: {}",
            log_identity(&controller.sunshine)
        );
        require(
            !vdisplay::display_is_online(id),
            "virtual display is still online",
        )?;
        require(
            read_output_name(&controller.sunshine.paths)
                .map_err(|e| e.to_string())?
                .is_none(),
            "output_name remains in sunshine.conf",
        )?;
        println!(
            "[assert] physical removed virtual display, cleared output_name, restarted and confirmed main"
        );

        let before_physical_second = log_identity(&controller.sunshine);
        controller
            .ensure(CaptureTarget::Physical, spec)
            .await
            .map_err(|e| format!("second physical ensure failed: {e}"))?;
        require(
            log_identity(&controller.sunshine) == before_physical_second,
            "second physical restarted Sunshine",
        )?;
        println!("[assert] second physical is a no-op");

        let generation_end = *mainloop::display_changes().borrow();
        println!("generation_end: {generation_end}");
        require(
            generation_end > generation_start,
            "display reconfiguration generation did not increase",
        )?;
        let conf_sha_after = sha256_file(&controller.sunshine.paths.conf_file);
        println!("conf_sha256_after: {conf_sha_after}");
        require(
            conf_sha_after == conf_sha_before,
            "sunshine.conf bytes changed across capture cycle",
        )?;
        println!("[assert] generation increased and conf bytes restored");
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn sha256_file(path: &std::path::Path) -> String {
        use sha2::{Digest, Sha256};
        std::fs::read(path)
            .map(|bytes| {
                let digest = Sha256::digest(&bytes);
                digest
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            })
            .unwrap_or_else(|_| "missing".to_owned())
    }

    #[cfg(target_os = "macos")]
    pub async fn capture_cycle_command(args: &[String]) -> Result<(), String> {
        use ws_daemon::capture::{CaptureController, CaptureTarget};
        use ws_daemon::platform::macos::vdisplay::VirtualDisplaySpec;

        let mut spec = VirtualDisplaySpec::default();
        let mut i = 2;
        while i + 1 < args.len() {
            let value = args[i + 1]
                .parse::<u32>()
                .map_err(|_| format!("invalid numeric value for {}", args[i]))?;
            match args[i].as_str() {
                "--width" => spec.width_px = value,
                "--height" => spec.height_px = value,
                "--hz" => spec.hz = value,
                other => return Err(format!("unknown capture-cycle option {other}")),
            }
            i += 2;
        }
        println!(
            "spec: {}x{}@{} HiDPI={}",
            spec.width_px, spec.height_px, spec.hz, spec.hidpi
        );
        let controller = CaptureController::new(Arc::new(sunshine()?));
        let result = capture_cycle_inner(&controller, spec).await;
        if result.is_err() {
            let cleanup = controller.ensure(CaptureTarget::Physical, spec).await;
            println!("cleanup_physical_result: {:?}", cleanup.map(|_| "ok"));
        }
        result
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn config_command(args: &[String]) -> Result<(), String> {
        match args {
            [_, _, command, path] if command == "check" => {
                match ws_daemon::config::load_daemon_config(std::path::Path::new(path)) {
                    Ok(cfg) => {
                        println!("ok: true");
                        println!("listen: {:?}", cfg.network.listen);
                        println!("sunshine_manage: {}", cfg.sunshine.manage);
                        println!(
                            "virtual_display: {:?}",
                            cfg.display
                                .virtual_display
                                .as_ref()
                                .map(|v| (v.width, v.height, v.hz))
                        );
                        println!("clipboard_enabled: {}", cfg.clipboard.enabled);
                        Ok(())
                    }
                    Err(e) => {
                        println!("ok: false");
                        println!("error: {e}");
                        Err(e.to_string())
                    }
                }
            }
            _ => Err("invalid config arguments".to_owned()),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn display_service() -> ws_daemon::rpc::display::DisplayService {
        ws_daemon::rpc::display::DisplayService::new(
            std::sync::Arc::from(ddc_backend()),
            "dev-self",
        )
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub async fn rpc_command(args: &[String]) -> Result<(), String> {
        use ws_proto::wire::ids::EdidHash;
        match args[2].as_str() {
            "host-info" if args.len() == 3 => {
                let s = sunshine()?;
                let sunshine = ws_daemon::rpc::sunshine::sunshine_status(&s).await;
                let out = ws_daemon::rpc::host::host_info(Some(sunshine));
                println!("{out:#?}");
                Ok(())
            }
            "net" => {
                let listen: Result<Vec<std::net::SocketAddr>, _> = args[3..]
                    .iter()
                    .map(|a| a.parse::<std::net::SocketAddr>())
                    .collect();
                let listen = listen.map_err(|e| format!("invalid listen addr: {e}"))?;
                let out = ws_daemon::net::network_interfaces(&listen).map_err(|e| e.to_string())?;
                println!("{out:#?}");
                Ok(())
            }
            "privacy" if args.len() == 3 => {
                let s = sunshine()?;
                let out = ws_daemon::rpc::host::privacy_status(&s).await;
                println!("{out:#?}");
                Ok(())
            }
            "display-list" if args.len() == 3 => {
                let service = display_service();
                let out = tokio::task::spawn_blocking(move || service.list())
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                println!("{out:#?}");
                Ok(())
            }
            "read-vcp" if args.len() == 5 => {
                let code = parse_code(&args[4])?;
                let service = display_service();
                let params = ws_proto::wire::rpc::ReadVcpParams {
                    edid_hash: EdidHash::new(args[3].clone()),
                    code,
                };
                let out = tokio::task::spawn_blocking(move || service.read_vcp(&params))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                println!("{out:#?}");
                Ok(())
            }
            "sunshine-status" if args.len() == 3 => {
                let s = sunshine()?;
                let out = ws_daemon::rpc::sunshine::sunshine_status(&s).await;
                println!("{out:#?}");
                Ok(())
            }
            _ => Err("invalid rpc arguments".to_owned()),
        }
    }

    pub async fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        if args.len() < 2 {
            print_usage();
            return 2;
        }
        let result = match args[1].as_str() {
            "sunshine" if args.len() == 4 && args[2] == "unpair" => {
                (async {
                    let s = sunshine()?;
                    let api = s.api().map_err(|e| e.to_string())?;
                    // unpair 接受前缀：经 clients_list 解析，必须恰好一个匹配，避免打印完整 uuid。
                    let clients = api.clients_list().await.map_err(|e| e.to_string())?;
                    let matches: Vec<_> = clients
                        .iter()
                        .filter(|(_, uuid)| uuid.starts_with(&args[3]))
                        .collect();
                    let uuid = match matches.len() {
                        1 => matches[0].1.clone(),
                        n => {
                            return Err(format!(
                                "unpair prefix matches {n} clients, need exactly 1"
                            ));
                        }
                    };
                    let ok = api.unpair(&uuid).await.map_err(|e| e.to_string())?;
                    println!("unpair status: {ok}");
                    Ok(())
                })
                .await
            }
            "sunshine" if args.len() == 3 => sunshine_command(&args[2]).await,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "ddc" => ddc_command(&args),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "privacy" if args.len() == 2 => privacy_command().await,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "config" => config_command(&args),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "rpc" if args.len() >= 3 => rpc_command(&args).await,
            #[cfg(target_os = "linux")]
            "power" => power_command(&args).await,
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

    #[cfg(target_os = "macos")]
    pub fn run_capture_cycle() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        ws_daemon::platform::macos::mainloop::run_app(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    eprintln!("error: tokio runtime: {e}");
                    return 1;
                }
            };
            match runtime.block_on(capture_cycle_command(&args)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        });
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("capture-cycle") {
        imp::run_capture_cycle();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    std::process::exit(runtime.block_on(imp::run()));
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("wsd_dev: unsupported operating system");
    std::process::exit(2);
}
