//! host.info / host.privacy_status 处理器与纯映射。

#[cfg(target_os = "linux")]
use crate::privacy::LinuxPrivacy;
#[cfg(target_os = "macos")]
use crate::privacy::{MacPrivacy, PermissionState};
use crate::sunshine::{Sunshine, SunshineHost};

#[cfg(target_os = "linux")]
use ws_proto::wire::rpc::LinuxPrivacyStatus;
use ws_proto::wire::rpc::{HostInfoResult, HostPrivacyStatusResult, SunshineStatus};
#[cfg(target_os = "macos")]
use ws_proto::wire::rpc::{MacPrivacyStatus, PermissionStatus};

#[cfg(target_os = "macos")]
fn command_output_with_timeout(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Option<String> {
    let output = crate::platform::run_command_with_timeout(program, args, timeout).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(target_os = "macos")]
fn command_output(program: &str, args: &[&str]) -> Option<String> {
    command_output_with_timeout(program, args, crate::platform::PROBE_COMMAND_TIMEOUT)
}

#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let product = command_output("/usr/bin/sw_vers", &["-productVersion"])?;
    let build = command_output("/usr/bin/sw_vers", &["-buildVersion"])?;
    Some(format!("macOS {product} ({build})"))
}

/// 解析 os-release 文本中的 PRETTY_NAME（回退 NAME）。
#[cfg(target_os = "linux")]
pub(crate) fn parse_os_release_name(text: &str) -> Option<String> {
    let mut pretty = None;
    let mut name = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').to_owned();
            match key {
                "PRETTY_NAME" => pretty = Some(value),
                "NAME" => name = Some(value),
                _ => {}
            }
        }
    }
    pretty.or(name).filter(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn os_version() -> Option<String> {
    let release_text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()?;
    let pretty = parse_os_release_name(&release_text)?;
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned());
    Some(format!("{pretty} (kernel {kernel})"))
}

/// host.info 处理器；sunshine 摘要由调用方先取（可能为 None）。
pub fn host_info(sunshine: Option<SunshineStatus>) -> HostInfoResult {
    host_info_from_probe(sunshine, os_version)
}

fn host_info_from_probe(
    sunshine: Option<SunshineStatus>,
    probe_os_version: impl FnOnce() -> Option<String>,
) -> HostInfoResult {
    HostInfoResult {
        os: std::env::consts::OS.to_owned(),
        os_version: probe_os_version().unwrap_or_else(|| "unknown".to_owned()),
        arch: std::env::consts::ARCH.to_owned(),
        hostname: crate::platform::unix_hostname().unwrap_or_else(|| "unknown".to_owned()),
        sunshine,
    }
}

async fn host_info_with(
    sunshine: Option<SunshineStatus>,
    probe_os_version: impl FnOnce() -> Option<String> + Send + 'static,
) -> Result<HostInfoResult, tokio::task::JoinError> {
    tokio::task::spawn_blocking(move || host_info_from_probe(sunshine, probe_os_version)).await
}

/// host.info 异步处理器：把同步系统探针（sw_vers / /etc/os-release）移出 Tokio 工作线程。
pub async fn host_info_async(
    sunshine: Option<SunshineStatus>,
) -> Result<HostInfoResult, tokio::task::JoinError> {
    host_info_with(sunshine, os_version).await
}

#[cfg(target_os = "macos")]
fn permission_out(state: &PermissionState) -> Option<PermissionStatus> {
    match state {
        PermissionState::Granted => Some(PermissionStatus::Granted),
        PermissionState::Denied => Some(PermissionStatus::Denied),
        PermissionState::NotDetermined => Some(PermissionStatus::NotDetermined),
        PermissionState::OnUse => Some(PermissionStatus::OnUse),
        PermissionState::Unknown(_) => None,
    }
}

/// macOS 隐私状态纯映射。
#[cfg(target_os = "macos")]
pub fn mac_privacy_out(privacy: &MacPrivacy) -> MacPrivacyStatus {
    use crate::privacy::PasteboardAccess;
    let clipboard_access_policy = match privacy.pasteboard_access_behavior {
        PasteboardAccess::Default => Some("default".to_owned()),
        PasteboardAccess::Ask => Some("ask".to_owned()),
        PasteboardAccess::AlwaysAllow => Some("always_allow".to_owned()),
        PasteboardAccess::AlwaysDeny => Some("always_deny".to_owned()),
        PasteboardAccess::Unavailable | PasteboardAccess::Unknown(_) => None,
    };
    MacPrivacyStatus {
        sunshine_screen_recording: permission_out(&privacy.sunshine_screen_recording),
        sunshine_accessibility: permission_out(&privacy.sunshine_accessibility),
        sunshine_system_audio: permission_out(&privacy.sunshine_system_audio),
        clipboard_access_policy,
    }
}

