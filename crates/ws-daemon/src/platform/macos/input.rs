//! macOS Sunshine 输入体验修复层（零 fork，纯 CoreGraphics EventTap 原地修正）。
//!
//! Sunshine（`libvirtualhid` `macos-virtual-hid-coregraphics`）在 macOS 上存在四处已知输入缺陷：
//! 1. **Caps Lock 失效**：将 `VKEY_CAPITAL (0x14)` 投递为 `KeyDown`/`KeyUp(kVK_CapsLock)` 而非
//!    `FlagsChanged` / `IOHIDSetModifierLockState`，且每次后续按键均以 `state.keyboard_flags`
//!    覆写事件 flags，清除 `kCGEventFlagMaskAlphaShift`。
//! 2. **滚轮丢失修饰键**：`MacosMouse::submit_scroll()` 忘记像 `post_mouse()` 一样附加
//!    `state.keyboard_flags`，导致 `Cmd`/`Ctrl`/`Option`/`Shift` + 滚轮在 AppKit/Chromium 下丢失修饰键。
//! 3. **缩放滚轮不跟手**：`submit_scroll()` 强制以 `kCGScrollEventUnitPixel` +
//!    `kCGScrollWheelEventIsContinuous = 1` + `scrollPhase = 0` 投递每格约 50 px 的伪触控板滚轮事件，
//!    在缩放场景下造成跳步、惯性拖尾与手势误判。
//! 4. **三击失效**：`submit_button()` 将 `kCGMouseEventClickState` 封顶为 2 且未校验点击距离。
//!
//! 本模块在独立有界线程的 `CFRunLoop` 上安装 `kCGSessionEventTap`（不订阅 `MouseMoved`，
//! 对高频指针移动零开销），仅按 `kCGEventSourceUnixProcessID` 精确过滤 Sunshine 进程事件，
//! 物理硬件输入（`source_pid == 0`）及其他应用完全不受影响；未授辅助功能权限时优雅降级。

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchQueueAttr};
use tracing::{info, warn};

// ── CoreGraphics / IOKit / Carbon 常量（均核对自 macOS SDK 头文件）────────

const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;

const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM: i32 = 1;

const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_KEY_UP: u32 = 11;
const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
const K_CG_EVENT_SCROLL_WHEEL: u32 = 22;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;
const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS_1: u32 = 11;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS_2: u32 = 12;
const K_CG_EVENT_SOURCE_UNIX_PROCESS_ID: u32 = 41;
const K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS: u32 = 88;
const K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS_1: u32 = 93;
const K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS_2: u32 = 94;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1: u32 = 96;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2: u32 = 97;
const K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE: u32 = 99;
const K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE: u32 = 123;

pub(crate) const K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT: u64 = 0x0001_0000;
pub(crate) const K_CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
pub(crate) const K_CG_EVENT_FLAG_MASK_CONTROL: u64 = 0x0004_0000;
pub(crate) const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
pub(crate) const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;

const NX_DEVICE_LCTL_KEY_MASK: u64 = 0x0000_0001;
const NX_DEVICE_LSHIFT_KEY_MASK: u64 = 0x0000_0002;
const NX_DEVICE_RSHIFT_KEY_MASK: u64 = 0x0000_0004;
const NX_DEVICE_LCMD_KEY_MASK: u64 = 0x0000_0008;
const NX_DEVICE_RCMD_KEY_MASK: u64 = 0x0000_0010;
const NX_DEVICE_LALT_KEY_MASK: u64 = 0x0000_0020;
const NX_DEVICE_RALT_KEY_MASK: u64 = 0x0000_0040;
const NX_DEVICE_RCTL_KEY_MASK: u64 = 0x0000_2000;

/// 需要从 Sunshine 键盘事件同步并补回滚轮事件的修饰键掩码（含左右设备位）。
pub(crate) const TRACKED_MODIFIER_MASK: u64 = K_CG_EVENT_FLAG_MASK_SHIFT
    | K_CG_EVENT_FLAG_MASK_CONTROL
    | K_CG_EVENT_FLAG_MASK_ALTERNATE
    | K_CG_EVENT_FLAG_MASK_COMMAND
    | NX_DEVICE_LSHIFT_KEY_MASK
    | NX_DEVICE_RSHIFT_KEY_MASK
    | NX_DEVICE_LCTL_KEY_MASK
    | NX_DEVICE_RCTL_KEY_MASK
    | NX_DEVICE_LALT_KEY_MASK
    | NX_DEVICE_RALT_KEY_MASK
    | NX_DEVICE_LCMD_KEY_MASK
    | NX_DEVICE_RCMD_KEY_MASK;

/// 触发画面缩放离散化的修饰键（Cmd / Ctrl / Option）。
pub(crate) const ZOOM_MODIFIER_MASK: u64 =
    K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_CONTROL | K_CG_EVENT_FLAG_MASK_ALTERNATE;

pub(crate) const K_VK_CAPS_LOCK: i64 = 0x39;

const K_IO_HID_PARAM_CONNECT_TYPE: u32 = 1;
const K_IO_HID_CAPS_LOCK_STATE: i32 = 1;

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT64_TYPE: i32 = 4;
const CF_NUMBER_FLOAT64_TYPE: i32 = 6;

const DEFAULT_SCROLLWHEEL_SCALING: f64 = 0.3125;
const DEFAULT_SCROLL_LINES_PER_DETENT: f64 = 5.0;
const DEFAULT_PIXELS_PER_LINE: i64 = 10;

/// `TISRomanSwitchState = 1` 下短按切中英文、长按切换大写的判定阈值（对齐 macOS 原生手感）。
const CAPS_LONG_PRESS_THRESHOLD: Duration = Duration::from_millis(400);
/// 若 Caps Lock KeyUp 异常丢失，超过此间隔的新 KeyDown 自动恢复为一次全新按下。
const CAPS_STALE_HOLD_TIMEOUT: Duration = Duration::from_millis(1500);
/// 触发 IOHID Caps Lock 后短窗内忽略迟到的硬件 FlagsChanged 回环，避免竞态回滚。
const CAPS_SELF_SYNC_GRACE: Duration = Duration::from_millis(80);
/// 缩放滚轮静止超过此时间后重置剩余累加器。
const ZOOM_SCROLL_IDLE_RESET: Duration = Duration::from_millis(250);
/// 连续多击最大时间间隔与指针漂移半径。
const MULTI_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(500);
const MULTI_CLICK_MAX_DISTANCE_PT: f64 = 5.0;
const MAX_ZOOM_STEPS_PER_EVENT: i64 = 12;

/// 与 `libvirtualhid` `macos_backend.cpp::scroll_lines_per_detent` 完全一致的换算公式。
pub(crate) fn scroll_lines_per_detent(scale: f64) -> i64 {
    let clamped = if scale.is_finite() {
        scale.clamp(0.0, 1.0)
    } else {
        DEFAULT_SCROLLWHEEL_SCALING
    };
    let lines_per_scale = (DEFAULT_SCROLL_LINES_PER_DETENT - 1.0) / DEFAULT_SCROLLWHEEL_SCALING;
    ((1.0 + clamped * lines_per_scale).ceil() as i64).max(1)
}

/// 识别官方或自定义安装路径下的 `Sunshine.app/Contents/MacOS/Sunshine`。
pub(crate) fn is_sunshine_executable_path(path: &str) -> bool {
    path == "/Applications/Sunshine.app/Contents/MacOS/Sunshine"
        || path.ends_with("/Sunshine.app/Contents/MacOS/Sunshine")
}

/// 缩放滚轮前沿离散量化器（O(1) 算术，零循环风险）。
///
/// 将 Sunshine 以 `kCGScrollEventUnitPixel` 投递的连续像素增量按 macOS 单格像素量 `detent_px`
/// 量化为离散滚轮格数：
/// - 离散滚轮一格（如 `50 px`）立即触发 `±1`，零延迟；
/// - 高精度平滑滚轮（如 MX Master 的 `6, 6, 6, ...`）在前沿（`detent_px / 4`）立即触发首步并吸收同格尾波；
/// - 方向反转或静止超过 `idle_reset` 立即清空残余累加，避免反向卡顿与惯性漂移。
#[derive(Debug, Clone)]
pub(crate) struct ZoomScrollQuantizer {
    detent_px: i64,
    leading_threshold_px: i64,
    idle_reset: Duration,
    accum_px: i64,
    last_dir: i8,
    last_at: Option<Instant>,
}

