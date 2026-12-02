//! Linux permission/configuration status probes. Everything here is read-only.

use std::ffi::CString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I2cStatus {
    pub dev_nodes: Vec<String>,
    pub accessible: Vec<String>,
    pub group_exists: bool,
    pub user_in_group_db: bool,
    pub process_in_group: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GsdPower {
    pub ac: Option<String>,
    pub battery: Option<String>,
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdmAutologin {
    /// true 表示已确认配置（含文件不存在时的默认关闭）；false 表示读取出错/未知。
    pub known: bool,
    pub enabled: bool,
    pub user: Option<String>,
    pub is_current_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetcapStatus {
    /// true 表示已确认该文件的能力集合（包含明确无 security.capability 属性的 ENODATA）；false 表示读取失败/未知。
    pub known: bool,
    pub present: bool,
    pub permitted: Vec<String>,
    pub inheritable: Vec<String>,
    pub effective: bool,
    pub has_cap_sys_admin: bool,
}

impl SetcapStatus {
    fn unknown() -> Self {
        Self {
            known: false,
            present: false,
            permitted: Vec::new(),
            inheritable: Vec::new(),
            effective: false,
            has_cap_sys_admin: false,
        }
    }

    fn absent() -> Self {
        Self {
            known: true,
            present: false,
            permitted: Vec::new(),
            inheritable: Vec::new(),
            effective: false,
            has_cap_sys_admin: false,
        }
    }
}

fn current_username() -> Option<String> {
    std::env::var("USER")
        .ok()
        .or_else(|| std::env::var("LOGNAME").ok())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let output = std::process::Command::new("/usr/bin/id")
                .arg("-un")
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })
}

fn i2c_group() -> Option<(u32, Vec<String>)> {
    let text = std::fs::read_to_string("/etc/group").ok()?;
    for line in text.lines() {
        let parts = line.split(':').collect::<Vec<_>>();
        if parts.len() >= 4 && parts[0] == "i2c" {
            let gid = parts[2].parse().ok()?;
            let members = parts[3]
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            return Some((gid, members));
        }
    }
    None
}

fn process_groups() -> Vec<u32> {
    // SAFETY: getgroups 先以 0/NULL 查询数量，再按该数量分配足够缓冲区；getegid 无前置条件。
    unsafe {
        let mut groups = vec![libc::getegid()];
        let count = libc::getgroups(0, std::ptr::null_mut());
        if count > 0 {
            let mut buf = vec![0 as libc::gid_t; count as usize];
            let actual = libc::getgroups(count, buf.as_mut_ptr());
            if actual >= 0 {
                buf.truncate(actual as usize);
                groups.extend(buf);
            }
        }
        groups
    }
}

pub fn i2c_status() -> I2cStatus {
    let mut nodes = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/dev") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with("i2c-") {
                nodes.push(format!("/dev/{name}"));
            }
        }
    }
    nodes.sort_by_key(|node| {
        node.rsplit("i2c-")
            .next()
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    });
    let accessible = nodes
        .iter()
        .filter(|node| {
            let path = CString::new(node.as_str()).expect("dev node path has no NUL");
            // SAFETY: path 是有效 NUL 结尾字符串；access 不修改内存。
            unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
        })
        .cloned()
        .collect();
    let group = i2c_group();
    let username = current_username();
    let user_in_group_db = group.as_ref().is_some_and(|(gid, members)| {
        // SAFETY: getgid 无前置条件。
        members
            .iter()
            .any(|member| Some(member) == username.as_ref())
            || unsafe { libc::getgid() } == *gid
    });
    let process_in_group = group
        .as_ref()
        .is_some_and(|(gid, _)| process_groups().contains(gid));
    I2cStatus {
        dev_nodes: nodes,
        accessible,
        group_exists: group.is_some(),
        user_in_group_db,
        process_in_group,
    }
}

fn strip_gsettings_value(text: &str) -> String {
    text.trim().trim_matches('\'').to_owned()
}

