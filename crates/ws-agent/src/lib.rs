//! Windows 后台进程库目标（裁定门 #8：`default-features = false` 仅暴露安全的管道客户端封装供 `ws-cli` 复用）。
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod win32;

#[cfg(feature = "agent")]
pub mod check;
#[cfg(feature = "agent")]
pub mod paths;
#[cfg(feature = "agent")]
pub mod registry;
