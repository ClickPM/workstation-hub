package e11ui

// e11-ui spike main: Per-Monitor-V2 DPI, D3D11 flip-model swapchain,
// event-driven MsgWaitForMultipleObjectsEx loop, tray, pipe client,
// crash dump injection, device-loss recovery. COMPILE-TIME SPIKE.
import "base:runtime"
import win32 "core:sys/windows"
import "core:fmt"
import "core:os"
import "core:strings"

import im "./odin-imgui"
import imwin32 "./odin-imgui/backends/win32"
import imdx11 "./odin-imgui/backends/dx11"

import "vendor:directx/d3d11"
import "vendor:directx/dxgi"

TRAY_MSG :: win32.WM_USER + 0x571
TRAY_ID :: 1
IDM_EXIT :: 1001

g_device: ^d3d11.IDevice
g_ctx: ^d3d11.IDeviceContext
g_swap: ^dxgi.ISwapChain2
g_rtv: ^d3d11.IRenderTargetView
g_frame_latency_waitable: win32.HANDLE
g_resize_w: u32
g_resize_h: u32
g_hwnd: win32.HWND

g_pipe: PipeClient
g_replica: Replica
g_tray_active: bool
g_dirty: bool
g_trailing: int
g_wakeups: u64
g_frames: u64
g_recoveries: u64
g_dpi_scale: f32 = 1.0
g_base_style_saved: bool
g_base_style: im.Style
g_agent_path: string
g_crash_av_at: i64 = -1
g_inject_lost_at: i64 = -1
g_done: bool
g_input_buf: [256]u8
g_input_len: int
g_last_delta_latency_vis: i64 = -1
g_last_delta_latency_tray: i64 = -1
g_last_rss_log: i64
g_sampled_burst_logs: int
g_sampled_tray_logs: int

now_ms :: proc() -> i64 {
	return i64(precise_us() / 1000)
}

// ---- crash dump ----

write_dump :: proc "system" (ep: ^win32.EXCEPTION_POINTERS) -> win32.LONG {
	context = runtime.default_context()
	dir := fmt.tprintf(`%s\WorkstationHubSpike\dumps`, os.get_env("LOCALAPPDATA", context.temp_allocator))
	mkdirp(dir)
	path := fmt.tprintf(`%s\ui-%d.dmp`, dir, precise_us())
	wpath := win32.utf8_to_wstring_alloc(path)
	hf := win32.CreateFileW(wpath, win32.GENERIC_WRITE, 0, nil, win32.CREATE_ALWAYS, 0, nil)
	if hf != win32.INVALID_HANDLE_VALUE {
		mep: win32.MINIDUMP_EXCEPTION_INFORMATION
		mep.ThreadId = win32.GetCurrentThreadId()
		mep.ExceptionPointers = ep
		mep.ClientPointers = false
		win32.MiniDumpWriteDump(
			win32.GetCurrentProcess(),
			win32.GetCurrentProcessId(),
			hf,
			win32.MINIDUMP_TYPE(0x1000 | 0x4), // WithThreadInfo | WithHandleData
			&mep,
			nil,
			nil,
		)
		win32.CloseHandle(hf)
	}
	log_line("crash", fmt.tprintf("unhandled exception code=%x dump=%s", u32(ep.ExceptionRecord.ExceptionCode), path))
	return 0 // EXCEPTION_CONTINUE_SEARCH
}

unhandled :: proc "system" (ep: ^win32.EXCEPTION_POINTERS) -> win32.LONG {
	return write_dump(ep)
}

crash_av :: proc() {
	// non-nil invalid address: Odin -debug nil checks only fire on literal nil,
	// so this reaches the access itself and the unhandled filter sees c0000005
	p := cast(^u8)uintptr(0x10)
	p^ = 42
}

// ---- device ----

