//! 跨平台网络接口原始类型与 host.network_interfaces 组装逻辑。

use std::net::{IpAddr, SocketAddr};

use ws_proto::wire::rpc::{HostNetworkInterfacesResult, InterfaceKind, NetworkInterfaceInfo};

use crate::rpc::RpcError;

/// 平台层提供的接口原始视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawInterface {
    pub name: String,
    pub kind: InterfaceKind,
    pub addrs: Vec<(IpAddr, u8)>,
    pub bridge_members: Vec<String>,
    pub loopback: bool,
}

fn is_ipv6_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
        IpAddr::V4(_) => false,
    }
}

fn has_usable_addr(iface: &RawInterface) -> bool {
    iface.addrs.iter().any(|(ip, _)| !is_ipv6_link_local(*ip))
}

/// 纯组装逻辑：包含非 loopback 且有至少一个非链路本地地址的接口，外加被包含网桥的全部成员。
pub fn build_network_interfaces(
    raw: Vec<RawInterface>,
    listen: &[SocketAddr],
) -> HostNetworkInterfacesResult {
    let mut included: Vec<&RawInterface> = raw
        .iter()
        .filter(|iface| !iface.loopback && has_usable_addr(iface))
        .collect();
    // 被包含网桥的成员即使自己没有地址也输出自己的条目。
    let members: Vec<&str> = included
        .iter()
        .filter(|iface| iface.kind == InterfaceKind::Bridge)
        .flat_map(|iface| iface.bridge_members.iter().map(String::as_str))
        .collect();
    for iface in &raw {
        if included.iter().any(|i| i.name == iface.name) {
            continue;
        }
        if members.contains(&iface.name.as_str()) {
            included.push(iface);
        }
    }
    let mut interfaces: Vec<NetworkInterfaceInfo> = included
        .iter()
        .map(|iface| {
            let listening = iface
                .addrs
                .iter()
                .any(|(ip, _)| listen.iter().any(|l| l.ip() == *ip));
            let mut bridge_members = iface.bridge_members.clone();
            bridge_members.sort();
            let mut addrs: Vec<String> = iface
                .addrs
                .iter()
                .map(|(ip, prefix)| format!("{ip}/{prefix}"))
                .collect();
            addrs.sort();
            NetworkInterfaceInfo {
                name: iface.name.clone(),
                kind: iface.kind,
                addrs,
                bridge_members,
                listening: Some(listening),
            }
        })
        .collect();
    interfaces.sort_by(|a, b| a.name.cmp(&b.name));
    HostNetworkInterfacesResult { interfaces }
}

