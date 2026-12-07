// SPDX-License-Identifier: GPL-3.0-or-later
package ws_ui

import "base:runtime"
import win32 "core:sys/windows"
import im "wsui_deps:imgui"
import imwin32 "wsui_deps:imgui/backends/win32"
import ipc "./ipc"
import ui "./ui"

TRAY_CALLBACK :: win32.WM_APP + 0x37
TRAY_ID :: 1
WINDOW_CLASS_NAME :: "WorkstationHubWsUi"
DWMWA_WINDOW_CORNER_PREFERENCE :: win32.DWORD(33)
DWMWCP_ROUND :: u32(2)

foreign import dwmapi "system:dwmapi.lib"
@(default_calling_convention = "system")
foreign dwmapi {
    DwmSetWindowAttribute :: proc(hwnd: win32.HWND, dwAttribute: win32.DWORD, pvAttribute: rawptr, cbAttribute: win32.DWORD) -> win32.HRESULT ---
}

window_client_size :: proc(hwnd: win32.HWND) -> (width, height: u32) {
    rc: win32.RECT
    if hwnd != nil && win32.GetClientRect(hwnd, &rc) != win32.FALSE {
        return u32(max(0, rc.right - rc.left)), u32(max(0, rc.bottom - rc.top))
    }
    return 0, 0
}

window_apply_dpi :: proc(dpi: win32.UINT) {
    app.scale = f32(dpi) / f32(ui.Dpi_Base)
    if app.scale <= 0 {
        app.scale = 1
    }
    style := im.GetStyle()
    style^ = app.base_style
    im.Style_ScaleAllSizes(style, app.scale)
    style.FontScaleDpi = app.scale
    ui.apply_imgui_colors(style, app.appearance)
    mark_dirty()
}

APP_ICON_RESOURCE_ID :: uintptr(1)

window_load_app_icon :: proc(instance: win32.HINSTANCE, small: bool) -> win32.HICON {
    res := transmute(win32.LPCWSTR)APP_ICON_RESOURCE_ID
    cx := win32.GetSystemMetrics(win32.SM_CXSMICON if small else win32.SM_CXICON)
    cy := win32.GetSystemMetrics(win32.SM_CYSMICON if small else win32.SM_CYICON)
    if h := win32.LoadImageW(
        instance,
        res,
        win32.IMAGE_ICON,
        cx,
        cy,
        win32.LR_DEFAULTCOLOR | win32.LR_SHARED,
    ); h != nil {
        return win32.HICON(h)
    }
    if h := win32.LoadIconW(instance, res); h != nil {
        return h
    }
    return win32.LoadIconW(nil, cast(win32.LPCWSTR)win32._IDI_APPLICATION)
}

window_make_notify_icon :: proc() -> win32.NOTIFYICONDATAW {
    instance := win32.HINSTANCE(win32.GetModuleHandleW(nil))
    nid := win32.NOTIFYICONDATAW{
        cbSize = size_of(win32.NOTIFYICONDATAW),
        hWnd = app.hwnd,
        uID = TRAY_ID,
        uFlags = win32.NIF_MESSAGE | win32.NIF_ICON | win32.NIF_TIP,
        uCallbackMessage = TRAY_CALLBACK,
        hIcon = window_load_app_icon(instance, true),
    }
    tip := win32.utf8_to_utf16(nid.szTip[:], "Workstation Hub")
    _ = tip
    return nid
}

window_add_tray :: proc() -> bool {
    if app.hwnd == nil || app.tray_added {
        return app.tray_added
    }
    nid := window_make_notify_icon()
    if win32.Shell_NotifyIconW(win32.NIM_ADD, &nid) == win32.FALSE {
        return false
    }
    app.tray_added = true
    return true
}

window_remove_tray :: proc() {
    if app.hwnd != nil && app.tray_added {
        nid := window_make_notify_icon()
        nid.uFlags = 0
        win32.Shell_NotifyIconW(win32.NIM_DELETE, &nid)
    }
    app.tray_added = false
}

hide_to_tray :: proc() {
    if app.hwnd == nil {
        return
    }
    if !app.tray_added && !window_add_tray() {
        when DIAGNOSTICS {
            if probe.kind == .Tray {
                probe_line("tray-error reason=notify-icon")
                app.exit_code = 1
            }
        }
        app.stop = true
        win32.PostQuitMessage(i32(app.exit_code))
        return
    }
    app.hidden = true
    sync_discover_timer()
    if !app.use_mock {
        ipc.live_client_set_hidden(&app.live, true)
    }
    win32.ShowWindow(app.hwnd, win32.SW_HIDE)
    diagnostics_event_tray_hidden()
}

