//! Moonlight 串流窗口内的鼠标滚轮体验优化（Win32 原生实现）：
//!
//! 1. **MX Master 横向侧滚轮反转**：Moonlight 6.2.0 只提供纵/横滚轮一起反转的开关，
//!    无法单独反转横向侧滚轮；本模块仅在目标窗口为 `Moonlight.exe` (`SDL_app`) 时反转 `WM_MOUSEHWHEEL`。
//! 2. **修饰键缩放滚轮前沿量化（Ctrl / Win / Alt + 纵滚轮）**：Logi Options+ 平滑滚动与高精度滚轮
//!    在缩放时会把一格物理滚轮拆成多段微增量及惯性尾波，经 Moonlight/Sunshine 传到远端后容易丢小包、
//!    产生延迟与过度缩放；本模块仅在 `Moonlight.exe` 窗口内按住 `Ctrl`/`Win`/`Alt` 滚动时，
//!    对非整格碎片执行前沿触发的 `±120` 整格量化，标准有级滚轮（`±120` 整倍数）直接零开销透传。
//!
//! 架构保证：
//! - **零卡顿**：非滚轮事件（`WM_MOUSEMOVE`、按键）仅做整数比较即透传；
//!   钩子回调内不做磁盘 I/O、不枚举进程、不调用 `SendInput`，微秒级返回。
//! - **零死锁**：绝不在 `WH_MOUSE_LL` 回调内同步调用 `SendInput`（避免与 `Logi Options+` 死锁），
//!   回调通过 `PostThreadMessageW` 非阻塞发给独立注入线程后再异步重注入带 `SELF_MARKER` 的事件。
//! - **兼容注入与原生设备**：仅按 `dwExtraInfo == SELF_MARKER` 识别自身重注入事件，
//!   同时兼容 `Logi Options+` 后台注入与原生 HID 设备。
//! - **精确作用范围**：按 Windows 滚轮路由规则（捕获窗口 / 悬停窗口 / 前台窗口）解析目标顶层窗口，
//!   仅当类名为 `SDL_app` 且进程映像为 `Moonlight.exe` 时生效，其余应用不受影响。

#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(windows)]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 本模块异步重注入滚轮事件的 `dwExtraInfo` 标记（ASCII `"WSHS"`），
/// 与 Windows Touch/Pen 签名 `0xFF51_5700` 无交集。
const SELF_MARKER: usize = 0x5753_4853;

/// Windows 标准单格滚轮增量。
pub(crate) const WHEEL_DELTA: i32 = 120;

/// 平滑滚轮缩放的前沿触发阈值（1/4 格，首段微动即响应，避免等满 120 带来明显迟滞）。
pub(crate) const ZOOM_LEADING_THRESHOLD: i32 = 30;

/// 缩放滚轮静止超过该时长后重置残余累加器。
pub(crate) const ZOOM_IDLE_RESET: Duration = Duration::from_millis(250);

/// 单次事件最多输出的标准滚轮格数（O(1) 截断，防止异常大值溢出）。
const MAX_ZOOM_DETENTS_PER_EVENT: i32 = 12;

/// `"SDL_app"` 的 UTF-16 常量，避免在钩子热路径上做堆分配。
const SDL_APP_CLASS_UTF16: [u16; 7] = [
    b'S' as u16,
    b'D' as u16,
    b'L' as u16,
    b'_' as u16,
    b'a' as u16,
    b'p' as u16,
    b'p' as u16,
];

/// `"moonlight.exe"` 的小写 ASCII 字节，供 UTF-16 文件名零分配比对。
const MOONLIGHT_EXE_LOWER: &[u8] = b"moonlight.exe";

/// 确保同一进程内最多只安装一个全局低级鼠标钩子实例。
#[cfg(windows)]
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 当前独立注入线程的 Win32 线程 ID；未就绪或停止时为 `0`。
#[cfg(windows)]
static INJECTOR_THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// `Ctrl`/`Win`/`Alt` + 纵滚轮的量化决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoomWheelDecision {
    /// 无需改写（如标准有级滚轮整格 `±120`），零开销原样透传。
    PassThrough,
    /// 吞掉尚未成格的平滑滚轮碎片或同格惯性尾波。
    Swallow,
    /// 吞掉原碎片并异步注入整格 `±120 * k` 纵滚轮事件。
    Inject(i16),
}