impl ZoomScrollQuantizer {
    pub(crate) fn new(detent_px: i64) -> Self {
        let detent = detent_px.max(10);
        let threshold = (detent / 4).max(1);
        Self {
            detent_px: detent,
            leading_threshold_px: threshold,
            idle_reset: ZOOM_SCROLL_IDLE_RESET,
            accum_px: 0,
            last_dir: 0,
            last_at: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.accum_px = 0;
        self.last_dir = 0;
        self.last_at = None;
    }

    pub(crate) fn feed(&mut self, delta_px: i64, now: Instant) -> i32 {
        if delta_px == 0 {
            return 0;
        }
        if self
            .last_at
            .is_some_and(|last| now.saturating_duration_since(last) >= self.idle_reset)
        {
            self.accum_px = 0;
            self.last_dir = 0;
        }
        let dir = if delta_px > 0 { 1 } else { -1 };
        if self.last_dir != 0 && self.last_dir != dir {
            self.accum_px = 0;
        }
        self.last_dir = dir;
        self.last_at = Some(now);

        let cap = self.detent_px.saturating_mul(MAX_ZOOM_STEPS_PER_EVENT);
        self.accum_px = self.accum_px.saturating_add(delta_px).clamp(-cap, cap);

        if dir > 0 && self.accum_px >= self.leading_threshold_px {
            let steps = ((self.accum_px - self.leading_threshold_px) / self.detent_px + 1)
                .min(MAX_ZOOM_STEPS_PER_EVENT);
            self.accum_px -= steps * self.detent_px;
            steps as i32
        } else if dir < 0 && self.accum_px <= -self.leading_threshold_px {
            let steps = (((-self.accum_px) - self.leading_threshold_px) / self.detent_px + 1)
                .min(MAX_ZOOM_STEPS_PER_EVENT);
            self.accum_px += steps * self.detent_px;
            -(steps as i32)
        } else {
            0
        }
    }
}

/// 左键多击计数器（校验时间间隔与空间距离，修复 Sunshine 封顶 2 击导致三击选行失效的问题）。
#[derive(Debug, Clone)]
pub(crate) struct MultiClickTracker {
    max_interval: Duration,
    max_distance_pt: f64,
    last_down_at: Option<Instant>,
    last_pos: (f64, f64),
    click_count: i64,
}

impl Default for MultiClickTracker {
    fn default() -> Self {
        Self {
            max_interval: MULTI_CLICK_MAX_INTERVAL,
            max_distance_pt: MULTI_CLICK_MAX_DISTANCE_PT,
            last_down_at: None,
            last_pos: (0.0, 0.0),
            click_count: 1,
        }
    }
}

impl MultiClickTracker {
    pub(crate) fn reset(&mut self) {
        self.last_down_at = None;
        self.click_count = 1;
    }

    pub(crate) fn on_left_down(&mut self, x: f64, y: f64, now: Instant) -> i64 {
        let within_time = self
            .last_down_at
            .is_some_and(|t| now.saturating_duration_since(t) <= self.max_interval);
        let within_dist = (x - self.last_pos.0).abs() <= self.max_distance_pt
            && (y - self.last_pos.1).abs() <= self.max_distance_pt;
        if within_time && within_dist {
            self.click_count = (self.click_count + 1).min(16);
        } else {
            self.click_count = 1;
        }
        self.last_down_at = Some(now);
        self.last_pos = (x, y);
        self.click_count
    }

    pub(crate) fn current_click_count(&self) -> i64 {
        self.click_count.max(1)
    }
}

/// 需在事件回调外异步执行的 Caps Lock 系统副作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapsSideEffect {
    /// 同步更新 IOHIDSystem Caps Lock 硬件锁状态。
    SetHidCapsLock(bool),
    /// `TISRomanSwitchState = 1` 下短按在 ABC 与上一个非拉丁输入法之间切换。
    ToggleRomanInputSource,
}

/// 事件状态机输出的纯指令；由薄 FFI 回调原地执行，绝不重投递循环。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventAction {
    PassThrough,
    Drop,
    SetFlags {
        flags: u64,
    },
    ConvertToFlagsChanged {
        flags: u64,
        side_effect: Option<CapsSideEffect>,
    },
    DropWithSideEffect(CapsSideEffect),
    RewriteDiscreteZoomScroll {
        flags: u64,
        lines: i32,
        pixels_per_line: i64,
    },
    SetClickCount {
        click_count: i64,
    },
}

fn apply_caps_flag(flags: u64, caps_on: bool) -> u64 {
    if caps_on {
        flags | K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT
    } else {
        flags & !K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT
    }
}

/// macOS Sunshine 输入修正纯状态机（与 CoreGraphics FFI 解耦，便于全覆盖单测）。
#[derive(Debug)]
pub(crate) struct SunshineInputState {
    active_sunshine_pid: Option<i32>,
    sunshine_modifiers: u64,
    caps_lock_on: bool,
    caps_key_held: bool,
    caps_press_roman_mode: bool,
    caps_long_press_fired: bool,
    caps_down_started_at: Option<Instant>,
    last_caps_down_event_at: Option<Instant>,
    last_caps_toggle_at: Option<Instant>,
    pixels_per_line: i64,
    zoom_quantizer: ZoomScrollQuantizer,
    multi_click: MultiClickTracker,
}

impl SunshineInputState {
    pub(crate) fn new(
        initial_caps_lock: bool,
        pixels_per_line: i64,
        lines_per_detent: i64,
    ) -> Self {
        let ppl = pixels_per_line.max(1);
        let detent_px = ppl.saturating_mul(lines_per_detent.max(1)).max(10);
        Self {
            active_sunshine_pid: None,
            sunshine_modifiers: 0,
            caps_lock_on: initial_caps_lock,
            caps_key_held: false,
            caps_press_roman_mode: false,
            caps_long_press_fired: false,
            caps_down_started_at: None,
            last_caps_down_event_at: None,
            last_caps_toggle_at: None,
            pixels_per_line: ppl,
            zoom_quantizer: ZoomScrollQuantizer::new(detent_px),
            multi_click: MultiClickTracker::default(),
        }
    }

    pub(crate) fn is_caps_key_held(&self) -> bool {
        self.caps_key_held
    }

    pub(crate) fn update_scroll_calibration(
        &mut self,
        pixels_per_line: i64,
        lines_per_detent: i64,
    ) {
        let ppl = pixels_per_line.max(1);
        let detent_px = ppl.saturating_mul(lines_per_detent.max(1)).max(10);
        self.pixels_per_line = ppl;
        self.zoom_quantizer = ZoomScrollQuantizer::new(detent_px);
    }

    pub(crate) fn on_sunshine_pid(&mut self, pid: i32) {
        if self.active_sunshine_pid != Some(pid) {
            self.active_sunshine_pid = Some(pid);
            self.sunshine_modifiers = 0;
            self.caps_key_held = false;
            self.caps_press_roman_mode = false;
            self.caps_long_press_fired = false;
            self.caps_down_started_at = None;
            self.last_caps_down_event_at = None;
            self.zoom_quantizer.reset();
            self.multi_click.reset();
        }
    }

    /// 与本机物理键盘 Caps Lock 保持同步，避免物理/远程混用时状态漂移。
    pub(crate) fn on_hardware_flags_changed(&mut self, flags: u64, now: Instant) {
        if self
            .last_caps_toggle_at
            .is_some_and(|t| now.saturating_duration_since(t) < CAPS_SELF_SYNC_GRACE)
        {
            return;
        }
        self.caps_lock_on = (flags & K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT) != 0;
    }

    pub(crate) fn handle_sunshine_key(
        &mut self,
        event_type: u32,
        keycode: i64,
        raw_flags: u64,
        roman_switch_enabled: bool,
        now: Instant,
    ) -> EventAction {
        // Sunshine 每次键盘事件都带完整的 state.keyboard_flags，直接同步即可零漂移。
        self.sunshine_modifiers = raw_flags & TRACKED_MODIFIER_MASK;

        if keycode == K_VK_CAPS_LOCK
            && matches!(event_type, K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP)
        {
            return self.handle_caps_lock_key(event_type, raw_flags, roman_switch_enabled, now);
        }

        if event_type == K_CG_EVENT_KEY_DOWN
            && self.caps_key_held
            && self
                .last_caps_down_event_at
                .is_some_and(|t| now.saturating_duration_since(t) >= CAPS_STALE_HOLD_TIMEOUT)
        {
            self.caps_key_held = false;
            self.caps_down_started_at = None;
            self.last_caps_down_event_at = None;
        }

        if self.caps_lock_on && (raw_flags & K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT) == 0 {
            EventAction::SetFlags {
                flags: raw_flags | K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
            }
        } else {
            EventAction::PassThrough
        }
    }

