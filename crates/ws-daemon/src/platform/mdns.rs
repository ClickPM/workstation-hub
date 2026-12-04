//! macOS / Linux mDNS 内核入站接口隔离。
//!
//! 仅本平台模块使用 `unsafe` 调用 `recvmsg` / `sendmsg`；核心层继续保持纯 DNS-SD
//! 解析与构造。入站只信任内核返回的真实 `if_index`，绝不按源 IP 子网猜测。

use std::collections::BTreeMap;
use std::ffi::CString;
use std::io;
use std::mem;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use tokio::task::JoinHandle;

use crate::mdns::MdnsInterfaceBinding;
use socket2::{Domain, Protocol, Socket, Type};
use ws_core::mdns::{MDNS_GROUP, MDNS_PORT, encode_advertisement, parse_dns_message};

#[derive(Clone)]
struct InterfacePlan {
    local_ip: Ipv4Addr,
    advertised_addrs: Vec<Ipv4Addr>,
}

/// 后台应答器；shutdown 先唤醒阻塞 `recvmsg`，再回收任务。
pub struct Responder {
    socket: Arc<std::net::UdpSocket>,
    task: Option<JoinHandle<()>>,
}

impl Responder {
    pub async fn shutdown(&mut self) {
        // SAFETY: self.socket 持有有效且仍打开的 UDP fd；shutdown 只内核唤醒接收端。
        let rc = unsafe { libc::shutdown(self.socket.as_raw_fd(), libc::SHUT_RDWR) };
        if rc != 0 {
            let _ = io::Error::last_os_error();
        }
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        // SAFETY: self.socket 持有有效 fd；shutdown 唤醒可能阻塞的 recvmsg。
        let _ = unsafe { libc::shutdown(self.socket.as_raw_fd(), libc::SHUT_RDWR) };
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn interface_index(name: &str) -> io::Result<u32> {
    let name = CString::new(name).map_err(|_| io::Error::other("invalid interface name"))?;
    // SAFETY: name 是当前调用栈上有效的 NUL 结尾字符串；if_nametoindex 只读取它。
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(index)
    }
}

fn enabled_packet_info(socket: &Socket) -> io::Result<()> {
    let fd = socket.as_raw_fd();
    let enabled: libc::c_int = 1;
    // SAFETY: fd 来自当前 socket，option 指向有效 c_int；setsockopt 只读取它们。
    let rc = unsafe {
        #[cfg(target_os = "macos")]
        {
            libc::setsockopt(
                fd,
                libc::IPPROTO_IP,
                libc::IP_RECVIF,
                (&enabled as *const libc::c_int).cast(),
                mem::size_of_val(&enabled) as libc::socklen_t,
            )
        }
        #[cfg(target_os = "linux")]
        {
            libc::setsockopt(
                fd,
                libc::IPPROTO_IP,
                libc::IP_PKTINFO,
                (&enabled as *const libc::c_int).cast(),
                mem::size_of_val(&enabled) as libc::socklen_t,
            )
        }
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn allowed_interface(
    index: u32,
    interfaces: &BTreeMap<u32, InterfacePlan>,
) -> Option<&InterfacePlan> {
    interfaces.get(&index)
}

fn source_address(from: &libc::sockaddr_in) -> SocketAddrV4 {
    SocketAddrV4::new(
        Ipv4Addr::from(u32::from_be(from.sin_addr.s_addr)),
        u16::from_be(from.sin_port),
    )
}

fn decode_packet_info(msg: &libc::msghdr) -> Option<u32> {
    // SAFETY: msg 来自 recvmsg 的合法控制缓冲区，CMSG_FIRSTHDR 只读取其首项。
    let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(msg) };
    while !cmsg.is_null() {
        // SAFETY: cmsg 来自 recvmsg 填充的 msghdr 控制缓冲区，CMSG_NXTHDR 只读取
        // 由内核保证边界合法的 cmsghdr 链。
        let header = unsafe { &*cmsg };
        if header.cmsg_level == libc::IPPROTO_IP {
            #[cfg(target_os = "macos")]
            if header.cmsg_type == libc::IP_RECVIF {
                // SAFETY: IP_RECVIF 的 cmsg data 是内核写入的 sockaddr_dl。
                let dl = unsafe { &*(libc::CMSG_DATA(cmsg).cast::<libc::sockaddr_dl>()) };
                return Some(u32::from(dl.sdl_index));
            }
            #[cfg(target_os = "linux")]
            if header.cmsg_type == libc::IP_PKTINFO {
                // SAFETY: IP_PKTINFO 的 cmsg data 是内核写入的 in_pktinfo。
                let info = unsafe { &*(libc::CMSG_DATA(cmsg).cast::<libc::in_pktinfo>()) };
                return Some(info.ipi_ifindex);
            }
        }
        // SAFETY: 同上，沿内核控制链前进；NULL 时停止。
        cmsg = unsafe { libc::CMSG_NXTHDR(msg, cmsg) };
    }
    None
}

fn send_response(
    socket: &std::net::UdpSocket,
    source: SocketAddrV4,
    if_index: u32,
    interface: &InterfacePlan,
    response: &[u8],
) -> io::Result<()> {
    // SAFETY: sockaddr_in 的所有位均有效，零初始化后立即写入所需字段。
    let mut destination: libc::sockaddr_in = unsafe { mem::zeroed() };
    destination.sin_family = libc::AF_INET as libc::sa_family_t;
    destination.sin_port = source.port().to_be();
    destination.sin_addr.s_addr = u32::from_ne_bytes(source.ip().octets());
    // SAFETY: in_pktinfo 的所有位均有效，零初始化后立即写入接口与源地址。
    let mut info: libc::in_pktinfo = unsafe { mem::zeroed() };
    info.ipi_ifindex = if_index;
    info.ipi_spec_dst.s_addr = u32::from_ne_bytes(interface.local_ip.octets());

    // SAFETY: CMSG_SPACE 是无指针输入的纯尺寸计算。
    let mut control =
        vec![0u8; unsafe { libc::CMSG_SPACE(mem::size_of::<libc::in_pktinfo>() as u32) } as usize];
    let mut iov = libc::iovec {
        iov_base: response.as_ptr().cast_mut().cast(),
        iov_len: response.len(),
    };
    // SAFETY: msghdr 的所有位均有效，零初始化后所有指针字段都会立即设置。
    let mut msg: libc::msghdr = unsafe { mem::zeroed() };
    msg.msg_name = (&mut destination as *mut libc::sockaddr_in).cast();
    msg.msg_namelen = mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
    msg.msg_iov = (&mut iov as *mut libc::iovec).cast();
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = control.len() as libc::socklen_t;

    // SAFETY: msg 所有指针均指向本栈有效对象；control 容量由 CMSG_SPACE 精确保证。
    let cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
    assert!(!cmsg.is_null(), "CMSG_SPACE must provide one header");
    // SAFETY: cmsg 位于刚分配的 control 缓冲区首项，写入 IP_PKTINFO 所需 cmsghdr。
    unsafe {
        (*cmsg).cmsg_level = libc::IPPROTO_IP;
        (*cmsg).cmsg_type = libc::IP_PKTINFO;
        (*cmsg).cmsg_len =
            libc::CMSG_LEN(mem::size_of::<libc::in_pktinfo>() as u32) as libc::socklen_t;
        std::ptr::copy_nonoverlapping(
            (&info as *const libc::in_pktinfo).cast(),
            libc::CMSG_DATA(cmsg),
            mem::size_of::<libc::in_pktinfo>(),
        );
        let rc = libc::sendmsg(socket.as_raw_fd(), &msg, 0);
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

fn serve_loop(
    socket: Arc<std::net::UdpSocket>,
    interfaces: BTreeMap<u32, InterfacePlan>,
    port: u16,
    spki_prefix: [u8; 8],
) {
    let mut buf = [0u8; 9021];
    let mut control = vec![0u8; 256];
    loop {
        // SAFETY: sockaddr_in 的所有位均有效，零初始化后由 recvmsg 填充。
        let mut from: libc::sockaddr_in = unsafe { mem::zeroed() };
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast(),
            iov_len: buf.len(),
        };
        // SAFETY: msghdr 的所有位均有效，零初始化后所有缓冲字段都会立即设置。
        let mut msg: libc::msghdr = unsafe { mem::zeroed() };
        msg.msg_name = (&mut from as *mut libc::sockaddr_in).cast();
        msg.msg_namelen = mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        msg.msg_iov = (&mut iov as *mut libc::iovec).cast();
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = control.len() as libc::socklen_t;
        // SAFETY: msg 的缓冲与长度均来自本栈有效对象，recvmsg 不会写入越界。
        let received = unsafe { libc::recvmsg(socket.as_raw_fd(), &mut msg, 0) };
        if received < 0 {
            let error = io::Error::last_os_error();
            if matches!(
                error.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) {
                continue;
            }
            return;
        }
        let Some(if_index) = decode_packet_info(&msg) else {
            continue;
        };
        let Some(interface) = allowed_interface(if_index, &interfaces) else {
            // 即使源 IP 与白名单接口同 / 重叠子网，也仅按内核 if_index 拒绝。
            continue;
        };
        let Ok(query) = parse_dns_message(&buf[..received as usize]) else {
            continue;
        };
        if !query.is_service_query() {
            continue;
        }
        let Ok(response) =
            encode_advertisement(&query, port, &interface.advertised_addrs, spki_prefix)
        else {
            continue;
        };
        let _ = send_response(
            &socket,
            source_address(&from),
            if_index,
            interface,
            &response,
        );
    }
}

/// 绑定通配 5353，仅加入白名单接口，并按内核入站 `if_index` 收发。
pub fn spawn_responder(
    interfaces: &[MdnsInterfaceBinding],
    port: u16,
    spki_prefix: [u8; 8],
) -> Result<Responder, String> {
    if port == 0 || interfaces.is_empty() {
        return Err("port and interfaces are required".into());
    }
    let mut plans = BTreeMap::<u32, InterfacePlan>::new();
    for interface in interfaces {
        let index = interface_index(&interface.name)
            .map_err(|error| format!("if_nametoindex({}) failed: {error}", interface.name))?;
        if plans
            .insert(
                index,
                InterfacePlan {
                    local_ip: interface.local_ip,
                    advertised_addrs: interface.advertised_addrs.clone(),
                },
            )
            .is_some()
        {
            return Err("duplicate mDNS interface index".into());
        }
    }

    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|error| error.to_string())?;
    socket
        .set_reuse_address(true)
        .map_err(|error| error.to_string())?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    socket
        .set_reuse_port(true)
        .map_err(|error| error.to_string())?;
    socket
        .bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())
        .map_err(|error| error.to_string())?;
    enabled_packet_info(&socket).map_err(|error| error.to_string())?;
    for (index, interface) in &plans {
        socket
            .join_multicast_v4(&MDNS_GROUP, &interface.local_ip)
            .map_err(|error| error.to_string())?;
        tracing::info!(interface = %index, bound = true, "mDNS responder bound by kernel if_index");
    }
    let socket: Arc<std::net::UdpSocket> = Arc::new(socket.into());
    let task_socket = socket.clone();
    let task =
        tokio::task::spawn_blocking(move || serve_loop(task_socket, plans, port, spki_prefix));
    Ok(Responder {
        socket,
        task: Some(task),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_allowlisted_kernel_ifindex_is_rejected_even_for_same_source_subnet() {
        let mut interfaces = BTreeMap::new();
        interfaces.insert(
            17,
            InterfacePlan {
                local_ip: Ipv4Addr::new(10, 0, 0, 2),
                advertised_addrs: vec![Ipv4Addr::new(10, 0, 0, 2)],
            },
        );
        assert!(allowed_interface(17, &interfaces).is_some());
        assert!(allowed_interface(18, &interfaces).is_none());
        // 两个接口可配置相同子网；allowed_interface 完全不看源 IP，因此不会误放行。
        assert!(allowed_interface(1, &interfaces).is_none());
    }
}
