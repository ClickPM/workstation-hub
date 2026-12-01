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
    let pasteboard = crate::platform::macos::privacy::pasteboard_access_behavior();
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