    fn handle_caps_lock_key(
        &mut self,
        event_type: u32,
        raw_flags: u64,
        roman_switch_enabled: bool,
        now: Instant,
    ) -> EventAction {
        if event_type == K_CG_EVENT_KEY_DOWN {
            if self.caps_key_held
                && self
                    .last_caps_down_event_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= CAPS_STALE_HOLD_TIMEOUT)
            {
                self.caps_key_held = false;
            }
            self.last_caps_down_event_at = Some(now);

            if !self.caps_key_held {
                self.caps_key_held = true;
                self.caps_down_started_at = Some(now);
                self.caps_long_press_fired = false;
                self.caps_press_roman_mode = roman_switch_enabled;

                if !roman_switch_enabled {
                    return self.toggle_caps_lock(raw_flags, now);
                }
                return EventAction::Drop;
            }

            // Sunshine 超过 key_repeat_delay(500ms) 会持续重发 KeyDown(57)：
            // 普通模式屏蔽重复；中英文切换模式下借长按触发一次大写锁定切换。
            if self.caps_press_roman_mode
                && !self.caps_long_press_fired
                && self
                    .caps_down_started_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= CAPS_LONG_PRESS_THRESHOLD)
            {
                self.caps_long_press_fired = true;
                return self.toggle_caps_lock(raw_flags, now);
            }
            return EventAction::Drop;
        }

        // K_CG_EVENT_KEY_UP(57)
        let was_held = self.caps_key_held;
        let held_for = self
            .caps_down_started_at
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();
        self.caps_key_held = false;
        self.caps_down_started_at = None;
        self.last_caps_down_event_at = None;

        if was_held && self.caps_press_roman_mode && !self.caps_long_press_fired {
            if held_for >= CAPS_LONG_PRESS_THRESHOLD {
                self.caps_long_press_fired = true;
                return self.toggle_caps_lock(raw_flags, now);
            }
            return EventAction::DropWithSideEffect(CapsSideEffect::ToggleRomanInputSource);
        }
        EventAction::Drop
    }

    fn toggle_caps_lock(&mut self, raw_flags: u64, now: Instant) -> EventAction {
        self.caps_lock_on = !self.caps_lock_on;
        self.last_caps_toggle_at = Some(now);
        let flags = apply_caps_flag(raw_flags | self.sunshine_modifiers, self.caps_lock_on);
        EventAction::ConvertToFlagsChanged {
            flags,
            side_effect: Some(CapsSideEffect::SetHidCapsLock(self.caps_lock_on)),
        }
    }

    pub(crate) fn handle_sunshine_scroll(
        &mut self,
        raw_flags: u64,
        point_delta_y: i64,
        point_delta_x: i64,
        now: Instant,
    ) -> EventAction {
        let merged_flags = raw_flags | self.sunshine_modifiers;
        let has_zoom_mod = (merged_flags & ZOOM_MODIFIER_MASK) != 0;

        if has_zoom_mod && point_delta_y != 0 && point_delta_x == 0 {
            let lines = self.zoom_quantizer.feed(point_delta_y, now);
            if lines == 0 {
                return EventAction::Drop;
            }
            return EventAction::RewriteDiscreteZoomScroll {
                flags: merged_flags,
                lines,
                pixels_per_line: self.pixels_per_line,
            };
        }

        self.zoom_quantizer.reset();
        if merged_flags != raw_flags {
            EventAction::SetFlags {
                flags: merged_flags,
            }
        } else {
            EventAction::PassThrough
        }
    }

    pub(crate) fn handle_sunshine_left_mouse(
        &mut self,
        is_down: bool,
        raw_flags: u64,
        x: f64,
        y: f64,
        now: Instant,
    ) -> EventAction {
        // `MacosMouse::post_mouse()` 会附带 `state.keyboard_flags`，顺带校准修饰键防漂移。
        self.sunshine_modifiers = raw_flags & TRACKED_MODIFIER_MASK;
        let click_count = if is_down {
            self.multi_click.on_left_down(x, y, now)
        } else {
            self.multi_click.current_click_count()
        };
        EventAction::SetClickCount { click_count }
    }
}

// ── CoreFoundation / CoreGraphics / ApplicationServices / IOKit / Carbon FFI ─

type CFAllocatorRef = *const c_void;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFMachPortRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CGEventRef = *mut c_void;
type CGEventSourceRef = *mut c_void;
type CGEventTapProxy = *mut c_void;
type CFTypeID = usize;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    static kCFPreferencesAnyApplication: CFStringRef;
    static kCFPreferencesCurrentUser: CFStringRef;
    static kCFPreferencesAnyHost: CFStringRef;

    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> bool;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberGetValue(number: CFTypeRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringGetDoubleValue(string: CFTypeRef) -> f64;
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        cstr: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFEqual(cf1: CFTypeRef, cf2: CFTypeRef) -> bool;
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> CFTypeRef;
    fn CFPreferencesCopyValue(
        key: CFStringRef,
        application_id: CFStringRef,
        user_name: CFStringRef,
        host_name: CFStringRef,
    ) -> CFTypeRef;
    fn CFMachPortCreateRunLoopSource(
        allocator: CFAllocatorRef,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFMachPortInvalidate(port: CFMachPortRef);
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetFlags(event: CGEventRef) -> u64;
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventSetType(event: CGEventRef, event_type: u32);
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: CGEventRef, field: u32, value: f64);
    fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
    fn CGEventSourceGetPixelsPerLine(source: CGEventSourceRef) -> f64;
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFTypeRef;
    fn IOServiceGetMatchingService(main_port: u32, matching: CFTypeRef) -> u32;
    fn IOServiceOpen(service: u32, owning_task: u32, connect_type: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOHIDGetModifierLockState(handle: u32, selector: i32, state: *mut bool) -> i32;
    fn IOHIDSetModifierLockState(handle: u32, selector: i32, state: bool) -> i32;
}

unsafe extern "C" {
    static mach_task_self_: u32;
}

fn current_mach_task() -> u32 {
    // SAFETY: `mach_task_self_` 是 macOS `libSystem` 在进程启动时初始化的当前任务 Mach 端口常量。
    unsafe { mach_task_self_ }
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyInputSourceCategory: CFStringRef;
    static kTISCategoryKeyboardInputSource: CFStringRef;
    static kTISPropertyInputSourceIsSelectCapable: CFStringRef;
    static kTISPropertyInputSourceIsASCIICapable: CFStringRef;
    static kTISPropertyInputSourceID: CFStringRef;

    fn TISCopyCurrentKeyboardInputSource() -> CFTypeRef;
    fn TISCopyCurrentASCIICapableKeyboardInputSource() -> CFTypeRef;
    fn TISCreateInputSourceList(properties: CFTypeRef, include_all_installed: bool) -> CFArrayRef;
    fn TISGetInputSourceProperty(source: CFTypeRef, property_key: CFStringRef) -> CFTypeRef;
    fn TISSelectInputSource(source: CFTypeRef) -> i32;
}

/// 当前进程是否已获 macOS 辅助功能（Accessibility）权限；只读查询，绝不弹出系统提示框。
pub fn is_accessibility_trusted() -> bool {
    // SAFETY: `AXIsProcessTrusted` 无参数、只读查询 TCC 信任状态，不触发弹窗。
    unsafe { AXIsProcessTrusted() }
}

fn read_hid_caps_lock_state() -> Option<bool> {
    let mut result = None;
    let service_name = CString::new("IOHIDSystem").expect("static string");
    // SAFETY: `IOServiceMatching` 消费有效 NUL 结尾 C 字符串；所有权移交给 `IOServiceGetMatchingService`。
    let matching = unsafe { IOServiceMatching(service_name.as_ptr()) };
    if matching.is_null() {
        return None;
    }
    // SAFETY: `matching` 非空，由 `IOServiceGetMatchingService` 消费；返回的 `service` 在下方精确 release 一次。
    let service = unsafe { IOServiceGetMatchingService(0, matching) };
    if service == 0 {
        return None;
    }
    let mut connect = 0u32;
    // SAFETY: `service` 有效，`current_mach_task()` 返回当前任务端口，`connect` 为栈上可写指针。
    let kr = unsafe {
        IOServiceOpen(
            service,
            current_mach_task(),
            K_IO_HID_PARAM_CONNECT_TYPE,
            &mut connect,
        )
    };
    if kr == 0 && connect != 0 {
        let mut enabled = false;
        // SAFETY: `connect` 为刚打开的有效 IOHIDSystem 连接，`enabled` 为可写本地变量。
        if unsafe { IOHIDGetModifierLockState(connect, K_IO_HID_CAPS_LOCK_STATE, &mut enabled) }
            == 0
        {
            result = Some(enabled);
        }
        // SAFETY: `connect` 由上方 `IOServiceOpen` 打开且仅关闭一次。
        let _ = unsafe { IOServiceClose(connect) };
    }
    // SAFETY: `service` 由 `IOServiceGetMatchingService` 返回且仅释放一次。
    let _ = unsafe { IOObjectRelease(service) };
    result
}

fn set_hid_caps_lock_state(enabled: bool) {
    let service_name = CString::new("IOHIDSystem").expect("static string");
    // SAFETY: `IOServiceMatching` 消费有效 C 字符串；所有权移交给 `IOServiceGetMatchingService`。
    let matching = unsafe { IOServiceMatching(service_name.as_ptr()) };
    if matching.is_null() {
        return;
    }
    // SAFETY: `matching` 非空且由 `IOServiceGetMatchingService` 消费。
    let service = unsafe { IOServiceGetMatchingService(0, matching) };
    if service == 0 {
        return;
    }
    let mut connect = 0u32;
    // SAFETY: `service` 有效，`connect` 为可写本地变量。
    let kr = unsafe {
        IOServiceOpen(
            service,
            current_mach_task(),
            K_IO_HID_PARAM_CONNECT_TYPE,
            &mut connect,
        )
    };
    if kr == 0 && connect != 0 {
        // SAFETY: `connect` 有效，设置 `kIOHIDCapsLockState` 锁状态无内存安全前置条件。
        let set_kr =
            unsafe { IOHIDSetModifierLockState(connect, K_IO_HID_CAPS_LOCK_STATE, enabled) };
        if set_kr != 0 {
            warn!(kr = set_kr, enabled, "IOHIDSetModifierLockState failed");
        }
        // SAFETY: `connect` 仅关闭一次。
        let _ = unsafe { IOServiceClose(connect) };
    }
    // SAFETY: `service` 仅释放一次。
    let _ = unsafe { IOObjectRelease(service) };
}

fn read_initial_caps_lock_state() -> bool {
    if let Some(state) = read_hid_caps_lock_state() {
        return state;
    }
    // SAFETY: `CGEventSourceFlagsState` 只读查询当前 HID 修饰键标志。
    let flags = unsafe { CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM) };
    (flags & K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT) != 0
}

