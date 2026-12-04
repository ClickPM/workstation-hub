// SPDX-License-Identifier: GPL-3.0-or-later
package ws_ui

import "core:fmt"
import "core:os"
import "core:strconv"
import win32 "core:sys/windows"
import im "wsui_deps:imgui"
import ui "./ui"

DIAGNOSTICS :: #config(WS_UI_DIAGNOSTICS, false)

Probe_Kind :: enum { None, Recovery, Tray, Crash, Ime, Capture }
PROBE_CONTROL :: win32.WM_APP + 0x58

foreign import wsui_kernel32 "system:Kernel32.lib"
@(default_calling_convention = "system")
foreign wsui_kernel32 {
    GetProcessHandleCount :: proc(hProcess: win32.HANDLE, pdwHandleCount: ^win32.DWORD) -> win32.BOOL ---
    SetErrorMode :: proc(uMode: win32.UINT) -> win32.UINT ---
}

Probe_State :: struct {
    kind: Probe_Kind,
    dir: string,
    file: ^os.File,
    ready_reported: bool,
    occluded: bool,
    recovery_count: int,
    inject_now: bool,
    waiting_after_inject: bool,
    font: string,
    ime_buf: [256]u8,
    capture_path: string,
    capture_done: bool,
    wait_snapshot: bool,
    wait_timer: win32.HANDLE,
    mock_nav_set: bool,
    mock_nav: ui.Nav,
    mock_overlay_set: bool,
    mock_overlay: ui.Overlay_Page,
    mock_endpoint_add: bool,
    capture_width: int,
    capture_height: int,
}
probe: Probe_State

dump_path_w: [win32.MAX_PATH]u16
dump_path_ready: bool
previous_filter: win32.LPTOP_LEVEL_EXCEPTION_FILTER

SEM_NOGPFAULTERRORBOX :: win32.UINT(0x0002)
CRASH_EXCEPTION_CODE :: win32.DWORD(0xE0425753)

diag_unhandled_filter :: proc "system" (info: ^win32.EXCEPTION_POINTERS) -> win32.LONG {
    if dump_path_ready {
        file := win32.CreateFileW(
            win32.LPCWSTR(rawptr(&dump_path_w[0])),
            win32.GENERIC_WRITE,
            0,
            nil,
            win32.CREATE_NEW,
            win32.FILE_ATTRIBUTE_NORMAL,
            nil,
        )
        if file != win32.INVALID_HANDLE_VALUE {
            dump_type := win32.MINIDUMP_TYPE(u32(win32.MINIDUMP_TYPE.WithThreadInfo) | u32(win32.MINIDUMP_TYPE.WithHandleData))
            exception := win32.MINIDUMP_EXCEPTION_INFORMATION{
                ThreadId = win32.GetCurrentThreadId(),
                ExceptionPointers = info,
                ClientPointers = win32.FALSE,
            }
            ok := win32.MiniDumpWriteDump(win32.GetCurrentProcess(), win32.GetCurrentProcessId(), file, dump_type, &exception, nil, nil)
            win32.CloseHandle(file)
            if ok == win32.FALSE {
                win32.DeleteFileW(win32.LPCWSTR(rawptr(&dump_path_w[0])))
            }
        }
    }
    return 0
}

diagnostics_prepare_dump_path :: proc() {
    dir := probe.dir
    if len(dir) == 0 {
        local := os.get_env("LOCALAPPDATA", context.temp_allocator)
        if len(local) == 0 {
            return
        }
        dir = fmt.tprintf("%s\\WorkstationHub\\Dumps", local)
        _ = os.make_directory_all(dir)
    }
    pid := win32.GetCurrentProcessId()
    for i in 0..<1000 {
        path := fmt.tprintf("%s\\ws-ui-%d-%d.dmp", dir, pid, i)
        if !os.exists(path) {
            wide := win32.utf8_to_utf16(dump_path_w[:], path)
            dump_path_ready = len(wide) > 0
            return
        }
    }
}

diagnostics_install_filter :: proc() {
    diagnostics_prepare_dump_path()
    previous_filter = win32.SetUnhandledExceptionFilter(diag_unhandled_filter)
}

diagnostics_restore_filter :: proc() {
    win32.SetUnhandledExceptionFilter(previous_filter)
}

probe_line :: proc(text: string) {
    if probe.file == nil {
        return
    }
    _, _ = os.write_string(probe.file, text)
    _, _ = os.write_string(probe.file, "\n")
    _ = os.flush(probe.file)
}

