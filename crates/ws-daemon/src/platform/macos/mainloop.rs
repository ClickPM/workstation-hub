//! AppKit main run loop support. CG display reconfiguration callbacks only fire under this loop.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_core_graphics::{
    CGDisplayChangeSummaryFlags, CGDisplayReconfigurationCallBack,
    CGDisplayRegisterReconfigurationCallback,
};
use thiserror::Error;
use tokio::sync::{oneshot, watch};

static RUNNING: AtomicBool = AtomicBool::new(false);
static DISPLAY_CHANGES: OnceLock<watch::Sender<u64>> = OnceLock::new();

fn changes_sender() -> &'static watch::Sender<u64> {
    DISPLAY_CHANGES.get_or_init(|| watch::channel(0).0)
}

unsafe extern "C-unwind" fn reconfiguration_callback(
    _display: u32,
    flags: CGDisplayChangeSummaryFlags,
    _user_info: *mut std::ffi::c_void,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if flags == CGDisplayChangeSummaryFlags::BeginConfigurationFlag {
            return;
        }
        changes_sender().send_modify(|generation| *generation += 1);
    }));
}

/// 订阅显示器重配置 generation。初始值为 0，非 pure-begin 回调递增。
pub fn display_changes() -> watch::Receiver<u64> {
    changes_sender().subscribe()
}

/// 在当前主线程启动无界面 NSApplication run loop，并永不返回。
///
/// `body` 在 worker thread 执行；它返回后进程按返回码退出。因为该函数只应在
/// 进程 main thread 调用，非主线程调用会直接 panic（开发 harness 编程错误）。
pub fn run_app(body: impl FnOnce() -> i32 + Send + 'static) -> ! {
    let mtm = MainThreadMarker::new().expect("run_app must be called on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    let _ = changes_sender();
    let callback: CGDisplayReconfigurationCallBack = Some(reconfiguration_callback);
    // SAFETY: callback 是 'static extern C-unwind 函数且内部 catch_unwind；user_info 为 null 且 callback 不解引用。
    let _ = unsafe { CGDisplayRegisterReconfigurationCallback(callback, std::ptr::null_mut()) };
    RUNNING.store(true, Ordering::SeqCst);
    std::thread::spawn(move || {
        let code = body();
        std::process::exit(code);
    });
    app.finishLaunching();
    app.run();
    std::process::exit(0);
}

#[derive(Debug, Error)]
pub enum MainLoopError {
    #[error("AppKit main loop is not running")]
    NotRunning,
    #[error("main-thread reply channel closed")]
    ReplyClosed,
    #[error("main-thread closure panicked")]
    Panicked,
}

/// 在 AppKit main thread 执行闭包。已在 main thread 时内联执行；loop 未运行时返回 NotRunning。
pub async fn on_main<R: Send + 'static>(
    f: impl FnOnce(MainThreadMarker) -> R + Send + 'static,
) -> Result<R, MainLoopError> {
    if !RUNNING.load(Ordering::SeqCst) {
        return Err(MainLoopError::NotRunning);
    }
    if let Some(mtm) = MainThreadMarker::new() {
        return Ok(f(mtm));
    }
    let (tx, rx) = oneshot::channel();
    DispatchQueue::main().exec_async(move || {
        // 调用方超时放弃后 rx 已 drop；此时执行平台闭包既无接收者也可能触碰过期状态，直接跳过。
        if tx.is_closed() {
            return;
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mtm = MainThreadMarker::new().expect("dispatch main queue runs on the main thread");
            f(mtm)
        }))
        .map_err(|_| MainLoopError::Panicked);
        let _ = tx.send(result);
    });
    rx.await.map_err(|_| MainLoopError::ReplyClosed)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn on_main_before_loop_is_not_running() {
        if MainThreadMarker::new().is_none() {
            assert!(matches!(
                on_main(|_| 1).await,
                Err(MainLoopError::NotRunning)
            ));
        }
    }
}