fn read_scroll_calibration() -> (i64, i64) {
    let mut pixels_per_line = DEFAULT_PIXELS_PER_LINE;
    // SAFETY: 创建临时 `CGEventSourceRef` 只读查询每行像素数，并立即 `CFRelease`。
    let source = unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM) };
    if !source.is_null() {
        // SAFETY: `source` 非空且有效。
        let ppl = unsafe { CGEventSourceGetPixelsPerLine(source) };
        if ppl.is_finite() && ppl > 0.0 {
            pixels_per_line = (ppl + 0.5) as i64;
        }
        // SAFETY: `source` 遵循 Create 规则，精确释放一次。
        unsafe { CFRelease(source.cast()) };
    }

    let mut scale = DEFAULT_SCROLLWHEEL_SCALING;
    if let Ok(key_c) = CString::new("com.apple.scrollwheel.scaling") {
        // SAFETY: `key_c` 为有效 NUL 结尾字符串；返回的 CFString 遵循 Create 规则并在下方释放。
        let key = unsafe {
            CFStringCreateWithCString(ptr::null(), key_c.as_ptr(), CF_STRING_ENCODING_UTF8)
        };
        if !key.is_null() {
            // SAFETY: 静态偏好域常量与 `key` 均有效；返回值若非空遵循 Copy 规则。
            let value = unsafe {
                CFPreferencesCopyValue(
                    key,
                    kCFPreferencesAnyApplication,
                    kCFPreferencesCurrentUser,
                    kCFPreferencesAnyHost,
                )
            };
            // SAFETY: `key` 仅释放一次。
            unsafe { CFRelease(key) };
            if !value.is_null() {
                // SAFETY: `value` 非空，按动态 CFTypeID 安全读取数值。
                unsafe {
                    let tid = CFGetTypeID(value);
                    if tid == CFNumberGetTypeID() {
                        let mut v = DEFAULT_SCROLLWHEEL_SCALING;
                        if CFNumberGetValue(
                            value,
                            CF_NUMBER_FLOAT64_TYPE,
                            (&mut v as *mut f64).cast(),
                        ) {
                            scale = v;
                        }
                    } else if tid == CFStringGetTypeID() {
                        scale = CFStringGetDoubleValue(value);
                    }
                    CFRelease(value);
                }
            }
        }
    }

    (pixels_per_line.max(1), scroll_lines_per_detent(scale))
}

fn read_tis_roman_switch_enabled() -> bool {
    let Ok(key_c) = CString::new("TISRomanSwitchState") else {
        return false;
    };
    // SAFETY: `key_c` 有效；返回的 CFString 遵循 Create 规则并在下方释放。
    let key =
        unsafe { CFStringCreateWithCString(ptr::null(), key_c.as_ptr(), CF_STRING_ENCODING_UTF8) };
    if key.is_null() {
        return false;
    }
    // SAFETY: 静态偏好域常量与 `key` 均有效；返回值若非空遵循 Copy 规则。
    let value = unsafe {
        CFPreferencesCopyValue(
            key,
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        )
    };
    // SAFETY: `key` 仅释放一次。
    unsafe { CFRelease(key) };
    if value.is_null() {
        return false;
    }
    let mut enabled = false;
    // SAFETY: `value` 非空，按动态 CFTypeID 读取布尔或整型偏好值并释放。
    unsafe {
        let tid = CFGetTypeID(value);
        if tid == CFBooleanGetTypeID() {
            enabled = CFBooleanGetValue(value);
        } else if tid == CFNumberGetTypeID() {
            let mut n = 0i64;
            if CFNumberGetValue(value, CF_NUMBER_SINT64_TYPE, (&mut n as *mut i64).cast()) {
                enabled = n != 0;
            }
        }
        CFRelease(value);
    }
    enabled
}