diagnostics_parse :: proc() -> bool {
    when DIAGNOSTICS {
        args := os.args
        for i := 1; i < len(args); i += 1 {
            switch args[i] {
            case "--smoke-recovery":
                probe.kind = .Recovery
            case "--smoke-tray":
                probe.kind = .Tray
            case "--smoke-crash":
                probe.kind = .Crash
            case "--ime":
                if probe.kind == .None {
                    probe.kind = .Ime
                }
            case "--capture-bmp":
                if i + 1 >= len(args) {
                    return false
                }
                i += 1
                probe.kind = .Capture
                probe.capture_path = args[i]
            case "--wait-snapshot":
                probe.wait_snapshot = true
            case "--capture-size":
                if i + 2 >= len(args) { return false }
                w,wok := strconv.parse_int(args[i+1])
                h,hok := strconv.parse_int(args[i+2])
                if !wok || !hok { return false }
                probe.capture_width = w
                probe.capture_height = h
                i += 2
            case "--mock-nav":
                if i + 1 >= len(args) {
                    return false
                }
                i += 1
                switch args[i] {
                case "overview":
                    probe.mock_nav = .Overview
                    probe.mock_nav_set = true
                case "display":
                    probe.mock_nav = .Display
                    probe.mock_nav_set = true
                case "stream":
                    probe.mock_nav = .Stream
                    probe.mock_nav_set = true
                case "clipboard":
                    probe.mock_nav = .Clipboard
                    probe.mock_nav_set = true
                case:
                    return false
                }
            case "--mock-overlay":
                if i + 1 >= len(args) { return false }
                i += 1
                probe.mock_overlay_set = true
                switch args[i] {
                case "switcher": probe.mock_overlay = .Switcher
                case "settings": probe.mock_overlay = .Settings
                case "policies": probe.mock_overlay = .Policies
                case "ssh": probe.mock_overlay = .Ssh
                case "endpoints": probe.mock_overlay = .Endpoints
                case "discover": probe.mock_overlay = .Discover
                case "endpoint-add":
                    probe.mock_overlay = .Endpoints
                    probe.mock_endpoint_add = true
                case: return false
                }
            case "--probe-dir":
                if i + 1 >= len(args) {
                    return false
                }
                i += 1
                probe.dir = args[i]
            case:
            }
        }
        if probe.kind == .Capture && len(probe.capture_path) == 0 {
            return false
        }
        if probe.kind == .Recovery || probe.kind == .Tray || probe.kind == .Crash {
            if len(probe.dir) == 0 || !os.is_directory(probe.dir) {
                return false
            }
            path := fmt.tprintf("%s\\events.txt", probe.dir)
            file, err := os.open(path, {.Write, .Create, .Excl}, os.Permissions_Default_File)
            if err != nil {
                return false
            }
            probe.file = file
        }
    }
    return true
}

diagnostics_init :: proc() -> bool {
    if !diagnostics_parse() {
        return false
    }
    when DIAGNOSTICS {
        if probe.kind == .Capture && probe.wait_snapshot {
            probe.wait_timer = win32.CreateWaitableTimerW(nil, win32.TRUE, nil)
            if probe.wait_timer == nil {
                return false
            }
            due := win32.LARGE_INTEGER(-5000 * 10000) // 5 second safety timeout
            if win32.SetWaitableTimerEx(probe.wait_timer, &due, 0, nil, nil, nil, 0) == win32.FALSE {
                win32.CloseHandle(probe.wait_timer)
                probe.wait_timer = nil
                return false
            }
        }
    }
    diagnostics_install_filter()
    return true
}

diagnostics_shutdown :: proc() {
    when DIAGNOSTICS {
        if probe.wait_timer != nil {
            win32.CloseHandle(probe.wait_timer)
            probe.wait_timer = nil
        }
    }
    if probe.file != nil {
        _ = os.flush(probe.file)
        _ = os.close(probe.file)
        probe.file = nil
    }
    diagnostics_restore_filter()
}

