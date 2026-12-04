//! Windows 后台进程库目标（裁定门 #8：`default-features = false` 仅暴露安全的管道客户端封装供 `ws-cli` 复用）。
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod win32;

#[cfg(feature = "agent")]
pub mod bootstrap;
#[cfg(feature = "agent")]
pub mod check;
#[cfg(all(windows, feature = "agent"))]
pub mod clipboard;
#[cfg(feature = "agent")]
pub mod clipboard_cache;
#[cfg(feature = "agent")]
pub mod discover;
#[cfg(feature = "agent")]
pub mod display;
#[cfg(feature = "agent")]
pub mod local_ipc;
#[cfg(feature = "agent")]
pub mod pair;
#[cfg(feature = "agent")]
pub mod paths;
#[cfg(feature = "agent")]
pub mod policy;
#[cfg(feature = "agent")]
pub mod registry;
#[cfg(feature = "agent")]
pub mod stream;