create_device :: proc(hwnd: win32.HWND) -> bool {
	feature_levels := [2]d3d11.FEATURE_LEVEL{._11_0, ._10_0}
	fl: d3d11.FEATURE_LEVEL
	hr := d3d11.CreateDevice(nil, .HARDWARE, nil, {}, &feature_levels[0], 2, d3d11.SDK_VERSION, &g_device, &fl, &g_ctx)
	if hr != 0 {
		hr = d3d11.CreateDevice(nil, .WARP, nil, {}, &feature_levels[0], 2, d3d11.SDK_VERSION, &g_device, &fl, &g_ctx)
	}
	if hr != 0 {
		log_line("d3d", fmt.tprintf("CreateDevice failed hr=%x", u32(hr)))
		return false
	}
	// factory from device: ID3D11Device -> IDXGIDevice -> IDXGIAdapter -> parent IDXGIFactory2
	dxdev: ^dxgi.IDevice
	if g_device->QueryInterface(dxgi.IDevice_UUID, (^rawptr)(&dxdev)) != 0 {
		log_line("d3d", "no IDXGIDevice")
		return false
	}
	defer dxdev->Release()
	adapter: ^dxgi.IAdapter
	if dxdev->GetAdapter(&adapter) != 0 {
		log_line("d3d", "no adapter")
		return false
	}
	defer adapter->Release()
	factory: ^dxgi.IFactory2
	if adapter->GetParent(dxgi.IFactory2_UUID, (^rawptr)(&factory)) != 0 {
		log_line("d3d", "no factory2")
		return false
	}
	defer factory->Release()
	factory->MakeWindowAssociation(dxgi.HWND(hwnd), {.NO_ALT_ENTER})
	return create_swapchain(hwnd)
}

create_swapchain :: proc(hwnd: win32.HWND) -> bool {
	// factory from device (fresh query each time)
	dxdev: ^dxgi.IDevice
	if g_device->QueryInterface(dxgi.IDevice_UUID, (^rawptr)(&dxdev)) != 0 {
		return false
	}
	defer dxdev->Release()
	adapter: ^dxgi.IAdapter
	if dxdev->GetAdapter(&adapter) != 0 {
		return false
	}
	defer adapter->Release()
	factory: ^dxgi.IFactory2
	if adapter->GetParent(dxgi.IFactory2_UUID, (^rawptr)(&factory)) != 0 {
		return false
	}
	defer factory->Release()

	sd := dxgi.SWAP_CHAIN_DESC1{
		Width = 0,
		Height = 0,
		Format = .R8G8B8A8_UNORM,
		Stereo = false,
		SampleDesc = {Count = 1, Quality = 0},
		BufferUsage = {.RENDER_TARGET_OUTPUT},
		BufferCount = 2,
		Scaling = .STRETCH,
		SwapEffect = .FLIP_DISCARD,
		AlphaMode = .UNSPECIFIED,
		Flags = {.FRAME_LATENCY_WAITABLE_OBJECT},
	}
	sc1: ^dxgi.ISwapChain1
	if factory->CreateSwapChainForHwnd(cast(^dxgi.IUnknown)g_device, dxgi.HWND(hwnd), &sd, nil, nil, &sc1) != 0 {
		log_line("d3d", "CreateSwapChainForHwnd failed")
		return false
	}
	// query ISwapChain2
	if sc1->QueryInterface(dxgi.ISwapChain2_UUID, (^rawptr)(&g_swap)) != 0 {
		log_line("d3d", "no swapchain2")
		return false
	}
	sc1->Release()
	g_swap->SetMaximumFrameLatency(1)
	g_frame_latency_waitable = win32.HANDLE(g_swap->GetFrameLatencyWaitableObject())
	create_rtv()
	return true
}

create_rtv :: proc() {
	bb: ^d3d11.ITexture2D
	if g_swap->GetBuffer(0, d3d11.ITexture2D_UUID, (^rawptr)(&bb)) == 0 {
		g_device->CreateRenderTargetView(cast(^d3d11.IResource)bb, nil, &g_rtv)
		bb->Release()
	}
}

