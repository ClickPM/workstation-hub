//! 内部 RPC 类型 → 线协议类型的映射。
//! 内部类型（rpc/types.rs）在 R1 落地 gap 项前保持原样；每条有损规则注明 R1 gap 编号。

use crate::rpc::types::{
    DisplayEntry, HostInfoOut, LinuxPrivacyOut, MacPrivacyOut, PermissionStatus, PrivacyStatusOut,
    SunshineStatusOut,
};
use ws_proto::wire::rpc::{
    ArchPrivacyStatus, DisplayInfo, HostInfoResult, HostPrivacyStatusResult, MacPrivacyStatus,
    SunshineStatus,
};

pub fn host_info_wire(out: HostInfoOut) -> HostInfoResult {
    HostInfoResult {
        os: out.os,
        os_version: out.os_version,
        arch: out.arch,
        hostname: out.hostname,
        // R1 gap #8：version/encoder/capture_backend 任一未知则 sunshine 整体省略。
        sunshine: out.sunshine.and_then(sunshine_status_wire),
    }
}

pub fn sunshine_status_wire(out: SunshineStatusOut) -> Option<SunshineStatus> {
    Some(SunshineStatus {
        version: out.version?,
        running: out.running,
        sessions: out.sessions,
        encoder: out.encoder?,
        capture_backend: out.capture_backend?,
    })
}

pub fn privacy_status_wire(out: PrivacyStatusOut) -> HostPrivacyStatusResult {
    HostPrivacyStatusResult {
        mac: out.mac.map(mac_privacy_wire),
        linux: out.linux.map(linux_privacy_wire),
    }
}

fn permission_wire(status: Option<PermissionStatus>) -> Option<bool> {
    // R1 gap #3：OnUse 无法在线协议布尔中表达，映射为 None。
    match status? {
        PermissionStatus::Granted => Some(true),
        PermissionStatus::Denied | PermissionStatus::NotDetermined => Some(false),
        PermissionStatus::OnUse => None,
    }
}

fn mac_privacy_wire(out: MacPrivacyOut) -> MacPrivacyStatus {
    MacPrivacyStatus {
        sunshine_screen_recording: permission_wire(out.sunshine_screen_recording),
        sunshine_accessibility: permission_wire(out.sunshine_accessibility),
        sunshine_system_audio: permission_wire(out.sunshine_system_audio),
        clipboard_access_policy: out.clipboard_access_policy,
    }
}

fn linux_privacy_wire(out: LinuxPrivacyOut) -> ArchPrivacyStatus {
    // R1 gap #4：user/gdm 两个来源线协议只有一个字段；任一启用即 true，都为 None 才 None。
    let gsd = match (out.gsd_power_suspend_user, out.gsd_power_suspend_gdm) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(false) || b.unwrap_or(false)),
    };
    ArchPrivacyStatus {
        i2c_permission: out.i2c_permission,
        gsd_power_suspend_enabled: gsd,
        gdm_autologin_enabled: out.gdm_autologin_enabled,
        sunshine_setcap: out.sunshine_setcap,
    }
}

pub fn display_entry_wire(entry: &DisplayEntry) -> Option<DisplayInfo> {
    // R1 gap #5：无 edid_hash 的项（本项目的虚拟屏）整条丢弃；uuid/connector None → ""。
    Some(DisplayInfo {
        edid_hash: entry.edid_hash.clone()?,
        uuid: entry.uuid.clone().unwrap_or_default(),
        connector: entry.connector.clone().unwrap_or_default(),
        hpd: entry.hpd,
        ddc_capable: entry.ddc_capable,
        is_virtual: entry.is_virtual,
    })
}

pub fn display_list_wire(entries: &[DisplayEntry]) -> Vec<DisplayInfo> {
    entries.iter().filter_map(display_entry_wire).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::wire::rpc::CaptureBackend;

    #[test]
    fn sunshine_incomplete_dropped() {
        let out = SunshineStatusOut {
            version: None,
            running: true,
            sessions: 0,
            encoder: Some("x".into()),
            capture_backend: Some(CaptureBackend::Sck),
        };
        assert!(sunshine_status_wire(out.clone()).is_none());
        let info = HostInfoOut {
            os: "macos".into(),
            os_version: "x".into(),
            arch: "aarch64".into(),
            hostname: "h".into(),
            sunshine: Some(out),
        };
        assert!(host_info_wire(info).sunshine.is_none());
    }

    #[test]
    fn permission_on_use_is_none() {
        assert_eq!(permission_wire(Some(PermissionStatus::OnUse)), None);
        assert_eq!(permission_wire(Some(PermissionStatus::Granted)), Some(true));
        assert_eq!(permission_wire(Some(PermissionStatus::Denied)), Some(false));
        assert_eq!(
            permission_wire(Some(PermissionStatus::NotDetermined)),
            Some(false)
        );
    }

    #[test]
    fn linux_gsd_or_rule() {
        let out = LinuxPrivacyOut {
            i2c_permission: Some(true),
            gsd_power_suspend_user: None,
            gsd_power_suspend_gdm: Some(true),
            gdm_autologin_enabled: None,
            sunshine_setcap: None,
        };
        let wire = linux_privacy_wire(out);
        assert_eq!(wire.gsd_power_suspend_enabled, Some(true));
        let out = LinuxPrivacyOut {
            i2c_permission: None,
            gsd_power_suspend_user: None,
            gsd_power_suspend_gdm: None,
            gdm_autologin_enabled: None,
            sunshine_setcap: None,
        };
        assert_eq!(linux_privacy_wire(out).gsd_power_suspend_enabled, None);
    }

    #[test]
    fn display_entry_rules() {
        use ws_proto::wire::ids::EdidHash;
        let no_hash = DisplayEntry {
            edid_hash: None,
            uuid: Some("u".into()),
            connector: None,
            hpd: true,
            ddc_capable: false,
            is_virtual: true,
        };
        assert!(display_entry_wire(&no_hash).is_none());
        let entry = DisplayEntry {
            edid_hash: Some(EdidHash::new("xmi27a1-9a5e19b758511d6b")),
            uuid: None,
            connector: None,
            hpd: true,
            ddc_capable: true,
            is_virtual: false,
        };
        let wire = display_entry_wire(&entry).unwrap();
        assert_eq!(wire.uuid, "");
        assert_eq!(wire.connector, "");
    }
}
