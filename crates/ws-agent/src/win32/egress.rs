//! Windows 运行时出口网卡分类与 `ws_core::channel::NetEnvironment` 实现（02 § 2.1）。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::watch;
use ws_core::channel::{Egress, NetEnvironment};
use ws_proto::config::hosts::LinkKind;
use ws_proto::local::LocalOutlets;

/// 发现可用的本机 IPv4 出口接口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalIpv4Interface {
    /// 接口 IPv4 地址。
    pub ip: Ipv4Addr,
    /// 接口展示名。
    pub name: String,
    /// 运行时链路类型。
    pub kind: LinkKind,
}

/// 枚举允许用于发现的 USB4/Thunderbolt 与有线 IPv4 接口。
#[cfg(windows)]
pub fn allowed_discovery_interfaces() -> Vec<LocalIpv4Interface> {
    imp::allowed_discovery_interfaces()
}

/// 非 Windows 平台没有 Win32 出口分类器。
#[cfg(not(windows))]
pub fn allowed_discovery_interfaces() -> Vec<LocalIpv4Interface> {
    Vec::new()
}

/// 根据接口描述、别名与 NDIS 介质类型分类链路类型（`usb4_tb` 优先于 `wired`）。
pub fn classify_link_kind(
    description: &str,
    alias: &str,
    if_type: u32,
    physical_medium: i32,
) -> LinkKind {
    let desc_lower = description.to_ascii_lowercase();
    let alias_lower = alias.to_ascii_lowercase();
    if desc_lower.contains("usb4")
        || desc_lower.contains("thunderbolt")
        || alias_lower.contains("usb4")
        || alias_lower.contains("thunderbolt")
    {
        return LinkKind::Usb4Tb;
    }
    // IF_TYPE_IEEE80211 = 71; NdisPhysicalMediumWirelessLan = 1, NdisPhysicalMediumNative802_11 = 9
    if if_type == 71 || physical_medium == 1 || physical_medium == 9 {
        return LinkKind::Wifi;
    }
    // IF_TYPE_ETHERNET_CSMACD = 6; NdisPhysicalMedium802_3 = 14
    if if_type == 6 || physical_medium == 14 {
        return LinkKind::Wired;
    }
    LinkKind::Other
}

