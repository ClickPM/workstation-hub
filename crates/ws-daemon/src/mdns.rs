//! `daemon.toml` mDNS 白名单到 `ws-core` 应答器绑定的安全映射。

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};

use ws_core::mdns::{MdnsInterfaceBinding, MdnsResponder, spawn_mdns_responder};
use ws_proto::config::daemon::NetworkConfig;

use crate::net::RawInterface;

fn ipv4_netmask(prefix: u8) -> Option<Ipv4Addr> {
    if prefix > 32 {
        return None;
    }
    Some(if prefix == 0 {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::from(u32::MAX << (32 - u32::from(prefix)))
    })
}

/// 按端口分组；同一接口的多个 IPv4 合并为一个绑定，只通告 `network.listen` 的交集。
pub fn build_interface_bindings(
    network: &NetworkConfig,
    raw: &[RawInterface],
) -> Result<BTreeMap<u16, Vec<MdnsInterfaceBinding>>, String> {
    let mut grouped: BTreeMap<u16, Vec<MdnsInterfaceBinding>> = BTreeMap::new();
    for name in &network.mdns_interfaces {
        let matches = raw
            .iter()
            .filter(|iface| iface.name == *name)
            .collect::<Vec<_>>();
        if matches.is_empty() {
            return Err(format!("mDNS interface '{name}' does not exist"));
        }
        if matches.iter().any(|iface| iface.loopback) {
            return Err(format!("mDNS interface '{name}' must not be loopback"));
        }
        let mut addresses = BTreeSet::new();
        let mut allowed_subnets = BTreeSet::new();
        for iface in matches {
            for (ip, prefix) in &iface.addrs {
                if let IpAddr::V4(ip) = ip
                    && !ip.is_unspecified()
                    && !ip.is_multicast()
                {
                    addresses.insert(*ip);
                    let netmask = ipv4_netmask(*prefix).ok_or_else(|| {
                        format!("mDNS interface '{name}' has invalid IPv4 prefix /{prefix}")
                    })?;
                    allowed_subnets.insert((*ip, netmask));
                }
            }
        }
        if addresses.is_empty() {
            return Err(format!(
                "mDNS interface '{name}' has no usable IPv4 address"
            ));
        }
        let mut ports: BTreeMap<u16, BTreeSet<Ipv4Addr>> = BTreeMap::new();
        for addr in &network.listen {
            if let IpAddr::V4(ip) = addr.ip()
                && addresses.contains(&ip)
            {
                ports.entry(addr.port()).or_default().insert(ip);
            }
        }
        if ports.is_empty() {
            return Err(format!(
                "mDNS interface '{name}' has no address present in network.listen"
            ));
        }
        for (port, addrs) in ports {
            let advertised_addrs = addrs.into_iter().collect::<Vec<_>>();
            let local_ip = advertised_addrs[0];
            grouped.entry(port).or_default().push(MdnsInterfaceBinding {
                name: name.clone(),
                local_ip,
                advertised_addrs,
                allowed_subnets: allowed_subnets.iter().copied().collect(),
            });
        }
    }
    Ok(grouped)
}

/// 在 daemon 执行任何配置 / 外部系统副作用前验证 mDNS 白名单。
pub fn validate_network(network: &NetworkConfig) -> Result<(), String> {
    if network.mdns_interfaces.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let raw = crate::platform::macos::net::raw_interfaces();
    #[cfg(target_os = "linux")]
    let raw = crate::platform::linux::net::raw_interfaces();
    let raw = raw.map_err(|error| format!("mDNS interface enumeration failed: {error}"))?;
    build_interface_bindings(network, &raw).map(|_| ())
}