/// 当前机器的 host.network_interfaces 结果。
pub fn network_interfaces(listen: &[SocketAddr]) -> Result<HostNetworkInterfacesResult, RpcError> {
    #[cfg(target_os = "macos")]
    let raw = crate::platform::macos::net::raw_interfaces();
    #[cfg(target_os = "linux")]
    let raw = crate::platform::linux::net::raw_interfaces();
    let raw = raw.map_err(|e| RpcError {
        code: ws_proto::error_code::ErrorCode::Internal,
        message: format!("network interface enumeration failed: {e}"),
    })?;
    Ok(build_network_interfaces(raw, listen))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn iface(
        name: &str,
        kind: InterfaceKind,
        addrs: Vec<(IpAddr, u8)>,
        members: Vec<&str>,
        loopback: bool,
    ) -> RawInterface {
        RawInterface {
            name: name.to_owned(),
            kind,
            addrs,
            bridge_members: members.iter().map(|s| s.to_string()).collect(),
            loopback,
        }
    }

    fn v4(a: u8, b: u8, c: u8, d: u8, prefix: u8) -> (IpAddr, u8) {
        (IpAddr::V4(Ipv4Addr::new(a, b, c, d)), prefix)
    }

    fn v6_link_local() -> (IpAddr, u8) {
        ("fe80::1".parse::<IpAddr>().unwrap(), 64)
    }

    #[test]
    fn mac_like_bridge_members_and_link_local_filter() {
        let raw = vec![
            iface(
                "bridge0",
                InterfaceKind::Bridge,
                vec![
                    v4(10, 0, 0, 2, 24),
                    v4(192, 168, 100, 169, 24),
                    v6_link_local(),
                ],
                vec!["en7", "en0", "en2", "en3", "en4"],
                false,
            ),
            iface(
                "en1",
                InterfaceKind::Wifi,
                vec![v4(192, 168, 1, 5, 24)],
                vec![],
                false,
            ),
            iface("en7", InterfaceKind::UsbEthernet, vec![], vec![], false),
            iface(
                "utun0",
                InterfaceKind::Virtual,
                vec![v6_link_local()],
                vec![],
                false,
            ),
            iface(
                "lo0",
                InterfaceKind::Other,
                vec![v4(127, 0, 0, 1, 8)],
                vec![],
                true,
            ),
        ];
        let listen = vec!["10.0.0.2:7443".parse().unwrap()];
        let result = build_network_interfaces(raw, &listen);
        let by_name: std::collections::HashMap<_, _> = result
            .interfaces
            .iter()
            .map(|i| (i.name.as_str(), i))
            .collect();
        // bridge0 命中 listen；成员 en7 无地址也有自己的条目；lo0/utun0 被排除。
        let bridge = by_name["bridge0"];
        assert_eq!(bridge.listening, Some(true));
        assert_eq!(
            bridge.bridge_members,
            vec!["en0", "en2", "en3", "en4", "en7"]
        );
        assert!(bridge.addrs.contains(&"10.0.0.2/24".to_owned()));
        assert!(by_name.contains_key("en7"));
        assert_eq!(by_name["en7"].listening, Some(false));
        assert_eq!(by_name["en1"].listening, Some(false));
        assert!(!by_name.contains_key("utun0"));
        assert!(!by_name.contains_key("lo0"));
        // 按名字排序。
        let names: Vec<_> = result.interfaces.iter().map(|i| i.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn arch_like_usb_nic() {
        let raw = vec![
            iface(
                "enp0s20f0u1",
                InterfaceKind::UsbEthernet,
                vec![v4(10, 0, 0, 3, 24), v6_link_local()],
                vec![],
                false,
            ),
            iface("wlp3s0", InterfaceKind::Wifi, vec![], vec![], false),
            iface(
                "docker0",
                InterfaceKind::Bridge,
                vec![v4(172, 17, 0, 1, 16)],
                vec!["vethabc"],
                false,
            ),
            iface(
                "vethabc",
                InterfaceKind::Virtual,
                vec![v6_link_local()],
                vec![],
                false,
            ),
            iface(
                "lo",
                InterfaceKind::Other,
                vec![v4(127, 0, 0, 1, 8)],
                vec![],
                true,
            ),
        ];
        let listen = vec!["10.0.0.3:7443".parse().unwrap()];
        let result = build_network_interfaces(raw, &listen);
        let by_name: std::collections::HashMap<_, _> = result
            .interfaces
            .iter()
            .map(|i| (i.name.as_str(), i))
            .collect();
        assert_eq!(by_name["enp0s20f0u1"].listening, Some(true));
        // docker0 有地址被包含；其成员 vethabc 虽只有链路本地地址也有条目。
        assert!(by_name.contains_key("docker0"));
        assert!(by_name.contains_key("vethabc"));
        // wlp3s0 完全没有地址 → 不包含。
        assert!(!by_name.contains_key("wlp3s0"));
        assert!(!by_name.contains_key("lo"));
    }

    #[test]
    fn missing_bridge_member_is_only_named() {
        let raw = vec![iface(
            "bridge0",
            InterfaceKind::Bridge,
            vec![v4(10, 0, 0, 2, 24)],
            vec!["en0", "en9"],
            false,
        )];
        let result = build_network_interfaces(raw, &[]);
        assert_eq!(result.interfaces.len(), 1);
        assert_eq!(result.interfaces[0].bridge_members, vec!["en0", "en9"]);
    }
}
