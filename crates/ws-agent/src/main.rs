//! Windows 后台进程；R3 实现。非 Windows 只编出空 main，让三平台 `cargo build --workspace` 都能过。

#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
fn main() {}
