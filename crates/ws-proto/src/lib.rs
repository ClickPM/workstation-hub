//! 线协议、本地协议、配置 Schema 与错误码；R1 交付物 B 实现。
#![forbid(unsafe_code)]

#[macro_use]
mod codec;

pub mod clipboard;
pub mod config;
pub mod edid;
pub mod error_code;
pub mod frame;
pub mod local;
pub mod version;
pub mod wire;

pub use codec::RawCbor;