show_from_tray :: proc() {
    if app.hwnd == nil {
        return
    }
    app.hidden = false
    if !app.use_mock {
        ipc.live_client_set_hidden(&app.live, false)
    }
    if win32.IsIconic(app.hwnd) != win32.FALSE {
        win32.ShowWindow(app.hwnd, win32.SW_RESTORE)
    } else {
        win32.ShowWindow(app.hwnd, win32.SW_SHOW)
    }
    if !app.test_window {
        win32.SetForegroundWindow(app.hwnd)
    }
    app.minimized = false
    app.resize_pending = true
    sync_discover_timer()
    mark_dirty()
}

window_show_tray_menu :: proc() {
    menu := win32.CreatePopupMenu()
    if menu == nil {
        return
    }
    open_w := win32.utf8_to_wstring("打开")
    quit_w := win32.utf8_to_wstring("退出")
    win32.AppendMenuW(menu, win32.MF_STRING, 1, open_w)
    win32.AppendMenuW(menu, win32.MF_STRING, 3, quit_w)
    pt: win32.POINT
    win32.GetCursorPos(&pt)
    win32.SetForegroundWindow(app.hwnd)
    cmd := win32.TrackPopupMenu(menu, win32.TPM_BOTTOMALIGN | win32.TPM_LEFTALIGN | win32.TPM_RETURNCMD, pt.x, pt.y, 0, app.hwnd, nil)
    win32.DestroyMenu(menu)
    win32.PostMessageW(app.hwnd, win32.WM_NULL, 0, 0)
    if cmd == 1 {
        show_from_tray()
    } else if cmd == 3 {
        app.stop = true
        win32.PostQuitMessage(0)
    }
}

window_is_input_message :: proc(msg: win32.UINT) -> bool {
    switch msg {
    case win32.WM_MOUSEMOVE, win32.WM_MOUSELEAVE,
         win32.WM_LBUTTONDOWN, win32.WM_LBUTTONUP, win32.WM_LBUTTONDBLCLK,
         win32.WM_RBUTTONDOWN, win32.WM_RBUTTONUP, win32.WM_RBUTTONDBLCLK,
         win32.WM_MBUTTONDOWN, win32.WM_MBUTTONUP, win32.WM_MBUTTONDBLCLK,
         win32.WM_XBUTTONDOWN, win32.WM_XBUTTONUP, win32.WM_XBUTTONDBLCLK,
         win32.WM_MOUSEWHEEL, win32.WM_MOUSEHWHEEL,
         win32.WM_KEYDOWN, win32.WM_KEYUP, win32.WM_CHAR,
         win32.WM_SYSKEYDOWN, win32.WM_SYSKEYUP, win32.WM_SYSCHAR,
         win32.WM_ACTIVATE, win32.WM_SETFOCUS, win32.WM_KILLFOCUS,
         win32.WM_IME_STARTCOMPOSITION, win32.WM_IME_ENDCOMPOSITION, win32.WM_IME_COMPOSITION,
         win32.WM_IME_NOTIFY, win32.WM_IME_CHAR, win32.WM_IME_REQUEST,
         win32.WM_IME_KEYDOWN, win32.WM_IME_KEYUP:
        return true
    case:
        return false
    }
}