fn gsettings_value_with(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    let output = crate::platform::run_command_with_timeout(program, args, timeout)
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(strip_gsettings_value(&String::from_utf8_lossy(
            &output.stdout,
        )))
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn gsettings_value(key: &str) -> Result<String, String> {
    gsettings_value_with(
        "/usr/bin/gsettings",
        &["get", "org.gnome.settings-daemon.plugins.power", key],
        crate::platform::PROBE_COMMAND_TIMEOUT,
    )
}

pub fn gsd_power_user() -> GsdPower {
    let ac = gsettings_value("sleep-inactive-ac-type");
    let battery = gsettings_value("sleep-inactive-battery-type");
    let mut notes = Vec::new();
    if let Err(e) = &ac {
        notes.push(format!("ac gsettings failed: {e}"));
    }
    if let Err(e) = &battery {
        notes.push(format!("battery gsettings failed: {e}"));
    }
    GsdPower {
        ac: ac.ok(),
        battery: battery.ok(),
        source: "user gsettings org.gnome.settings-daemon.plugins.power".to_owned(),
        note: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}

fn parse_keyfile_power(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut in_section = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[org/gnome/settings-daemon/plugins/power]";
            continue;
        }
        if !in_section || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && matches!(
                key.trim(),
                "sleep-inactive-ac-type" | "sleep-inactive-battery-type"
            )
        {
            out.push((key.trim().to_owned(), strip_gsettings_value(value)));
        }
    }
    out
}

fn sorted_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    files.sort();
    files
}

pub fn gsd_power_gdm() -> GsdPower {
    let profile = std::fs::read_to_string("/etc/dconf/profile/gdm")
        .or_else(|_| std::fs::read_to_string("/usr/share/dconf/profile/gdm"))
        .unwrap_or_default();
    let system_dbs = profile
        .lines()
        .filter_map(|line| line.trim().strip_prefix("system-db:"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut ac = None;
    let mut battery = None;
    let mut sources = Vec::new();
    let mut locked = Vec::new();
    for db in &system_dbs {
        let dir = Path::new("/etc/dconf/db").join(format!("{db}.d"));
        for file in sorted_files(&dir) {
            if file.file_name().is_some_and(|name| name == "locks") {
                continue;
            }
            let mut changed = false;
            for (key, value) in parse_keyfile_power(&file) {
                changed = true;
                if key == "sleep-inactive-ac-type" {
                    ac = Some(value);
                } else if key == "sleep-inactive-battery-type" {
                    battery = Some(value);
                }
            }
            if changed {
                sources.push(file.display().to_string());
            }
        }
        let locks_dir = dir.join("locks");
        for file in sorted_files(&locks_dir) {
            if let Ok(text) = std::fs::read_to_string(&file) {
                for line in text.lines() {
                    let line = line.trim();
                    if line.contains("sleep-inactive-ac-type") {
                        locked.push("sleep-inactive-ac-type".to_owned());
                    }
                    if line.contains("sleep-inactive-battery-type") {
                        locked.push("sleep-inactive-battery-type".to_owned());
                    }
                }
            }
        }
    }
    let mut notes = Vec::new();
    if ac.is_none() || battery.is_none() {
        notes.push("greeter default applies for keys not set in any system db".to_owned());
    }
    if Path::new("/var/lib/gdm/.config/dconf/user").exists() {
        notes.push("gdm user dconf database exists and could override the system db".to_owned());
    }
    if !locked.is_empty() {
        locked.sort();
        locked.dedup();
        notes.push(format!("locked keys: {}", locked.join(",")));
    }
    GsdPower {
        ac,
        battery,
        source: if sources.is_empty() {
            "no system-db keyfile sets these keys".to_owned()
        } else {
            sources.join(",")
        },
        note: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}

fn gdm_autologin_from_path(path: &Path) -> GdmAutologin {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => {
            return GdmAutologin {
                known: false,
                enabled: false,
                user: None,
                is_current_user: false,
            };
        }
    };
    let mut in_daemon = false;
    let mut enabled = false;
    let mut user = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_daemon = line.eq_ignore_ascii_case("[daemon]");
            continue;
        }
        if !in_daemon || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "AutomaticLoginEnable" => {
                    let value = value.trim();
                    enabled = value.eq_ignore_ascii_case("true") || value == "1";
                }
                "AutomaticLogin" => user = Some(value.trim().to_owned()),
                _ => {}
            }
        }
    }
    let is_current_user = user.is_some() && user == current_username();
    GdmAutologin {
        known: true,
        enabled,
        user,
        is_current_user,
    }
}

