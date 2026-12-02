//! Win32 顶层窗口一次性定位辅助（规则 2 / 规则 6 / E6）。
//!
//! 关键约束：
//! - 仅按精确 PID + 窗口类名（如 `"SDL_app"`）查找顶层可见窗口；
//! - 仅调用 `SetWindowPos(SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)` 一次性挪到目标显示器；
//! - **严禁**建立任何跨进程 `SetParent` / `GWLP_HWNDPARENT` owner/parent 关系。

/// 枚举到的 Windows 显示器工作区与完整矩形。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorRect {
    /// GDI 设备名（如 `\\.\DISPLAY6`）。
    pub device_name: String,
    /// 显示器完整区域左边界（物理像素）。
    pub left: i32,
    /// 显示器完整区域上边界（物理像素）。
    pub top: i32,
    /// 显示器完整区域右边界（物理像素）。
    pub right: i32,
    /// 显示器完整区域下边界（物理像素）。
    pub bottom: i32,
    /// 工作区左边界（排除任务栏）。
    pub work_left: i32,
    /// 工作区上边界（排除任务栏）。
    pub work_top: i32,
    /// 是否为主显示器。
    pub is_primary: bool,
}

/// 根据窗口模式计算目标显示器上的放置坐标（纯函数，跨平台可测）。
pub fn compute_placement_origin(monitor: &MonitorRect, borderless: bool) -> (i32, i32) {
    if borderless {
        // E6 实测：无边框全屏移至目标屏左上角后，moonlight-qt 会自动按目标屏尺寸重新铺满。
        (monitor.left, monitor.top)
    } else {
        // 窗口模式放在目标屏工作区偏内一点的位置，避免贴边遮挡标题栏。
        let width = (monitor.right - monitor.left).max(0);
        let height = (monitor.bottom - monitor.top).max(0);
        let dx = if width > 200 { 64 } else { 0 };
        let dy = if height > 200 { 48 } else { 0 };
        (monitor.work_left + dx, monitor.work_top + dy)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::mem::size_of;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
        MONITORINFOF_PRIMARY, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    use windows::core::BOOL;

    fn utf16_z_to_string(slice: &[u16]) -> String {
        let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        String::from_utf16_lossy(&slice[..len])
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        if lparam.0 == 0 {
            return BOOL(0);
        }
        // SAFETY: `lparam` 是 `list_monitor_rects` 在同一线程栈上构造的 `&mut Vec<MonitorRect>` 指针，
        // 在 `EnumDisplayMonitors` 同步返回前始终有效且无别名。
        let out = unsafe { &mut *(lparam.0 as *mut Vec<MonitorRect>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` 已正确填写 `cbSize` 字段，可按 `MONITORINFO` 基类指针传给 `GetMonitorInfoW`。
        let ok = unsafe {
            GetMonitorInfoW(hmonitor, (&mut info as *mut MONITORINFOEXW).cast()).as_bool()
        };
        if ok {
            let rc = info.monitorInfo.rcMonitor;
            let work = info.monitorInfo.rcWork;
            out.push(MonitorRect {
                device_name: utf16_z_to_string(&info.szDevice),
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
                work_left: work.left,
                work_top: work.top,
                is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
            });
        }
        BOOL(1)
    }

    pub fn list_monitor_rects() -> Vec<MonitorRect> {
        let mut out: Vec<MonitorRect> = Vec::new();
        let lparam = LPARAM((&mut out as *mut Vec<MonitorRect>) as isize);
        // SAFETY: `enum_monitor_cb` 仅在本次同步调用期间借用栈上的 `out`。
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitor_cb), lparam) };
        out
    }

    struct FindWindowCtx<'a> {
        pid: u32,
        class_name: &'a str,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_window_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if lparam.0 == 0 {
            return BOOL(0);
        }
        // SAFETY: `lparam` 是 `find_top_level_window_for_pid` 在同一线程栈上构造的 `&mut FindWindowCtx`，
        // 在 `EnumWindows` 同步返回前保持有效且独占访问。
        let ctx = unsafe { &mut *(lparam.0 as *mut FindWindowCtx<'_>) };
        let mut win_pid = 0u32;
        // SAFETY: `hwnd` 由 `EnumWindows` 提供，`win_pid` 为可写本地变量。
        let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut win_pid)) };
        if win_pid != ctx.pid {
            return BOOL(1);
        }
        // SAFETY: `hwnd` 由 `EnumWindows` 提供，查询可见性无副作用。
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }
        let mut buf = [0u16; 128];
        // SAFETY: `buf` 为有效可写缓冲区，长度为 `buf.len()`。
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return BOOL(1);
        }
        let cls = String::from_utf16_lossy(&buf[..len as usize]);
        if cls == ctx.class_name {
            ctx.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }

    pub fn find_top_level_window_for_pid(pid: u32, class_name: &str) -> Option<HWND> {
        let mut ctx = FindWindowCtx {
            pid,
            class_name,
            found: None,
        };
        let lparam = LPARAM((&mut ctx as *mut FindWindowCtx<'_>) as isize);
        // SAFETY: `enum_window_cb` 仅在本次同步调用期间借用栈上的 `ctx`。
        let _ = unsafe { EnumWindows(Some(enum_window_cb), lparam) };
        ctx.found
    }

    pub fn place_window_on_monitor(
        pid: u32,
        class_name: &str,
        target_device_name: &str,
        borderless: bool,
    ) -> Result<bool, String> {
        let monitors = list_monitor_rects();
        let target = monitors
            .iter()
            .find(|m| m.device_name.eq_ignore_ascii_case(target_device_name))
            .ok_or_else(|| format!("target monitor '{target_device_name}' not found"))?;
        let Some(hwnd) = find_top_level_window_for_pid(pid, class_name) else {
            return Ok(false);
        };
        let (x, y) = compute_placement_origin(target, borderless);
        // 规则 2 / E6：一次性 SetWindowPos(NOSIZE | NOZORDER | NOACTIVATE)，不建立任何跨进程 owner/parent 关系。
        // SAFETY: `hwnd` 为 `EnumWindows` 刚返回的顶层窗口句柄；`SetWindowPos` 仅移动坐标且安全校验无效句柄。
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| format!("SetWindowPos failed: {e}"))?;
        Ok(true)
    }
}

/// 枚举本机所有显示器的物理矩形与工作区。
pub fn list_monitor_rects() -> Vec<MonitorRect> {
    #[cfg(windows)]
    {
        imp::list_monitor_rects()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 对指定精确 PID 的可见顶层窗口执行一次性显示器定位（不建立 owner/parent 关系）。
///
/// 返回 `Ok(true)` 表示已定位；`Ok(false)` 表示窗口尚未出现。
pub fn place_window_on_monitor(
    pid: u32,
    class_name: &str,
    target_device_name: &str,
    borderless: bool,
) -> Result<bool, String> {
    #[cfg(windows)]
    {
        imp::place_window_on_monitor(pid, class_name, target_device_name, borderless)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, class_name, target_device_name, borderless);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_origin_handles_borderless_and_windowed() {
        let ext = MonitorRect {
            device_name: r"\\.\DISPLAY6".into(),
            left: -3840,
            top: -169,
            right: 0,
            bottom: 1991,
            work_left: -3840,
            work_top: -169,
            is_primary: false,
        };
        assert_eq!(compute_placement_origin(&ext, true), (-3840, -169));
        assert_eq!(compute_placement_origin(&ext, false), (-3776, -121));
    }

    #[cfg(windows)]
    #[test]
    fn list_monitor_rects_returns_at_least_one_monitor_on_windows() {
        let rects = list_monitor_rects();
        assert!(!rects.is_empty(), "expected at least one Win32 monitor");
        assert!(rects.iter().all(|r| !r.device_name.is_empty()));
    }
}