#[cfg(target_os = "linux")]
fn gsd_suspend_enabled(gsd: &crate::platform::linux::privacy::GsdPower) -> Option<bool> {
    match (gsd.ac.as_deref(), gsd.battery.as_deref()) {
        (Some(v), _) | (_, Some(v)) if v != "nothing" => Some(true),
        (Some("nothing"), Some("nothing")) => Some(false),
        _ => None,
    }
}

/// Linux 隐私状态纯映射。
#[cfg(target_os = "linux")]
pub fn linux_privacy_out(privacy: &LinuxPrivacy) -> LinuxPrivacyStatus {
    LinuxPrivacyStatus {
        i2c_permission: Some(!privacy.i2c.accessible.is_empty()),
        gsd_power_suspend_user: gsd_suspend_enabled(&privacy.gsd_power_user),
        gsd_power_suspend_gdm: gsd_suspend_enabled(&privacy.gsd_power_gdm),
        gdm_autologin_enabled: privacy
            .gdm_autologin
            .known
            .then_some(privacy.gdm_autologin.enabled),
        sunshine_setcap: privacy
            .sunshine_setcap
            .known
            .then_some(privacy.sunshine_setcap.has_cap_sys_admin),
    }
}

/// host.privacy_status 处理器；绝不失败：API 不可用只让 Sunshine TCC 字段变 None。
pub async fn privacy_status<H: SunshineHost>(s: &Sunshine<H>) -> HostPrivacyStatusResult {
    #[cfg(target_os = "macos")]
    {
        let inner = match s.api_async().await {
            Ok(api) => crate::privacy::mac_privacy(&api).await,
            Err(e) => MacPrivacy {
                sunshine_screen_recording: PermissionState::Unknown(e.to_string()),
                sunshine_accessibility: PermissionState::Unknown(e.to_string()),
                sunshine_system_audio: PermissionState::Unknown(e.to_string()),
                pasteboard_access_behavior:
                    crate::platform::macos::privacy::pasteboard_access_behavior_main().await,
                sunshine_permissions: Vec::new(),
            },
        };
        HostPrivacyStatusResult {
            mac: Some(mac_privacy_out(&inner)),
            linux: None,
            allow_remote_display_sleep: None,
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Linux 字段全部来自平台探针，不依赖 Sunshine API。
        let _ = s;
        linux_privacy_with(|| LinuxPrivacy {
            i2c: crate::platform::linux::privacy::i2c_status(),
            gsd_power_user: crate::platform::linux::privacy::gsd_power_user(),
            gsd_power_gdm: crate::platform::linux::privacy::gsd_power_gdm(),
            gdm_autologin: crate::platform::linux::privacy::gdm_autologin(),
            sunshine_setcap: crate::platform::linux::privacy::sunshine_setcap(),
            sunshine_permissions: Vec::new(),
        })
        .await
    }
}

#[cfg(target_os = "linux")]
async fn linux_privacy_with(
    probe: impl FnOnce() -> LinuxPrivacy + Send + 'static,
) -> HostPrivacyStatusResult {
    let linux = tokio::task::spawn_blocking(move || linux_privacy_out(&probe()))
        .await
        .ok();
    HostPrivacyStatusResult {
        mac: None,
        linux,
        allow_remote_display_sleep: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn os_release_parsing() {
        let arch = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nID=arch\n";
        assert_eq!(parse_os_release_name(arch).as_deref(), Some("Arch Linux"));
        let no_pretty = "NAME=\"Some Distro\"\nID=x\n";
        assert_eq!(
            parse_os_release_name(no_pretty).as_deref(),
            Some("Some Distro")
        );
        let unquoted = "PRETTY_NAME=Plain Text\n";
        assert_eq!(
            parse_os_release_name(unquoted).as_deref(),
            Some("Plain Text")
        );
        assert_eq!(parse_os_release_name("# comment only\n"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_privacy_mapping() {
        use crate::privacy::PasteboardAccess;
        let privacy = MacPrivacy {
            sunshine_screen_recording: PermissionState::Granted,
            sunshine_accessibility: PermissionState::Denied,
            sunshine_system_audio: PermissionState::Unknown("api down".to_owned()),
            pasteboard_access_behavior: PasteboardAccess::AlwaysAllow,
            sunshine_permissions: Vec::new(),
        };
        let out = mac_privacy_out(&privacy);
        assert_eq!(
            out.sunshine_screen_recording,
            Some(PermissionStatus::Granted)
        );
        assert_eq!(out.sunshine_accessibility, Some(PermissionStatus::Denied));
        assert_eq!(out.sunshine_system_audio, None);
        assert_eq!(out.clipboard_access_policy.as_deref(), Some("always_allow"));
        for (behavior, expected) in [
            (PasteboardAccess::Default, Some("default")),
            (PasteboardAccess::Ask, Some("ask")),
            (PasteboardAccess::AlwaysDeny, Some("always_deny")),
            (PasteboardAccess::Unavailable, None),
            (PasteboardAccess::Unknown(42), None),
        ] {
            let p = MacPrivacy {
                pasteboard_access_behavior: behavior,
                ..privacy.clone()
            };
            assert_eq!(
                mac_privacy_out(&p).clipboard_access_policy.as_deref(),
                expected,
                "{behavior:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_privacy_mapping() {
        use crate::platform::linux::privacy::{GdmAutologin, GsdPower, I2cStatus, SetcapStatus};
        let gsd = |ac: Option<&str>, battery: Option<&str>| GsdPower {
            ac: ac.map(str::to_owned),
            battery: battery.map(str::to_owned),
            source: "test".to_owned(),
            note: None,
        };
        let base = LinuxPrivacy {
            i2c: I2cStatus {
                dev_nodes: vec!["/dev/i2c-0".to_owned()],
                accessible: vec!["/dev/i2c-0".to_owned()],
                group_exists: true,
                user_in_group_db: false,
                process_in_group: false,
            },
            gsd_power_user: gsd(Some("nothing"), Some("suspend")),
            gsd_power_gdm: gsd(Some("nothing"), Some("nothing")),
            gdm_autologin: GdmAutologin {
                known: true,
                enabled: true,
                user: Some("chenkun".to_owned()),
                is_current_user: true,
            },
            sunshine_setcap: SetcapStatus {
                known: true,
                present: true,
                permitted: vec!["cap_sys_admin".to_owned()],
                inheritable: Vec::new(),
                effective: false,
                has_cap_sys_admin: true,
            },
            sunshine_permissions: Vec::new(),
        };
        let out = linux_privacy_out(&base);
        assert_eq!(out.i2c_permission, Some(true));
        assert_eq!(out.gsd_power_suspend_user, Some(true));
        assert_eq!(out.gsd_power_suspend_gdm, Some(false));
        assert_eq!(out.gdm_autologin_enabled, Some(true));
        assert_eq!(out.sunshine_setcap, Some(true));

        // ac/battery 都未知 → None；都 nothing → Some(false)。
        let mut unknown = base.clone();
        unknown.gsd_power_user = gsd(None, None);
        assert_eq!(linux_privacy_out(&unknown).gsd_power_suspend_user, None);
        // 无 i2c 访问 → false；明确无 capability 属性（known=true, present=false）→ Some(false)。
        let mut no_cap = base.clone();
        no_cap.i2c.accessible = Vec::new();
        no_cap.sunshine_setcap.present = false;
        no_cap.sunshine_setcap.has_cap_sys_admin = false;
        let out = linux_privacy_out(&no_cap);
        assert_eq!(out.i2c_permission, Some(false));
        assert_eq!(out.sunshine_setcap, Some(false));
        // 读取失败/未知（known=false）→ None。
        let mut setcap_err = no_cap;
        setcap_err.sunshine_setcap.known = false;
        assert_eq!(linux_privacy_out(&setcap_err).sunshine_setcap, None);
    }

    // (review-4 #4) 一项探针超时（None）、另一项为 nothing 时必须省略字段（None），
    // 不得误报为 false；任一已知值启用挂起即报 Some(true)；两项均为 nothing 才报 Some(false)。
    #[cfg(target_os = "linux")]
    #[test]
    fn gsd_suspend_aggregation_handles_partial_unknown() {
        use crate::platform::linux::privacy::GsdPower;
        let gsd = |ac: Option<&str>, battery: Option<&str>| GsdPower {
            ac: ac.map(str::to_owned),
            battery: battery.map(str::to_owned),
            source: "test".to_owned(),
            note: None,
        };
        assert_eq!(gsd_suspend_enabled(&gsd(Some("nothing"), None)), None);
        assert_eq!(gsd_suspend_enabled(&gsd(None, Some("nothing"))), None);
        assert_eq!(gsd_suspend_enabled(&gsd(None, None)), None);
        assert_eq!(gsd_suspend_enabled(&gsd(Some("suspend"), None)), Some(true));
        assert_eq!(gsd_suspend_enabled(&gsd(None, Some("suspend"))), Some(true));
        assert_eq!(
            gsd_suspend_enabled(&gsd(Some("nothing"), Some("suspend"))),
            Some(true)
        );
        assert_eq!(
            gsd_suspend_enabled(&gsd(Some("nothing"), Some("nothing"))),
            Some(false)
        );
    }

    // (review-2 #9) host.info 的同步系统探针必须在 blocking 线程而非 Tokio 工作线程上执行。
    #[tokio::test]
    async fn host_info_runs_probe_off_tokio_worker_thread() {
        let worker_tid = std::thread::current().id();
        let probe_tid = std::sync::Arc::new(std::sync::Mutex::new(None));
        let probe_tid2 = std::sync::Arc::clone(&probe_tid);
        let out = host_info_with(None, move || {
            *probe_tid2.lock().unwrap() = Some(std::thread::current().id());
            Some("test-os".to_owned())
        })
        .await
        .unwrap();
        assert_eq!(out.os_version, "test-os");
        let ran_on = probe_tid.lock().unwrap().expect("probe must run");
        assert_ne!(
            ran_on, worker_tid,
            "host.info probe must run on spawn_blocking, not the Tokio worker thread"
        );
    }

    // (review-2 #9) Linux host.privacy_status 的同步探针必须在 blocking 线程上执行。
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn linux_privacy_status_runs_probe_off_tokio_worker_thread() {
        use crate::platform::linux::privacy::{GdmAutologin, GsdPower, I2cStatus, SetcapStatus};
        let worker_tid = std::thread::current().id();
        let probe_tid = std::sync::Arc::new(std::sync::Mutex::new(None));
        let probe_tid2 = std::sync::Arc::clone(&probe_tid);
        let out = linux_privacy_with(move || {
            *probe_tid2.lock().unwrap() = Some(std::thread::current().id());
            LinuxPrivacy {
                i2c: I2cStatus {
                    dev_nodes: Vec::new(),
                    accessible: Vec::new(),
                    group_exists: false,
                    user_in_group_db: false,
                    process_in_group: false,
                },
                gsd_power_user: GsdPower {
                    ac: Some("nothing".to_owned()),
                    battery: Some("nothing".to_owned()),
                    source: "test".to_owned(),
                    note: None,
                },
                gsd_power_gdm: GsdPower {
                    ac: None,
                    battery: None,
                    source: "test".to_owned(),
                    note: None,
                },
                gdm_autologin: GdmAutologin {
                    known: true,
                    enabled: false,
                    user: None,
                    is_current_user: false,
                },
                sunshine_setcap: SetcapStatus {
                    known: false,
                    present: false,
                    permitted: Vec::new(),
                    inheritable: Vec::new(),
                    effective: false,
                    has_cap_sys_admin: false,
                },
                sunshine_permissions: Vec::new(),
            }
        })
        .await;
        assert!(out.linux.is_some());
        let ran_on = probe_tid.lock().unwrap().expect("probe must run");
        assert_ne!(
            ran_on, worker_tid,
            "linux privacy probe must run on spawn_blocking, not the Tokio worker thread"
        );
    }

    // (review-3 #7) macOS sw_vers 探针超时后返回 None，os_version 回落为 unknown。
    #[cfg(target_os = "macos")]
    #[test]
    fn command_output_timeout_returns_none() {
        let out = command_output_with_timeout(
            "/bin/sleep",
            &["2"],
            std::time::Duration::from_millis(100),
        );
        assert_eq!(out, None);
    }
}
