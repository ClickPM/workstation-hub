// SPDX-License-Identifier: GPL-3.0-or-later
package ws_ui

import "core:fmt"
import "core:os"
import "core:strings"
import win32 "core:sys/windows"
import im "wsui_deps:imgui"
import imwin32 "wsui_deps:imgui/backends/win32"
import imdx11 "wsui_deps:imgui/backends/dx11"
import ipc "./ipc"
import ui "./ui"

foreign import user32 "system:User32.lib"
@(default_calling_convention = "system")
foreign user32 {
    MsgWaitForMultipleObjectsEx :: proc(nCount: win32.DWORD, pHandles: ^win32.HANDLE, milliseconds, wakeMask, flags: win32.DWORD) -> win32.DWORD ---
}

foreign import wsui_imgui "wsui_deps:imgui/imgui_windows_x86_64.lib"
@(default_calling_convention = "c")
foreign wsui_imgui {
    WsUi_EnableDirectWriteFonts :: proc(atlas: ^im.FontAtlas) -> bool ---
}
MWMO_INPUTAVAILABLE :: 0x0004

App :: struct {
    hwnd: win32.HWND,
    imgui: ^im.Context,
    renderer: Renderer,
    win32_ready, dx11_ready: bool,
    tray_added, hidden, minimized, stop: bool,
    taskbar_created: win32.UINT,
    scale: f32,
    resize_pending: bool,
    dirty_frames: int,
    base_style: im.Style,
    presented: u64,
    exit_code: int,
    use_mock: bool,
    mock: ui.Mock,
    overlay: ui.Overlay_View,
    live: ipc.Live_Client,
    pipe_suffix: string,
    agent_exe: string,
    appearance: ui.Appearance,
    strong_font, mono_font: ^im.Font,
    recovery_pending_present: bool,
    frame_ready: bool,
    test_window: bool,
    discover_timer_active: bool,
}
app: App

Window_Action :: enum { Minimize, Maximize_Toggle, Close }
DISCOVER_TIMER_ID :: win32.UINT_PTR(1)

request_window_action :: proc(action: Window_Action) {
    if app.hwnd == nil {
        return
    }
    command: win32.WPARAM
    switch action {
    case .Minimize:
        command = win32.WPARAM(win32.SC_MINIMIZE)
    case .Maximize_Toggle:
        if win32.IsZoomed(app.hwnd) != win32.FALSE {
            command = win32.WPARAM(win32.SC_RESTORE)
        } else {
            command = win32.WPARAM(win32.SC_MAXIMIZE)
        }
    case .Close:
        command = win32.WPARAM(win32.SC_CLOSE)
    }
    win32.PostMessageW(app.hwnd, win32.WM_SYSCOMMAND, command, 0)
}

mark_dirty :: proc(frames := 2) {
    app.dirty_frames = max(app.dirty_frames, frames)
}

sync_discover_timer :: proc() {
    wanted := app.overlay.page == .Discover && window_visible_for_render()
    if wanted && !app.discover_timer_active {
        app.discover_timer_active = win32.SetTimer(app.hwnd,DISCOVER_TIMER_ID,1000,nil) != 0
    } else if !wanted && app.discover_timer_active {
        win32.KillTimer(app.hwnd,DISCOVER_TIMER_ID)
        app.discover_timer_active = false
    }
}