destroy_rtv :: proc() {
	if g_rtv != nil {
		g_rtv->Release()
		g_rtv = nil
	}
}

cleanup_device :: proc() {
	destroy_rtv()
	if g_frame_latency_waitable != nil {
		win32.CloseHandle(g_frame_latency_waitable)
		g_frame_latency_waitable = nil
	}
	if g_swap != nil {
		g_swap->Release()
		g_swap = nil
	}
	if g_ctx != nil {
		g_ctx->Release()
		g_ctx = nil
	}
	if g_device != nil {
		g_device->Release()
		g_device = nil
	}
}

recover_device :: proc(injected: bool) {
	how := "real"
	if injected {
		how = "injected"
	}
	reason: win32.HRESULT = 0
	if g_device != nil {
		reason = win32.HRESULT(g_device->GetDeviceRemovedReason())
	}
	log_line("d3d", fmt.tprintf("device loss (%s) reason=%x - recovering", how, u32(reason)))
	jlog("device_loss", fmt.tprintf(`,"injected":%v,"reason":%d`, injected, u32(reason)))
	// full device restart: both backends shut down and re-initialised around the
	// device recreation. the dx11 backend Shutdown destroys viewport platform data
	// (DestroyPlatformWindows); re-initialising the win32 backend recreates the
	// main viewport's platform data, which is what the next core NewFrame needs.
	imdx11.Shutdown()
	imwin32.Shutdown()
	cleanup_device()
	if create_device(g_hwnd) {
		imwin32.Init(g_hwnd)
		imdx11.Init(g_device, g_ctx)
		g_recoveries += 1
		g_dirty = true
		log_line("d3d", fmt.tprintf("device recovered new_device=%x", uintptr(g_device)))
		jlog("device_recovered", fmt.tprintf(`,"device":%d`, u64(uintptr(g_device))))
	} else {
		log_line("d3d", "device recovery FAILED")
	}
}

// ---- dpi ----

apply_dpi :: proc(hwnd: win32.HWND) {
	dpi := win32.GetDpiForWindow(hwnd)
	scale := f32(dpi) / 96.0
	if scale != g_dpi_scale {
		ratio := scale / g_dpi_scale
		style := im.GetStyle()
		im.Style_ScaleAllSizes(style, ratio)
		g_dpi_scale = scale
		style.FontScaleDpi = scale
		log_line("dpi", fmt.tprintf("dpi=%d scale=%.2f", dpi, scale))
	}
	g_dirty = true
}

// ---- tray ----

tray_add :: proc(hwnd: win32.HWND) {
	nid: win32.NOTIFYICONDATAW
	nid.cbSize = size_of(win32.NOTIFYICONDATAW)
	nid.hWnd = hwnd
	nid.uID = TRAY_ID
	nid.uFlags = win32.NIF_MESSAGE | win32.NIF_ICON | win32.NIF_TIP
	nid.uCallbackMessage = TRAY_MSG
	nid.hIcon = win32.LoadIconW(nil, cast(win32.wstring)win32.MAKEINTRESOURCEW(32512)) // IDI_APPLICATION
	tip := win32.utf8_to_wstring_alloc("e11-ui spike")
	tiputf16 := win32.utf8_to_utf16_alloc("e11-ui spike")
	for ch, i in tiputf16 {
		if i >= len(nid.szTip) - 1 {
			break
		}
		nid.szTip[i] = ch
	}
	win32.Shell_NotifyIconW(win32.NIM_ADD, &nid)
}

tray_remove :: proc(hwnd: win32.HWND) {
	nid: win32.NOTIFYICONDATAW
	nid.cbSize = size_of(win32.NOTIFYICONDATAW)
	nid.hWnd = hwnd
	nid.uID = TRAY_ID
	win32.Shell_NotifyIconW(win32.NIM_DELETE, &nid)
}