fn cf_string_to_rust(cf_str: CFTypeRef) -> Option<String> {
    if cf_str.is_null() {
        return None;
    }
    // SAFETY: `cf_str` 非空，先校验 CFStringTypeID 再拷贝到栈缓冲区。
    unsafe {
        if CFGetTypeID(cf_str) != CFStringGetTypeID() {
            return None;
        }
        let mut buf = [0i8; 256];
        if !CFStringGetCString(
            cf_str,
            buf.as_mut_ptr(),
            buf.len() as isize,
            CF_STRING_ENCODING_UTF8,
        ) {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn cf_bool_value(val: CFTypeRef) -> bool {
    if val.is_null() {
        return false;
    }
    // SAFETY: `val` 非空，先校验 CFBooleanTypeID 再取值。
    unsafe { CFGetTypeID(val) == CFBooleanGetTypeID() && CFBooleanGetValue(val) }
}

#[derive(Default)]
struct RomanSwitchHistory {
    last_ascii_id: Option<String>,
    last_non_ascii_id: Option<String>,
}

fn roman_switch_history() -> &'static Mutex<RomanSwitchHistory> {
    static HISTORY: OnceLock<Mutex<RomanSwitchHistory>> = OnceLock::new();
    HISTORY.get_or_init(|| Mutex::new(RomanSwitchHistory::default()))
}

/// 在主线程执行 ABC / 非拉丁输入法切换（Carbon TIS API 要求主线程调用）。
fn toggle_roman_input_source_on_main() {
    // SAFETY: 本函数仅通过 `DispatchQueue::main().exec_async` 在主线程执行；所有 Copy/Create 对象精确释放一次。
    unsafe {
        let current = TISCopyCurrentKeyboardInputSource();
        if current.is_null() {
            return;
        }
        let current_id = cf_string_to_rust(TISGetInputSourceProperty(
            current,
            kTISPropertyInputSourceID,
        ));
        let current_is_ascii = cf_bool_value(TISGetInputSourceProperty(
            current,
            kTISPropertyInputSourceIsASCIICapable,
        ));
        CFRelease(current);

        let list = TISCreateInputSourceList(ptr::null(), false);
        if list.is_null() {
            return;
        }
        let count = CFArrayGetCount(list);

        let mut preferred_ascii: Option<CFTypeRef> = None;
        let mut fallback_ascii: Option<CFTypeRef> = None;
        let mut preferred_non_ascii: Option<CFTypeRef> = None;
        let mut fallback_non_ascii: Option<CFTypeRef> = None;

        let (wanted_ascii_id, wanted_non_ascii_id) = {
            let mut hist = roman_switch_history()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref id) = current_id {
                if current_is_ascii {
                    hist.last_ascii_id = Some(id.clone());
                } else {
                    hist.last_non_ascii_id = Some(id.clone());
                }
            }
            (hist.last_ascii_id.clone(), hist.last_non_ascii_id.clone())
        };

        for idx in 0..count {
            let item = CFArrayGetValueAtIndex(list, idx);
            if item.is_null() {
                continue;
            }
            let cat = TISGetInputSourceProperty(item, kTISPropertyInputSourceCategory);
            if cat.is_null() || !CFEqual(cat, kTISCategoryKeyboardInputSource) {
                continue;
            }
            if !cf_bool_value(TISGetInputSourceProperty(
                item,
                kTISPropertyInputSourceIsSelectCapable,
            )) {
                continue;
            }
            let Some(id) =
                cf_string_to_rust(TISGetInputSourceProperty(item, kTISPropertyInputSourceID))
            else {
                continue;
            };
            let is_ascii = cf_bool_value(TISGetInputSourceProperty(
                item,
                kTISPropertyInputSourceIsASCIICapable,
            ));
            if is_ascii {
                if fallback_ascii.is_none() {
                    fallback_ascii = Some(item);
                }
                if wanted_ascii_id.as_deref() == Some(id.as_str()) {
                    preferred_ascii = Some(item);
                }
            } else {
                if fallback_non_ascii.is_none() {
                    fallback_non_ascii = Some(item);
                }
                if wanted_non_ascii_id.as_deref() == Some(id.as_str()) {
                    preferred_non_ascii = Some(item);
                }
            }
        }

        if current_is_ascii {
            if let Some(target) = preferred_non_ascii.or(fallback_non_ascii) {
                let _ = TISSelectInputSource(target);
            }
        } else if let Some(target) = preferred_ascii.or(fallback_ascii) {
            let _ = TISSelectInputSource(target);
        } else {
            let ascii = TISCopyCurrentASCIICapableKeyboardInputSource();
            if !ascii.is_null() {
                let _ = TISSelectInputSource(ascii);
                CFRelease(ascii);
            }
        }

        CFRelease(list);
    }
}

fn pid_is_sunshine(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` 对 `PROC_PIDPATHINFO_MAXSIZE` 字节可写；`proc_pidpath` 不会越界。
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return false;
    }
    let path = std::str::from_utf8(&buf[..len as usize]).unwrap_or("");
    is_sunshine_executable_path(path)
}

fn hid_side_effect_queue() -> &'static DispatchQueue {
    static QUEUE: OnceLock<dispatch2::DispatchRetained<DispatchQueue>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        DispatchQueue::new(
            "dev.workstationhub.daemon.input-hid",
            DispatchQueueAttr::SERIAL,
        )
    })
}

fn dispatch_caps_side_effect(effect: CapsSideEffect) {
    match effect {
        CapsSideEffect::SetHidCapsLock(enabled) => {
            hid_side_effect_queue().exec_async(move || {
                set_hid_caps_lock_state(enabled);
            });
        }
        CapsSideEffect::ToggleRomanInputSource => {
            DispatchQueue::main().exec_async(toggle_roman_input_source_on_main);
        }
    }
}

struct TapCallbackContext {
    own_pid: i32,
    tap_port: CFMachPortRef,
    cached_sunshine_pid: i32,
    cached_other_pid: i32,
    state: SunshineInputState,
}

impl TapCallbackContext {
    fn is_sunshine_pid(&mut self, pid: i32) -> bool {
        if pid <= 0 || pid == self.own_pid || pid == self.cached_other_pid {
            return false;
        }
        if pid == self.cached_sunshine_pid {
            return true;
        }
        if pid_is_sunshine(pid) {
            self.cached_sunshine_pid = pid;
            self.state.on_sunshine_pid(pid);
            let (ppl, lpd) = read_scroll_calibration();
            self.state.update_scroll_calibration(ppl, lpd);
            true
        } else {
            self.cached_other_pid = pid;
            false
        }
    }
}

unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `user_info` 指向运行在当前 CFRunLoop 线程上的有效 `TapCallbackContext`，
        // 仅在事件回调同步单线程内访问，且在 `CFRunLoopRun` 退出前保持有效。
        let ctx = unsafe { &mut *user_info.cast::<TapCallbackContext>() };

        if matches!(
            event_type,
            K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT | K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
        ) {
            if !ctx.tap_port.is_null() {
                // SAFETY: `ctx.tap_port` 为当前有效事件监听端口，超时后立即重新启用。
                unsafe { CGEventTapEnable(ctx.tap_port, true) };
            }
            return event;
        }

        if event.is_null() {
            return event;
        }

        // SAFETY: `event` 非空且由 WindowServer 在回调期间保证有效。
        let source_pid =
            unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_UNIX_PROCESS_ID) } as i32;

        if source_pid == 0 {
            if event_type == K_CG_EVENT_FLAGS_CHANGED {
                // SAFETY: `event` 有效。
                let flags = unsafe { CGEventGetFlags(event) };
                ctx.state.on_hardware_flags_changed(flags, Instant::now());
            }
            return event;
        }

        if !ctx.is_sunshine_pid(source_pid) {
            return event;
        }

        let now = Instant::now();
        // SAFETY: `event` 有效。
        let raw_flags = unsafe { CGEventGetFlags(event) };

        let action = match event_type {
            K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP | K_CG_EVENT_FLAGS_CHANGED => {
                // SAFETY: `event` 为有效键盘事件。
                let keycode =
                    unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
                let roman_switch = if keycode == K_VK_CAPS_LOCK
                    && event_type == K_CG_EVENT_KEY_DOWN
                    && !ctx.state.is_caps_key_held()
                {
                    read_tis_roman_switch_enabled()
                } else {
                    false
                };
                ctx.state
                    .handle_sunshine_key(event_type, keycode, raw_flags, roman_switch, now)
            }
            K_CG_EVENT_SCROLL_WHEEL => {
                // SAFETY: `event` 为有效滚轮事件。
                let point_y = unsafe {
                    CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1)
                };
                // SAFETY: `event` 为有效滚轮事件。
                let point_x = unsafe {
                    CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2)
                };
                ctx.state
                    .handle_sunshine_scroll(raw_flags, point_y, point_x, now)
            }
            K_CG_EVENT_LEFT_MOUSE_DOWN | K_CG_EVENT_LEFT_MOUSE_UP => {
                // SAFETY: `event` 为有效鼠标按键事件。
                let loc = unsafe { CGEventGetLocation(event) };
                ctx.state.handle_sunshine_left_mouse(
                    event_type == K_CG_EVENT_LEFT_MOUSE_DOWN,
                    raw_flags,
                    loc.x,
                    loc.y,
                    now,
                )
            }
            _ => EventAction::PassThrough,
        };

        match action {
            EventAction::PassThrough => event,
            EventAction::Drop => ptr::null_mut(),
            EventAction::SetFlags { flags } => {
                // SAFETY: 原地更新有效 `CGEvent` 的标志位。
                unsafe { CGEventSetFlags(event, flags) };
                event
            }
            EventAction::ConvertToFlagsChanged { flags, side_effect } => {
                // SAFETY: 原地将 Sunshine 的 `KeyDown(57)` 转换为标准 `FlagsChanged(57)`。
                unsafe {
                    CGEventSetType(event, K_CG_EVENT_FLAGS_CHANGED);
                    CGEventSetFlags(event, flags);
                }
                if let Some(effect) = side_effect {
                    dispatch_caps_side_effect(effect);
                }
                event
            }
            EventAction::DropWithSideEffect(effect) => {
                dispatch_caps_side_effect(effect);
                ptr::null_mut()
            }
            EventAction::RewriteDiscreteZoomScroll {
                flags,
                lines,
                pixels_per_line,
            } => {
                let point_y = i64::from(lines).saturating_mul(pixels_per_line);
                // SAFETY: 原地改写为标准离散鼠标滚轮事件，字段顺序经 macOS 实测与原生 `UnitLine` 完全一致。
                unsafe {
                    CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS, 0);
                    CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE, 0);
                    CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE, 0);
                    CGEventSetIntegerValueField(
                        event,
                        K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
                        i64::from(lines),
                    );
                    CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS_2, 0);
                    CGEventSetDoubleValueField(
                        event,
                        K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS_1,
                        f64::from(lines),
                    );
                    CGEventSetDoubleValueField(
                        event,
                        K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS_2,
                        0.0,
                    );
                    CGEventSetIntegerValueField(
                        event,
                        K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                        point_y,
                    );
                    CGEventSetIntegerValueField(
                        event,
                        K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
                        0,
                    );
                    CGEventSetFlags(event, flags);
                }
                event
            }
            EventAction::SetClickCount { click_count } => {
                // SAFETY: 原地更新左键连击计数。
                unsafe {
                    CGEventSetIntegerValueField(event, K_CG_MOUSE_EVENT_CLICK_STATE, click_count)
                };
                event
            }
        }
    }));
    result.unwrap_or(event)
}

/// 持有 `CFRunLoopRef` +1 所有权的跨线程停止句柄。
struct RunLoopStopper(CFRunLoopRef);

// SAFETY: `CFRunLoopStop` 与 `CFRelease` 在 Apple CoreFoundation 文档中明确为线程安全。
unsafe impl Send for RunLoopStopper {}

impl RunLoopStopper {
    fn stop(&self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` 为本结构体持有的有效 retained `CFRunLoopRef`。
            unsafe { CFRunLoopStop(self.0) };
        }
    }
}