draw_board :: proc() {
    old_page := app.overlay.page
    if !app.use_mock && ipc.live_take_discover_pair_completed(&app.live) {
        ui.discover_close_pair(&app.overlay)
    }
    if !app.use_mock && ipc.live_take_discover_pair_code_clear(&app.live) {
        ui.discover_clear_pair_code(&app.overlay)
    }
    if !app.use_mock && ipc.live_policy_editor_ack_sync(&app.live) {
        app.overlay.policy_synced = false
    }
    if !app.use_mock && app.overlay.page == .Ssh && ipc.live_open_bootstrapped_endpoints(&app.live) {
        ui.reset_endpoint_draft(&app.overlay)
        ui.open_overlay(&app.overlay,.Endpoints)
    }
    state := ui.mock_snapshot(&app.mock,string(cstring(&app.overlay.endpoint_address[0])),app.overlay.via_choice,app.overlay.bind_choice) if app.use_mock else ipc.live_client_snapshot(&app.live)
    view := ui.Board_View{
        appearance = app.appearance,
        scale = app.scale,
        maximized = win32.IsZoomed(app.hwnd) != win32.FALSE,
        strong_font = app.strong_font,
        mono_font = app.mono_font,
        overlay = &app.overlay,
        assets = renderer_ui_assets(&app.renderer),
    }
    ui.draw(state, view, handle_ui_intent)
    sync_discover_timer()
    if !app.use_mock do ipc.live_policy_editor_set_open(&app.live, app.overlay.page == .Policies)
    if !app.use_mock && ui.overlay_page_entered(old_page, app.overlay.page, .Discover) {
        ipc.live_discover_open(&app.live)
    }
    if !app.use_mock && ui.overlay_page_entered(old_page, app.overlay.page, .Policies) {
        ipc.live_policy_editor_open(&app.live)
    }
    if !app.use_mock {
        ipc.live_update_policy_preflight(&app.live, state.nav == .Overview && state.has_policies && app.overlay.page == .None)
    }
    if !app.use_mock && ui.overlay_page_entered(old_page, app.overlay.page, .Settings) {
        ipc.live_request_clipboard_privacy(&app.live)
        mark_dirty()
    }
    if !app.use_mock && old_page == .Ssh && app.overlay.page == .None {
        ipc.live_client_handle_intent(&app.live,{kind=.Bootstrap_Cancel})
        ipc.live_bootstrap_dialog_closed(&app.live)
    }
    if !app.use_mock && old_page == .Discover && app.overlay.page != .Discover {
        ui.discover_close_pair(&app.overlay)
    }
    if !app.use_mock && old_page == .Endpoints && app.overlay.page != .Endpoints {
        ipc.live_close_endpoints(&app.live)
        ui.reset_endpoint_draft(&app.overlay)
        if app.overlay.page == .None do ipc.live_bootstrap_dialog_closed(&app.live)
    }
}

handle_ui_intent :: proc(intent: ui.Intent) {
    #partial switch intent.kind {
    case .Minimize: request_window_action(.Minimize)
    case .Maximize_Toggle: request_window_action(.Maximize_Toggle)
    case .Close: request_window_action(.Close)
    case .Toggle_Theme:
        app.appearance = .Light if app.appearance == .Dark else .Dark
    case .Edit_Endpoints:
        if app.use_mock {
            ui.open_overlay(&app.overlay, .Endpoints)
        } else if ipc.live_open_endpoints(&app.live) {
            ui.open_overlay(&app.overlay, .Endpoints)
        }
    case .Quick_Action:
        if app.use_mock {
            ui.mock_apply(&app.mock, intent)
        } else if intent.quick_action.kind == .Checklist {
            if !ipc.live_open_endpoints(&app.live,intent.quick_action.host_index) do ui.open_overlay(&app.overlay,.Switcher)
        } else {
            ipc.live_client_handle_intent(&app.live, intent)
        }
    case .Copy_Instructions:
        if app.use_mock {
            ui.mock_apply(&app.mock, intent)
        } else if ipc.bootstrap_copy_command(intent.text) {
            im.SetClipboardText(intent.text)
        }
    case .Discover_Copy_Pair_Command:
        if string(intent.text) == "ws pair open --ttl 120" {
            im.SetClipboardText(intent.text)
            if !app.use_mock do ipc.live_discover_pair_window_reopened(&app.live)
        }
    case:
        if app.use_mock {
            ui.mock_apply(&app.mock, intent)
            if intent.kind == .Bootstrap_Confirm && app.mock.ssh_phase == .Complete do app.overlay.page = .Endpoints
        } else {
            ipc.live_client_handle_intent(&app.live, intent)
        }
    }
    mark_dirty()
}

debug_log :: proc(operation, text: string) {
    line := fmt.tprintf("ws-ui %s: %s\n", operation, text)
    wide := win32.utf8_to_wstring(line)
    if wide != nil {
        win32.OutputDebugStringW(wide)
    }
}

die :: proc(operation: string, hr: win32.HRESULT) {
    app.stop = true
    app.exit_code = 1
    debug_log(operation, fmt.tprintf("hr=0x%08x", u32(hr)))
}