/// 启动全部白名单接口应答器；空列表返回空集合。
pub fn start_responders(
    network: &NetworkConfig,
    spki_prefix: [u8; 8],
) -> Result<Vec<MdnsResponder>, String> {
    if network.mdns_interfaces.is_empty() {
        return Ok(Vec::new());
    }
    #[cfg(target_os = "macos")]
    let raw = crate::platform::macos::net::raw_interfaces();
    #[cfg(target_os = "linux")]
    let raw = crate::platform::linux::net::raw_interfaces();
    let raw = raw.map_err(|error| format!("mDNS interface enumeration failed: {error}"))?;
    let grouped = build_interface_bindings(network, &raw)?;
    let mut responders = Vec::new();
    for (port, interfaces) in grouped {
        match spawn_mdns_responder(&interfaces, port, spki_prefix) {
            Ok(responder) => responders.push(responder),
            Err(error) => {
                drop(responders);
                return Err(format!("mDNS bind failed on port {port}: {error}"));
            }
        }
    }
    Ok(responders)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use ws_proto::wire::rpc::InterfaceKind;

    fn iface(name: &str, ips: &[&str]) -> RawInterface {
        RawInterface {
            name: name.to_owned(),
            kind: InterfaceKind::Other,
            addrs: ips
                .iter()
                .map(|ip| (ip.parse::<IpAddr>().unwrap(), 24))
                .collect(),
            bridge_members: Vec::new(),
            loopback: false,
        }
    }

    #[test]
    fn only_allowlisted_interface_and_listen_intersection_are_advertised() {
        let network = NetworkConfig {
            listen: vec![
                "10.0.0.2:7443".parse::<SocketAddr>().unwrap(),
                "192.168.100.169:7443".parse::<SocketAddr>().unwrap(),
            ],
            mdns_interfaces: vec!["bridge0".to_owned()],
        };
        let raw = vec![
            iface("bridge0", &["10.0.0.2", "192.168.100.169", "10.0.0.99"]),
            iface("en1", &["192.168.1.5"]),
        ];
        let grouped = build_interface_bindings(&network, &raw).unwrap();
        let bindings = &grouped[&7443];
        assert_eq!(bindings.len(), 1, "one socket per physical interface");
        assert_eq!(bindings[0].name, "bridge0");
        assert_eq!(bindings[0].local_ip, Ipv4Addr::new(10, 0, 0, 2));
        assert_eq!(
            bindings[0].allowed_subnets,
            vec![
                (Ipv4Addr::new(10, 0, 0, 2), Ipv4Addr::new(255, 255, 255, 0),),
                (Ipv4Addr::new(10, 0, 0, 99), Ipv4Addr::new(255, 255, 255, 0),),
                (
                    Ipv4Addr::new(192, 168, 100, 169),
                    Ipv4Addr::new(255, 255, 255, 0),
                ),
            ]
        );
        let advertised = bindings[0]
            .advertised_addrs
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            advertised,
            BTreeSet::from([
                Ipv4Addr::new(10, 0, 0, 2),
                Ipv4Addr::new(192, 168, 100, 169),
            ])
        );
        assert!(!advertised.contains(&Ipv4Addr::new(192, 168, 1, 5)));
        assert!(!advertised.contains(&Ipv4Addr::new(10, 0, 0, 99)));
    }

    #[test]
    fn ipv4_netmask_handles_prefix_limits() {
        assert_eq!(ipv4_netmask(0), Some(Ipv4Addr::UNSPECIFIED));
        assert_eq!(ipv4_netmask(24), Some(Ipv4Addr::new(255, 255, 255, 0)));
        assert_eq!(ipv4_netmask(32), Some(Ipv4Addr::BROADCAST));
        assert_eq!(ipv4_netmask(33), None);
    }

    #[test]
    fn missing_interface_or_non_listening_address_is_rejected() {
        let network = NetworkConfig {
            listen: vec!["10.0.0.2:7443".parse().unwrap()],
            mdns_interfaces: vec!["bridge0".to_owned()],
        };
        assert!(build_interface_bindings(&network, &[]).is_err());
        assert!(build_interface_bindings(&network, &[iface("bridge0", &["10.0.0.3"])]).is_err());
    }
}