impl Drop for RunLoopStopper {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: 释放构造时 `CFRetain` 获得的 +1 引用，仅释放一次。
            unsafe { CFRelease(self.0.cast()) };
            self.0 = ptr::null_mut();
        }
    }
}

static TAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 运行中的 macOS Sunshine 输入优化事件监听句柄。
pub struct SunshineInputFixer {
    run_loop: Option<RunLoopStopper>,
    thread: Option<JoinHandle<()>>,
}

impl SunshineInputFixer {
    /// 尝试启动 `kCGSessionEventTap` 优化 Sunshine 键盘/鼠标输入。
    ///
    /// 若尚未授予辅助功能权限，返回 `Ok(None)` 而非中止 daemon。
    pub fn try_start() -> Result<Option<Self>, String> {
        if !is_accessibility_trusted() {
            return Ok(None);
        }
        if TAP_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("macOS Sunshine input fixer already active".to_owned());
        }

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<RunLoopStopper, String>>(1);
        let thread = match std::thread::Builder::new() // THREAD-BOUNDED: single macOS Sunshine CGEventTap run-loop thread, stopped cleanly on shutdown
            .name("ws-mac-input".to_owned())
            .spawn(move || run_event_tap_thread(ready_tx))
        {
            Ok(handle) => handle,
            Err(err) => {
                TAP_ACTIVE.store(false, Ordering::Release);
                return Err(format!("spawn macOS input tap thread failed: {err}"));
            }
        };

        match ready_rx.recv() {
            Ok(Ok(stopper)) => Ok(Some(Self {
                run_loop: Some(stopper),
                thread: Some(thread),
            })),
            Ok(Err(err)) => {
                let _ = thread.join();
                TAP_ACTIVE.store(false, Ordering::Release);
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                TAP_ACTIVE.store(false, Ordering::Release);
                Err("macOS input tap thread exited before ready".to_owned())
            }
        }
    }

    /// 停止 `CFRunLoop`、卸载 `CGEventTap` 并回收线程。
    pub fn shutdown(&mut self) {
        if let Some(stopper) = self.run_loop.take() {
            stopper.stop();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        TAP_ACTIVE.store(false, Ordering::Release);
    }
}

impl Drop for SunshineInputFixer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_event_tap_thread(ready_tx: mpsc::SyncSender<Result<RunLoopStopper, String>>) {
    let initial_caps = read_initial_caps_lock_state();
    let (pixels_per_line, lines_per_detent) = read_scroll_calibration();
    let mut ctx = Box::new(TapCallbackContext {
        own_pid: std::process::id() as i32,
        tap_port: ptr::null_mut(),
        cached_sunshine_pid: 0,
        cached_other_pid: 0,
        state: SunshineInputState::new(initial_caps, pixels_per_line, lines_per_detent),
    });

    // 刻意不监听 MouseMoved / MouseDragged，确保高频鼠标移动零开销。
    let mask: u64 = (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
        | (1u64 << K_CG_EVENT_LEFT_MOUSE_UP)
        | (1u64 << K_CG_EVENT_KEY_DOWN)
        | (1u64 << K_CG_EVENT_KEY_UP)
        | (1u64 << K_CG_EVENT_FLAGS_CHANGED)
        | (1u64 << K_CG_EVENT_SCROLL_WHEEL);

    let ctx_ptr: *mut c_void = (&mut *ctx as *mut TapCallbackContext).cast();

    // SAFETY: `event_tap_callback` 为 `'static extern "C"` 函数；`ctx_ptr` 指向堆上 `Box`，
    // 在本线程 `CFRunLoopRun` 返回并销毁 `tap_port` 前始终有效且不移动。
    let tap_port = unsafe {
        CGEventTapCreate(
            K_CG_SESSION_EVENT_TAP,
            K_CG_HEAD_INSERT_EVENT_TAP,
            K_CG_EVENT_TAP_OPTION_DEFAULT,
            mask,
            event_tap_callback,
            ctx_ptr,
        )
    };
    if tap_port.is_null() {
        let _ = ready_tx.send(Err(
            "CGEventTapCreate(session tap) returned null (check Accessibility permission)"
                .to_owned(),
        ));
        return;
    }
    ctx.tap_port = tap_port;

    // SAFETY: `tap_port` 非空且有效；返回的 `source` 遵循 Create 规则，退出前释放。
    let source = unsafe { CFMachPortCreateRunLoopSource(ptr::null(), tap_port, 0) };
    if source.is_null() {
        // SAFETY: 清理刚创建的 `tap_port`。
        unsafe {
            CFMachPortInvalidate(tap_port);
            CFRelease(tap_port.cast());
        }
        let _ = ready_tx.send(Err("CFMachPortCreateRunLoopSource returned null".to_owned()));
        return;
    }

    // SAFETY: 获取当前线程的 `CFRunLoopRef`，并额外 `CFRetain` 交给 `RunLoopStopper` 跨线程停止。
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    // SAFETY: `run_loop` 非空；`CFRetain` 增加 +1 所有权由 `RunLoopStopper::drop` 释放。
    let retained_rl = unsafe { CFRetain(run_loop.cast()) as CFRunLoopRef };

    // SAFETY: `run_loop`、`source`、`kCFRunLoopCommonModes` 均有效；开启事件监听。
    unsafe {
        CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap_port, true);
    }

    info!(
        pixels_per_line,
        lines_per_detent,
        initial_caps_lock = initial_caps,
        "macOS Sunshine input fixer active (Caps Lock + modifier/zoom scroll + multi-click)"
    );

    if ready_tx.send(Ok(RunLoopStopper(retained_rl))).is_ok() {
        // SAFETY: 在专用线程运行 `CFRunLoop`，空闲内核阻塞零轮询，直到 `CFRunLoopStop` 唤醒退出。
        unsafe { CFRunLoopRun() };
    }