pub fn gdm_autologin() -> GdmAutologin {
    gdm_autologin_from_path(Path::new("/etc/gdm/custom.conf"))
}

const CAP_NAMES: [&str; 41] = [
    "cap_chown",
    "cap_dac_override",
    "cap_dac_read_search",
    "cap_fowner",
    "cap_fsetid",
    "cap_kill",
    "cap_setgid",
    "cap_setuid",
    "cap_setpcap",
    "cap_linux_immutable",
    "cap_net_bind_service",
    "cap_net_broadcast",
    "cap_net_admin",
    "cap_net_raw",
    "cap_ipc_lock",
    "cap_ipc_owner",
    "cap_sys_module",
    "cap_sys_rawio",
    "cap_sys_chroot",
    "cap_sys_ptrace",
    "cap_sys_pacct",
    "cap_sys_admin",
    "cap_sys_boot",
    "cap_sys_nice",
    "cap_sys_resource",
    "cap_sys_time",
    "cap_sys_tty_config",
    "cap_mknod",
    "cap_lease",
    "cap_audit_write",
    "cap_audit_control",
    "cap_setfcap",
    "cap_mac_override",
    "cap_mac_admin",
    "cap_syslog",
    "cap_wake_alarm",
    "cap_block_suspend",
    "cap_audit_read",
    "cap_perfmon",
    "cap_bpf",
    "cap_checkpoint_restore",
];

fn read_u32le(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn capability_names(low: u32, high: u32) -> Vec<String> {
    let mut out = Vec::new();
    for bit in 0..=40u32 {
        let present = if bit < 32 {
            low & (1u32 << bit) != 0
        } else {
            high & (1u32 << (bit - 32)) != 0
        };
        if present {
            out.push(CAP_NAMES[bit as usize].to_owned());
        }
    }
    out
}

fn decode_capability_bytes(bytes: &[u8]) -> Option<SetcapStatus> {
    if bytes.len() < 4 {
        return None;
    }
    let magic = read_u32le(bytes, 0)?;
    let revision = magic & 0xff00_0000;
    let words = match revision {
        0x0100_0000 => 1,
        0x0200_0000 | 0x0300_0000 => 2,
        _ => return None,
    };
    let needed = 4 + words * 8 + usize::from(revision == 0x0300_0000) * 4;
    if bytes.len() < needed {
        return None;
    }
    let perm_low = read_u32le(bytes, 4)?;
    let inh_low = read_u32le(bytes, 8)?;
    let (perm_high, inh_high) = if words == 2 {
        (read_u32le(bytes, 12)?, read_u32le(bytes, 16)?)
    } else {
        (0, 0)
    };
    let permitted = capability_names(perm_low, perm_high);
    let has_cap_sys_admin = permitted.iter().any(|name| name == "cap_sys_admin");
    Some(SetcapStatus {
        known: true,
        present: true,
        permitted,
        inheritable: capability_names(inh_low, inh_high),
        effective: magic & 1 != 0,
        has_cap_sys_admin,
    })
}

fn setcap_for_path(file: &Path) -> SetcapStatus {
    let Ok(path) = CString::new(file.as_os_str().as_encoded_bytes()) else {
        return SetcapStatus::unknown();
    };
    let name = CString::new("security.capability").expect("xattr name has no NUL");
    // SAFETY: path/name 是有效 NUL 结尾字符串；先以 NULL/0 查询长度，再分配足够缓冲区读取一次。
    let bytes = unsafe {
        let needed = libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0);
        if needed < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODATA) {
                return SetcapStatus::absent();
            }
            return SetcapStatus::unknown();
        }
        if needed == 0 {
            return SetcapStatus::unknown();
        }
        let mut bytes = vec![0u8; needed as usize];
        let actual = libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        );
        if actual < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODATA) {
                return SetcapStatus::absent();
            }
            return SetcapStatus::unknown();
        }
        if actual == 0 {
            return SetcapStatus::unknown();
        }
        bytes.truncate(actual as usize);
        bytes
    };
    decode_capability_bytes(&bytes).unwrap_or_else(SetcapStatus::unknown)
}

