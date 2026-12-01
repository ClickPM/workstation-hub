//! 内部输出类型。ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。

use ws_proto::wire::ids::EdidHash;

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfoOut {
    pub os: String,
    pub os_version: String,
    pub arch: String,
    pub hostname: String,
    pub sunshine: Option<SunshineStatusOut>,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionStatus {
    Granted,
    Denied,
    NotDetermined,
    OnUse,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacPrivacyOut {
    pub sunshine_screen_recording: Option<PermissionStatus>,
    pub sunshine_accessibility: Option<PermissionStatus>,
    pub sunshine_system_audio: Option<PermissionStatus>,
    pub clipboard_access_policy: Option<String>,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxPrivacyOut {
    pub i2c_permission: Option<bool>,
    pub gsd_power_suspend_user: Option<bool>,
    pub gsd_power_suspend_gdm: Option<bool>,
    pub gdm_autologin_enabled: Option<bool>,
    pub sunshine_setcap: Option<bool>,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivacyStatusOut {
    pub mac: Option<MacPrivacyOut>,
    pub linux: Option<LinuxPrivacyOut>,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayEntry {
    pub edid_hash: Option<EdidHash>,
    pub uuid: Option<String>,
    pub connector: Option<String>,
    pub hpd: bool,
    pub ddc_capable: bool,
    pub is_virtual: bool,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayListOut {
    pub displays: Vec<DisplayEntry>,
}

/// ws-proto 缺口，待 R1 改；见任务卡「需要 R1 改动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SunshineStatusOut {
    pub version: Option<String>,
    pub running: bool,
    pub sessions: u32,
    pub encoder: Option<String>,
    pub capture_backend: Option<ws_proto::wire::rpc::CaptureBackend>,
}
