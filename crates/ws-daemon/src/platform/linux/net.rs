//! Linux 网络接口枚举：getifaddrs + sysfs 类型/网桥判定。

use std::collections::HashMap;
use std::path::Path;

use crate::net::RawInterface;

fn sorted_dir_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// sysfs 单接口分类与网桥成员；可注入 root 便于测试。
pub(crate) fn sysfs_kind(
    iface_dir: &Path,
) -> (ws_proto::wire::rpc::InterfaceKind, Vec<String>, bool) {
    use ws_proto::wire::rpc::InterfaceKind;
    if iface_dir.join("bridge").is_dir() {
        return (
            InterfaceKind::Bridge,
            sorted_dir_names(&iface_dir.join("brif")),
            false,
        );
    }
    if iface_dir.join("wireless").exists() || iface_dir.join("phy80211").exists() {
        return (InterfaceKind::Wifi, Vec::new(), false);
    }
    let iftype = std::fs::read_to_string(iface_dir.join("type"))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    if iftype == "772" {
        // loopback：getifaddrs 的 IFF_LOOPBACK 之外的第二标志来源。
        return (InterfaceKind::Other, Vec::new(), true);
    }
    let device = iface_dir.join("device");
    if !device.exists() {
        return (InterfaceKind::Virtual, Vec::new(), false);
    }
    let canonical = std::fs::canonicalize(&device).unwrap_or(device);
    let text = canonical.to_string_lossy().replace('\\', "/");
    if text.contains("/usb") {
        (InterfaceKind::UsbEthernet, Vec::new(), false)
    } else if text.contains("thunderbolt") {
        (InterfaceKind::Thunderbolt, Vec::new(), false)
    } else {
        (InterfaceKind::Wired, Vec::new(), false)
    }
}

/// 当前 Linux 网络接口原始视图；sysfs root 可注入（测试）。
pub fn raw_interfaces_with_root(sysfs_root: &Path) -> Result<Vec<RawInterface>, String> {
    let entries = crate::platform::unix_ifaddrs()?;
    let mut by_name: HashMap<String, RawInterface> = HashMap::new();
    let mut order = Vec::new();
    for entry in entries {
        let iface = by_name.entry(entry.name.clone()).or_insert_with(|| {
            order.push(entry.name.clone());
            RawInterface {
                name: entry.name.clone(),
                kind: ws_proto::wire::rpc::InterfaceKind::Other,
                addrs: Vec::new(),
                bridge_members: Vec::new(),
                loopback: entry.loopback,
            }
        });
        iface.loopback |= entry.loopback;
        if let Some(addr) = entry.addr
            && !iface.addrs.contains(&addr)
        {
            iface.addrs.push(addr);
        }
    }
    let mut out = Vec::new();
    for name in order {
        let mut iface = by_name.remove(&name).expect("order built from map");
        let iface_dir = sysfs_root.join(&name);
        if iface_dir.exists() {
            let (kind, members, sysfs_loopback) = sysfs_kind(&iface_dir);
            iface.kind = kind;
            iface.bridge_members = members;
            iface.loopback |= sysfs_loopback;
        }
        out.push(iface);
    }
    Ok(out)
}

/// 默认 sysfs root 的接口枚举。
pub fn raw_interfaces() -> Result<Vec<RawInterface>, String> {
    raw_interfaces_with_root(Path::new("/sys/class/net"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface_dir(root: &Path, name: &str) -> std::path::PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sysfs_classification_arch_shapes() {
        let root = tempfile::tempdir().unwrap();
        let sys = root.path();

        // lo：type 772。
        let lo = iface_dir(sys, "lo");
        std::fs::write(lo.join("type"), "772\n").unwrap();
        let (kind, _, loopback) = sysfs_kind(&lo);
        assert_eq!(kind, ws_proto::wire::rpc::InterfaceKind::Other);
        assert!(loopback);

        // wlp3s0：wireless 目录。
        let wlan = iface_dir(sys, "wlp3s0");
        std::fs::write(wlan.join("type"), "1\n").unwrap();
        std::fs::create_dir(wlan.join("wireless")).unwrap();
        std::fs::create_dir_all(wlan.join("device")).unwrap();
        assert_eq!(
            sysfs_kind(&wlan).0,
            ws_proto::wire::rpc::InterfaceKind::Wifi
        );

        // enp0s20f0u1：canonical device 路径含 /usb。
        let usbnet = iface_dir(sys, "enp0s20f0u1");
        std::fs::write(usbnet.join("type"), "1\n").unwrap();
        let usb_target = sys.join("devices/pci0000:00/usb1/1-2/net/enp0s20f0u1");
        std::fs::create_dir_all(&usb_target).unwrap();
        std::os::unix::fs::symlink(&usb_target, usbnet.join("device")).unwrap();
        assert_eq!(
            sysfs_kind(&usbnet).0,
            ws_proto::wire::rpc::InterfaceKind::UsbEthernet
        );

        // thunderbolt device 路径。
        let tb = iface_dir(sys, "tb0");
        let tb_target = sys.join("devices/pci0000:00/thunderbolt0/net/tb0");
        std::fs::create_dir_all(&tb_target).unwrap();
        std::os::unix::fs::symlink(&tb_target, tb.join("device")).unwrap();
        assert_eq!(
            sysfs_kind(&tb).0,
            ws_proto::wire::rpc::InterfaceKind::Thunderbolt
        );

        // 普通有线。
        let eth = iface_dir(sys, "eno1");
        let eth_target = sys.join("devices/pci0000:00/0000:00:1f.6/net/eno1");
        std::fs::create_dir_all(&eth_target).unwrap();
        std::os::unix::fs::symlink(&eth_target, eth.join("device")).unwrap();
        assert_eq!(
            sysfs_kind(&eth).0,
            ws_proto::wire::rpc::InterfaceKind::Wired
        );

        // docker0：bridge + brif 成员。
        let br = iface_dir(sys, "docker0");
        std::fs::create_dir(br.join("bridge")).unwrap();
        let brif = br.join("brif");
        std::fs::create_dir(&brif).unwrap();
        std::fs::create_dir(brif.join("vethabc")).unwrap();
        std::fs::create_dir(brif.join("vethdef")).unwrap();
        let (kind, members, _) = sysfs_kind(&br);
        assert_eq!(kind, ws_proto::wire::rpc::InterfaceKind::Bridge);
        assert_eq!(members, vec!["vethabc", "vethdef"]);

        // veth / 无 device → virtual。
        let veth = iface_dir(sys, "vethabc");
        std::fs::write(veth.join("type"), "1\n").unwrap();
        assert_eq!(
            sysfs_kind(&veth).0,
            ws_proto::wire::rpc::InterfaceKind::Virtual
        );
    }
}