/// 修饰键缩放场景下的平滑纵滚轮前沿离散量化器。
#[derive(Debug, Clone)]
pub(crate) struct ZoomWheelQuantizer {
    accum: i32,
    last_dir: i8,
    last_at: Option<Instant>,
}

impl Default for ZoomWheelQuantizer {
    fn default() -> Self {
        Self::new()
    }
}

impl ZoomWheelQuantizer {
    pub(crate) const fn new() -> Self {
        Self {
            accum: 0,
            last_dir: 0,
            last_at: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.accum = 0;
        self.last_dir = 0;
        self.last_at = None;
    }

    pub(crate) fn feed(&mut self, delta: i16, now: Instant) -> ZoomWheelDecision {
        if delta == 0 {
            return ZoomWheelDecision::PassThrough;
        }
        if self
            .last_at
            .is_some_and(|last| now.saturating_duration_since(last) >= ZOOM_IDLE_RESET)
        {
            self.accum = 0;
            self.last_dir = 0;
        }
        let d = i32::from(delta);
        let dir = if d > 0 { 1 } else { -1 };

        // 标准有级滚轮（累加器空闲且恰好是 120 整倍数）直接零开销透传。
        if self.accum == 0 && d % WHEEL_DELTA == 0 {
            self.last_dir = dir;
            self.last_at = Some(now);
            return ZoomWheelDecision::PassThrough;
        }

        if self.last_dir != 0 && self.last_dir != dir {
            self.accum = 0;
        }
        self.last_dir = dir;
        self.last_at = Some(now);

        let cap = WHEEL_DELTA * MAX_ZOOM_DETENTS_PER_EVENT;
        self.accum = self.accum.saturating_add(d).clamp(-cap, cap);

        if dir > 0 && self.accum >= ZOOM_LEADING_THRESHOLD {
            let detents = ((self.accum - ZOOM_LEADING_THRESHOLD) / WHEEL_DELTA + 1)
                .min(MAX_ZOOM_DETENTS_PER_EVENT);
            self.accum -= detents * WHEEL_DELTA;
            let out =
                (detents * WHEEL_DELTA).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            ZoomWheelDecision::Inject(out)
        } else if dir < 0 && self.accum <= -ZOOM_LEADING_THRESHOLD {
            let detents = (((-self.accum) - ZOOM_LEADING_THRESHOLD) / WHEEL_DELTA + 1)
                .min(MAX_ZOOM_DETENTS_PER_EVENT);
            self.accum += detents * WHEEL_DELTA;
            let out =
                (-(detents * WHEEL_DELTA)).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            ZoomWheelDecision::Inject(out)
        } else {
            ZoomWheelDecision::Swallow
        }
    }
}

/// 从 `MSLLHOOKSTRUCT.mouseData` 高 16 位提取有符号滚轮增量。
pub(crate) fn extract_wheel_delta(mouse_data: u32) -> i16 {
    ((mouse_data >> 16) as u16) as i16
}

/// 反转非零滚轮增量（`i16::MIN` 饱和到 `i16::MAX` 防止溢出；`0` 返回 `None` 透传）。
pub(crate) fn invert_wheel_delta(delta: i16) -> Option<i16> {
    if delta == 0 {
        None
    } else {
        Some(delta.saturating_neg())
    }
}

/// 将有符号 `i16` 增量无损编码进 `WPARAM` 低 16 位。
pub(crate) fn encode_delta_wparam(delta: i16) -> usize {
    (delta as u16) as usize
}

/// 从 `WPARAM` 低 16 位无损解码有符号 `i16` 增量。
pub(crate) fn decode_delta_wparam(wparam: usize) -> i16 {
    (wparam as u16) as i16
}

/// 判断 UTF-16 窗口类名是否为 Moonlight 流窗口类名 `"SDL_app"`。
pub(crate) fn is_sdl_app_class_utf16(class_name: &[u16]) -> bool {
    class_name == SDL_APP_CLASS_UTF16
}

/// 判断 UTF-16 进程完整路径的基名是否为 `Moonlight.exe`（ASCII 大小写不敏感，零分配）。
pub(crate) fn is_moonlight_image_path_utf16(path: &[u16]) -> bool {
    let start = path
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
        .map_or(0, |idx| idx + 1);
    let file_name = &path[start..];
    if file_name.len() != MOONLIGHT_EXE_LOWER.len() {
        return false;
    }
    file_name
        .iter()
        .zip(MOONLIGHT_EXE_LOWER.iter())
        .all(|(&utf16_ch, &expected)| {
            utf16_ch <= 0x7F && (utf16_ch as u8).to_ascii_lowercase() == expected
        })
}

/// 由 `ws-agent` 持有生命周期的横向滚动反转器。
pub struct HorizontalScrollInverter {
    inner: Option<InverterInner>,
}

#[cfg(windows)]
struct InverterInner {
    hook_tid: u32,
    injector_tid: u32,
    hook_thread: Option<JoinHandle<()>>,
    injector_thread: Option<JoinHandle<()>>,
}

#[cfg(not(windows))]
struct InverterInner;

impl HorizontalScrollInverter {
    /// 启动原生 `WH_MOUSE_LL` 钩子线程与异步 `SendInput` 注入线程。
    ///
    /// 失败仅返回错误文本，不阻止 `ws-agent` 正常启动。
    pub fn start() -> Result<Self, String> {
        #[cfg(windows)]
        {
            imp::start()
        }
        #[cfg(not(windows))]
        {
            Err("horizontal scroll inverter is only available on Windows".to_owned())
        }
    }