hide_to_tray :: proc() {
	g_tray_active = true
	win32.ShowWindow(g_hwnd, win32.SW_HIDE)
	g_dirty = false
	jlog("tray_hide", "")
	log_line("tray", "hidden to tray - rendering stopped")
}

restore_from_tray :: proc() {
	g_tray_active = false
	win32.ShowWindow(g_hwnd, win32.SW_RESTORE)
	win32.SetForegroundWindow(g_hwnd)
	g_dirty = true
	g_trailing = 2
	jlog("tray_restore", "")
	log_line("tray", "restored")
}

// ---- wnd proc ----

wnd_proc :: proc "system" (hwnd: win32.HWND, msg: win32.UINT, wparam: win32.WPARAM, lparam: win32.LPARAM) -> win32.LRESULT {
	context = runtime.default_context()
	if result := imwin32.WndProcHandler(hwnd, msg, wparam, lparam); result != 0 {
		g_dirty = true
		g_trailing = 2
		return result
	}
	switch msg {
	case win32.WM_CLOSE:
		hide_to_tray()
		return 0
	case win32.WM_SIZE:
		if wparam == win32.SIZE_MINIMIZED {
			return 0
		}
		g_resize_w = u32(win32.LOWORD(u32(lparam)))
		g_resize_h = u32(win32.HIWORD(u32(lparam)))
		g_dirty = true
		return 0
	case win32.WM_DPICHANGED:
		rect := cast(^win32.RECT)uintptr(lparam)
		win32.SetWindowPos(hwnd, nil, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, win32.SWP_NOZORDER | win32.SWP_NOACTIVATE)
		apply_dpi(hwnd)
		return 0
	case win32.WM_KEYDOWN:
		if wparam == 0x78 { // VK_F9
			log_line("d3d", "F9 pressed - injecting device loss")
			recover_device(true)
		}
		g_dirty = true
		return 0
	case win32.WM_DESTROY:
		win32.PostQuitMessage(0)
		return 0
	case TRAY_MSG:
		if lparam == win32.WM_LBUTTONUP {
			restore_from_tray()
		} else if lparam == win32.WM_RBUTTONUP {
			menu := win32.CreatePopupMenu()
			win32.AppendMenuW(menu, win32.MF_STRING, IDM_EXIT, win32.L("Exit"))
			pt: win32.POINT
			win32.GetCursorPos(&pt)
			win32.SetForegroundWindow(hwnd)
			cmd := win32.TrackPopupMenu(menu, 0x0100, pt.x, pt.y, 0, hwnd, nil) // TPM_RETURNCMD
			win32.DestroyMenu(menu)
			if cmd == IDM_EXIT {
				g_done = true
			}
		}
		return 0
	case win32.WM_MOUSEMOVE, win32.WM_LBUTTONDOWN, win32.WM_LBUTTONUP, win32.WM_RBUTTONDOWN, win32.WM_MOUSEWHEEL, win32.WM_CHAR, win32.WM_KEYUP, win32.WM_SYSKEYDOWN, win32.WM_SYSKEYUP:
		g_dirty = true
		g_trailing = 2
	}
	return win32.DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---- rendering ----

render_frame :: proc(clear_color: ^im.Vec4) {
	imdx11.NewFrame()
	imwin32.NewFrame()
	im.NewFrame()

	io := im.GetIO()
	im.Begin("e11-ui spike (hosts)")
	im.Text("seq=%d hash=%x resyncs=%d deltas=%d", g_replica.seq, replica_hash(&g_replica), g_replica.resyncs, g_replica.deltas)
	im.Text("wakeups=%d frames=%d recoveries=%d tray=%v", g_wakeups, g_frames, g_recoveries, g_tray_active)
	im.Text("last delta latency vis=%dus tray=%dus", g_last_delta_latency_vis, g_last_delta_latency_tray)
	if im.Button("Crash (AV)") {
		crash_av()
	}
	im.SeparatorText("hosts")
	if im.BeginTable("hosts", 4, {}) {
		im.TableSetupColumn("id")
		im.TableSetupColumn("name")
		im.TableSetupColumn("online")
		im.TableSetupColumn("rtt_ms")
		im.TableHeadersRow()
		ids := make([dynamic]u64, 0, len(g_replica.hosts), context.temp_allocator)
		for id in g_replica.hosts {
			append(&ids, id)
		}
		for i in 1 ..< len(ids) {
			for j := i; j > 0 && ids[j] < ids[j - 1]; j -= 1 {
				ids[j], ids[j - 1] = ids[j - 1], ids[j]
			}
		}
		for id in ids {
			h := g_replica.hosts[id]
			im.TableNextRow()
			im.TableNextColumn()
			im.Text("%d", h.id)
			im.TableNextColumn()
			im.Text("%s", h.name)
			im.TableNextColumn()
			im.Text("%v", h.online)
			im.TableNextColumn()
			im.Text("%d", h.rtt_ms)
		}
		im.EndTable()
	}
	im.SeparatorText("chinese input")
	// InputText with backing buffer; imgui is utf8 - msyh font renders it
	if im.InputText("##zh", cast(cstring)&g_input_buf[0], len(g_input_buf) - 1, {}) {
		log_line("ime", "input committed")
	}
	im.End()

	im.Render()
	cc := [4]f32{clear_color.x * clear_color.w, clear_color.y * clear_color.w, clear_color.z * clear_color.w, clear_color.w}
	g_ctx->OMSetRenderTargets(1, &g_rtv, nil)
	g_ctx->ClearRenderTargetView(g_rtv, &cc)
	imdx11.RenderDrawData(im.GetDrawData())
	hr := g_swap->Present(1, {})
	g_frames += 1
	if hr == dxgi.ERROR_DEVICE_REMOVED || hr == dxgi.ERROR_DEVICE_RESET {
		recover_device(false)
	}
	_ = io
}

// ---- memory log ----

log_rss :: proc() {
	pmc: win32.PROCESS_MEMORY_COUNTERS
	pmc.cb = size_of(win32.PROCESS_MEMORY_COUNTERS)
	if win32.GetProcessMemoryInfo(win32.GetCurrentProcess(), &pmc, size_of(pmc)) {
		jlog("rss", fmt.tprintf(`,"rss_bytes":%d,"priv_bytes":%d,"wakeups":%d,"frames":%d,"tray":%v,"seq":%d,"hash":"%x"`, pmc.WorkingSetSize, pmc.PagefileUsage, g_wakeups, g_frames, g_tray_active, g_replica.seq, replica_hash(&g_replica)))
	}
}

win32_utf8_env :: proc(name: string) -> string {
	return env_get(name)
}

// ---- main ----

main :: proc() {
	args := parse_args()
	g_agent_path = args.agent_path
	if args.crash_av_after_ms >= 0 {
		g_crash_av_at = now_ms() + args.crash_av_after_ms
	}
	if args.inject_lost_after_ms >= 0 {
		g_inject_lost_at = now_ms() + args.inject_lost_after_ms
	}

	// Per-Monitor-V2 before any window
	win32.SetProcessDpiAwarenessContext(win32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
	win32.SetUnhandledExceptionFilter(unhandled)

	main_scale := imwin32.GetDpiScaleForMonitor(win32.MonitorFromPoint(win32.POINT{0, 0}, .MONITOR_DEFAULTTOPRIMARY))
	g_dpi_scale = main_scale

	wc := win32.WNDCLASSEXW{
		cbSize = size_of(win32.WNDCLASSEXW),
		style = win32.CS_CLASSDC,
		lpfnWndProc = wnd_proc,
		hInstance = win32.HINSTANCE(win32.GetModuleHandleW(nil)),
		lpszClassName = win32.L("e11-ui-spike"),
	}
	win32.RegisterClassExW(&wc)
	hwnd := win32.CreateWindowW(
		wc.lpszClassName,
		win32.L("e11-ui spike"),
		win32.WS_OVERLAPPEDWINDOW,
		100,
		100,
		i32(900 * main_scale),
		i32(600 * main_scale),
		nil,
		nil,
		wc.hInstance,
		nil,
	)
	g_hwnd = hwnd

	if !create_device(hwnd) {
		log_line("d3d", "device creation failed at startup")
		return
	}
	win32.ShowWindow(hwnd, win32.SW_SHOWDEFAULT)
	win32.UpdateWindow(hwnd)
	tray_add(hwnd)
	defer tray_remove(hwnd)

	im.CHECKVERSION()
	im.CreateContext()
	io := im.GetIO()
	io.ConfigFlags |= {.NavEnableKeyboard}
	im.StyleColorsDark()
	style := im.GetStyle()
	im.Style_ScaleAllSizes(style, main_scale)
	style.FontScaleDpi = main_scale
	io.ConfigDpiScaleFonts = true

	// font: msyh dynamic glyphs, 16px x dpi scale
	font_cfg := im.FontConfig{}
	font_path := `C:\Windows\Fonts\msyh.ttc`
	im.FontAtlas_AddFontFromFileTTF(io.Fonts, cast(cstring)raw_data(font_path), 16.0, nil, nil)
	log_line("font", "msyh.ttc loaded with dynamic glyph lookup")

	imwin32.Init(hwnd)
	imdx11.Init(g_device, g_ctx)

	// pipe connect (optional - ui must still run standalone)
	pipe_ok := false
	if g_agent_path != "" {
		pipe_ok = pipe_connect(&g_pipe, g_agent_path)
		if pipe_ok {
			hello := hello_frame("ui")
			pipe_write_frame(&g_pipe, hello)
			sub := subscribe_frame()
			pipe_write_frame(&g_pipe, sub)
			log_line("pipe", "connected + subscribed")
			jlog("pipe_connected", "")
		} else {
			log_line("pipe", "connect failed - running standalone")
		}
	}

	clear_color := im.Vec4{0.1, 0.1, 0.12, 1.0}
	g_dirty = true
	g_last_rss_log = now_ms()

	for !g_done {
		// timed injections
		if g_crash_av_at >= 0 && now_ms() >= g_crash_av_at {
			g_crash_av_at = -1
			log_line("crash", "--crash-av-after-ms fired")
			crash_av()
		}
		if g_inject_lost_at >= 0 && now_ms() >= g_inject_lost_at {
			g_inject_lost_at = -1
			recover_device(true)
		}
		if now_ms() - g_last_rss_log >= 10000 {
			g_last_rss_log = now_ms()
			log_rss()
		}

		// build wait set: pipe read event always (if connected); frame latency
		// waitable only when a frame is actually pending (dirty/trailing) and the
		// window is visible - otherwise an idle visible window would wake every
		// vsync for nothing.
		handles: [2]win32.HANDLE
		nh := 0
		pipe_idx := -1
		swap_idx := -1
		if g_pipe.connected {
			pipe_idx = nh
			handles[nh] = g_pipe.read_event
			nh += 1
		}
		rendering := !g_tray_active
		frame_pending := rendering && (g_dirty || g_trailing > 0)
		if frame_pending && g_frame_latency_waitable != nil {
			swap_idx = nh
			handles[nh] = g_frame_latency_waitable
			nh += 1
		}

		// timeout = ms until the earliest pending deadline (crash injection,
		// device-loss injection, next RSS log); INFINITE when nothing is pending
		now := now_ms()
		timeout := win32.INFINITE
		shrink :: proc(timeout: ^win32.DWORD, at: i64, now: i64) {
			dt := at - now
			if dt < 0 {
				dt = 0
			}
			if u64(dt) < u64(timeout^) {
				timeout^ = win32.DWORD(dt)
			}
		}
		if g_crash_av_at >= 0 {
			shrink(&timeout, g_crash_av_at, now)
		}
		if g_inject_lost_at >= 0 {
			shrink(&timeout, g_inject_lost_at, now)
		}
		shrink(&timeout, g_last_rss_log + 10000, now)

		wait := MsgWaitForMultipleObjectsEx(win32.DWORD(nh), nh > 0 ? &handles[0] : nil, timeout, QS_ALLINPUT_EX, MWMO_INPUTAVAILABLE)
		g_wakeups += 1

		// pump windows messages
		msg: win32.MSG
		for win32.PeekMessageW(&msg, nil, 0, 0, win32.PM_REMOVE) {
			win32.TranslateMessage(&msg)
			win32.DispatchMessageW(&msg)
			if msg.message == win32.WM_QUIT {
				g_done = true
			}
		}
		if g_done {
			break
		}

		// pipe data
		if pipe_idx >= 0 && wait == win32.DWORD(pipe_idx) {
			pipe_pump(&g_pipe)
		}
		for {
			frame := pipe_next_frame(&g_pipe)
			if frame == nil {
				break
			}
			kind, t_us := apply_message(&g_replica, frame)
			delete(frame)
			if kind == "delta" && t_us != 0 {
				lat := i64(precise_us()) - i64(t_us)
				if g_tray_active {
					g_last_delta_latency_tray = lat
				} else {
					g_last_delta_latency_vis = lat
				}
				counter := &g_sampled_tray_logs if g_tray_active else &g_sampled_burst_logs
				if counter^ < 200 {
					counter^ += 1
					jlog("delta_latency", fmt.tprintf(`,"lat_us":%d,"tray":%v`, lat, g_tray_active))
				}
			}
			if kind != "" {
				g_dirty = true
			}
		}

		if !rendering {
			continue // tray: no rendering at all
		}

		// resize
		if g_resize_w != 0 && g_resize_h != 0 {
			destroy_rtv()
			hr := g_swap->ResizeBuffers(0, g_resize_w, g_resize_h, .UNKNOWN, {.FRAME_LATENCY_WAITABLE_OBJECT})
			if hr == dxgi.ERROR_DEVICE_REMOVED || hr == dxgi.ERROR_DEVICE_RESET {
				recover_device(false)
			} else {
				create_rtv()
			}
			g_resize_w, g_resize_h = 0, 0
			g_dirty = true
		}

		if g_dirty || g_trailing > 0 {
			render_frame(&clear_color)
			if g_trailing > 0 {
				g_trailing -= 1
			}
			g_dirty = false
		}
	}

	imdx11.Shutdown()
	imwin32.Shutdown()
	im.DestroyContext()
	cleanup_device()
	win32.DestroyWindow(hwnd)
	log_line("ui", fmt.tprintf("exit wakeups=%d frames=%d", g_wakeups, g_frames))
}

Args :: struct {
	agent_path:           string,
	crash_av_after_ms:    i64,
	inject_lost_after_ms: i64,
}

parse_args :: proc() -> Args {
	a: Args
	a.crash_av_after_ms = -1
	a.inject_lost_after_ms = -1
	args := os.args
	i := 1
	for i < len(args) {
		arg := args[i]
		if arg == "--agent-path" && i + 1 < len(args) {
			a.agent_path = args[i + 1]
			i += 2
		} else if arg == "--crash-av-after-ms" && i + 1 < len(args) {
			a.crash_av_after_ms = parse_i64(args[i + 1])
			i += 2
		} else if arg == "--inject-device-lost-after-ms" && i + 1 < len(args) {
			a.inject_lost_after_ms = parse_i64(args[i + 1])
			i += 2
		} else {
			i += 1
		}
	}
	return a
}
