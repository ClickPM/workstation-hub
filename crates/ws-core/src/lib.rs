//! mTLS、SPKI 校验、会话与信道管理核心。
#![forbid(unsafe_code)]

pub mod channel;
pub mod client;
pub mod clipboard;
pub mod identity;
pub mod logic;
pub mod server;
pub mod tls;

/// 主机身份 = SHA-256(证书 SPKI)。
pub type HostId = ws_proto::config::hosts::SpkiSha256;
/// 控制连接 ALPN。
pub const ALPN_CONTROL: &[u8] = b"wsh/1";
/// 数据连接 ALPN。
pub const ALPN_DATA: &[u8] = b"wsh-data/1";