window_hit_test :: proc(hwnd: win32.HWND, lparam: win32.LPARAM) -> win32.LRESULT {
    pt := win32.POINT{x = win32.GET_X_LPARAM(lparam), y = win32.GET_Y_LPARAM(lparam)}
    win32.ScreenToClient(hwnd, &pt)
    rc: win32.RECT
    win32.GetClientRect(hwnd, &rc)
    width := rc.right - rc.left
    height := rc.bottom - rc.top
    dpi := win32.GetDpiForWindow(hwnd)
    if dpi == 0 {
        dpi = ui.Dpi_Base
    }
    mx := win32.GetSystemMetricsForDpi(win32.SM_CXFRAME, dpi) + win32.GetSystemMetricsForDpi(win32.SM_CXPADDEDBORDER, dpi)
    my := win32.GetSystemMetricsForDpi(win32.SM_CYFRAME, dpi) + win32.GetSystemMetricsForDpi(win32.SM_CXPADDEDBORDER, dpi)
    if win32.IsZoomed(hwnd) == win32.FALSE {
        left := pt.x < mx
        right := pt.x >= width - mx
        top := pt.y < my
        bottom := pt.y >= height - my
        if top && left do return win32.HTTOPLEFT
        if top && right do return win32.HTTOPRIGHT
        if bottom && left do return win32.HTBOTTOMLEFT
        if bottom && right do return win32.HTBOTTOMRIGHT
        if left do return win32.HTLEFT
        if right do return win32.HTRIGHT
        if top do return win32.HTTOP
        if bottom do return win32.HTBOTTOM
    }
    sidebar := win32.LONG(f32(ui.Sidebar_Width) * app.scale)
    reserved := win32.LONG(f32(ui.Caption_Reserved_Right) * app.scale)
    cap_top := win32.LONG(f32(ui.Caption_Top_Inset) * app.scale)
    cap_bottom := win32.LONG(f32(ui.Caption_Top_Inset + ui.Caption_Height) * app.scale)
    if pt.x >= sidebar && pt.x < width - reserved && pt.y >= cap_top && pt.y < cap_bottom {
        return win32.HTCAPTION
    }
    return win32.HTCLIENT
}

window_wndproc :: proc "system" (hwnd: win32.HWND, msg: win32.UINT, wparam: win32.WPARAM, lparam: win32.LPARAM) -> win32.LRESULT {
    context = runtime.default_context()
    backend_result: win32.LRESULT
    if app.win32_ready {
        backend_result = imwin32.WndProcHandler(hwnd, msg, wparam, lparam)
    }

    when DIAGNOSTICS {
        if msg == PROBE_CONTROL {
            diagnostics_control(wparam)
            return 0
        }
    }

    if app.taskbar_created != 0 && msg == app.taskbar_created {
        had_tray := app.tray_added
        app.tray_added = false
        if (had_tray || app.hidden) && !window_add_tray() && app.hidden {
            show_from_tray()
        }
        return 0
    }

    switch msg {
    case win32.WM_NCCALCSIZE:
        if wparam == 0 {
            break
        }
        params := (^win32.NCCALCSIZE_PARAMS)(rawptr(uintptr(lparam)))
        if win32.IsZoomed(hwnd) != win32.FALSE {
            monitor := win32.MonitorFromWindow(hwnd, .MONITOR_DEFAULTTONEAREST)
            mi := win32.MONITORINFO{cbSize = size_of(win32.MONITORINFO)}
            if win32.GetMonitorInfoW(monitor, &mi) != win32.FALSE {
                params.rgrc[0] = mi.rcWork
            }
        }
        return 0
    case win32.WM_NCHITTEST:
        return window_hit_test(hwnd, lparam)
    case win32.WM_GETMINMAXINFO:
        info := (^win32.MINMAXINFO)(rawptr(uintptr(lparam)))
        info.ptMinTrackSize.x = win32.LONG(f32(ui.Min_Client_Width) * app.scale)
        info.ptMinTrackSize.y = win32.LONG(f32(ui.Min_Client_Height) * app.scale)
        return 0
    case win32.WM_ERASEBKGND:
        return 1
    case win32.WM_TIMER:
        if wparam == win32.WPARAM(DISCOVER_TIMER_ID) && app.overlay.page == .Discover {
            mark_dirty()
        }
        return 0
    case win32.WM_PAINT:
        ps: win32.PAINTSTRUCT
        win32.BeginPaint(hwnd, &ps)
        win32.EndPaint(hwnd, &ps)
        mark_dirty()
        return 0
    case win32.WM_SIZE:
        app.minimized = wparam == win32.WPARAM(win32.SIZE_MINIMIZED)
        app.resize_pending = true
        if !app.minimized {
            mark_dirty()
        }
        return 0
    case win32.WM_DPICHANGED:
        dpi := win32.UINT(win32.LOWORD(wparam))
        window_apply_dpi(dpi)
        suggested := (^win32.RECT)(rawptr(uintptr(lparam)))
        win32.SetWindowPos(hwnd, nil, suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, win32.SWP_NOZORDER | win32.SWP_NOACTIVATE)
        app.resize_pending = true
        return 0
    case win32.WM_CLOSE:
        hide_to_tray()
        return 0
    case TRAY_CALLBACK:
        if wparam == win32.WPARAM(TRAY_ID) {
            if lparam == win32.LPARAM(win32.WM_LBUTTONUP) || lparam == win32.LPARAM(win32.WM_LBUTTONDBLCLK) {
                show_from_tray()
            } else if lparam == win32.LPARAM(win32.WM_RBUTTONUP) {
                window_show_tray_menu()
            }
        }
        return 0
    case win32.WM_DESTROY:
        if app.discover_timer_active {
            win32.KillTimer(hwnd,DISCOVER_TIMER_ID)
            app.discover_timer_active = false
        }
        window_remove_tray()
        app.hwnd = nil
        win32.PostQuitMessage(0)
        return 0
    case:
    }

    if window_is_input_message(msg) {
        mark_dirty()
    }
    if backend_result != 0 {
        return backend_result
    }
    return win32.DefWindowProcW(hwnd, msg, wparam, lparam)
}