renderer_backends_shutdown :: proc() {
    if app.dx11_ready {
        imdx11.Shutdown()
        app.dx11_ready = false
    }
    if app.win32_ready {
        imwin32.Shutdown()
        app.win32_ready = false
    }
}

renderer_bootstrap :: proc() -> win32.HRESULT {
    hr := renderer_open(&app.renderer, app.hwnd)
    if hr < 0 {
        return hr
    }
    if !imwin32.Init(cast(rawptr)app.hwnd) {
        renderer_close(&app.renderer)
        return win32.HRESULT(-2147467259)
    }
    app.win32_ready = true
    if !imdx11.Init(app.renderer.device, app.renderer.device_context) {
        imwin32.Shutdown()
        app.win32_ready = false
        renderer_close(&app.renderer)
        return win32.HRESULT(-2147467259)
    }
    app.dx11_ready = true
    app.frame_ready = false
    return 0
}

recover_renderer :: proc() -> bool {
    if app.recovery_pending_present {
        debug_log("renderer recovery", "previous recovery has not presented successfully")
        return false
    }
    renderer_backends_shutdown()
    renderer_close(&app.renderer)
    hr := renderer_bootstrap()
    if hr < 0 {
        debug_log("renderer recovery bootstrap", fmt.tprintf("hr=0x%08x", u32(hr)))
        return false
    }
    app.recovery_pending_present = true
    mark_dirty()
    return true
}

render_frame :: proc() -> win32.HRESULT {
    ui.apply_imgui_colors(im.GetStyle(), app.appearance)
    imdx11.NewFrame()
    imwin32.NewFrame()
    im.NewFrame()
    draw_board()
    diagnostics_draw_ime()
    im.Render()
    return renderer_present(&app.renderer, ui.clear_color(app.appearance))
}

drain_messages :: proc() {
    msg: win32.MSG
    input_messages := 0
    for win32.PeekMessageW(&msg, nil, 0, 0, win32.PM_REMOVE) != win32.FALSE {
        if msg.message == win32.WM_QUIT {
            app.stop = true
            app.exit_code = int(msg.wParam)
            break
        }
        if window_is_input_message(msg.message) {
            input_messages += 1
        }
        win32.TranslateMessage(&msg)
        win32.DispatchMessageW(&msg)
        if app.stop {
            break
        }
    }
    if input_messages > 0 {
        mark_dirty(min(input_messages + 1, 16))
    }
}

window_visible_for_render :: proc() -> bool {
    return app.hwnd != nil && !app.hidden && !app.minimized && win32.IsWindowVisible(app.hwnd) != win32.FALSE
}

handle_queued_resize :: proc() {
    if !app.resize_pending || !window_visible_for_render() {
        return
    }
    width, height := window_client_size(app.hwnd)
    if width == 0 || height == 0 {
        app.resize_pending = false
        return
    }
    hr := renderer_resize(&app.renderer, width, height)
    app.resize_pending = false
    if hr < 0 {
        if renderer_is_device_loss(hr, &app.renderer) {
            if !recover_renderer() {
                die("renderer resize recovery", hr)
            }
        } else {
            die("renderer resize", hr)
        }
    } else {
        mark_dirty()
    }
}

