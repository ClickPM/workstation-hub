//! 平台层；规则 6 允许的唯一 ws-daemon unsafe 区域。

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

use crate::sunshine::SunshineHost;

/// 当前进程 uid。
pub fn current_uid() -> u32 {
    // SAFETY: libc::getuid 没有输入指针、内存安全前置条件或线程安全约束，总是可安全调用。
    unsafe { libc::getuid() }
}

/// 当前平台的 Sunshine host 适配器。
pub fn sunshine_host() -> impl SunshineHost {
    #[cfg(target_os = "macos")]
    {
        macos::sunshine::MacSunshineHost::default()
    }
    #[cfg(target_os = "linux")]
    {
        linux::sunshine::LinuxSunshineHost::default()
    }
}
