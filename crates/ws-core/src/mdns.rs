//! 精简 RFC 6762 § 6.7 DNS-SD 发现与接口白名单应答器。
//!
//! 客户端只绑定临时端口、绝不加入组播组；服务端只绑定调用方明确允许的
//! 本地 IPv4 接口，并且只发布固定的服务名与 `v=1` / SPKI 前缀。

use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket as StdUdpSocket};
use std::time::Duration;
use thiserror::Error;
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// mDNS 组播地址。
pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// mDNS 端口。
pub const MDNS_PORT: u16 = 5353;
/// 本项目 DNS-SD 服务名。
pub const SERVICE_NAME: &str = "_workstation-hub._udp.local.";
/// 固定实例名，不泄露主机名或 OS。
pub const INSTANCE_NAME: &str = "wsh._workstation-hub._udp.local.";
/// 固定 SRV target，不泄露主机名或 OS。
pub const SRV_TARGET: &str = "wsh.local.";
/// DNS 类 IN。
pub const CLASS_IN: u16 = 1;
/// A 记录。
pub const TYPE_A: u16 = 1;
/// PTR 记录。
pub const TYPE_PTR: u16 = 12;
/// TXT 记录。
pub const TYPE_TXT: u16 = 16;
/// SRV 记录。
pub const TYPE_SRV: u16 = 33;
/// ANY 查询。
pub const TYPE_ANY: u16 = 255;

/// legacy 查询首次发送失败后的重试间隔。
const QUERY_RETRY_DELAY: Duration = Duration::from_millis(350);

/// mDNS 错误。
#[derive(Debug, Error)]
pub enum MdnsError {
    /// socket I/O 失败。
    #[error("mDNS I/O error: {0}")]
    Io(String),
    /// DNS 报文非法。
    #[error("invalid mDNS message: {0}")]
    Parse(String),
    /// 接口或发布配置非法。
    #[error("invalid mDNS configuration: {0}")]
    Config(String),
}

fn parse_error(message: impl Into<String>) -> MdnsError {
    MdnsError::Parse(message.into())
}

/// DNS 问题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsQuestion {
    /// 规范化后的完整域名。
    pub name: String,
    /// QTYPE。
    pub qtype: u16,
    /// QCLASS。
    pub qclass: u16,
}

/// DNS 资源记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsRecord {
    /// owner 名。
    pub name: String,
    /// TYPE。
    pub rrtype: u16,
    /// CLASS。
    pub class: u16,
    /// TTL。
    pub ttl: u32,
    /// RDATA。
    pub rdata: Vec<u8>,
}

/// 已解析的 DNS 报文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsMessage {
    /// 事务 ID。
    pub id: u16,
    /// flags。
    pub flags: u16,
    /// 问题列表。
    pub questions: Vec<DnsQuestion>,
    /// 应答记录。
    pub answers: Vec<DnsRecord>,
    /// authority 记录。
    pub authority: Vec<DnsRecord>,
    /// additional 记录。
    pub additional: Vec<DnsRecord>,
}

impl DnsMessage {
    /// 是否响应帧。
    pub fn is_response(&self) -> bool {
        self.flags & 0x8000 != 0
    }

    /// 是否查询本项目服务名、实例 SRV/TXT 或固定 target A 记录。
    pub fn is_service_query(&self) -> bool {
        !self.is_response()
            && self.questions.iter().any(|question| {
                question.qclass == CLASS_IN
                    && match question.qtype {
                        TYPE_PTR | TYPE_ANY => {
                            question.name.eq_ignore_ascii_case(SERVICE_NAME)
                                || question.name.eq_ignore_ascii_case(INSTANCE_NAME)
                                || question.name.eq_ignore_ascii_case(SRV_TARGET)
                        }
                        TYPE_SRV | TYPE_TXT => question.name.eq_ignore_ascii_case(INSTANCE_NAME),
                        TYPE_A => question.name.eq_ignore_ascii_case(SRV_TARGET),
                        _ => false,
                    }
            })
    }
}

fn read_u16(input: &[u8], pos: &mut usize) -> Result<u16, MdnsError> {
    if input.len().saturating_sub(*pos) < 2 {
        return Err(parse_error("truncated u16"));
    }
    let value = u16::from_be_bytes([input[*pos], input[*pos + 1]]);
    *pos += 2;
    Ok(value)
}