run_loop_iteration :: proc() -> bool {
    defer free_all(context.temp_allocator)
    drain_messages()
    if app.stop do return false
    handle_queued_resize()
    if app.stop do return false
    can_draw := window_visible_for_render() && app.dirty_frames > 0 && app.win32_ready && app.dx11_ready && app.renderer.target != nil && app.renderer.latency != nil
    if can_draw && app.frame_ready {
        if diagnostics_should_inject() {
            if !recover_renderer() { die("controlled recovery", win32.HRESULT(-2147467259)); return false }
            return true
        }
        app.frame_ready = false
        hr := render_frame()
        accepted := hr == 0
        when DIAGNOSTICS {
            if !accepted && probe.kind != .None && renderer_is_occluded(hr) {
                probe.occluded = true
                accepted = true
            }
        }
        if accepted {
            app.presented += 1
            app.dirty_frames -= 1
            app.recovery_pending_present = false
            diagnostics_after_present()
        } else if hr > 0 {
            app.dirty_frames -= 1
        } else if renderer_is_device_loss(hr, &app.renderer) {
            if !recover_renderer() {
                die("renderer recovery", hr)
                return false
            }
        } else {
            die("renderer present", hr)
            return false
        }
        return !app.stop
    }

    handles: [3]win32.HANDLE
    handle_count: win32.DWORD
    latency_idx := -1
    ipc_idx := -1
    diag_idx := -1
    ipc_is_read := false
    if can_draw {
        latency_idx = int(handle_count)
        handles[handle_count] = app.renderer.latency
        handle_count += 1
    }
    if !app.use_mock {
        if h, is_read, ok := ipc.live_client_wait_handle(&app.live); ok {
            ipc_idx = int(handle_count)
            ipc_is_read = is_read
            handles[handle_count] = h
            handle_count += 1
        }
    }
    when DIAGNOSTICS {
        if probe.kind == .Capture && probe.wait_snapshot && !app.use_mock && probe.wait_timer != nil {
            diag_idx = int(handle_count)
            handles[handle_count] = probe.wait_timer
            handle_count += 1
        }
    }
    wait_ptr: ^win32.HANDLE = &handles[0] if handle_count > 0 else nil
    wait_result := MsgWaitForMultipleObjectsEx(handle_count, wait_ptr, win32.INFINITE, win32.QS_ALLINPUT, MWMO_INPUTAVAILABLE)
    input_result := win32.WAIT_OBJECT_0 + handle_count
    if wait_result == win32.WAIT_FAILED {
        die("message wait", win32.HRESULT(-2147467259))
        return false
    }
    if wait_result == input_result do return true
    if latency_idx >= 0 && wait_result == win32.WAIT_OBJECT_0 + win32.DWORD(latency_idx) {
        app.frame_ready = true
        return true
    }
    if ipc_idx >= 0 && wait_result == win32.WAIT_OBJECT_0 + win32.DWORD(ipc_idx) {
        if ipc_is_read {
            ipc.live_client_on_read_ready(&app.live)
        } else {
            ipc.live_client_on_timer_ready(&app.live)
        }
        if app.live.dirty {
            app.live.dirty = false
            if window_visible_for_render() {
                mark_dirty()
            }
        }
        return true
    }
    when DIAGNOSTICS {
        if diag_idx >= 0 && wait_result == win32.WAIT_OBJECT_0 + win32.DWORD(diag_idx) {
            app.exit_code = 1
            app.stop = true
            win32.PostQuitMessage(1)
            return false
        }
    }
    die("message wait result", win32.HRESULT(-2147467259))
    return false
}

run_loop :: proc() {
    for !app.stop {
        if !run_loop_iteration() {
            break
        }
    }
}