    // SAFETY: `CFRunLoopRun` 已退出，按逆序禁用、摘除 source、失效并释放全部 CF 对象，随后才释放 `ctx`。
    unsafe {
        CGEventTapEnable(tap_port, false);
        CFRunLoopRemoveSource(run_loop, source, kCFRunLoopCommonModes);
        CFMachPortInvalidate(tap_port);
        CFRelease(source.cast());
        CFRelease(tap_port.cast());
    }
    drop(ctx);
}

/// 异步托管 Sunshine 输入优化器：若启动时尚未获辅助功能权限，低频等待授权后自动激活。
pub async fn run_managed(mut stop_rx: tokio::sync::watch::Receiver<bool>) {
    let mut fixer: Option<SunshineInputFixer> = None;
    let mut warned_untrusted = false;

    loop {
        if *stop_rx.borrow() {
            break;
        }
        if fixer.is_none() {
            match SunshineInputFixer::try_start() {
                Ok(Some(active)) => {
                    fixer = Some(active);
                }
                Ok(None) => {
                    if !warned_untrusted {
                        warned_untrusted = true;
                        warn!(
                            "macOS Sunshine input fixer paused: grant Accessibility permission to WorkStationDaemon.app in System Settings -> Privacy & Security -> Accessibility (will auto-activate once granted)"
                        );
                    }
                }
                Err(err) => {
                    if !warned_untrusted {
                        warned_untrusted = true;
                        warn!(error = %err, "macOS Sunshine input fixer unavailable");
                    }
                }
            }
        }

        if fixer.is_some() {
            // 已激活后完全事件驱动，零轮询，只等待关停信号。
            let _ = stop_rx.changed().await;
            break;
        }

        // 未授权时 15s 低频复查，授权后免重启自动生效。
        tokio::select! {
            _ = stop_rx.changed() => break,
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }
    }

    if let Some(mut active) = fixer {
        let _ = tokio::task::spawn_blocking(move || active.shutdown()).await;
    }
}