fn read_u32(input: &[u8], pos: &mut usize) -> Result<u32, MdnsError> {
    if input.len().saturating_sub(*pos) < 4 {
        return Err(parse_error("truncated u32"));
    }
    let value = u32::from_be_bytes(input[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(value)
}

/// 解码 DNS 名称；压缩指针必须向后，天然拒绝指针环。
fn decode_name(input: &[u8], pos: &mut usize) -> Result<String, MdnsError> {
    let original = *pos;
    let mut cursor = *pos;
    let mut labels = Vec::new();
    let mut total = 0usize;
    let mut end_pos = None;
    loop {
        if cursor >= input.len() {
            return Err(parse_error("truncated DNS name"));
        }
        let length = input[cursor];
        if length & 0xc0 == 0xc0 {
            if cursor + 1 >= input.len() {
                return Err(parse_error("truncated compression pointer"));
            }
            let pointer =
                usize::from((u16::from(length & 0x3f) << 8) | u16::from(input[cursor + 1]));
            if pointer >= cursor {
                return Err(parse_error("forward or cyclic compression pointer"));
            }
            if end_pos.is_none() {
                end_pos = Some(cursor + 2);
            }
            cursor = pointer;
            continue;
        }
        if length & 0xc0 != 0 {
            return Err(parse_error("reserved DNS label type"));
        }
        cursor += 1;
        if length == 0 {
            *pos = end_pos.unwrap_or(cursor);
            break;
        }
        if length > 63 {
            return Err(parse_error("DNS label exceeds 63 bytes"));
        }
        if input.len().saturating_sub(cursor) < usize::from(length) {
            return Err(parse_error("truncated DNS label"));
        }
        total = total
            .checked_add(usize::from(length) + 1)
            .ok_or_else(|| parse_error("DNS name too long"))?;
        if total > 255 {
            return Err(parse_error("DNS name exceeds 255 bytes"));
        }
        let label = std::str::from_utf8(&input[cursor..cursor + usize::from(length)])
            .map_err(|_| parse_error("DNS label is not UTF-8"))?;
        labels.push(label.to_owned());
        cursor += usize::from(length);
    }
    if labels.is_empty() {
        return Ok(".".to_owned());
    }
    let mut name = labels.join(".");
    name.push('.');
    if name.len() > 255 || original == *pos {
        return Err(parse_error("invalid DNS name"));
    }
    Ok(name)
}

fn encode_name(name: &str) -> Result<Vec<u8>, MdnsError> {
    if name.len() > 255 {
        return Err(MdnsError::Config("DNS name exceeds 255 bytes".into()));
    }
    let mut out = Vec::new();
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    if trimmed.is_empty() {
        out.push(0);
        return Ok(out);
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(MdnsError::Config("invalid DNS label length".into()));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(out)
}

fn parse_records(input: &[u8], pos: &mut usize, count: u16) -> Result<Vec<DnsRecord>, MdnsError> {
    let mut records = Vec::new();
    for _ in 0..count {
        let name = decode_name(input, pos)?;
        let rrtype = read_u16(input, pos)?;
        let class = read_u16(input, pos)?;
        let ttl = read_u32(input, pos)?;
        let rdlength = read_u16(input, pos)? as usize;
        if input.len().saturating_sub(*pos) < rdlength {
            return Err(parse_error("truncated RDATA"));
        }
        let mut rdata = input[*pos..*pos + rdlength].to_vec();
        if rrtype == TYPE_PTR {
            let mut name_pos = *pos;
            let name = decode_name(input, &mut name_pos)?;
            if name_pos != *pos + rdlength {
                return Err(parse_error("PTR RDATA must contain exactly one name"));
            }
            rdata = encode_name(&name)?;
        } else if rrtype == TYPE_SRV {
            if rdlength < 7 {
                return Err(parse_error("SRV RDATA is truncated"));
            }
            let mut name_pos = *pos + 6;
            let name = decode_name(input, &mut name_pos)?;
            if name_pos != *pos + rdlength {
                return Err(parse_error("SRV RDATA has trailing bytes"));
            }
            let mut canonical = Vec::with_capacity(6 + name.len() + 2);
            canonical.extend_from_slice(&rdata[..6]);
            canonical.extend_from_slice(&encode_name(&name)?);
            rdata = canonical;
        }
        *pos += rdlength;
        records.push(DnsRecord {
            name,
            rrtype,
            class,
            ttl,
            rdata,
        });
    }
    Ok(records)
}

/// 安全解析 DNS 报文；拒绝截断、越界、超长标签与压缩指针环。
pub fn parse_dns_message(input: &[u8]) -> Result<DnsMessage, MdnsError> {
    if input.len() < 12 {
        return Err(parse_error("DNS header is truncated"));
    }
    let mut pos = 0usize;
    let id = read_u16(input, &mut pos)?;
    let flags = read_u16(input, &mut pos)?;
    let qdcount = read_u16(input, &mut pos)?;
    let ancount = read_u16(input, &mut pos)?;
    let nscount = read_u16(input, &mut pos)?;
    let arcount = read_u16(input, &mut pos)?;
    if qdcount > 128 || ancount > 256 || nscount > 128 || arcount > 128 {
        return Err(parse_error("DNS section count exceeds safety limit"));
    }
    let mut questions = Vec::new();
    for _ in 0..qdcount {
        let name = decode_name(input, &mut pos)?;
        let qtype = read_u16(input, &mut pos)?;
        let qclass = read_u16(input, &mut pos)?;
        questions.push(DnsQuestion {
            name,
            qtype,
            qclass,
        });
    }
    let answers = parse_records(input, &mut pos, ancount)?;
    let authority = parse_records(input, &mut pos, nscount)?;
    let additional = parse_records(input, &mut pos, arcount)?;
    if pos != input.len() {
        return Err(parse_error("trailing bytes after DNS message"));
    }
    Ok(DnsMessage {
        id,
        flags,
        questions,
        answers,
        authority,
        additional,
    })
}

/// 构造 legacy 单播 PTR 查询。
pub fn encode_service_query() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&encode_name(SERVICE_NAME).expect("static DNS name"));
    out.extend_from_slice(&TYPE_PTR.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out
}

fn encode_record(out: &mut Vec<u8>, name: &str, rrtype: u16, ttl: u32, rdata: &[u8]) {
    out.extend_from_slice(&encode_name(name).expect("static DNS name"));
    out.extend_from_slice(&rrtype.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
}

/// 为合法服务查询构造广告应答；TXT 仅含 `v=1` 与 `spki=<16hex>`。
pub fn encode_advertisement(
    query: &DnsMessage,
    port: u16,
    addresses: &[Ipv4Addr],
    spki_prefix: [u8; 8],
) -> Result<Vec<u8>, MdnsError> {
    if !query.is_service_query() || port == 0 || addresses.len() > 32 {
        return Err(MdnsError::Config("invalid advertisement request".into()));
    }
    let mut records = Vec::new();
    let ptr = encode_name(INSTANCE_NAME).expect("static DNS name");
    records.push((TYPE_PTR, ptr));
    let mut srv = Vec::new();
    srv.extend_from_slice(&0u16.to_be_bytes());
    srv.extend_from_slice(&0u16.to_be_bytes());
    srv.extend_from_slice(&port.to_be_bytes());
    srv.extend_from_slice(&encode_name(SRV_TARGET).expect("static DNS name"));
    records.push((TYPE_SRV, srv));
    let spki = spki_prefix
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut txt = Vec::new();
    for value in ["v=1".to_owned(), format!("spki={spki}")] {
        if value.len() > 255 {
            return Err(MdnsError::Config("TXT value too long".into()));
        }
        txt.push(value.len() as u8);
        txt.extend_from_slice(value.as_bytes());
    }
    records.push((TYPE_TXT, txt));
    for address in addresses {
        if address.is_unspecified() || address.is_multicast() {
            return Err(MdnsError::Config("invalid advertised IPv4 address".into()));
        }
        records.push((TYPE_A, address.octets().to_vec()));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&query.id.to_be_bytes());
    out.extend_from_slice(&0x8400u16.to_be_bytes());
    out.extend_from_slice(&(query.questions.len() as u16).to_be_bytes());
    out.extend_from_slice(&(records.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    for question in &query.questions {
        out.extend_from_slice(&encode_name(&question.name)?);
        out.extend_from_slice(&question.qtype.to_be_bytes());
        out.extend_from_slice(&question.qclass.to_be_bytes());
    }
    for (index, (rrtype, rdata)) in records.into_iter().enumerate() {
        let name = match index {
            0 => SERVICE_NAME,
            1 | 2 => INSTANCE_NAME,
            _ => SRV_TARGET,
        };
        encode_record(&mut out, name, rrtype, 120, &rdata);
    }
    Ok(out)
}

fn parse_txt(rdata: &[u8]) -> Result<BTreeMap<String, String>, MdnsError> {
    let mut values = BTreeMap::new();
    let mut pos = 0usize;
    while pos < rdata.len() {
        let len = usize::from(rdata[pos]);
        pos += 1;
        if len == 0 || rdata.len().saturating_sub(pos) < len {
            return Err(parse_error("invalid TXT string"));
        }
        let text = std::str::from_utf8(&rdata[pos..pos + len])
            .map_err(|_| parse_error("TXT string is not UTF-8"))?;
        pos += len;
        if let Some((key, value)) = text.split_once('=')
            && values.insert(key.to_owned(), value.to_owned()).is_some()
        {
            return Err(parse_error("duplicate TXT key"));
        }
    }
    Ok(values)
}

/// 从应答中聚合 `spki_prefix -> socket addresses`；忽略非本项目或信息不完整的记录。
pub fn discovered_addresses(message: &DnsMessage) -> BTreeMap<String, BTreeSet<SocketAddr>> {
    let mut out = BTreeMap::new();
    if !message.is_response() {
        return out;
    }
    let mut instances = BTreeSet::new();
    for record in message.answers.iter().chain(message.additional.iter()) {
        if record.rrtype == TYPE_PTR && record.name.eq_ignore_ascii_case(SERVICE_NAME) {
            let mut pos = 0usize;
            if let Ok(instance) = decode_name(&record.rdata, &mut pos)
                && pos == record.rdata.len()
            {
                instances.insert(instance);
            }
        }
    }
    for instance in instances {
        let Some(srv) = message
            .answers
            .iter()
            .chain(message.additional.iter())
            .find(|record| {
                record.rrtype == TYPE_SRV && record.name.eq_ignore_ascii_case(&instance)
            })
        else {
            continue;
        };
        if srv.rdata.len() < 7 {
            continue;
        }
        let port = u16::from_be_bytes([srv.rdata[4], srv.rdata[5]]);
        if port == 0 {
            continue;
        }
        let mut target_pos = 6usize;
        let Ok(target) = decode_name(&srv.rdata, &mut target_pos) else {
            continue;
        };
        let Some(txt) = message
            .answers
            .iter()
            .chain(message.additional.iter())
            .find(|record| {
                record.rrtype == TYPE_TXT && record.name.eq_ignore_ascii_case(&instance)
            })
        else {
            continue;
        };
        let Ok(txt) = parse_txt(&txt.rdata) else {
            continue;
        };
        if txt.len() != 2 || txt.get("v").map(String::as_str) != Some("1") {
            continue;
        }
        let Some(prefix) = txt.get("spki") else {
            continue;
        };
        if prefix.len() != 16
            || !prefix
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            continue;
        }
        let entry = out.entry(prefix.clone()).or_default();
        for record in message
            .answers
            .iter()
            .chain(message.additional.iter())
            .filter(|record| record.rrtype == TYPE_A && record.name.eq_ignore_ascii_case(&target))
        {
            if record.rdata.len() == 4 {
                let octets: [u8; 4] = record.rdata[..4].try_into().unwrap();
                let ip = Ipv4Addr::from(octets);
                entry.insert(SocketAddr::V4(SocketAddrV4::new(ip, port)));
            }
        }
    }
    out
}

async fn query_to(
    bind_ip: Option<Ipv4Addr>,
    destination: SocketAddr,
    timeout: Duration,
) -> Result<BTreeMap<String, BTreeSet<SocketAddr>>, MdnsError> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|err| MdnsError::Io(err.to_string()))?;
    socket
        .set_nonblocking(true)
        .map_err(|err| MdnsError::Io(err.to_string()))?;
    let bind = bind_ip.unwrap_or(Ipv4Addr::UNSPECIFIED);
    socket
        .bind(&SocketAddr::new(bind.into(), 0).into())
        .map_err(|err| MdnsError::Io(err.to_string()))?;
    if bind_ip.is_some_and(|ip| !ip.is_unspecified()) {
        // Windows 默认路由可能是 Wi-Fi；显式 IP_MULTICAST_IF 才能从 USB4/有线接口发出。
        socket
            .set_multicast_if_v4(&bind)
            .map_err(|err| MdnsError::Io(err.to_string()))?;
    }
    let std: StdUdpSocket = socket.into();
    let socket = UdpSocket::from_std(std).map_err(|err| MdnsError::Io(err.to_string()))?;
    let query = encode_service_query();
    socket
        .send_to(&query, destination)
        .await
        .map_err(|err| MdnsError::Io(err.to_string()))?;
    let mut found: BTreeMap<String, BTreeSet<SocketAddr>> = BTreeMap::new();
    let started = tokio::time::Instant::now();
    let deadline = started + timeout;
    let mut retried = false;
    loop {
        let now = tokio::time::Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            break;
        }
        let wait = if retried {
            remaining
        } else {
            remaining.min(QUERY_RETRY_DELAY.saturating_sub(started.elapsed()))
        };
        let mut buf = vec![0u8; 9021];
        let received = tokio::time::timeout(wait, socket.recv_from(&mut buf)).await;
        match received {
            Ok(Ok((len, _source))) => {
                if let Ok(message) = parse_dns_message(&buf[..len]) {
                    for (prefix, addrs) in discovered_addresses(&message) {
                        found.entry(prefix).or_default().extend(addrs);
                    }
                }
            }
            Ok(Err(err)) => return Err(MdnsError::Io(err.to_string())),
            Err(_) => {
                if retried {
                    break;
                }
                retried = true;
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                // 单次 UDP 丢包时补发一次；仍使用同一个临时端口与允许出口。
                socket
                    .send_to(&query, destination)
                    .await
                    .map_err(|err| MdnsError::Io(err.to_string()))?;
            }
        }
    }
    Ok(found)
}

/// RFC 6762 § 6.7 legacy 单播查询：临时端口、不绑定 5353、不加入组播组。
pub async fn legacy_query(
    bind_ip: Option<Ipv4Addr>,
    timeout: Duration,
) -> Result<BTreeMap<String, BTreeSet<SocketAddr>>, MdnsError> {
    if bind_ip.is_some_and(|ip| ip.is_multicast()) {
        return Err(MdnsError::Config("invalid query bind address".into()));
    }
    query_to(
        bind_ip,
        SocketAddr::new(MDNS_GROUP.into(), MDNS_PORT),
        timeout,
    )
    .await
}

/// 服务端允许接口与发布地址。
#[derive(Clone, Debug)]
pub struct MdnsInterfaceBinding {
    /// 接口名，仅用于诊断与配置绑定。
    pub name: String,
    /// 本地 IPv4 接口地址。
    pub local_ip: Ipv4Addr,
    /// 该接口上实际监听的 IPv4 地址。
    pub advertised_addrs: Vec<Ipv4Addr>,
    /// 允许应答的 IPv4 子网（接口地址 + 子网掩码）；为空时仅允许本机地址。
    pub allowed_subnets: Vec<(Ipv4Addr, Ipv4Addr)>,
}

#[derive(Clone, Debug)]
struct InterfacePlan {
    name: String,
    local_ip: Ipv4Addr,
    advertised_addrs: Vec<Ipv4Addr>,
    allowed_subnets: BTreeSet<(Ipv4Addr, Ipv4Addr)>,
}

fn is_contiguous_ipv4_mask(mask: Ipv4Addr) -> bool {
    let host_bits = !u32::from(mask);
    host_bits & host_bits.wrapping_add(1) == 0
}

/// 同一物理接口的多个 IPv4 合并为一个 socket，避免重复应答与 `SO_REUSEPORT` 分流。
fn prepare_interfaces(
    interfaces: &[MdnsInterfaceBinding],
) -> Result<Vec<InterfacePlan>, MdnsError> {
    let mut plans: BTreeMap<String, InterfacePlan> = BTreeMap::new();
    for interface in interfaces {
        if interface.name.is_empty()
            || interface.local_ip.is_unspecified()
            || interface.local_ip.is_multicast()
            || interface.advertised_addrs.is_empty()
            || interface.advertised_addrs.len() > 32
            || interface
                .advertised_addrs
                .iter()
                .any(|ip| ip.is_unspecified() || ip.is_multicast())
            || interface.allowed_subnets.len() > 64
            || interface.allowed_subnets.iter().any(|(ip, mask)| {
                ip.is_unspecified() || ip.is_multicast() || !is_contiguous_ipv4_mask(*mask)
            })
        {
            return Err(MdnsError::Config("invalid interface binding".into()));
        }
        let plan = plans.entry(interface.name.clone()).or_insert_with(|| {
            let mut advertised_addrs = BTreeSet::new();
            advertised_addrs.extend(interface.advertised_addrs.iter().copied());
            InterfacePlan {
                name: interface.name.clone(),
                local_ip: interface.local_ip,
                advertised_addrs: advertised_addrs.into_iter().collect(),
                allowed_subnets: interface.allowed_subnets.iter().copied().collect(),
            }
        });
        for ip in &interface.advertised_addrs {
            if let Err(index) = plan.advertised_addrs.binary_search(ip) {
                plan.advertised_addrs.insert(index, *ip);
            }
        }
        plan.allowed_subnets
            .extend(interface.allowed_subnets.iter().copied());
        if plan.advertised_addrs.len() > 32 || plan.allowed_subnets.len() > 64 {
            return Err(MdnsError::Config("too many interface addresses".into()));
        }
        plan.local_ip = plan.advertised_addrs[0];
    }
    Ok(plans.into_values().collect())
}

/// mDNS 应答器句柄。
pub struct MdnsResponder {
    tasks: Vec<JoinHandle<()>>,
}

impl MdnsResponder {
    /// 停止全部接口应答任务。
    pub fn close(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.tasks.clear();
    }

    /// 停止并回收全部接口应答任务，确保优雅退出后没有后台任务残留。
    pub async fn shutdown(&mut self) {
        let tasks = std::mem::take(&mut self.tasks);
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
    }
}

impl Drop for MdnsResponder {
    fn drop(&mut self) {
        self.close();
    }
}

fn source_is_allowed(
    source: SocketAddr,
    local_ip: Ipv4Addr,
    allowed_subnets: &[(Ipv4Addr, Ipv4Addr)],
) -> bool {
    let SocketAddr::V4(v4) = source else {
        return false;
    };
    if allowed_subnets.is_empty() {
        return v4.ip() == &local_ip || v4.ip().is_loopback();
    }
    allowed_subnets.iter().any(|(ip, mask)| {
        (u32::from(*v4.ip()) & u32::from(*mask)) == (u32::from(*ip) & u32::from(*mask))
    })
}

async fn serve_interface(
    socket: UdpSocket,
    local_ip: Ipv4Addr,
    allowed_subnets: Vec<(Ipv4Addr, Ipv4Addr)>,
    port: u16,
    advertised_addrs: Vec<Ipv4Addr>,
    spki_prefix: [u8; 8],
) {
    let mut buf = vec![0u8; 9021];
    loop {
        let (len, source) = match socket.recv_from(&mut buf).await {
            Ok(value) => value,
            Err(_) => return,
        };
        if !source_is_allowed(source, local_ip, &allowed_subnets) {
            continue;
        }
        let Ok(query) = parse_dns_message(&buf[..len]) else {
            continue;
        };
        if !query.is_service_query() {
            continue;
        }
        let Ok(response) = encode_advertisement(&query, port, &advertised_addrs, spki_prefix)
        else {
            continue;
        };
        // 始终从绑定 5353 的 socket 单播回源，匹配 Windows Public 防火墙的 UDP 回包表。
        let _ = socket.send_to(&response, source).await;
    }
}

/// 按接口白名单启动 mDNS 应答器；任一接口绑定失败则整体失败并清理已绑定 socket。
pub fn spawn_mdns_responder(
    interfaces: &[MdnsInterfaceBinding],
    port: u16,
    spki_prefix: [u8; 8],
) -> Result<MdnsResponder, MdnsError> {
    if port == 0 || interfaces.is_empty() {
        return Err(MdnsError::Config("port and interfaces are required".into()));
    }
    let plans = prepare_interfaces(interfaces)?;
    let mut sockets = Vec::new();
    for interface in &plans {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        socket
            .set_reuse_address(true)
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        socket
            .set_reuse_port(true)
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        socket
            .set_nonblocking(true)
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        // 必须绑定通配地址，内核才会把 224.0.0.251 组播包投递给本 socket。
        socket
            .bind(&SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), MDNS_PORT).into())
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        // macOS 上 IP_BOUND_IF 会吞掉入站组播；入口隔离改由源地址子网白名单完成。
        socket
            .set_multicast_if_v4(&interface.local_ip)
            .map_err(|err| MdnsError::Io(err.to_string()))?;
        let join_addrs = if interface.allowed_subnets.is_empty() {
            BTreeSet::from([interface.local_ip])
        } else {
            interface
                .allowed_subnets
                .iter()
                .map(|(ip, _)| *ip)
                .collect()
        };
        for ip in join_addrs {
            socket
                .join_multicast_v4(&MDNS_GROUP, &ip)
                .map_err(|err| MdnsError::Io(err.to_string()))?;
        }
        let std: StdUdpSocket = socket.into();
        let socket = UdpSocket::from_std(std).map_err(|err| MdnsError::Io(err.to_string()))?;
        sockets.push((
            socket,
            interface.local_ip,
            interface.allowed_subnets.iter().copied().collect(),
            interface.advertised_addrs.clone(),
        ));
    }
    for interface in &plans {
        tracing::info!(interface = %interface.name, bound = true, "mDNS responder bound");
    }
    let tasks = sockets
        .into_iter()
        .map(|(socket, local_ip, allowed_subnets, addrs)| {
            tokio::spawn(serve_interface(
                socket,
                local_ip,
                allowed_subnets,
                port,
                addrs,
                spki_prefix,
            ))
        })
        .collect();
    Ok(MdnsResponder { tasks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    #[test]
    fn query_and_advertisement_roundtrip_with_only_allowed_txt() {
        let query = parse_dns_message(&encode_service_query()).unwrap();
        assert!(query.is_service_query());
        let response = encode_advertisement(
            &query,
            7443,
            &[Ipv4Addr::LOCALHOST],
            [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
        )
        .unwrap();
        let message = parse_dns_message(&response).unwrap();
        assert!(message.is_response());
        assert_eq!(message.answers.len(), 4);
        let txt = message
            .answers
            .iter()
            .find(|record| record.rrtype == TYPE_TXT)
            .unwrap();
        let values = parse_txt(&txt.rdata).unwrap();
        assert_eq!(values.get("v").map(String::as_str), Some("1"));
        assert_eq!(
            values.get("spki").map(String::as_str),
            Some("0123456789abcdef")
        );
        assert_eq!(values.len(), 2);
        assert_eq!(
            discovered_addresses(&message)["0123456789abcdef"],
            BTreeSet::from(["127.0.0.1:7443".parse().unwrap()])
        );
    }

    #[test]
    fn direct_srv_txt_and_a_queries_are_answered() {
        for (name, qtype) in [
            (INSTANCE_NAME, TYPE_SRV),
            (INSTANCE_NAME, TYPE_TXT),
            (SRV_TARGET, TYPE_A),
        ] {
            let mut packet = Vec::new();
            packet.extend_from_slice(&[0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
            packet.extend_from_slice(&encode_name(name).unwrap());
            packet.extend_from_slice(&qtype.to_be_bytes());
            packet.extend_from_slice(&CLASS_IN.to_be_bytes());
            let query = parse_dns_message(&packet).unwrap();
            assert!(query.is_service_query());
            assert!(encode_advertisement(&query, 7443, &[Ipv4Addr::LOCALHOST], [0xaa; 8]).is_ok());
        }
    }

    #[test]
    fn parser_rejects_pointer_loops_truncation_and_long_labels() {
        let mut pointer_loop = Vec::new();
        pointer_loop.extend_from_slice(&[0; 12]);
        pointer_loop.extend_from_slice(&[0xc0, 0x0c]);
        assert!(parse_dns_message(&pointer_loop).is_err());
        assert!(parse_dns_message(&[0; 11]).is_err());
        assert!(parse_dns_message(&encode_service_query()[..20]).is_err());
        let mut long_label = Vec::new();
        long_label.extend_from_slice(&[0; 12]);
        long_label.push(64);
        assert!(parse_dns_message(&long_label).is_err());
    }

    #[tokio::test]
    async fn legacy_query_uses_ephemeral_port_and_aggregates_local_loopback() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 9021];
            let (len, peer) = server.recv_from(&mut buf).await.unwrap();
            assert_ne!(peer.port(), MDNS_PORT);
            let query = parse_dns_message(&buf[..len]).unwrap();
            let response =
                encode_advertisement(&query, 7443, &[Ipv4Addr::LOCALHOST], [0xaa; 8]).unwrap();
            server.send_to(&response, peer).await.unwrap();
        });
        let found = timeout(
            Duration::from_secs(2),
            query_to(Some(Ipv4Addr::LOCALHOST), addr, Duration::from_millis(200)),
        )
        .await
        .unwrap()
        .unwrap();
        task.await.unwrap();
        assert_eq!(
            found["aaaaaaaaaaaaaaaa"],
            BTreeSet::from(["127.0.0.1:7443".parse().unwrap()])
        );
    }

    #[tokio::test]
    async fn legacy_query_retries_once_after_initial_packet_loss() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 9021];
            let (len, first_peer) = server.recv_from(&mut buf).await.unwrap();
            assert_ne!(first_peer.port(), MDNS_PORT);
            assert!(parse_dns_message(&buf[..len]).unwrap().is_service_query());

            // 丢弃首个查询，只应答 350ms 后的重试。
            let (len, second_peer) = server.recv_from(&mut buf).await.unwrap();
            assert_eq!(second_peer, first_peer);
            let query = parse_dns_message(&buf[..len]).unwrap();
            let response =
                encode_advertisement(&query, 7443, &[Ipv4Addr::LOCALHOST], [0xbb; 8]).unwrap();
            server.send_to(&response, second_peer).await.unwrap();
        });
        let found = timeout(
            Duration::from_secs(2),
            query_to(Some(Ipv4Addr::LOCALHOST), addr, Duration::from_millis(800)),
        )
        .await
        .unwrap()
        .unwrap();
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            found["bbbbbbbbbbbbbbbb"],
            BTreeSet::from(["127.0.0.1:7443".parse().unwrap()])
        );
    }

    #[test]
    fn same_interface_addresses_share_one_plan() {
        let bindings = [
            MdnsInterfaceBinding {
                name: "bridge0".into(),
                local_ip: Ipv4Addr::new(10, 0, 0, 2),
                advertised_addrs: vec![Ipv4Addr::new(10, 0, 0, 2)],
                allowed_subnets: vec![(
                    Ipv4Addr::new(10, 0, 0, 2),
                    Ipv4Addr::new(255, 255, 255, 0),
                )],
            },
            MdnsInterfaceBinding {
                name: "bridge0".into(),
                local_ip: Ipv4Addr::new(192, 168, 100, 169),
                advertised_addrs: vec![Ipv4Addr::new(192, 168, 100, 169)],
                allowed_subnets: vec![(
                    Ipv4Addr::new(192, 168, 100, 169),
                    Ipv4Addr::new(255, 255, 255, 0),
                )],
            },
        ];
        let plans = prepare_interfaces(&bindings).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].local_ip, Ipv4Addr::new(10, 0, 0, 2));
        assert_eq!(
            plans[0].advertised_addrs,
            vec![
                Ipv4Addr::new(10, 0, 0, 2),
                Ipv4Addr::new(192, 168, 100, 169)
            ]
        );
        assert_eq!(plans[0].allowed_subnets.len(), 2);
    }

    #[test]
    fn source_whitelist_allows_same_subnet_and_rejects_other_subnet() {
        let local_ip = Ipv4Addr::new(10, 0, 0, 2);
        let allowed = [(Ipv4Addr::new(10, 0, 0, 2), Ipv4Addr::new(255, 255, 255, 0))];
        assert!(source_is_allowed(
            "10.0.0.1:5353".parse().unwrap(),
            local_ip,
            &allowed,
        ));
        assert!(!source_is_allowed(
            "10.10.1.5:5353".parse().unwrap(),
            local_ip,
            &allowed,
        ));
        assert!(!source_is_allowed(
            "[fd00::1]:5353".parse().unwrap(),
            local_ip,
            &allowed,
        ));
        assert!(source_is_allowed(
            "127.0.0.1:5353".parse().unwrap(),
            local_ip,
            &[],
        ));
        assert!(!source_is_allowed(
            "10.0.0.1:5353".parse().unwrap(),
            local_ip,
            &[],
        ));
    }

    #[tokio::test]
    async fn responder_replies_to_allowed_source_and_drops_cross_subnet() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();
        let task = tokio::spawn(serve_interface(
            server,
            Ipv4Addr::LOCALHOST,
            vec![(Ipv4Addr::LOCALHOST, Ipv4Addr::new(255, 255, 255, 254))],
            7443,
            vec![Ipv4Addr::LOCALHOST],
            [0xcc; 8],
        ));

        let allowed = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        allowed
            .send_to(&encode_service_query(), server_addr)
            .await
            .unwrap();
        let mut buf = [0u8; 9021];
        let (len, source) = timeout(Duration::from_secs(1), allowed.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(source, server_addr);
        assert!(parse_dns_message(&buf[..len]).unwrap().is_response());

        task.abort();
        let _ = task.await;

        let denied_server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let denied_server_addr = denied_server.local_addr().unwrap();
        let denied_task = tokio::spawn(serve_interface(
            denied_server,
            Ipv4Addr::LOCALHOST,
            vec![(Ipv4Addr::new(10, 10, 0, 2), Ipv4Addr::new(255, 255, 255, 0))],
            7443,
            vec![Ipv4Addr::LOCALHOST],
            [0xcc; 8],
        ));
        let denied = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        denied
            .send_to(&encode_service_query(), denied_server_addr)
            .await
            .unwrap();
        assert!(
            timeout(Duration::from_millis(250), denied.recv_from(&mut buf))
                .await
                .is_err()
        );

        denied_task.abort();
        let _ = denied_task.await;
    }

    #[test]
    fn compression_pointer_to_earlier_name_is_accepted() {
        // header + question(name at 12, pointer at 27) + second question pointer to 12.
        let mut packet = Vec::new();
        packet.extend_from_slice(&[0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0]);
        packet.extend_from_slice(&encode_name(SERVICE_NAME).unwrap());
        packet.extend_from_slice(&TYPE_PTR.to_be_bytes());
        packet.extend_from_slice(&CLASS_IN.to_be_bytes());
        packet.extend_from_slice(&[0xc0, 0x0c]);
        packet.extend_from_slice(&TYPE_ANY.to_be_bytes());
        packet.extend_from_slice(&CLASS_IN.to_be_bytes());
        let message = parse_dns_message(&packet).unwrap();
        assert_eq!(message.questions.len(), 2);
        assert_eq!(message.questions[1].name, SERVICE_NAME);
    }
}