window_create :: proc(test_mode: bool) -> bool {
    instance := win32.HINSTANCE(win32.GetModuleHandleW(nil))
    class_name := win32.utf8_to_wstring(WINDOW_CLASS_NAME)
    cursor := win32.LoadCursorW(nil, cast(win32.LPCWSTR)win32._IDC_ARROW)
    wc := win32.WNDCLASSEXW{
        cbSize = size_of(win32.WNDCLASSEXW),
        style = 0,
        lpfnWndProc = window_wndproc,
        hInstance = instance,
        hIcon = window_load_app_icon(instance, false),
        hIconSm = window_load_app_icon(instance, true),
        hCursor = cursor,
        hbrBackground = nil,
        lpszClassName = class_name,
    }
    if win32.RegisterClassExW(&wc) == 0 {
        return false
    }

    dpi := win32.GetDpiForSystem()
    if dpi == 0 {
        dpi = ui.Dpi_Base
    }
    app.scale = f32(dpi) / f32(ui.Dpi_Base)
    exstyle: win32.DWORD
    if test_mode {
        exstyle = win32.DWORD(win32.WS_EX_NOACTIVATE | win32.WS_EX_TOOLWINDOW)
    }
    design_w := f32(ui.Design_Width)
    design_h := f32(ui.Design_Height)
    when DIAGNOSTICS {
        if probe.capture_width > 0 do design_w = f32(probe.capture_width)
        if probe.capture_height > 0 do design_h = f32(probe.capture_height)
    }
    client_w := win32.LONG(design_w * app.scale)
    client_h := win32.LONG(design_h * app.scale)
    title := win32.utf8_to_wstring("Workstation Hub")
    app.hwnd = win32.CreateWindowExW(
        exstyle,
        class_name,
        title,
        win32.WS_OVERLAPPEDWINDOW,
        win32.CW_USEDEFAULT,
        win32.CW_USEDEFAULT,
        client_w,
        client_h,
        nil,
        nil,
        instance,
        nil,
    )
    if app.hwnd == nil {
        return false
    }
    actual_dpi := win32.GetDpiForWindow(app.hwnd)
    if actual_dpi != 0 && actual_dpi != dpi {
        scale := f32(actual_dpi) / f32(ui.Dpi_Base)
        win32.SetWindowPos(app.hwnd, nil, 0, 0,
            win32.LONG(design_w * scale), win32.LONG(design_h * scale),
            win32.SWP_NOMOVE | win32.SWP_NOZORDER | win32.SWP_NOACTIVATE)
    }
    win32.SetWindowPos(app.hwnd, nil, 0, 0, 0, 0, win32.SWP_FRAMECHANGED | win32.SWP_NOMOVE | win32.SWP_NOZORDER | win32.SWP_NOACTIVATE | win32.SWP_NOSIZE)
    corner := DWMWCP_ROUND
    _ = DwmSetWindowAttribute(app.hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner, size_of(corner))
    window_apply_dpi(actual_dpi)
    if test_mode {
        win32.ShowWindow(app.hwnd, win32.SW_SHOWNOACTIVATE)
    } else {
        win32.ShowWindow(app.hwnd, win32.SW_RESTORE)
    }
    win32.UpdateWindow(app.hwnd)
    app.resize_pending = true
    mark_dirty()
    return true
}
