//! 平台层；规则 6 允许的唯一 ws-daemon unsafe 区域。

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

use crate::sunshine::SunshineHost;

/// 当前进程 uid。
pub fn current_uid() -> u32 {
    // SAFETY: libc::getuid 没有输入指针、内存安全前置条件或线程安全约束，总是可安全调用。
    unsafe { libc::getuid() }
}

/// getifaddrs 单项：接口名、IP/prefix（仅 AF_INET/AF_INET6）、loopback 标志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixIfaddr {
    pub name: String,
    pub addr: Option<(std::net::IpAddr, u8)>,
    pub loopback: bool,
}

fn netmask_prefix_len(bytes: &[u8]) -> u8 {
    let mut prefix = 0u8;
    'outer: for byte in bytes {
        for bit in (0..8).rev() {
            if byte & (1 << bit) != 0 {
                prefix += 1;
            } else {
                break 'outer;
            }
        }
    }
    prefix
}

/// 共享 unix getifaddrs 枚举；包含 AF_LINK/AF_PACKET 等无 IP 的条目（只提供名字与 flags）。
pub fn unix_ifaddrs() -> Result<Vec<UnixIfaddr>, String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: head 是有效的输出指针；成功后链表由本函数末尾的 freeifaddrs 释放。
    let rc = unsafe { libc::getifaddrs(&mut head) };
    if rc != 0 {
        return Err(format!(
            "getifaddrs failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut out = Vec::new();
    let mut current = head;
    while !current.is_null() {
        // SAFETY: current 来自 getifaddrs 返回的有效链表节点，生命期覆盖整个循环。
        let ifa = unsafe { &*current };
        let name = if ifa.ifa_name.is_null() {
            String::new()
        } else {
            // SAFETY: ifa_name 是 getifaddrs 提供的 NUL 结尾字符串。
            unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned()
        };
        let loopback = (ifa.ifa_flags as u64) & (libc::IFF_LOOPBACK as u64) != 0;
        let mut addr = None;
        if !ifa.ifa_addr.is_null() {
            // SAFETY: ifa_addr 非空时指向有效 sockaddr；按 sa_family 分派读取对应结构。
            let family = unsafe { (*ifa.ifa_addr).sa_family };
            if family == libc::AF_INET as libc::sa_family_t {
                // SAFETY: family 为 AF_INET，sockaddr 实际是 sockaddr_in。
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = std::net::IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(
                    sin.sin_addr.s_addr,
                )));
                let prefix = if ifa.ifa_netmask.is_null() {
                    0
                } else {
                    // SAFETY: family 为 AF_INET，netmask 实际是 sockaddr_in。
                    let mask = unsafe { &*(ifa.ifa_netmask as *const libc::sockaddr_in) };
                    netmask_prefix_len(&u32::from_be(mask.sin_addr.s_addr).to_be_bytes())
                };
                addr = Some((ip, prefix));
            } else if family == libc::AF_INET6 as libc::sa_family_t {
                // SAFETY: family 为 AF_INET6，sockaddr 实际是 sockaddr_in6。
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let ip = std::net::IpAddr::V6(std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr));
                let prefix = if ifa.ifa_netmask.is_null() {
                    0
                } else {
                    // SAFETY: family 为 AF_INET6，netmask 实际是 sockaddr_in6。
                    let mask = unsafe { &*(ifa.ifa_netmask as *const libc::sockaddr_in6) };
                    netmask_prefix_len(&mask.sin6_addr.s6_addr)
                };
                addr = Some((ip, prefix));
            }
        }
        out.push(UnixIfaddr {
            name,
            addr,
            loopback,
        });
        current = ifa.ifa_next;
    }
    // SAFETY: head 是 getifaddrs 分配的链表头，只释放一次。
    unsafe { libc::freeifaddrs(head) };
    Ok(out)
}

/// 当前主机名（共享 unix gethostname）。
pub fn unix_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: buf 是 buf.len() 字节的有效可写内存；gethostname 最多写入 len 字节。
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]).into_owned();
    (!name.is_empty()).then_some(name)
}

/// 当前平台的 Sunshine host 适配器。
pub fn sunshine_host() -> impl SunshineHost {
    #[cfg(target_os = "macos")]
    {
        macos::sunshine::MacSunshineHost::default()
    }
    #[cfg(target_os = "linux")]
    {
        linux::sunshine::LinuxSunshineHost::default()
    }
}
