//! Sunshine/macOS 权限状态聚合；只读，绝不请求权限或修改 TCC。

use crate::sunshine::api::SunshinePermission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
    OnUse,
    Unknown(String),
}

#[cfg(target_os = "macos")]
impl PermissionState {
    fn from_sunshine(status: &str) -> Self {
        match status {
            "granted" => Self::Granted,
            "denied" => Self::Denied,
            "not_determined" => Self::NotDetermined,
            "on_use" => Self::OnUse,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

#[cfg(target_os = "macos")]
pub use crate::platform::macos::privacy::PasteboardAccess;

#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteboardAccess {
    Unavailable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MacPrivacy {
    pub sunshine_screen_recording: PermissionState,
    pub sunshine_accessibility: PermissionState,
    pub sunshine_system_audio: PermissionState,
    pub pasteboard_access_behavior: PasteboardAccess,
    pub sunshine_permissions: Vec<SunshinePermission>,
}

#[cfg(target_os = "macos")]
fn permission_for(items: &[SunshinePermission], id: &str) -> PermissionState {
    items
        .iter()
        .find(|item| item.id == id)
        .map(|item| PermissionState::from_sunshine(&item.status))
        .unwrap_or_else(|| PermissionState::Unknown(format!("missing {id}")))
}

/// 从 Sunshine `/api/permissions` 构造状态；API 失败时三项均为 Unknown(reason)。
#[cfg(target_os = "macos")]
pub async fn mac_privacy(api: &crate::sunshine::api::SunshineApi) -> MacPrivacy {
    let pasteboard = crate::platform::macos::privacy::pasteboard_access_behavior_main().await;
    match api.permissions().await {
        Ok(items) => MacPrivacy {
            sunshine_screen_recording: permission_for(&items, "screen_recording"),
            sunshine_accessibility: permission_for(&items, "input"),
            sunshine_system_audio: permission_for(&items, "system_audio"),
            pasteboard_access_behavior: pasteboard,
            sunshine_permissions: items,
        },
        Err(e) => {
            let reason = e.to_string();
            MacPrivacy {
                sunshine_screen_recording: PermissionState::Unknown(reason.clone()),
                sunshine_accessibility: PermissionState::Unknown(reason.clone()),
                sunshine_system_audio: PermissionState::Unknown(reason),
                pasteboard_access_behavior: pasteboard,
                sunshine_permissions: Vec::new(),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use crate::platform::linux::privacy::{GdmAutologin, GsdPower, I2cStatus, SetcapStatus};

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq)]
pub struct LinuxPrivacy {
    pub i2c: I2cStatus,
    pub gsd_power_user: GsdPower,
    pub gsd_power_gdm: GsdPower,
    pub gdm_autologin: GdmAutologin,
    pub sunshine_setcap: SetcapStatus,
    pub sunshine_permissions: Vec<SunshinePermission>,
}

/// Arch/Linux 只读权限与配置状态聚合。
#[cfg(target_os = "linux")]
pub async fn linux_privacy(api: &crate::sunshine::api::SunshineApi) -> LinuxPrivacy {
    let sunshine_permissions = api.permissions().await.unwrap_or_default();
    LinuxPrivacy {
        i2c: crate::platform::linux::privacy::i2c_status(),
        gsd_power_user: crate::platform::linux::privacy::gsd_power_user(),
        gsd_power_gdm: crate::platform::linux::privacy::gsd_power_gdm(),
        gdm_autologin: crate::platform::linux::privacy::gdm_autologin(),
        sunshine_setcap: crate::platform::linux::privacy::sunshine_setcap(),
        sunshine_permissions,
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn status_mapping() {
        assert_eq!(
            PermissionState::from_sunshine("granted"),
            PermissionState::Granted
        );
        assert_eq!(
            PermissionState::from_sunshine("denied"),
            PermissionState::Denied
        );
        assert_eq!(
            PermissionState::from_sunshine("not_determined"),
            PermissionState::NotDetermined
        );
        assert_eq!(
            PermissionState::from_sunshine("on_use"),
            PermissionState::OnUse
        );
        assert!(matches!(
            PermissionState::from_sunshine("x"),
            PermissionState::Unknown(_)
        ));
    }
}
