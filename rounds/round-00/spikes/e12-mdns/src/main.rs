//! E12 spike: can a fresh, never-allowed exe on a Public-profile NIC receive mDNS?
//! `qm <local-ip>`: bind 0.0.0.0:5353 (shared), join 224.0.0.251 on <local-ip>,
//!   send a multicast-response (QM) query and listen — needs inbound multicast.
//! `legacy <local-ip>`: send the query from an ephemeral port; RFC 6762 §6.7
//!   responders answer by unicast to that port (stateful reply path).
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

fn query(qu: bool) -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in ["_services", "_dns-sd", "_udp", "local"] {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 12]); // PTR
    q.extend_from_slice(&if qu { [0x80, 1] } else { [0, 1] });
    q
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("qm");
    let local: Ipv4Addr = args.get(2).and_then(|s| s.parse().ok()).expect("local ipv4");
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let bind_port = if mode == "qm" {
        sock.set_reuse_address(true)?;
        5353
    } else {
        0
    };
    sock.bind(&SocketAddr::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, bind_port)).into())?;
    if mode == "qm" {
        sock.join_multicast_v4(&GROUP, &local)?;
    }
    sock.set_multicast_if_v4(&local)?;
    sock.set_read_timeout(Some(Duration::from_millis(500)))?;
    let to = SocketAddr::from(SocketAddrV4::new(GROUP, 5353));
    let start = Instant::now();
    let mut sent = 0;
    let mut got = std::collections::BTreeMap::<String, (u32, usize)>::new();
    let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 9000];
    while start.elapsed() < Duration::from_secs(8) {
        if sent < 3 && start.elapsed() >= Duration::from_secs(sent * 2) {
            sock.send_to(&query(false), &to.into())?;
            sent += 1;
        }
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            let from = from.as_socket().map_or("?".into(), |a| a.to_string());
            let e = got.entry(from).or_default();
            e.0 += 1;
            e.1 += n;
        }
    }
    println!("{{\"mode\":\"{mode}\",\"local\":\"{local}\",\"queries_sent\":{sent},\"sources\":{}}}", got.len());
    for (src, (pk, bytes)) in &got {
        println!("{{\"from\":\"{src}\",\"packets\":{pk},\"bytes\":{bytes}}}");
    }
    Ok(())
}