ensure_per_monitor_v2 :: proc() -> bool {
    if win32.SetProcessDpiAwarenessContext(win32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == win32.FALSE &&
       win32.GetThreadDpiAwarenessContext() != win32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 {
        debug_log("dpi", "per-monitor-v2 awareness unavailable")
        return false
    }
    return true
}

// Exclude Basic Latin + Latin-1 Supplement (0x0020..0x00FF) from merged CJK fallback
// so ASCII, numbers, middle dot (·), and multiplication sign (×) stay in Segoe UI / Cascadia Mono.
cjk_exclude_latin := [3]im.Wchar{0x0020, 0x00FF, 0}

dwrite_fonts_enabled: bool

make_font_config :: proc(merge := false, font_no: u32 = 0, y_offset: f32 = 0, exclude_latin := false) -> im.FontConfig {
    cfg := im.FontConfig{
        FontDataOwnedByAtlas = true,
        MergeMode = merge,
        PixelSnapH = true,
        OversampleH = 1 if dwrite_fonts_enabled else 2,
        OversampleV = 1,
        ExtraSizeScale = 1.0,
        GlyphMaxAdvanceX = max(f32),
        RasterizerMultiply = 1.0,
        RasterizerDensity = 1.0,
        FontNo = font_no,
        GlyphOffset = {0, y_offset},
    }
    if exclude_latin {
        cfg.GlyphExcludeRanges = &cjk_exclude_latin[0]
    }
    return cfg
}

add_font_file :: proc(io: ^im.IO, path: string, size: f32, cfg: ^im.FontConfig) -> ^im.Font {
    if !os.exists(path) do return nil
    cpath, err := strings.clone_to_cstring(path, context.temp_allocator)
    if err != nil do return nil
    return im.FontAtlas_AddFontFromFileTTF(io.Fonts, cpath, size, cfg, nil)
}

load_fonts :: proc() -> bool {
    io := im.GetIO()
    dwrite_fonts_enabled = WsUi_EnableDirectWriteFonts(io.Fonts)
    if !dwrite_fonts_enabled {
        debug_log("font", "DirectWrite loader unavailable; falling back to stb_truetype")
    }
    windir := os.get_env("WINDIR", context.temp_allocator)
    if len(windir) == 0 {
        windir = "C:\\Windows"
    }
    segoe := fmt.tprintf("%s\\Fonts\\segoeui.ttf", windir)
    msyh := fmt.tprintf("%s\\Fonts\\msyh.ttc", windir)

    base_cfg := make_font_config(false, 0, 0, false)
    if add_font_file(io, segoe, ui.Body_Font_Size, &base_cfg) != nil {
        merge_cfg := make_font_config(true, 1, 0, true)
        if add_font_file(io, msyh, ui.Body_Font_Size, &merge_cfg) == nil {
            merge_cfg.FontNo = 0
            _ = add_font_file(io, msyh, ui.Body_Font_Size, &merge_cfg)
        }
        probe.font = "segoeui+msyh"
        return true
    }
    fallback_cfg := make_font_config(false, 1, 0, false)
    if add_font_file(io, msyh, ui.Body_Font_Size, &fallback_cfg) != nil {
        probe.font = "msyh"
        return true
    }
    if im.FontAtlas_AddFontDefault(io.Fonts, nil) == nil {
        return false
    }
    probe.font = "fallback"
    debug_log("font", "segoeui/msyh unavailable; using default font")
    return true
}

load_optional_fonts :: proc() {
    io := im.GetIO()
    windir := os.get_env("WINDIR", context.temp_allocator)
    if len(windir) == 0 do windir = "C:\\Windows"

    seguisb := fmt.tprintf("%s\\Fonts\\seguisb.ttf", windir)
    segoeuib := fmt.tprintf("%s\\Fonts\\segoeuib.ttf", windir)
    msyhbd := fmt.tprintf("%s\\Fonts\\msyhbd.ttc", windir)
    msyh := fmt.tprintf("%s\\Fonts\\msyh.ttc", windir)

    strong_cfg := make_font_config(false, 0, 0, false)
    app.strong_font = add_font_file(io, seguisb, ui.Body_Font_Size, &strong_cfg)
    if app.strong_font == nil {
        app.strong_font = add_font_file(io, segoeuib, ui.Body_Font_Size, &strong_cfg)
    }
    if app.strong_font != nil {
        merge_bd := make_font_config(true, 1, 0, true)
        if add_font_file(io, msyhbd, ui.Body_Font_Size, &merge_bd) == nil {
            merge_bd.FontNo = 0
            _ = add_font_file(io, msyhbd, ui.Body_Font_Size, &merge_bd)
        }
    } else {
        fb_bd := make_font_config(false, 1, 0, false)
        app.strong_font = add_font_file(io, msyhbd, ui.Body_Font_Size, &fb_bd)
    }

    cascadia := fmt.tprintf("%s\\Fonts\\CascadiaMono.ttf", windir)
    consola := fmt.tprintf("%s\\Fonts\\consola.ttf", windir)
    mono_cfg := make_font_config(false, 0, 0, false)
    app.mono_font = add_font_file(io, cascadia, ui.Small_Font_Size, &mono_cfg)
    if app.mono_font == nil {
        app.mono_font = add_font_file(io, consola, ui.Small_Font_Size, &mono_cfg)
    }
    if app.mono_font != nil {
        merge_cjk := make_font_config(true, 1, 0, true)
        if add_font_file(io, msyh, ui.Small_Font_Size, &merge_cjk) == nil {
            merge_cjk.FontNo = 0
            _ = add_font_file(io, msyh, ui.Small_Font_Size, &merge_cjk)
        }
    }
}

main :: proc() {
    os.exit(run_app())
}

run_app :: proc() -> int {
    app.scale = 1
    app.exit_code = 0
    if !diagnostics_init() {
        return 2
    }
    defer diagnostics_shutdown()

    im.CHECKVERSION()
    app.imgui = im.CreateContext(nil)
    if app.imgui == nil {
        return 1
    }
    defer im.DestroyContext(app.imgui)

    io := im.GetIO()
    io.IniFilename = nil
    io.LogFilename = nil
    io.ConfigFlags += {.NavEnableKeyboard}
    if !load_fonts() {
        return 1
    }
    load_optional_fonts()
    app.base_style = im.GetStyle()^
    app.base_style.FontSizeBase = ui.Body_Font_Size
    app.base_style.PopupRounding = 6
    app.base_style.PopupBorderSize = 1

    app.taskbar_created = win32.RegisterWindowMessageW(win32.utf8_to_wstring("TaskbarCreated"))
    offline := false
    for i := 1; i < len(os.args); i += 1 {
        a := os.args[i]
        switch a {
        case "--mock":
            app.use_mock = true
        case "--mock-offline":
            app.use_mock = true
            offline = true
        case "--dark":
            app.appearance = .Dark
        case "--pipe-suffix":
            if i + 1 < len(os.args) {
                i += 1
                app.pipe_suffix = os.args[i]
            }
        case "--agent-exe":
            if i + 1 < len(os.args) {
                i += 1
                app.agent_exe = os.args[i]
            }
        }
    }
    app.mock = ui.mock_new(offline)
    when DIAGNOSTICS {
        if probe.mock_nav_set {
            app.use_mock = true
            app.mock.nav = probe.mock_nav
        }
        if probe.mock_overlay_set {
            app.use_mock = true
            ui.open_overlay(&app.overlay, probe.mock_overlay)
            if probe.mock_overlay == .Switcher do app.overlay.switch_selected = 2
            if probe.mock_overlay == .Ssh {
                app.overlay.ssh_target = {}
                target := "130"
                for i in 0..<len(target) do app.overlay.ssh_target[i] = target[i]
                app.overlay.focus_target = false
                app.mock.ssh_phase = .Needs_Confirmation
            }
            if probe.mock_overlay == .Endpoints {
                app.mock.trusted_arch = true
                app.mock.ssh_phase = .Complete
                if probe.mock_endpoint_add {
                    app.overlay.endpoint_open = true
                    app.overlay.focus_endpoint = true
                    sample := "192.168.100.135"
                    for i in 0..<len(sample) do app.overlay.endpoint_address[i] = sample[i]
                }
            }
            if probe.mock_overlay == .Discover {
                ui.discover_select_pair_device(&app.overlay, 0, "7b4e2c91a1b2c3d4")
                code := "K7M9-Q4P2"
                for i in 0..<len(code) do app.overlay.discover_pair_code[i] = code[i]
                alias := "工作站-2"
                for i in 0..<len(alias) do app.overlay.discover_pair_alias[i] = alias[i]
            }
            if probe.mock_overlay == .Policies {
                app.mock.policy_selected = 2
                ui.mock_policy_reset_editor(&app.mock)
                app.overlay.policy_synced = false
            }
        }
    }
    if !app.use_mock {
        if ipc.live_client_init(&app.live, app.pipe_suffix, app.agent_exe) {
            _ = ipc.live_client_try_connect(&app.live)
        }
    }
    defer ipc.live_client_destroy(&app.live)
    app.test_window = probe.kind == .Recovery || probe.kind == .Tray || probe.kind == .Crash || probe.kind == .Capture
    if !ensure_per_monitor_v2() {
        return 1
    }
    if !window_create(app.test_window) {
        return 1
    }
    if probe.kind == .None {
        _ = window_add_tray()
    }

    hr := renderer_bootstrap()
    if hr < 0 {
        die("renderer bootstrap", hr)
    } else {
        mark_dirty()
        run_loop()
    }

    renderer_backends_shutdown()
    renderer_close(&app.renderer)
    if app.hwnd != nil {
        window_remove_tray()
        win32.DestroyWindow(app.hwnd)
        app.hwnd = nil
    }
    return app.exit_code
}
