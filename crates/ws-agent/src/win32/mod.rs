//! Win32 平台层；规则 6 允许 `unsafe` 的唯一位置（每处必须附 `// SAFETY:` 注释）。

#[cfg(all(windows, feature = "agent"))]
pub mod horizontal_scroll;
#[cfg(feature = "agent")]
pub mod ipc;

#[cfg(feature = "agent")]
pub mod atomic;
#[cfg(all(windows, feature = "agent"))]
pub mod clipboard;
#[cfg(feature = "agent")]
pub mod crash;
#[cfg(feature = "agent")]
pub mod ddc;
#[cfg(feature = "agent")]
pub mod dpapi;
#[cfg(feature = "agent")]
pub mod egress;
#[cfg(feature = "agent")]
pub mod sensors;
#[cfg(feature = "agent")]
pub mod watch;
#[cfg(feature = "agent")]
pub mod window;
