//! macOS display power helpers. 本轮只提供能力，不在验收中主动睡眠或唤醒显示器。

use std::ffi::{CString, c_void};
use std::process::Command;
use std::ptr;
use std::time::Duration;

use objc2_core_graphics::{CGDisplayIsAsleep, CGMainDisplayID};
use thiserror::Error;

type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_IO_PM_USER_ACTIVE_LOCAL: u32 = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        cstr: *const std::ffi::c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionDeclareUserActivity(
        reason: CFStringRef,
        user_active_type: u32,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

#[derive(Debug, Error)]
pub enum PowerError {
    #[error("pmset displaysleepnow failed: {0}")]
    SleepCommand(String),
    #[error("IOPMAssertionDeclareUserActivity failed: {0}")]
    WakeAssertion(i32),
    #[error("failed to create CFString")]
    CFString,
    #[error("IOPMAssertionRelease failed: {0}")]
    ReleaseAssertion(i32),
}

/// 立即让显示器睡眠；本 handoff 不调用它（现场批次的最后实测项）。
pub fn display_sleep() -> Result<(), PowerError> {
    let status = Command::new("/usr/bin/pmset")
        .arg("displaysleepnow")
        .status()
        .map_err(|e| PowerError::SleepCommand(e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(PowerError::SleepCommand(format!("exit status {status}")))
    }
}

/// 通过用户活动 assertion 唤醒显示器，assertion 保持约 2 秒。
pub fn display_wake() -> Result<(), PowerError> {
    let reason = CString::new("ws-daemon display_wake").expect("static string has no NUL");
    // SAFETY: reason 是有效 NUL 结尾字符串；返回 CFString 遵循 Create 规则，下面精确 release 一次。
    let cf_reason =
        unsafe { CFStringCreateWithCString(ptr::null(), reason.as_ptr(), CF_STRING_ENCODING_UTF8) };
    if cf_reason.is_null() {
        return Err(PowerError::CFString);
    }
    let mut assertion = 0u32;
    // SAFETY: cf_reason 有效；assertion 指针可写。该 API 无额外线程约束。
    let rc = unsafe {
        IOPMAssertionDeclareUserActivity(cf_reason, K_IO_PM_USER_ACTIVE_LOCAL, &mut assertion)
    };
    // SAFETY: cf_reason 是本函数 Create 得到的 +1 对象，且只释放这一次。
    unsafe { CFRelease(cf_reason) };
    if rc != 0 {
        return Err(PowerError::WakeAssertion(rc));
    }
    std::thread::sleep(Duration::from_secs(2));
    // SAFETY: assertion 来自上方成功调用，且只在这里 release 一次。
    let rc = unsafe { IOPMAssertionRelease(assertion) };
    if rc != 0 {
        return Err(PowerError::ReleaseAssertion(rc));
    }
    Ok(())
}

/// 主显示器当前是否 asleep。
pub fn displays_asleep() -> bool {
    CGDisplayIsAsleep(CGMainDisplayID())
}
