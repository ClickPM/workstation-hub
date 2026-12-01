//! macOS 网络接口枚举：getifaddrs + networksetup/ifconfig 类型判定。

use std::collections::HashMap;

use crate::net::RawInterface;

/// 解析 `networksetup -listallhardwareports`：Device → Hardware Port。
pub(crate) fn parse_networksetup(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut port: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Hardware Port:") {
            port = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("Device:")
            && let (Some(port), device) = (port.take(), rest.trim().to_owned())
            && !device.is_empty()
        {
            map.insert(device, port);
        }
    }
    map
}

/// 解析 `ifconfig bridgeX` 的 `member: enX` 行。
pub(crate) fn parse_ifconfig_members(text: &str) -> Vec<String> {
    let mut members = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("member:")
            && let Some(name) = rest.split_whitespace().next()
        {
            members.push(name.to_owned());
        }
    }
    members.sort();
    members
}

fn networksetup_ports() -> HashMap<String, String> {
    let output = std::process::Command::new("/usr/sbin/networksetup")
        .arg("-listallhardwareports")
        .output();
    match output {
        Ok(out) if out.status.success() => {
            parse_networksetup(&String::from_utf8_lossy(&out.stdout))
        }
        _ => HashMap::new(),
    }
}

fn bridge_members(name: &str) -> Vec<String> {
    let output = std::process::Command::new("/sbin/ifconfig")
        .arg(name)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            parse_ifconfig_members(&String::from_utf8_lossy(&out.stdout))
        }
        _ => Vec::new(),
    }
}

fn kind_for(name: &str, ports: &HashMap<String, String>) -> ws_proto::wire::rpc::InterfaceKind {
    use ws_proto::wire::rpc::InterfaceKind;
    if name.starts_with("bridge") {
        return InterfaceKind::Bridge;
    }
    match ports.get(name).map(String::as_str) {
        Some("Wi-Fi") => InterfaceKind::Wifi,
        Some(port) if port.starts_with("Thunderbolt") => InterfaceKind::Thunderbolt,
        Some(port) if port.contains("USB") => InterfaceKind::UsbEthernet,
        Some(port) if port.contains("Ethernet") => InterfaceKind::Wired,
        _ => InterfaceKind::Virtual,
    }
}

/// 当前 macOS 网络接口原始视图。
pub fn raw_interfaces() -> Result<Vec<RawInterface>, String> {
    let entries = crate::platform::unix_ifaddrs()?;
    let ports = networksetup_ports();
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
        let members = if name.starts_with("bridge") {
            bridge_members(&name)
        } else {
            Vec::new()
        };
        iface.kind = kind_for(&name, &ports);
        iface.bridge_members = members;
        out.push(iface);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networksetup_real_shape() {
        let text = "Hardware Port: Wi-Fi\nDevice: en1\nEthernet Address: 00:11:22:33:44:55\n\
                    \nHardware Port: USB 10/100/1000 LAN\nDevice: en7\nEthernet Address: 00:11:22:33:44:66\n\
                    \nHardware Port: Thunderbolt 1\nDevice: en2\nEthernet Address: 00:11:22:33:44:77\n\
                    \nHardware Port: Ethernet\nDevice: en0\nEthernet Address: 00:11:22:33:44:88\n";
        let map = parse_networksetup(text);
        assert_eq!(map.get("en1").map(String::as_str), Some("Wi-Fi"));
        assert_eq!(
            map.get("en7").map(String::as_str),
            Some("USB 10/100/1000 LAN")
        );
        assert_eq!(map.get("en2").map(String::as_str), Some("Thunderbolt 1"));
        assert_eq!(map.get("en0").map(String::as_str), Some("Ethernet"));
    }

    #[test]
    fn ifconfig_members_real_shape() {
        let text = "bridge0: flags=8863<UP,BROADCAST> mtu 1500\n\
                    \toptions=240<CHANNEL_IO>\n\
                    \tether 00:11:22:33:44:55\n\
                    \tinet 10.0.0.2 netmask 0xffffff00 broadcast 10.0.0.255\n\
                    \tmember: en7 flags=3<LEARNING,DISCOVER>\n\
                    \t\tifmaxaddr 0 port 6 priority 0 path cost 0\n\
                    \tmember: en0 flags=3<LEARNING,DISCOVER>\n\
                    \t\tifmaxaddr 0 port 5 priority 0 path cost 0\n\
                    \tnd6 options=201<PERFORMNUD,DAD>\n";
        assert_eq!(parse_ifconfig_members(text), vec!["en0", "en7"]);
        assert!(parse_ifconfig_members("bridge100: no members").is_empty());
    }

    #[test]
    fn kind_classification() {
        let ports = parse_networksetup(
            "Hardware Port: Wi-Fi\nDevice: en1\n\nHardware Port: USB 10/100/1000 LAN\nDevice: en7\n\
             \nHardware Port: Thunderbolt 1\nDevice: en2\n\nHardware Port: Ethernet\nDevice: en0\n",
        );
        assert_eq!(
            kind_for("bridge0", &ports),
            ws_proto::wire::rpc::InterfaceKind::Bridge
        );
        assert_eq!(
            kind_for("en1", &ports),
            ws_proto::wire::rpc::InterfaceKind::Wifi
        );
        assert_eq!(
            kind_for("en7", &ports),
            ws_proto::wire::rpc::InterfaceKind::UsbEthernet
        );
        assert_eq!(
            kind_for("en2", &ports),
            ws_proto::wire::rpc::InterfaceKind::Thunderbolt
        );
        assert_eq!(
            kind_for("en0", &ports),
            ws_proto::wire::rpc::InterfaceKind::Wired
        );
        assert_eq!(
            kind_for("utun0", &ports),
            ws_proto::wire::rpc::InterfaceKind::Virtual
        );
    }
}
