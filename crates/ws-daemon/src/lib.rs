#![deny(unsafe_code)]
//! ws-daemon 的 Sunshine 托管层。

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod fsutil;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod paths;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(unsafe_code)]
pub mod platform;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod sunshine;