pub fn sunshine_setcap() -> SetcapStatus {
    setcap_for_path(Path::new("/usr/bin/sunshine"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capability_xattr(revision: u32, rootid: bool) -> Vec<u8> {
        let permitted = (1u32 << 21) | (1u32 << 23);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&revision.to_le_bytes());
        bytes.extend_from_slice(&permitted.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        if revision != 0x0100_0000 {
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
        }
        if rootid {
            bytes.extend_from_slice(&0u32.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn capability_decoder_v2_and_v3() {
        for (revision, rootid) in [(0x0200_0000u32, false), (0x0300_0000, true)] {
            let decoded = decode_capability_bytes(&capability_xattr(revision, rootid)).unwrap();
            assert!(decoded.present);
            assert!(!decoded.effective);
            assert_eq!(
                decoded.permitted,
                vec!["cap_sys_admin".to_owned(), "cap_sys_nice".to_owned()]
            );
            assert!(decoded.inheritable.is_empty());
            assert!(decoded.has_cap_sys_admin);
        }
    }

    #[test]
    fn capability_decoder_effective_and_absent() {
        let mut bytes = capability_xattr(0x0200_0001, false);
        assert!(decode_capability_bytes(&bytes).unwrap().effective);
        bytes.truncate(3);
        assert_eq!(decode_capability_bytes(&bytes), None);
        assert_eq!(decode_capability_bytes(&[]), None);
    }

    // (review-2 #14) 文件存在且无 security.capability（ENODATA）⇒ known=true, has_cap_sys_admin=false；
    // 文件不存在（ENOENT）⇒ known=false。
    #[test]
    fn setcap_enodata_is_known_false_and_enoent_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain-bin");
        std::fs::write(&file, b"elf").unwrap();
        let status = setcap_for_path(&file);
        assert!(
            status.known,
            "ENODATA on existing file must be known (cap absent)"
        );
        assert!(!status.present);
        assert!(!status.has_cap_sys_admin);

        let missing = setcap_for_path(&dir.path().join("does-not-exist"));
        assert!(!missing.known, "ENOENT must remain unknown");
        assert!(!missing.present);
    }

    // (自查 Cat-5) gdm custom.conf 缺失按默认关闭（known=true, enabled=false）；
    // 读取出错（例如路径是目录）必须报 unknown（known=false），不得当成确认关闭。
    #[test]
    fn gdm_autologin_distinguishes_not_found_from_read_error() {
        let dir = tempfile::tempdir().unwrap();
        let absent = gdm_autologin_from_path(&dir.path().join("missing.conf"));
        assert!(absent.known);
        assert!(!absent.enabled);

        let unreadable = gdm_autologin_from_path(dir.path());
        assert!(!unreadable.known);
    }

    // (review-3 #7) gsettings 子进程超时后被终止并回收，返回 Err 使对应字段为未知（None）。
    #[test]
    fn gsettings_timeout_returns_error_promptly() {
        let start = std::time::Instant::now();
        let res = gsettings_value_with("/bin/sleep", &["2"], std::time::Duration::from_millis(100));
        assert!(res.is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
}