/// 单个出口探测结果的完整信息（供 `hosts check` 与 LUID 过滤使用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressProbe {
    /// 出口判定结果。
    pub egress: Egress,
    /// 若可达，对应接口的 `NET_LUID` 值。
    pub luid: Option<u64>,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::ptr;
    use windows::Win32::Foundation::NO_ERROR;
    use windows::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetBestInterfaceEx, GetIfEntry2, GetUnicastIpAddressTable, MIB_IF_ROW2,
        MIB_UNICASTIPADDRESS_TABLE,
    };
    use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
    use windows::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, SOCKADDR,
        SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_IN6_0, SOCKADDR_INET,
    };

    struct MibTableGuard(*mut MIB_UNICASTIPADDRESS_TABLE);
    impl Drop for MibTableGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` 由 `GetUnicastIpAddressTable` 分配，只释放一次。
                unsafe { FreeMibTable(self.0.cast()) };
            }
        }
    }

    fn utf16_z_to_string(slice: &[u16]) -> String {
        let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        String::from_utf16_lossy(&slice[..len])
    }

    fn sockaddr_inet_to_ip(addr: &SOCKADDR_INET) -> Option<IpAddr> {
        // SAFETY: 按 `si_family` 判别式读取对应 union 分支。
        let family = unsafe { addr.si_family };
        if family == AF_INET {
            // SAFETY: `si_family == AF_INET`，`Ipv4` 分支有效。
            let raw = unsafe { addr.Ipv4.sin_addr.S_un.S_addr };
            Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(raw))))
        } else if family == AF_INET6 {
            // SAFETY: `si_family == AF_INET6`，`Ipv6` 分支有效。
            let raw = unsafe { addr.Ipv6.sin6_addr.u.Byte };
            Some(IpAddr::V6(Ipv6Addr::from(raw)))
        } else {
            None
        }
    }

    fn fetch_if_row_by_luid(luid: NET_LUID_LH) -> Option<MIB_IF_ROW2> {
        let mut row = MIB_IF_ROW2 {
            InterfaceLuid: luid,
            ..Default::default()
        };
        // SAFETY: `row` 已初始化 `InterfaceLuid` 字段并由 `GetIfEntry2` 填充其余字段。
        if unsafe { GetIfEntry2(&mut row) } == NO_ERROR {
            Some(row)
        } else {
            None
        }
    }

    fn fetch_if_row_by_index(index: u32) -> Option<MIB_IF_ROW2> {
        let mut row = MIB_IF_ROW2 {
            InterfaceIndex: index,
            ..Default::default()
        };
        // SAFETY: `row` 已初始化 `InterfaceIndex` 字段并由 `GetIfEntry2` 填充其余字段。
        if unsafe { GetIfEntry2(&mut row) } == NO_ERROR {
            Some(row)
        } else {
            None
        }
    }

    fn row_to_egress_probe(row: &MIB_IF_ROW2) -> EgressProbe {
        if row.OperStatus != IfOperStatusUp {
            return EgressProbe {
                egress: Egress::NotReachableFromHere,
                luid: None,
            };
        }
        let alias = utf16_z_to_string(&row.Alias);
        let desc = utf16_z_to_string(&row.Description);
        let kind = classify_link_kind(&desc, &alias, row.Type, row.PhysicalMediumType.0);
        let name = if alias.is_empty() { desc } else { alias };
        // SAFETY: `NET_LUID_LH` 的 `Value` 字段是与位域共享存储的 u64 视图。
        let luid = unsafe { row.InterfaceLuid.Value };
        EgressProbe {
            egress: Egress::Interface { name, kind },
            luid: Some(luid),
        }
    }

    fn probe_by_bind_ip(bind_ip: IpAddr) -> EgressProbe {
        let mut table_ptr: *mut MIB_UNICASTIPADDRESS_TABLE = ptr::null_mut();
        // SAFETY: `table_ptr` 由 `GetUnicastIpAddressTable` 写入并交由 `MibTableGuard` 释放。
        if unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut table_ptr) } != NO_ERROR
            || table_ptr.is_null()
        {
            return EgressProbe {
                egress: Egress::NotReachableFromHere,
                luid: None,
            };
        }
        let _guard = MibTableGuard(table_ptr);
        // SAFETY: `table_ptr` 非空且由 Windows 填充了 `NumEntries` 条连续 `MIB_UNICASTIPADDRESS_ROW`。
        let rows = unsafe {
            let count = (*table_ptr).NumEntries as usize;
            std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count)
        };
        for entry in rows {
            if sockaddr_inet_to_ip(&entry.Address) == Some(bind_ip)
                && let Some(row) = fetch_if_row_by_luid(entry.InterfaceLuid)
                && row.OperStatus == IfOperStatusUp
            {
                return row_to_egress_probe(&row);
            }
        }
        EgressProbe {
            egress: Egress::NotReachableFromHere,
            luid: None,
        }
    }

    pub fn probe_egress(remote: SocketAddr, bind_local_ip: Option<IpAddr>) -> EgressProbe {
        if let Some(bind_ip) = bind_local_ip {
            return probe_by_bind_ip(bind_ip);
        }

        let mut best_index = 0u32;
        let rc = match remote {
            SocketAddr::V4(v4) => {
                let sa = SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_port: v4.port().to_be(),
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(v4.ip().octets()),
                        },
                    },
                    sin_zero: [0; 8],
                };
                // SAFETY: `sa` 是初始化完整的 `SOCKADDR_IN`，首字段为 `AF_INET`，可作为 `*const SOCKADDR` 传入。
                unsafe {
                    GetBestInterfaceEx(
                        (&sa as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                        &mut best_index,
                    )
                }
            }
            SocketAddr::V6(v6) => {
                let sa = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_port: v6.port().to_be(),
                    sin6_flowinfo: v6.flowinfo(),
                    sin6_addr: IN6_ADDR {
                        u: IN6_ADDR_0 {
                            Byte: v6.ip().octets(),
                        },
                    },
                    Anonymous: SOCKADDR_IN6_0 {
                        sin6_scope_id: v6.scope_id(),
                    },
                };
                // SAFETY: `sa` 是初始化完整的 `SOCKADDR_IN6`，首字段为 `AF_INET6`，可作为 `*const SOCKADDR` 传入。
                unsafe {
                    GetBestInterfaceEx(
                        (&sa as *const SOCKADDR_IN6).cast::<SOCKADDR>(),
                        &mut best_index,
                    )
                }
            }
        };
        if rc != NO_ERROR.0 || best_index == 0 {
            return EgressProbe {
                egress: Egress::NotReachableFromHere,
                luid: None,
            };
        }
        match fetch_if_row_by_index(best_index) {
            Some(row) => row_to_egress_probe(&row),
            None => EgressProbe {
                egress: Egress::NotReachableFromHere,
                luid: None,
            },
        }
    }
    pub fn probe_local_outlets() -> LocalOutlets {
        let mut outlets = LocalOutlets {
            tb: false,
            wired: false,
            wifi: false,
        };
        let mut table_ptr: *mut MIB_UNICASTIPADDRESS_TABLE = ptr::null_mut();
        // SAFETY: `table_ptr` 由 `GetUnicastIpAddressTable` 写入并交由 `MibTableGuard` 释放。
        if unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut table_ptr) } != NO_ERROR
            || table_ptr.is_null()
        {
            return outlets;
        }
        let _guard = MibTableGuard(table_ptr);
        // SAFETY: `table_ptr` 非空且由 Windows 填充了 `NumEntries` 条连续 `MIB_UNICASTIPADDRESS_ROW`。
        let rows = unsafe {
            let count = (*table_ptr).NumEntries as usize;
            std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count)
        };
        for entry in rows {
            let Some(ip) = sockaddr_inet_to_ip(&entry.Address) else {
                continue;
            };
            // 跳过回环与链路本地地址（169.254.0.0/16、fe80::/10），仅统计有效路由出口。
            let usable = match ip {
                IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified(),
                IpAddr::V6(v6) => {
                    !v6.is_loopback() && !v6.is_unicast_link_local() && !v6.is_unspecified()
                }
            };
            if !usable {
                continue;
            }
            let Some(row) = fetch_if_row_by_luid(entry.InterfaceLuid) else {
                continue;
            };
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            let alias = utf16_z_to_string(&row.Alias);
            let desc = utf16_z_to_string(&row.Description);
            match classify_link_kind(&desc, &alias, row.Type, row.PhysicalMediumType.0) {
                LinkKind::Usb4Tb => outlets.tb = true,
                LinkKind::Wired => outlets.wired = true,
                LinkKind::Wifi => outlets.wifi = true,
                LinkKind::Other => {}
            }
        }
        outlets
    }

    pub fn allowed_discovery_interfaces() -> Vec<LocalIpv4Interface> {
        let mut out = Vec::new();
        let mut table_ptr: *mut MIB_UNICASTIPADDRESS_TABLE = ptr::null_mut();
        // SAFETY: `table_ptr` 由 `GetUnicastIpAddressTable` 写入并交由 `MibTableGuard` 释放。
        if unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut table_ptr) } != NO_ERROR
            || table_ptr.is_null()
        {
            return out;
        }
        let _guard = MibTableGuard(table_ptr);
        // SAFETY: `table_ptr` 非空且由 Windows 填充了 `NumEntries` 条连续 `MIB_UNICASTIPADDRESS_ROW`。
        let rows = unsafe {
            let count = (*table_ptr).NumEntries as usize;
            std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count)
        };
        for entry in rows {
            let Some(IpAddr::V4(ip)) = sockaddr_inet_to_ip(&entry.Address) else {
                continue;
            };
            if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() {
                continue;
            }
            let Some(row) = fetch_if_row_by_luid(entry.InterfaceLuid) else {
                continue;
            };
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            let alias = utf16_z_to_string(&row.Alias);
            let desc = utf16_z_to_string(&row.Description);
            let kind = classify_link_kind(&desc, &alias, row.Type, row.PhysicalMediumType.0);
            if !matches!(kind, LinkKind::Usb4Tb | LinkKind::Wired) {
                continue;
            }
            let name = if alias.is_empty() { desc } else { alias };
            out.push(LocalIpv4Interface { ip, name, kind });
        }
        out.sort_by_key(|item| (item.kind != LinkKind::Usb4Tb, item.ip));
        out.dedup_by(|a, b| a.ip == b.ip && a.kind == b.kind);
        out
    }

    pub fn local_os_version() -> String {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
            RegQueryValueExW,
        };
        use windows::core::PCWSTR;

        let subkey: Vec<u16> = OsStr::new(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        // SAFETY: 以只读权限 `KEY_READ` 打开已存在系统版本注册表项，离开前 `RegCloseKey`。
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR::from_raw(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        }
        .0 != 0
        {
            return "Windows".into();
        }
        let val_name: Vec<u16> = OsStr::new("CurrentBuildNumber")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut val_type = REG_VALUE_TYPE::default();
        let mut buf = [0u16; 64];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: `hkey` 为有效只读句柄，`buf` 长度为 `bytes` 字节。
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::from_raw(val_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        // SAFETY: `hkey` 由 `RegOpenKeyExW` 打开，只关闭一次。
        let _ = unsafe { RegCloseKey(hkey) };
        if rc.0 == 0 && val_type == REG_SZ {
            let build_str = utf16_z_to_string(&buf[..(bytes as usize / 2).min(buf.len())]);
            if let Ok(build) = build_str.trim().parse::<u32>() {
                if build >= 22000 {
                    return "Windows 11".into();
                }
                return "Windows 10".into();
            }
        }
        "Windows".into()
    }
}

/// 探测本机活动出口网卡类别（雷电 / 有线 / Wi-Fi），供 `ws-ui` 状态栏实时展示。
pub fn probe_local_outlets() -> LocalOutlets {
    #[cfg(windows)]
    {
        imp::probe_local_outlets()
    }
    #[cfg(not(windows))]
    {
        LocalOutlets {
            tb: false,
            wired: false,
            wifi: false,
        }
    }
}

/// 返回本机主机名（如 `"CKROG14AIR"`）。
pub fn local_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Windows".into())
}

/// 返回本机操作系统展示版本（如 `"Windows 11"`）。
pub fn local_os_version() -> String {
    #[cfg(windows)]
    {
        imp::local_os_version()
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_owned()
    }
}

/// 探测到达 `remote`（可选绑定 `bind_local_ip`）的运行时出口网卡与 LUID。
pub fn probe_egress(remote: SocketAddr, bind_local_ip: Option<IpAddr>) -> EgressProbe {
    #[cfg(windows)]
    {
        imp::probe_egress(remote, bind_local_ip)
    }
    #[cfg(not(windows))]
    {
        let _ = (remote, bind_local_ip);
        EgressProbe {
            egress: Egress::NotReachableFromHere,
            luid: None,
        }
    }
}

#[derive(Default)]
struct EnvInner {
    bind_ips: HashMap<SocketAddr, IpAddr>,
    hosts_up: HashMap<String, bool>,
}

/// 基于 Win32 IP Helper API 实现的 `ws_core::channel::NetEnvironment`。
pub struct Win32NetEnvironment {
    inner: StdMutex<EnvInner>,
    changes: watch::Sender<u64>,
    generation: AtomicU64,
}

impl Win32NetEnvironment {
    /// 创建运行时网络环境实例。
    pub fn new() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self {
            inner: StdMutex::new(EnvInner::default()),
            changes: tx,
            generation: AtomicU64::new(0),
        }
    }

    /// 登记或移除某个远端地址关联的 `bind_local_ip`。
    pub fn register_bind_ip(&self, remote: SocketAddr, bind_local_ip: Option<IpAddr>) {
        let mut guard = self.inner.lock().expect("win32 net env");
        match bind_local_ip {
            Some(ip) => {
                guard.bind_ips.insert(remote, ip);
            }
            None => {
                guard.bind_ips.remove(&remote);
            }
        }
        drop(guard);
        self.notify_change();
    }

    /// 更新依赖主机的在线状态（由 Host Actor 差量协调调用）。
    pub fn set_host_up(&self, host_id: impl Into<String>, up: bool) {
        self.inner
            .lock()
            .expect("win32 net env")
            .hosts_up
            .insert(host_id.into(), up);
        self.notify_change();
    }

    /// 通知所有订阅者本机网络或依赖状态已变化。
    pub fn notify_change(&self) {
        let next = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.changes.send(next);
    }

    /// 结合已登记 `bind_local_ip` 执行出口探测，并返回 `Egress` 与可选 LUID。
    pub fn probe(&self, remote: SocketAddr) -> EgressProbe {
        let bind_ip = self
            .inner
            .lock()
            .expect("win32 net env")
            .bind_ips
            .get(&remote)
            .copied();
        probe_egress(remote, bind_ip)
    }
}

impl Default for Win32NetEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl NetEnvironment for Win32NetEnvironment {
    fn egress(&self, remote: SocketAddr) -> Egress {
        self.probe(remote).egress
    }

    fn egress_with_bind(&self, remote: SocketAddr, bind: Option<IpAddr>) -> Egress {
        probe_egress(remote, bind).egress
    }

    fn host_up(&self, host: &str) -> bool {
        self.inner
            .lock()
            .expect("win32 net env")
            .hosts_up
            .get(host)
            .copied()
            .unwrap_or(true)
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_link_kind_prefers_usb4_over_ethernet() {
        assert_eq!(
            classify_link_kind("USB4(TM) P2P Network Adapter", "以太网 4", 6, 14),
            LinkKind::Usb4Tb
        );
        assert_eq!(
            classify_link_kind("Intel Thunderbolt Networking", "Ethernet 2", 6, 14),
            LinkKind::Usb4Tb
        );
        assert_eq!(
            classify_link_kind("MediaTek Wi-Fi 6E MT7922", "WLAN", 71, 9),
            LinkKind::Wifi
        );
        assert_eq!(
            classify_link_kind("Realtek PCIe GbE Family Controller", "以太网", 6, 14),
            LinkKind::Wired
        );
        assert_eq!(
            classify_link_kind("Tailscale Tunnel", "Tailscale", 53, 0),
            LinkKind::Other
        );
    }

    #[cfg(windows)]
    #[test]
    fn rog_live_egress_classification_and_missing_bind_ip() {
        let env = Win32NetEnvironment::new();
        let tb_remote: SocketAddr = "10.0.0.2:7443".parse().unwrap();
        let tb_bind: IpAddr = "10.0.0.1".parse().unwrap();
        env.register_bind_ip(tb_remote, Some(tb_bind));

        // 1) 不存在的 bind_local_ip 必须直接判 NotReachableFromHere（绝不回退默认路由）。
        let bogus_remote: SocketAddr = "10.0.0.2:17443".parse().unwrap();
        let bogus_bind: IpAddr = "198.51.100.1".parse().unwrap();
        env.register_bind_ip(bogus_remote, Some(bogus_bind));
        assert_eq!(env.egress(bogus_remote), Egress::NotReachableFromHere);

        // 2) 192.168.100.169:7443 与公网路由（例如 1.1.1.1:443）走本机活动网卡正常分类。
        let lan_remote: SocketAddr = "192.168.100.169:7443".parse().unwrap();
        let lan_probe = env.probe(lan_remote);
        println!("ROG egress 192.168.100.169:7443 => {lan_probe:?}");
        assert!(
            matches!(lan_probe.egress, Egress::Interface { .. }),
            "expected reachable LAN egress, got {lan_probe:?}"
        );
        let wan_probe = env.probe("1.1.1.1:443".parse().unwrap());
        println!("ROG egress 1.1.1.1:443 => {wan_probe:?}");

        // 3) 10.0.0.2:7443 (bind 10.0.0.1)：雷电在线时为 Usb4Tb，否则为 NotReachableFromHere。
        let tb_probe = env.probe(tb_remote);
        println!("ROG egress 10.0.0.2:7443 (bind 10.0.0.1) => {tb_probe:?}");
        match &tb_probe.egress {
            Egress::Interface {
                kind: LinkKind::Usb4Tb,
                ..
            } => {
                let interfaces = allowed_discovery_interfaces();
                println!("ROG discovery interfaces => {interfaces:?}");
                assert!(
                    interfaces.iter().any(|interface| {
                        interface.ip == Ipv4Addr::new(10, 0, 0, 1)
                            && interface.kind == LinkKind::Usb4Tb
                    }),
                    "active USB4 adapter must be returned to discovery: {interfaces:?}"
                );
            }
            Egress::Interface { .. } => {
                panic!("10.0.0.1 active adapter must classify as Usb4Tb: {tb_probe:?}")
            }
            Egress::NotReachableFromHere => {}
        }

        // 4) host_up 与 changes 通知正常工作。
        let rx = env.changes();
        let before = *rx.borrow();
        env.set_host_up("mac-mini-m4", false);
        assert!(!env.host_up("mac-mini-m4"));
        assert!(*rx.borrow() > before);
    }
}
