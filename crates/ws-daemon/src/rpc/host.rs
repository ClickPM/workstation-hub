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
fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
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
    HostInfoResult {
        os: std::env::consts::OS.to_owned(),
        os_version: os_version().unwrap_or_else(|| "unknown".to_owned()),
        arch: std::env::consts::ARCH.to_owned(),
        hostname: crate::platform::unix_hostname().unwrap_or_else(|| "unknown".to_owned()),
        sunshine,
    }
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
    match (&gsd.ac, &gsd.battery) {
        (None, None) => None,
        (ac, battery) => Some(
            [ac.as_deref(), battery.as_deref()]
                .into_iter()
                .flatten()
                .any(|v| v != "nothing"),
        ),
    }
}

/// Linux 隐私状态纯映射。
#[cfg(target_os = "linux")]
pub fn linux_privacy_out(privacy: &LinuxPrivacy) -> LinuxPrivacyStatus {
    LinuxPrivacyStatus {
        i2c_permission: Some(!privacy.i2c.accessible.is_empty()),
        gsd_power_suspend_user: gsd_suspend_enabled(&privacy.gsd_power_user),
        gsd_power_suspend_gdm: gsd_suspend_enabled(&privacy.gsd_power_gdm),
        gdm_autologin_enabled: Some(privacy.gdm_autologin.enabled),
        sunshine_setcap: privacy
            .sunshine_setcap
            .present
            .then_some(privacy.sunshine_setcap.has_cap_sys_admin),
    }
}

/// host.privacy_status 处理器；绝不失败：API 不可用只让 Sunshine TCC 字段变 None。
pub async fn privacy_status<H: SunshineHost>(s: &Sunshine<H>) -> HostPrivacyStatusResult {
    #[cfg(target_os = "macos")]
    {
        let pasteboard = crate::platform::macos::privacy::pasteboard_access_behavior();
        let inner = match s.api() {
            Ok(api) => crate::privacy::mac_privacy(&api).await,
            Err(e) => MacPrivacy {
                sunshine_screen_recording: PermissionState::Unknown(e.to_string()),
                sunshine_accessibility: PermissionState::Unknown(e.to_string()),
                sunshine_system_audio: PermissionState::Unknown(e.to_string()),
                pasteboard_access_behavior: pasteboard,
                sunshine_permissions: Vec::new(),
            },
        };
        HostPrivacyStatusResult {
            mac: Some(mac_privacy_out(&inner)),
            linux: None,
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Linux 字段全部来自平台探针，不依赖 Sunshine API。
        let _ = s;
        let inner = LinuxPrivacy {
            i2c: crate::platform::linux::privacy::i2c_status(),
            gsd_power_user: crate::platform::linux::privacy::gsd_power_user(),
            gsd_power_gdm: crate::platform::linux::privacy::gsd_power_gdm(),
            gdm_autologin: crate::platform::linux::privacy::gdm_autologin(),
            sunshine_setcap: crate::platform::linux::privacy::sunshine_setcap(),
            sunshine_permissions: Vec::new(),
        };
        HostPrivacyStatusResult {
            mac: None,
            linux: Some(linux_privacy_out(&inner)),
        }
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
                enabled: true,
                user: Some("chenkun".to_owned()),
                is_current_user: true,
            },
            sunshine_setcap: SetcapStatus {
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
        // 无 i2c 访问 → false；setcap 缺失 → None。
        let mut no_access = base.clone();
        no_access.i2c.accessible = Vec::new();
        no_access.sunshine_setcap.present = false;
        let out = linux_privacy_out(&no_access);
        assert_eq!(out.i2c_permission, Some(false));
        assert_eq!(out.sunshine_setcap, None);
    }
}
