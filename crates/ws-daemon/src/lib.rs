#![deny(unsafe_code)]
//! ws-daemon 的 Sunshine 托管层。

#[cfg(target_os = "macos")]
pub mod capture;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod cli;
#[cfg(target_os = "macos")]
pub mod clipboard;
#[cfg(target_os = "macos")]
pub mod clipboard_files;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod config;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod display;
pub mod fsutil;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod local;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod mdns;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod net;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod paths;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(unsafe_code)]
pub mod platform;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod privacy;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod rpc;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod run;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod service;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod sunshine;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod trust;