diagnostics_event_ready :: proc() {
    if probe.ready_reported {
        return
    }
    probe.ready_reported = true
    if probe.file == nil {
        return
    }
    font := probe.font
    if len(font) == 0 {
        font = "fallback"
    }
    if probe.occluded {
        probe_line(fmt.tprintf("ready hwnd=%d frames=%d font=%s occluded=true", u64(uintptr(app.hwnd)), app.presented, font))
    } else {
        probe_line(fmt.tprintf("ready hwnd=%d frames=%d font=%s", u64(uintptr(app.hwnd)), app.presented, font))
    }
    when DIAGNOSTICS {
        if probe.kind == .Crash {
            SetErrorMode(SEM_NOGPFAULTERRORBOX)
            win32.RaiseException(CRASH_EXCEPTION_CODE, 0, 0, nil)
        }
    }
}

diagnostics_snapshot_ready :: proc() -> bool {
    return app.live.connected && (app.live.seq > 0 || len(app.live.health) > 0 || len(app.live.hosts) > 0)
}

diagnostics_should_capture :: proc() -> bool {
    when DIAGNOSTICS {
        if probe.kind != .Capture || probe.capture_done || len(probe.capture_path) == 0 {
            return false
        }
        if probe.wait_snapshot && !app.use_mock {
            return diagnostics_snapshot_ready() && app.presented >= 1
        }
        return app.presented >= 1
    }
    return false
}

diagnostics_should_inject :: proc() -> bool {
    when DIAGNOSTICS {
        if probe.kind == .Recovery && probe.inject_now {
            probe.inject_now = false
            probe.waiting_after_inject = true
            return true
        }
    }
    return false
}

diagnostics_after_present :: proc() {
    diagnostics_event_ready()
    when DIAGNOSTICS {
        if probe.kind == .Capture && probe.capture_done {
            app.stop = true
            win32.PostQuitMessage(i32(app.exit_code))
            return
        }
        if probe.kind == .Recovery && probe.recovery_count == 0 && !probe.inject_now && !probe.waiting_after_inject && app.presented >= 2 {
            probe.inject_now = true
            mark_dirty()
        }
        if probe.kind == .Recovery && probe.waiting_after_inject {
            probe.waiting_after_inject = false
            probe.recovery_count += 1
            handles: win32.DWORD
            if GetProcessHandleCount(win32.GetCurrentProcess(), &handles) == win32.FALSE {
                probe_line("probe-error reason=handle-count")
                app.exit_code = 1
                app.stop = true
                win32.PostQuitMessage(1)
                return
            }
            memory: win32.PROCESS_MEMORY_COUNTERS_EX
            memory.cb = size_of(win32.PROCESS_MEMORY_COUNTERS_EX)
            if win32.GetProcessMemoryInfo(win32.GetCurrentProcess(), cast(win32.PPROCESS_MEMORY_COUNTERS)&memory, size_of(win32.PROCESS_MEMORY_COUNTERS_EX)) == win32.FALSE {
                probe_line("probe-error reason=memory-info")
                app.exit_code = 1
                app.stop = true
                win32.PostQuitMessage(1)
                return
            }
            private_bytes := u64(memory.PrivateUsage)
            probe_line(fmt.tprintf("recovered n=%d frames=%d handles=%d private=%d", probe.recovery_count, app.presented, handles, private_bytes))
            if probe.recovery_count >= 10 {
                app.stop = true
                win32.PostQuitMessage(0)
            } else {
                probe.inject_now = true
                mark_dirty()
            }
        }
    }
}

diagnostics_event_tray_hidden :: proc() {
    when DIAGNOSTICS {
        if probe.kind == .Tray && probe.file != nil {
            probe_line(fmt.tprintf("tray-hidden frames=%d", app.presented))
        }
    }
}

diagnostics_control :: proc(wparam: win32.WPARAM) {
    when DIAGNOSTICS {
        if probe.kind != .Tray {
            return
        }
        switch wparam {
        case 1:
            hide_to_tray()
        case 2:
            probe_line(fmt.tprintf("sample frames=%d", app.presented))
        case 3:
            app.stop = true
            win32.PostQuitMessage(0)
        case:
        }
    }
}

diagnostics_draw_ime :: proc() {
    when DIAGNOSTICS {
        if probe.kind != .Ime {
            return
        }
        im.SetNextWindowPos(im.Vec2{f32(ui.Ime_X), f32(ui.Ime_Y)}, .Once)
        im.SetNextWindowSize(im.Vec2{f32(ui.Ime_W), f32(ui.Ime_H)}, .Once)
        if im.Begin("IME diagnostics", nil, {.NoSavedSettings}) {
            _ = im.InputText("##ime", cstring(&probe.ime_buf[0]), len(probe.ime_buf))
        }
        im.End()
    }
}