/// 仅用于测试或诊断的 `Arc<Mutex<...>>` 占位不使用；防止未使用警告。
#[allow(dead_code)]
fn _assert_send_sync() {
    fn assert_send<T: Send>() {}
    assert_send::<SunshineInputFixer>();
    assert_send::<Arc<Mutex<RomanSwitchHistory>>>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_lines_per_detent_matches_libvirtualhid_defaults() {
        assert_eq!(scroll_lines_per_detent(0.3125), 5);
        assert_eq!(scroll_lines_per_detent(0.0), 1);
        assert_eq!(scroll_lines_per_detent(1.0), 14);
        assert_eq!(scroll_lines_per_detent(f64::NAN), 5);
        assert_eq!(scroll_lines_per_detent(-1.0), 1);
    }

    #[test]
    fn sunshine_executable_path_matching() {
        assert!(is_sunshine_executable_path(
            "/Applications/Sunshine.app/Contents/MacOS/Sunshine"
        ));
        assert!(is_sunshine_executable_path(
            "/Users/alice/Applications/Sunshine.app/Contents/MacOS/Sunshine"
        ));
        assert!(!is_sunshine_executable_path("/usr/bin/Sunshine"));
        assert!(!is_sunshine_executable_path(
            "/Applications/FakeSunshine.app/Contents/MacOS/Sunshine"
        ));
    }

    #[test]
    fn zoom_quantizer_handles_discrete_clicks_and_smooth_scroll_bursts() {
        let mut q = ZoomScrollQuantizer::new(50);
        let t0 = Instant::now();

        // 标准离散滚轮一格 50px：立即出 1 步，零延迟。
        assert_eq!(q.feed(50, t0), 1);
        assert_eq!(q.feed(50, t0 + Duration::from_millis(20)), 1);
        // 快速批处理两格 100px：立即出 2 步。
        assert_eq!(q.feed(100, t0 + Duration::from_millis(40)), 2);

        // 方向反转立即重置累加器，一格 -50px 立即出 -1 步。
        assert_eq!(q.feed(-50, t0 + Duration::from_millis(50)), -1);

        // MX Master 平滑滚轮：1 物理格拆成 8 × 6px = 48px + 惯性尾波 3, 2, 1px。
        let t1 = t0 + Duration::from_millis(500); // 超过 250ms 自动重置
        assert_eq!(q.feed(6, t1), 0);
        // 第 2 个子包达到前沿阈值 12px 立即出 1 步！
        assert_eq!(q.feed(6, t1 + Duration::from_millis(10)), 1);
        // 后续 6 × 6px = 36px 与尾波 3, 2, 1px 全部吸收，绝不抖动多缩放。
        for i in 2..8 {
            assert_eq!(q.feed(6, t1 + Duration::from_millis(i * 10)), 0);
        }
        assert_eq!(q.feed(3, t1 + Duration::from_millis(90)), 0);
        assert_eq!(q.feed(2, t1 + Duration::from_millis(100)), 0);
        assert_eq!(q.feed(1, t1 + Duration::from_millis(110)), 0);

        // 反向微动立即响应：-6, -6 -> 立即 -1 步。
        assert_eq!(q.feed(-6, t1 + Duration::from_millis(120)), 0);
        assert_eq!(q.feed(-6, t1 + Duration::from_millis(130)), -1);
    }

    #[test]
    fn zoom_quantizer_clamps_extreme_deltas_in_constant_time() {
        let mut q = ZoomScrollQuantizer::new(50);
        let t0 = Instant::now();
        assert_eq!(q.feed(i64::MAX, t0), MAX_ZOOM_STEPS_PER_EVENT as i32);
        assert_eq!(
            q.feed(i64::MIN + 1, t0 + Duration::from_millis(10)),
            -(MAX_ZOOM_STEPS_PER_EVENT as i32)
        );
    }

    #[test]
    fn caps_lock_standard_mode_toggles_and_restores_alpha_shift_on_subsequent_keys() {
        let mut st = SunshineInputState::new(false, 10, 5);
        st.on_sunshine_pid(100);
        let t0 = Instant::now();

        // 按下 Caps Lock -> 转为 FlagsChanged 并置 AlphaShift + 请求同步 IOHID 锁状态。
        assert_eq!(
            st.handle_sunshine_key(K_CG_EVENT_KEY_DOWN, K_VK_CAPS_LOCK, 0, false, t0),
            EventAction::ConvertToFlagsChanged {
                flags: K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
                side_effect: Some(CapsSideEffect::SetHidCapsLock(true)),
            }
        );

        // Sunshine 500ms 后的按键重复 KeyDown(57) 必须被吞掉，绝不反复翻转。
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                K_VK_CAPS_LOCK,
                0,
                false,
                t0 + Duration::from_millis(550)
            ),
            EventAction::Drop
        );

        // 抬起 Caps Lock 吞掉。
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_UP,
                K_VK_CAPS_LOCK,
                0,
                false,
                t0 + Duration::from_millis(600)
            ),
            EventAction::Drop
        );

        // 后续字母按键（Sunshine 剥掉了 AlphaShift）必须自动补回 AlphaShift！
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                0, // kVK_ANSI_A
                0,
                false,
                t0 + Duration::from_millis(700)
            ),
            EventAction::SetFlags {
                flags: K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
            }
        );

        // Cmd+C 组合键也保留 Command 同时叠加 AlphaShift（与原生 macOS 一致）。
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                8, // kVK_ANSI_C
                K_CG_EVENT_FLAG_MASK_COMMAND | NX_DEVICE_LCMD_KEY_MASK,
                false,
                t0 + Duration::from_millis(800)
            ),
            EventAction::SetFlags {
                flags: K_CG_EVENT_FLAG_MASK_COMMAND
                    | NX_DEVICE_LCMD_KEY_MASK
                    | K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
            }
        );

        // 再次按下 Caps Lock -> 关闭大写锁定。
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                K_VK_CAPS_LOCK,
                0,
                false,
                t0 + Duration::from_millis(900)
            ),
            EventAction::ConvertToFlagsChanged {
                flags: 0,
                side_effect: Some(CapsSideEffect::SetHidCapsLock(false)),
            }
        );
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_UP,
                K_VK_CAPS_LOCK,
                0,
                false,
                t0 + Duration::from_millis(950)
            ),
            EventAction::Drop
        );
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                0,
                0,
                false,
                t0 + Duration::from_millis(1000)
            ),
            EventAction::PassThrough
        );
    }

    #[test]
    fn caps_lock_roman_switch_mode_short_tap_switches_ime_and_long_press_toggles_caps() {
        let mut st = SunshineInputState::new(false, 10, 5);
        st.on_sunshine_pid(200);
        let t0 = Instant::now();

        // 短按 (< 400ms) -> 切换 ABC / 中文输入法，不打开大写锁定。
        assert_eq!(
            st.handle_sunshine_key(K_CG_EVENT_KEY_DOWN, K_VK_CAPS_LOCK, 0, true, t0),
            EventAction::Drop
        );
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_UP,
                K_VK_CAPS_LOCK,
                0,
                true,
                t0 + Duration::from_millis(120)
            ),
            EventAction::DropWithSideEffect(CapsSideEffect::ToggleRomanInputSource)
        );
        assert!(!st.caps_lock_on);

        // 长按 (>= 400ms，经 Sunshine 500ms 重复触发) -> 打开大写锁定，松手不再切输入法。
        let t1 = t0 + Duration::from_millis(500);
        assert_eq!(
            st.handle_sunshine_key(K_CG_EVENT_KEY_DOWN, K_VK_CAPS_LOCK, 0, true, t1),
            EventAction::Drop
        );
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                K_VK_CAPS_LOCK,
                0,
                true,
                t1 + Duration::from_millis(500)
            ),
            EventAction::ConvertToFlagsChanged {
                flags: K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
                side_effect: Some(CapsSideEffect::SetHidCapsLock(true)),
            }
        );
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_UP,
                K_VK_CAPS_LOCK,
                0,
                true,
                t1 + Duration::from_millis(600)
            ),
            EventAction::Drop
        );
        assert!(st.caps_lock_on);
    }

    #[test]
    fn modifier_scroll_restores_flags_and_discretizes_zoom_without_affecting_normal_scroll() {
        let mut st = SunshineInputState::new(false, 10, 5);
        st.on_sunshine_pid(300);
        let t0 = Instant::now();
        let base_flags = 0x2000_0000u64;

        // 无修饰键普通纵滚轮：原样透传（保留平滑滚动手感）。
        assert_eq!(
            st.handle_sunshine_scroll(base_flags, 50, 0, t0),
            EventAction::PassThrough
        );

        // 按下 Command（Windows Ctrl 经 keybindings 映射后）：
        let cmd = K_CG_EVENT_FLAG_MASK_COMMAND | NX_DEVICE_LCMD_KEY_MASK;
        assert_eq!(
            st.handle_sunshine_key(K_CG_EVENT_FLAGS_CHANGED, 55, cmd, false, t0),
            EventAction::PassThrough
        );

        // Sunshine 滚轮事件缺失 Command 标志且发送 pixel(50) -> 补回 Command 并离散化为 line(1)！
        assert_eq!(
            st.handle_sunshine_scroll(base_flags, 50, 0, t0 + Duration::from_millis(10)),
            EventAction::RewriteDiscreteZoomScroll {
                flags: base_flags | cmd,
                lines: 1,
                pixels_per_line: 10,
            }
        );

        // Cmd + 横向侧滚轮：补回 Command 标志但保留横向滚动，不做纵轴离散改写。
        assert_eq!(
            st.handle_sunshine_scroll(base_flags, 0, 25, t0 + Duration::from_millis(20)),
            EventAction::SetFlags {
                flags: base_flags | cmd,
            }
        );

        // Shift + 纵滚轮（水平滚动）：仅补回 Shift 标志，不触发缩放离散化。
        let shift = K_CG_EVENT_FLAG_MASK_SHIFT | NX_DEVICE_LSHIFT_KEY_MASK;
        let _ = st.handle_sunshine_key(
            K_CG_EVENT_FLAGS_CHANGED,
            56,
            shift,
            false,
            t0 + Duration::from_millis(30),
        );
        assert_eq!(
            st.handle_sunshine_scroll(base_flags, 50, 0, t0 + Duration::from_millis(40)),
            EventAction::SetFlags {
                flags: base_flags | shift,
            }
        );

        // 松开全部修饰键后恢复普通滚动透传。
        let _ = st.handle_sunshine_key(
            K_CG_EVENT_FLAGS_CHANGED,
            56,
            0,
            false,
            t0 + Duration::from_millis(50),
        );
        assert_eq!(
            st.handle_sunshine_scroll(base_flags, 50, 0, t0 + Duration::from_millis(60)),
            EventAction::PassThrough
        );
    }

    #[test]
    fn multi_click_supports_triple_click_and_rejects_distant_clicks() {
        let mut st = SunshineInputState::new(false, 10, 5);
        st.on_sunshine_pid(400);
        let t0 = Instant::now();

        assert_eq!(
            st.handle_sunshine_left_mouse(true, 0, 100.0, 200.0, t0),
            EventAction::SetClickCount { click_count: 1 }
        );
        assert_eq!(
            st.handle_sunshine_left_mouse(false, 0, 100.0, 200.0, t0 + Duration::from_millis(40)),
            EventAction::SetClickCount { click_count: 1 }
        );
        assert_eq!(
            st.handle_sunshine_left_mouse(true, 0, 102.0, 201.0, t0 + Duration::from_millis(120)),
            EventAction::SetClickCount { click_count: 2 }
        );
        assert_eq!(
            st.handle_sunshine_left_mouse(true, 0, 101.0, 200.0, t0 + Duration::from_millis(240)),
            EventAction::SetClickCount { click_count: 3 }
        );
        assert_eq!(
            st.handle_sunshine_left_mouse(false, 0, 101.0, 200.0, t0 + Duration::from_millis(260)),
            EventAction::SetClickCount { click_count: 3 }
        );
        // 远距离点击重置为单击。
        assert_eq!(
            st.handle_sunshine_left_mouse(true, 0, 500.0, 500.0, t0 + Duration::from_millis(300)),
            EventAction::SetClickCount { click_count: 1 }
        );
    }

    #[test]
    fn caps_lock_recovers_from_dropped_keyup_and_syncs_with_hardware_keyboard() {
        let mut st = SunshineInputState::new(false, 10, 5);
        st.on_sunshine_pid(500);
        let t0 = Instant::now();

        // 按下 Caps Lock 打开，但模拟 KeyUp 丢包。
        assert_eq!(
            st.handle_sunshine_key(K_CG_EVENT_KEY_DOWN, K_VK_CAPS_LOCK, 0, false, t0),
            EventAction::ConvertToFlagsChanged {
                flags: K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
                side_effect: Some(CapsSideEffect::SetHidCapsLock(true)),
            }
        );

        // 80ms 保护窗内迟到的硬件 FlagsChanged(0) 不得把刚打开的状态回滚。
        st.on_hardware_flags_changed(0, t0 + Duration::from_millis(30));
        assert!(st.caps_lock_on);

        // 超过 1500ms 未收到重复也未收到 KeyUp，下一次 KeyDown(57) 自动恢复为全新按下并关闭。
        assert_eq!(
            st.handle_sunshine_key(
                K_CG_EVENT_KEY_DOWN,
                K_VK_CAPS_LOCK,
                0,
                false,
                t0 + Duration::from_millis(1600)
            ),
            EventAction::ConvertToFlagsChanged {
                flags: 0,
                side_effect: Some(CapsSideEffect::SetHidCapsLock(false)),
            }
        );

        // 超过保护窗后物理键盘打开 Caps Lock，状态机自动同步。
        st.on_hardware_flags_changed(
            K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT,
            t0 + Duration::from_millis(2000),
        );
        assert!(st.caps_lock_on);
    }

    #[test]
    fn sunshine_pid_restart_resets_stale_modifiers_and_caps_hold() {
        let mut st = SunshineInputState::new(false, 10, 5);
        let t0 = Instant::now();
        st.on_sunshine_pid(100);
        let cmd = K_CG_EVENT_FLAG_MASK_COMMAND | NX_DEVICE_LCMD_KEY_MASK;
        let _ = st.handle_sunshine_key(K_CG_EVENT_FLAGS_CHANGED, 55, cmd, false, t0);

        // Sunshine 重启为新 PID -> 旧修饰键清零，避免卡死。
        st.on_sunshine_pid(101);
        assert_eq!(
            st.handle_sunshine_scroll(0x2000_0000, 50, 0, t0 + Duration::from_millis(10)),
            EventAction::PassThrough
        );
    }
}