    /// 精确停止钩子线程与注入线程并回收全部句柄（不阻塞 Tokio worker）。
    pub async fn shutdown(&mut self) {
        if let Some(inner) = self.inner.take() {
            let _ = tokio::task::spawn_blocking(move || stop_inner(inner)).await;
        }
    }
}

impl Drop for HorizontalScrollInverter {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            stop_inner(inner);
        }
    }
}

fn stop_inner(inner: InverterInner) {
    #[cfg(windows)]
    {
        imp::stop_inner(inner);
    }
    #[cfg(not(windows))]
    {
        let _ = inner;
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::mpsc;
    use std::thread;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_HWHEEL,
        MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GA_ROOT, GUITHREADINFO, GWL_EXSTYLE, GetAncestor,
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetWindowLongW,
        GetWindowRect, GetWindowThreadProcessId, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
        PostThreadMessageW, SPI_GETMOUSEWHEELROUTING, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SetWindowsHookExW, SystemParametersInfoW, TranslateMessage, UnhookWindowsHookEx,
        WH_MOUSE_LL, WM_APP, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT, WS_EX_LAYERED,
        WS_EX_TRANSPARENT, WindowFromPoint,
    };
    use windows::core::PWSTR;

    /// 钩子线程投递给独立注入线程的自定义消息（`wParam` 携带已反转的横滚 `i16` delta）。
    const WM_INJECT_HWHEEL: u32 = WM_APP + 1;
    /// 钩子线程投递给独立注入线程的自定义消息（`wParam` 携带已量化的缩放纵滚 `i16` delta）。
    const WM_INJECT_VWHEEL: u32 = WM_APP + 2;

    /// `SPI_GETMOUSEWHEELROUTING` 返回 `0` 表示仅焦点窗口滚动，非零表示悬停滚动。
    const MOUSEWHEEL_ROUTING_FOCUS: u32 = 0;

    thread_local! {
        /// 钩子线程本地单槽缓存：`(hwnd, pid, is_moonlight)`，避免连续滚轮刻度重复打开进程句柄。
        static TARGET_CACHE: Cell<(isize, u32, bool)> = const { Cell::new((0, 0, false)) };
        /// 钩子线程本地修饰键缩放纵滚轮前沿量化器。
        static ZOOM_QUANTIZER: RefCell<ZoomWheelQuantizer> = const { RefCell::new(ZoomWheelQuantizer::new()) };
    }

    pub(super) fn start() -> Result<HorizontalScrollInverter, String> {
        if ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("horizontal scroll inverter already active".to_owned());
        }

        match start_threads() {
            Ok(inner) => Ok(HorizontalScrollInverter { inner: Some(inner) }),
            Err(err) => {
                INJECTOR_THREAD_ID.store(0, Ordering::Release);
                ACTIVE.store(false, Ordering::Release);
                Err(err)
            }
        }
    }

    fn start_threads() -> Result<InverterInner, String> {
        // 1. 先启动独立异步注入线程并确保其 Win32 消息队列已建立。
        let (inj_tx, inj_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let injector_thread = thread::Builder::new()
            .name("ws-hscroll-inject".to_owned())
            .spawn(move || run_injector_loop(inj_tx))
            .map_err(|err| format!("spawn horizontal scroll injector thread failed: {err}"))?;

        let injector_tid = match inj_rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(err)) => {
                let _ = injector_thread.join();
                return Err(err);
            }
            Err(_) => {
                let _ = injector_thread.join();
                return Err("horizontal scroll injector thread exited before ready".to_owned());
            }
        };

        INJECTOR_THREAD_ID.store(injector_tid, Ordering::Release);

        // 2. 再启动低级鼠标钩子线程并确认 `SetWindowsHookExW` 安装成功。
        let (hook_tx, hook_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let hook_thread = match thread::Builder::new()
            .name("ws-hscroll-hook".to_owned())
            .spawn(move || run_hook_loop(hook_tx))
        {
            Ok(handle) => handle,
            Err(err) => {
                INJECTOR_THREAD_ID.store(0, Ordering::Release);
                post_quit(injector_tid);
                let _ = injector_thread.join();
                return Err(format!("spawn horizontal scroll hook thread failed: {err}"));
            }
        };

        let hook_tid = match hook_rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(err)) => {
                INJECTOR_THREAD_ID.store(0, Ordering::Release);
                let _ = hook_thread.join();
                post_quit(injector_tid);
                let _ = injector_thread.join();
                return Err(err);
            }
            Err(_) => {
                INJECTOR_THREAD_ID.store(0, Ordering::Release);
                let _ = hook_thread.join();
                post_quit(injector_tid);
                let _ = injector_thread.join();
                return Err("horizontal scroll hook thread exited before ready".to_owned());
            }
        };

        Ok(InverterInner {
            hook_tid,
            injector_tid,
            hook_thread: Some(hook_thread),
            injector_thread: Some(injector_thread),
        })
    }

    pub(super) fn stop_inner(mut inner: InverterInner) {
        // 先停钩子线程（卸载 WH_MOUSE_LL，保证不再产生新投递），再停注入线程。
        INJECTOR_THREAD_ID.store(0, Ordering::Release);
        post_quit(inner.hook_tid);
        if let Some(handle) = inner.hook_thread.take() {
            let _ = handle.join();
        }
        post_quit(inner.injector_tid);
        if let Some(handle) = inner.injector_thread.take() {
            let _ = handle.join();
        }
        ACTIVE.store(false, Ordering::Release);
    }

    fn post_quit(tid: u32) {
        if tid != 0 {
            // SAFETY: 向已创建消息队列的本进程工作线程投递 `WM_QUIT`，线程若已退出仅返回错误，无副作用。
            let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
    }

    fn ensure_thread_message_queue() {
        let mut msg = MSG::default();
        // SAFETY: `PeekMessageW(..., PM_NOREMOVE)` 在当前线程无消息时强制建立 Win32 线程消息队列，无副作用。
        let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
    }

    fn run_injector_loop(ready_tx: mpsc::SyncSender<Result<u32, String>>) {
        ensure_thread_message_queue();
        // SAFETY: `GetCurrentThreadId` 返回当前线程的 Win32 线程 ID，无前置条件。
        let tid = unsafe { GetCurrentThreadId() };
        let _ = ready_tx.send(Ok(tid));

        let mut msg = MSG::default();
        // SAFETY: `GetMessageW` 仅读写本线程栈上的 `msg`，空闲时在内核态阻塞等待，零轮询。
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            if msg.message == WM_INJECT_HWHEEL {
                let inverted = decode_delta_wparam(msg.wParam.0);
                if inverted != 0 {
                    send_wheel(MOUSEEVENTF_HWHEEL, inverted);
                }
            } else if msg.message == WM_INJECT_VWHEEL {
                let quantized = decode_delta_wparam(msg.wParam.0);
                if quantized != 0 {
                    send_wheel(MOUSEEVENTF_WHEEL, quantized);
                }
            }
        }
    }

    fn send_wheel(flags: MOUSE_EVENT_FLAGS, delta: i16) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: i32::from(delta) as u32,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: SELF_MARKER,
                },
            },
        };
        // SAFETY: `input` 为有效栈上 `INPUT` 结构体，长度与 `size_of::<INPUT>()` 精确匹配；
        // 本函数只在独立注入线程运行，绝不在 `WH_MOUSE_LL` 回调线程上调用。
        let _ = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    }

    fn run_hook_loop(ready_tx: mpsc::SyncSender<Result<u32, String>>) {
        // `MSLLHOOKSTRUCT.pt` 始终采用 Per-Monitor 物理屏幕坐标；
        // 将钩子线程设为 Per-Monitor V2，确保多屏高分屏下 `WindowFromPoint`/`GetWindowRect`
        // 与 `info.pt` 坐标系完全一致，且不影响进程内其他线程。
        // SAFETY: 仅修改当前专用钩子线程的 DPI 感知上下文，无内存安全前提条件。
        let _ = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        ensure_thread_message_queue();
        // SAFETY: `GetModuleHandleW(None)` 返回当前可执行文件模块句柄，无所有权转移。
        let hmod = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
        // SAFETY: `low_level_mouse_proc` 具有 `'static` 生命周期且在本线程消息循环运行期间持续有效，
        // 退出前必调用 `UnhookWindowsHookEx` 卸载。
        let hook = match unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), hmod, 0)
        } {
            Ok(hhook) => hhook,
            Err(err) => {
                let _ = ready_tx.send(Err(format!("SetWindowsHookExW(WH_MOUSE_LL) failed: {err}")));
                return;
            }
        };

        // SAFETY: `GetCurrentThreadId` 无前置条件。
        let tid = unsafe { GetCurrentThreadId() };
        let _ = ready_tx.send(Ok(tid));

        let mut msg = MSG::default();
        // SAFETY: `GetMessageW` 驱动 `WH_MOUSE_LL` 回调派发，空闲时在内核态阻塞，零轮询。
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            // SAFETY: `msg` 为 `GetMessageW` 刚填充的有效消息。
            let _ = unsafe { TranslateMessage(&msg) };
            // SAFETY: `msg` 为 `GetMessageW` 刚填充的有效消息。
            let _ = unsafe { DispatchMessageW(&msg) };
        }

        // SAFETY: `hook` 由本线程刚安装的 `SetWindowsHookExW` 返回且仅卸载一次。
        let _ = unsafe { UnhookWindowsHookEx(hook) };
        TARGET_CACHE.with(|cache| cache.set((0, 0, false)));
        ZOOM_QUANTIZER.with(|q| q.borrow_mut().reset());
    }

    fn zoom_modifier_active() -> bool {
        // SAFETY: `GetAsyncKeyState` 只读查询内核共享按键状态表，无锁无分配，微秒级返回。
        unsafe {
            GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
                || GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
                || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0
        }
    }

    unsafe extern "system" fn low_level_mouse_proc(
        ncode: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let msg = wparam.0 as u32;
        // 绝大多数事件是 WM_MOUSEMOVE / 按键，整数比较直接透传，零开销不卡鼠标。
        if ncode < 0 || (msg != WM_MOUSEHWHEEL && msg != WM_MOUSEWHEEL) {
            // SAFETY: `CallNextHookEx` 对 `None` 句柄与原样参数透传安全。
            return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
        }

        if lparam.0 == 0 {
            // SAFETY: 原样透传。
            return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
        }

        // SAFETY: `ncode >= 0` 的 `WH_MOUSE_LL` 回调中，Windows 保证 `lparam` 指向有效 `MSLLHOOKSTRUCT`。
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };

        // 本模块异步重注入的事件带 `SELF_MARKER`，直接透传避免循环处理。
        if info.dwExtraInfo == SELF_MARKER {
            // SAFETY: 原样透传。
            return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
        }

        let delta = extract_wheel_delta(info.mouseData);

        if msg == WM_MOUSEHWHEEL {
            let Some(inverted) = invert_wheel_delta(delta) else {
                // SAFETY: 零增量事件原样透传。
                return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
            };

            if is_moonlight_wheel_target(info.pt) {
                let injector_tid = INJECTOR_THREAD_ID.load(Ordering::Acquire);
                if injector_tid != 0 {
                    // SAFETY: `PostThreadMessageW` 非阻塞投递整数 `WPARAM` 到独立注入线程，绝不死锁。
                    if unsafe {
                        PostThreadMessageW(
                            injector_tid,
                            WM_INJECT_HWHEEL,
                            WPARAM(encode_delta_wparam(inverted)),
                            LPARAM(0),
                        )
                    }
                    .is_ok()
                    {
                        return LRESULT(1);
                    }
                }
            }
        } else {
            // WM_MOUSEWHEEL：仅在按住 Ctrl/Win/Alt 且目标为 Moonlight 串流窗口时量化平滑缩放碎片；
            // 普通纵滚轮与标准有级滚轮整格（±120）零开销直接透传。
            if !zoom_modifier_active() || !is_moonlight_wheel_target(info.pt) {
                ZOOM_QUANTIZER.with(|q| q.borrow_mut().reset());
                // SAFETY: 非缩放或非 Moonlight 目标原样透传。
                return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
            }

            let decision = ZOOM_QUANTIZER.with(|q| q.borrow_mut().feed(delta, Instant::now()));
            match decision {
                ZoomWheelDecision::PassThrough => {}
                ZoomWheelDecision::Swallow => return LRESULT(1),
                ZoomWheelDecision::Inject(quantized) => {
                    let injector_tid = INJECTOR_THREAD_ID.load(Ordering::Acquire);
                    if injector_tid != 0 {
                        // SAFETY: `PostThreadMessageW` 非阻塞投递量化后的整格增量到独立注入线程。
                        if unsafe {
                            PostThreadMessageW(
                                injector_tid,
                                WM_INJECT_VWHEEL,
                                WPARAM(encode_delta_wparam(quantized)),
                                LPARAM(0),
                            )
                        }
                        .is_ok()
                        {
                            return LRESULT(1);
                        }
                    }
                }
            }
        }

        // SAFETY: 非 Moonlight 目标、透传或投递失败时原样放行，绝不吞掉正常滚轮事件。
        unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
    }

    fn hover_wheel_routing_enabled() -> bool {
        let mut routing: u32 = 1;
        // SAFETY: `routing` 为有效可写 `u32`，符合 `SPI_GETMOUSEWHEELROUTING` 文档要求。
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETMOUSEWHEELROUTING,
                0,
                Some((&mut routing as *mut u32).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        !ok || routing != MOUSEWHEEL_ROUTING_FOCUS
    }

    fn resolve_wheel_target_hwnd(pt: POINT) -> Option<HWND> {
        // SAFETY: `GetForegroundWindow` 无副作用，无前台窗口时返回空句柄。
        let fg = unsafe { GetForegroundWindow() };

        // 若前台线程持有鼠标捕获（如相对鼠标锁定模式），滚轮路由到捕获窗口所属顶层窗口。
        if !fg.is_invalid() {
            let mut fg_pid = 0u32;
            // SAFETY: `fg` 非空，`fg_pid` 为有效可写本地变量。
            let fg_tid = unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) };
            if fg_tid != 0 {
                let mut gui = GUITHREADINFO {
                    cbSize: size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                // SAFETY: `gui.cbSize` 已正确填写，查询 GUI 线程信息无副作用。
                if unsafe { GetGUIThreadInfo(fg_tid, &mut gui) }.is_ok()
                    && !gui.hwndCapture.is_invalid()
                {
                    // SAFETY: `gui.hwndCapture` 非空，`GetAncestor` 仅查询其顶层根窗口。
                    let root = unsafe { GetAncestor(gui.hwndCapture, GA_ROOT) };
                    return Some(if root.is_invalid() { fg } else { root });
                }
            }
        }

        // Windows 10/11 默认开启悬停滚动非活动窗口：优先按光标所在顶层窗口判定，
        // 双屏下悬停在 Moonlight 上也能生效，悬停在其他应用上时绝不误伤。
        if hover_wheel_routing_enabled() {
            // SAFETY: `WindowFromPoint` 接受虚拟屏幕坐标 `pt`，无命中时返回空句柄。
            let under = unsafe { WindowFromPoint(pt) };
            if !under.is_invalid() {
                // SAFETY: `under` 非空，`GetAncestor` 仅查询其顶层根窗口。
                let root = unsafe { GetAncestor(under, GA_ROOT) };
                let target = if root.is_invalid() { under } else { root };
                if !target.is_invalid() {
                    // 跨进程 `WindowFromPoint` 可能命中鼠标穿透的透明覆盖层（如 OSD/输入法浮层）；
                    // 若前台窗口包含该坐标则回退到前台窗口，避免穿透层屏蔽 Moonlight 识别。
                    if is_click_through_overlay(target)
                        && !fg.is_invalid()
                        && hwnd_contains_point(fg, pt)
                    {
                        return Some(fg);
                    }
                    return Some(target);
                }
            }
        }

        if fg.is_invalid() { None } else { Some(fg) }
    }

    fn is_click_through_overlay(hwnd: HWND) -> bool {
        // SAFETY: `GetWindowLongW` 仅读取窗口扩展样式，无副作用。
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        let click_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        (ex_style & click_through) == click_through
    }

    fn hwnd_contains_point(hwnd: HWND, pt: POINT) -> bool {
        let mut rect = RECT::default();
        // SAFETY: `rect` 为有效可写栈变量。
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return false;
        }
        pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
    }

    fn is_moonlight_wheel_target(pt: POINT) -> bool {
        let Some(hwnd) = resolve_wheel_target_hwnd(pt) else {
            return false;
        };
        is_moonlight_stream_window(hwnd)
    }

    fn is_moonlight_stream_window(hwnd: HWND) -> bool {
        let mut class_buf = [0u16; 32];
        // SAFETY: `class_buf` 为有效可写栈缓冲区，长度为 `class_buf.len()`。
        let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
        if class_len <= 0 || !is_sdl_app_class_utf16(&class_buf[..class_len as usize]) {
            return false;
        }

        let mut pid = 0u32;
        // SAFETY: `hwnd` 有效，`pid` 为有效可写本地变量。
        let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return false;
        }

        let hwnd_key = hwnd.0 as isize;
        TARGET_CACHE.with(|cache| {
            let (cached_hwnd, cached_pid, cached_match) = cache.get();
            if cached_hwnd == hwnd_key && cached_pid == pid {
                return cached_match;
            }
            let matched = is_moonlight_process(pid);
            cache.set((hwnd_key, pid, matched));
            matched
        })
    }

    fn is_moonlight_process(pid: u32) -> bool {
        // SAFETY: 仅申请 `PROCESS_QUERY_LIMITED_INFORMATION` 只读权限，函数返回前必关闭句柄。
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return false;
        };
        let mut path_buf = [0u16; 512];
        let mut len = path_buf.len() as u32;
        // SAFETY: `handle` 为刚打开的有效进程句柄，`path_buf` 容量与 `len` 一致。
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        // SAFETY: `handle` 由 `OpenProcess` 返回且此后不再使用。
        let _ = unsafe { CloseHandle(handle) };
        if !ok {
            return false;
        }
        let slice_len = (len as usize).min(path_buf.len());
        is_moonlight_image_path_utf16(&path_buf[..slice_len])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn wheel_delta_extraction_inversion_and_wparam_roundtrip() {
        assert_eq!(extract_wheel_delta(120u32 << 16), 120);
        assert_eq!(extract_wheel_delta(((-120i16) as u16 as u32) << 16), -120);
        assert_eq!(extract_wheel_delta(0), 0);

        assert_eq!(invert_wheel_delta(120), Some(-120));
        assert_eq!(invert_wheel_delta(-120), Some(120));
        assert_eq!(invert_wheel_delta(15), Some(-15));
        assert_eq!(invert_wheel_delta(-30), Some(30));
        assert_eq!(invert_wheel_delta(0), None);
        assert_eq!(invert_wheel_delta(i16::MIN), Some(i16::MAX));

        for sample in [i16::MIN, -240, -120, -1, 0, 1, 120, 240, i16::MAX] {
            assert_eq!(decode_delta_wparam(encode_delta_wparam(sample)), sample);
        }
    }

    #[test]
    fn sdl_class_and_moonlight_image_path_matching() {
        assert!(is_sdl_app_class_utf16(&to_utf16("SDL_app")));
        assert!(!is_sdl_app_class_utf16(&to_utf16("sdl_app")));
        assert!(!is_sdl_app_class_utf16(&to_utf16("Qt672QWindowIcon")));
        assert!(!is_sdl_app_class_utf16(&[]));

        assert!(is_moonlight_image_path_utf16(&to_utf16(
            r"C:\Users\Click\AppData\Local\Programs\Moonlight\6.2.0\Moonlight.exe"
        )));
        assert!(is_moonlight_image_path_utf16(&to_utf16(
            r"D:\工具\moonlight.EXE"
        )));
        assert!(is_moonlight_image_path_utf16(&to_utf16("Moonlight.exe")));
        assert!(!is_moonlight_image_path_utf16(&to_utf16(
            r"C:\Program Files\Other\MoonlightHelper.exe"
        )));
        assert!(!is_moonlight_image_path_utf16(&to_utf16(
            r"C:\Windows\explorer.exe"
        )));
    }

    #[test]
    fn zoom_wheel_quantizer_passes_discrete_and_quantizes_smooth_scroll() {
        let mut q = ZoomWheelQuantizer::new();
        let t0 = Instant::now();

        // 标准有级滚轮整格 ±120 直接零开销透传。
        assert_eq!(q.feed(120, t0), ZoomWheelDecision::PassThrough);
        assert_eq!(
            q.feed(-120, t0 + Duration::from_millis(20)),
            ZoomWheelDecision::PassThrough
        );
        assert_eq!(
            q.feed(240, t0 + Duration::from_millis(40)),
            ZoomWheelDecision::PassThrough
        );
        assert_eq!(
            q.feed(0, t0 + Duration::from_millis(50)),
            ZoomWheelDecision::PassThrough
        );

        // MX Master + Logi Options+ 平滑滚轮（1 物理格拆成 8 × 15 + 尾波 6, 4, 2, 1）：
        let t1 = t0 + Duration::from_millis(400); // 超过 250ms 空闲自动重置
        assert_eq!(q.feed(15, t1), ZoomWheelDecision::Swallow);
        // 第 2 段即达前沿阈值 30 -> 立即注入 +120，无明显迟滞！
        assert_eq!(
            q.feed(15, t1 + Duration::from_millis(10)),
            ZoomWheelDecision::Inject(120)
        );
        // 剩余 6 × 15 + 尾波 6, 4, 2, 1 全部吸收，绝不抖动过冲。
        for i in 2..8 {
            assert_eq!(
                q.feed(15, t1 + Duration::from_millis(i * 10)),
                ZoomWheelDecision::Swallow
            );
        }
        for (idx, tail) in [6, 4, 2, 1].into_iter().enumerate() {
            assert_eq!(
                q.feed(tail, t1 + Duration::from_millis(90 + (idx as u64) * 10)),
                ZoomWheelDecision::Swallow
            );
        }

        // 反向微动立即重置并响应：
        assert_eq!(
            q.feed(-15, t1 + Duration::from_millis(140)),
            ZoomWheelDecision::Swallow
        );
        assert_eq!(
            q.feed(-15, t1 + Duration::from_millis(150)),
            ZoomWheelDecision::Inject(-120)
        );

        // 连续两格快速滚动（30, 60, 60, 30）：
        let t2 = t1 + Duration::from_millis(500);
        assert_eq!(q.feed(30, t2), ZoomWheelDecision::Inject(120));
        assert_eq!(
            q.feed(60, t2 + Duration::from_millis(10)),
            ZoomWheelDecision::Swallow
        );
        assert_eq!(
            q.feed(60, t2 + Duration::from_millis(20)),
            ZoomWheelDecision::Inject(120)
        );
        // 显式 reset 清空残余累加器，极端值 O(1) 截断不溢出。
        q.reset();
        assert_eq!(
            q.feed(i16::MAX, t2 + Duration::from_millis(50)),
            ZoomWheelDecision::Inject((WHEEL_DELTA * MAX_ZOOM_DETENTS_PER_EVENT) as i16)
        );
        q.reset();
        assert_eq!(
            q.feed(i16::MIN, t2 + Duration::from_millis(60)),
            ZoomWheelDecision::Inject((-(WHEEL_DELTA * MAX_ZOOM_DETENTS_PER_EVENT)) as i16)
        );
    }

    #[test]
    fn self_marker_does_not_collide_with_touch_pen_signature() {
        const MI_WP_SIGNATURE: usize = 0xFF51_5700;
        const SIGNATURE_MASK: usize = 0xFFFF_FF00;
        assert_ne!(SELF_MARKER & SIGNATURE_MASK, MI_WP_SIGNATURE);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_inverter_starts_rejects_duplicate_and_shuts_down_cleanly() {
        let mut first = HorizontalScrollInverter::start().expect("start inverter");
        assert!(
            HorizontalScrollInverter::start().is_err(),
            "duplicate inverter must be rejected"
        );
        first.shutdown().await;

        let mut second = HorizontalScrollInverter::start().expect("restart inverter");
        second.shutdown().await;
    }
}
