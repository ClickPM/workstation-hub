// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import "core:os"
import "core:strings"
import win32 "core:sys/windows"

foreign import ipc_kernel32 "system:Kernel32.lib"
@(default_calling_convention = "system")
foreign ipc_kernel32 {
	GetNamedPipeServerProcessId :: proc(Pipe: win32.HANDLE, ServerProcessId: ^win32.DWORD) -> win32.BOOL ---
	QueryFullProcessImageNameW :: proc(hProcess: win32.HANDLE, dwFlags: win32.DWORD, lpExeName: win32.LPWSTR, lpdwSize: ^win32.DWORD) -> win32.BOOL ---
	CancelWaitableTimer :: proc(hTimer: win32.HANDLE) -> win32.BOOL ---
	GetComputerNameExW :: proc(NameType: win32.DWORD, lpBuffer: win32.LPWSTR, nSize: ^win32.DWORD) -> win32.BOOL ---
}

IPC_PROCESS_QUERY_LIMITED_INFORMATION :: win32.DWORD(0x1000)
IPC_TOKEN_QUERY :: win32.DWORD(0x0008)
IPC_ERROR_INSUFFICIENT_BUFFER :: win32.DWORD(122)
IPC_ERROR_IO_PENDING :: win32.DWORD(997)
IPC_ERROR_IO_INCOMPLETE :: win32.DWORD(996)
IPC_BCRYPT_USE_SYSTEM_PREFERRED_RNG :: win32.ULONG(0x00000002)
IPC_DETACHED_PROCESS :: win32.DWORD(0x00000008)
IPC_CREATE_NO_WINDOW :: win32.DWORD(0x08000000)
IPC_COMPUTER_NAME_PHYSICAL_DNS_HOSTNAME :: win32.DWORD(5)

gen_request_id :: proc() -> [16]u8 {
	id: [16]u8
	status := win32.BCryptGenRandom(nil, &id[0], win32.ULONG(len(id)), IPC_BCRYPT_USE_SYSTEM_PREFERRED_RNG)
	if status != 0 {
		// Monotonic non-zero fallback if RNG ever fails.
		@(static) seq: u64 = 1
		seq += 1
		pid := u64(win32.GetCurrentProcessId())
		for i in 0 ..< 8 {
			id[i] = u8(pid >> u32(i * 8))
			id[8 + i] = u8(seq >> u32(i * 8))
		}
	}
	return id
}

local_hostname :: proc(allocator := context.allocator) -> string {
	buf: [256]u16
	size := win32.DWORD(len(buf))
	if GetComputerNameExW(IPC_COMPUTER_NAME_PHYSICAL_DNS_HOSTNAME, &buf[0], &size) != win32.FALSE && size > 0 {
		if s, err := win32.utf16_to_utf8(buf[:size], allocator); err == nil && len(s) > 0 {
			return s
		}
	}
	return strings.clone("本机", allocator)
}

current_user_sid :: proc(allocator := context.allocator) -> (string, bool) {
	token: win32.HANDLE
	if win32.OpenProcessToken(win32.GetCurrentProcess(), IPC_TOKEN_QUERY, &token) == win32.FALSE {
		return "", false
	}
	defer win32.CloseHandle(token)

	needed: win32.DWORD
	first := win32.GetTokenInformation(token, .TokenUser, nil, 0, &needed)
	if first != win32.FALSE || needed == 0 || win32.GetLastError() != IPC_ERROR_INSUFFICIENT_BUFFER {
		return "", false
	}

	words := make([]u64, (int(needed) + 7) / 8, context.temp_allocator)
	if win32.GetTokenInformation(token, .TokenUser, &words[0], needed, &needed) == win32.FALSE {
		return "", false
	}

	tu := (^win32.TOKEN_USER)(&words[0])
	sid_w: win32.LPCWSTR
	if win32.ConvertSidToStringSidW(cast(^win32.SID)tu.User.Sid, &sid_w) == win32.FALSE || sid_w == nil {
		return "", false
	}
	defer win32.LocalFree(rawptr(sid_w))

	sid, err := win32.wstring_to_utf8_alloc(sid_w, -1, allocator)
	if err != nil || len(sid) == 0 {
		return "", false
	}
	return sid, true
}

pipe_name_for_current_user :: proc(suffix: string = "", allocator := context.allocator) -> (string, bool) {
	sid, ok := current_user_sid(context.temp_allocator)
	if !ok {
		return "", false
	}
	if len(suffix) > 0 {
		return fmt.aprintf("\\\\.\\pipe\\workstation-hub.%s.%s", sid, suffix, allocator = allocator), true
	}
	return fmt.aprintf("\\\\.\\pipe\\workstation-hub.%s", sid, allocator = allocator), true
}

default_agent_exe_path :: proc(allocator := context.allocator) -> (string, bool) {
	buf: [1024]u16
	n := win32.GetModuleFileNameW(nil, &buf[0], win32.DWORD(len(buf)))
	if n == 0 || int(n) >= len(buf) {
		return "", false
	}
	self_path, err := win32.utf16_to_utf8(buf[:n], context.temp_allocator)
	if err != nil {
		return "", false
	}
	sep := strings.last_index_any(self_path, "\\/")
	if sep < 0 {
		return strings.clone("ws-agent.exe", allocator), true
	}
	dir := self_path[:sep]
	return fmt.aprintf("%s\\ws-agent.exe", dir, allocator = allocator), true
}

@(private)
canonicalize_windows_path :: proc(path: string, allocator := context.temp_allocator) -> string {
	wide := win32.utf8_to_wstring(path, context.temp_allocator)
	if wide == nil {
		return path
	}
	h := win32.CreateFileW(
		wide,
		0,
		win32.FILE_SHARE_READ | win32.FILE_SHARE_WRITE | win32.FILE_SHARE_DELETE,
		nil,
		win32.OPEN_EXISTING,
		win32.FILE_FLAG_BACKUP_SEMANTICS,
		nil,
	)
	if h != win32.INVALID_HANDLE_VALUE {
		defer win32.CloseHandle(h)
		buf: [1024]u16
		n := win32.GetFinalPathNameByHandleW(h, win32.LPCWSTR(&buf[0]), win32.DWORD(len(buf)), 0)
		if n > 0 && int(n) < len(buf) {
			if s, err := win32.utf16_to_utf8(buf[:n], allocator); err == nil {
				return s
			}
		}
	}
	buf: [1024]u16
	n := win32.GetFullPathNameW(wide, win32.DWORD(len(buf)), win32.LPCWSTR(&buf[0]), nil)
	if n > 0 && int(n) < len(buf) {
		if s, err := win32.utf16_to_utf8(buf[:n], allocator); err == nil {
			return s
		}
	}
	return path
}

normalize_windows_path :: proc(path: string, allocator := context.temp_allocator) -> string {
	resolved := canonicalize_windows_path(path, context.temp_allocator)
	s := resolved
	if strings.has_prefix(s, "\\\\?\\") {
		s = s[4:]
	} else if strings.has_prefix(s, "\\??\\") {
		s = s[4:]
	}
	out := make([]u8, len(s), allocator)
	for i in 0 ..< len(s) {
		b := s[i]
		if b == '/' {
			b = '\\'
		} else if b >= 'A' && b <= 'Z' {
			b += 'a' - 'A'
		}
		out[i] = b
	}
	return string(out)
}

query_process_image_path :: proc(pid: win32.DWORD, allocator := context.temp_allocator) -> (string, bool) {
	proc_handle := win32.OpenProcess(IPC_PROCESS_QUERY_LIMITED_INFORMATION, win32.FALSE, pid)
	if proc_handle == nil {
		return "", false
	}
	defer win32.CloseHandle(proc_handle)

	cap_len := 1024
	for cap_len <= 32768 {
		buf := make([]u16, cap_len, context.temp_allocator)
		size := win32.DWORD(cap_len)
		if QueryFullProcessImageNameW(proc_handle, 0, &buf[0], &size) != win32.FALSE {
			s, err := win32.utf16_to_utf8(buf[:size], allocator)
			if err != nil {
				return "", false
			}
			return s, true
		}
		if win32.GetLastError() == IPC_ERROR_INSUFFICIENT_BUFFER {
			cap_len *= 2
			continue
		}
		return "", false
	}
	return "", false
}

// Rule 7: verify server executable image BEFORE sending LocalHello or trusting data.
verify_pipe_server_image :: proc(pipe: win32.HANDLE, expected_exe: string) -> bool {
	if len(expected_exe) == 0 {
		return false
	}
	server_pid: win32.DWORD
	if GetNamedPipeServerProcessId(pipe, &server_pid) == win32.FALSE || server_pid == 0 {
		return false
	}
	actual_path, ok := query_process_image_path(server_pid, context.temp_allocator)
	if !ok {
		return false
	}
	expected_norm := normalize_windows_path(expected_exe, context.temp_allocator)
	actual_norm := normalize_windows_path(actual_path, context.temp_allocator)
	return len(expected_norm) > 0 && expected_norm == actual_norm
}

launch_agent_exe :: proc(agent_exe: string) -> bool {
	if len(agent_exe) == 0 || !os.exists(agent_exe) {
		return false
	}
	exe_w := win32.utf8_to_wstring(agent_exe, context.temp_allocator)
	if exe_w == nil {
		return false
	}
	work_dir_w: win32.LPCWSTR = nil
	if sep := strings.last_index_any(agent_exe, "\\/"); sep > 0 {
		work_dir_w = win32.utf8_to_wstring(agent_exe[:sep], context.temp_allocator)
	}
	si: win32.STARTUPINFOW
	si.cb = size_of(win32.STARTUPINFOW)
	pi: win32.PROCESS_INFORMATION
	ok := win32.CreateProcessW(
		exe_w,
		nil,
		nil,
		nil,
		win32.FALSE,
		IPC_DETACHED_PROCESS | IPC_CREATE_NO_WINDOW,
		nil,
		work_dir_w,
		&si,
		&pi,
	)
	if ok == win32.FALSE {
		return false
	}
	if pi.hThread != nil do win32.CloseHandle(pi.hThread)
	if pi.hProcess != nil do win32.CloseHandle(pi.hProcess)
	return true
}

Pipe_Client :: struct {
	pipe_name:       string,
	agent_exe:       string,
	pipe:            win32.HANDLE,
	read_event:      win32.HANDLE,
	write_event:     win32.HANDLE,
	reconnect_timer: win32.HANDLE,
	timer_armed:     bool,
	backoff_ms:      i64,
	read_ov:         win32.OVERLAPPED,
	read_pending:    bool,
	read_chunk:      [8192]u8,
	recv_buf:        [dynamic]u8,
}

pipe_client_init :: proc(p: ^Pipe_Client, pipe_suffix: string = "", agent_exe_override: string = "") -> bool {
	p^ = {}
	p.pipe = win32.INVALID_HANDLE_VALUE
	p.backoff_ms = 500

	name, nok := pipe_name_for_current_user(pipe_suffix)
	if !nok {
		return false
	}
	p.pipe_name = name

	if len(agent_exe_override) > 0 {
		p.agent_exe = strings.clone(agent_exe_override)
	} else {
		exe, eok := default_agent_exe_path()
		if !eok {
			delete(p.pipe_name)
			p.pipe_name = ""
			return false
		}
		p.agent_exe = exe
	}

	p.read_event = win32.CreateEventW(nil, win32.TRUE, win32.FALSE, nil)
	p.write_event = win32.CreateEventW(nil, win32.TRUE, win32.FALSE, nil)
	p.reconnect_timer = win32.CreateWaitableTimerW(nil, win32.TRUE, nil)
	if p.read_event == nil || p.write_event == nil || p.reconnect_timer == nil {
		pipe_client_destroy(p)
		return false
	}
	p.recv_buf = make([dynamic]u8, 0, 4096)
	return true
}

pipe_client_destroy :: proc(p: ^Pipe_Client) {
	pipe_client_disconnect(p)
	if p.read_event != nil {
		win32.CloseHandle(p.read_event)
		p.read_event = nil
	}
	if p.write_event != nil {
		win32.CloseHandle(p.write_event)
		p.write_event = nil
	}
	if p.reconnect_timer != nil {
		win32.CloseHandle(p.reconnect_timer)
		p.reconnect_timer = nil
	}
	delete(p.recv_buf)
	delete(p.pipe_name)
	delete(p.agent_exe)
	p^ = {}
	p.pipe = win32.INVALID_HANDLE_VALUE
}

pipe_client_is_connected :: proc(p: ^Pipe_Client) -> bool {
	return p.pipe != win32.INVALID_HANDLE_VALUE && p.pipe != nil
}

pipe_client_cancel_timer :: proc(p: ^Pipe_Client) {
	if p.reconnect_timer != nil && p.timer_armed {
		_ = CancelWaitableTimer(p.reconnect_timer)
		p.timer_armed = false
	}
}

pipe_client_arm_timer :: proc(p: ^Pipe_Client, delay_ms: i64) {
	if p.reconnect_timer == nil {
		return
	}
	due: win32.LARGE_INTEGER
	due = win32.LARGE_INTEGER(-delay_ms * 10000) // relative 100ns units
	if win32.SetWaitableTimerEx(p.reconnect_timer, &due, 0, nil, nil, nil, 0) != win32.FALSE {
		p.timer_armed = true
	}
}

pipe_client_disconnect :: proc(p: ^Pipe_Client) {
	if p.pipe != win32.INVALID_HANDLE_VALUE && p.pipe != nil {
		_ = win32.CancelIoEx(p.pipe, nil)
		win32.CloseHandle(p.pipe)
		p.pipe = win32.INVALID_HANDLE_VALUE
	}
	p.read_pending = false
	if p.read_event != nil {
		_ = win32.ResetEvent(p.read_event)
	}
	clear(&p.recv_buf)
}

pipe_client_write_frame :: proc(p: ^Pipe_Client, frame: []u8) -> bool {
	if !pipe_client_is_connected(p) || len(frame) == 0 {
		return false
	}
	off := 0
	for off < len(frame) {
		_ = win32.ResetEvent(p.write_event)
		ov: win32.OVERLAPPED
		ov.hEvent = p.write_event
		written: win32.DWORD
		chunk := win32.DWORD(min(len(frame) - off, 65536))
		ok := win32.WriteFile(p.pipe, &frame[off], chunk, &written, &ov)
		if ok == win32.FALSE {
			err := win32.GetLastError()
			if err != IPC_ERROR_IO_PENDING {
				return false
			}
			wait := win32.WaitForSingleObject(p.write_event, 2000)
			if wait != win32.WAIT_OBJECT_0 {
				_ = win32.CancelIoEx(p.pipe, &ov)
				_ = win32.GetOverlappedResult(p.pipe, &ov, &written, win32.TRUE)
				return false
			}
			if win32.GetOverlappedResult(p.pipe, &ov, &written, win32.FALSE) == win32.FALSE {
				return false
			}
		}
		if written == 0 {
			return false
		}
		off += int(written)
	}
	return true
}

pipe_client_connect :: proc(p: ^Pipe_Client) -> bool {
	if pipe_client_is_connected(p) {
		return true
	}
	name_w := win32.utf8_to_wstring(p.pipe_name, context.temp_allocator)
	if name_w == nil {
		return false
	}
	h := win32.CreateFileW(
		name_w,
		win32.GENERIC_READ | win32.GENERIC_WRITE,
		0,
		nil,
		win32.OPEN_EXISTING,
		win32.FILE_FLAG_OVERLAPPED,
		nil,
	)
	if h == win32.INVALID_HANDLE_VALUE {
		return false
	}
	// Rule 7: verify server executable image BEFORE sending LocalHello or trusting data.
	if !verify_pipe_server_image(h, p.agent_exe) {
		win32.CloseHandle(h)
		return false
	}

	p.pipe = h
	p.backoff_ms = 500
	pipe_client_cancel_timer(p)

	hello_frame, hok := encode_local_hello_frame(u32(win32.GetCurrentProcessId()), context.temp_allocator)
	if !hok || !pipe_client_write_frame(p, hello_frame) {
		pipe_client_disconnect(p)
		return false
	}

	sub_frame, sok := encode_subscribe_frame(gen_request_id(), context.temp_allocator)
	if !sok || !pipe_client_write_frame(p, sub_frame) {
		pipe_client_disconnect(p)
		return false
	}
	return true
}

pipe_client_start_read :: proc(p: ^Pipe_Client, on_frame: proc(ctx: rawptr, payload: []u8) -> bool, ctx: rawptr) -> bool {
	for pipe_client_is_connected(p) && !p.read_pending {
		_ = win32.ResetEvent(p.read_event)
		p.read_ov = {}
		p.read_ov.hEvent = p.read_event
		nread: win32.DWORD
		ok := win32.ReadFile(p.pipe, &p.read_chunk[0], win32.DWORD(len(p.read_chunk)), &nread, &p.read_ov)
		if ok == win32.FALSE {
			err := win32.GetLastError()
			if err == IPC_ERROR_IO_PENDING {
				p.read_pending = true
				return true
			}
			pipe_client_disconnect(p)
			return false
		}
		if nread == 0 {
			pipe_client_disconnect(p)
			return false
		}
		if !pipe_client_ingest_bytes(p, p.read_chunk[:nread], on_frame, ctx) {
			pipe_client_disconnect(p)
			return false
		}
	}
	return pipe_client_is_connected(p)
}

pipe_client_poll_read :: proc(p: ^Pipe_Client, on_frame: proc(ctx: rawptr, payload: []u8) -> bool, ctx: rawptr) -> bool {
	if !pipe_client_is_connected(p) {
		return false
	}
	if p.read_pending {
		nread: win32.DWORD
		if win32.GetOverlappedResult(p.pipe, &p.read_ov, &nread, win32.FALSE) == win32.FALSE {
			err := win32.GetLastError()
			if err == IPC_ERROR_IO_INCOMPLETE {
				return true
			}
			pipe_client_disconnect(p)
			return false
		}
		p.read_pending = false
		_ = win32.ResetEvent(p.read_event)
		if nread == 0 {
			pipe_client_disconnect(p)
			return false
		}
		if !pipe_client_ingest_bytes(p, p.read_chunk[:nread], on_frame, ctx) {
			pipe_client_disconnect(p)
			return false
		}
	}
	return pipe_client_start_read(p, on_frame, ctx)
}

@(private)
pipe_client_ingest_bytes :: proc(
	p: ^Pipe_Client,
	chunk: []u8,
	on_frame: proc(ctx: rawptr, payload: []u8) -> bool,
	ctx: rawptr,
) -> bool {
	append(&p.recv_buf, ..chunk)
	// Hard upper bound prevents unbounded buffering on malformed peers.
	if len(p.recv_buf) > MAX_FRAME_LEN + 4 + len(p.read_chunk) {
		return false
	}

	consumed := 0
	for len(p.recv_buf) - consumed >= 4 {
		hdr := [4]u8{
			p.recv_buf[consumed + 0],
			p.recv_buf[consumed + 1],
			p.recv_buf[consumed + 2],
			p.recv_buf[consumed + 3],
		}
		frame_len, ok := frame_parse_header(hdr)
		if !ok {
			return false
		}
		total := 4 + frame_len
		if len(p.recv_buf) - consumed < total {
			break
		}
		payload := p.recv_buf[consumed + 4:consumed + total]
		if !validate_cbor_frame_payload(payload) {
			return false
		}
		if !on_frame(ctx, payload) {
			return false
		}
		consumed += total
		if !pipe_client_is_connected(p) || consumed > len(p.recv_buf) {
			return false
		}
	}

	if consumed > 0 {
		if consumed >= len(p.recv_buf) {
			clear(&p.recv_buf)
		} else {
			remaining := len(p.recv_buf) - consumed
			copy(p.recv_buf[:remaining], p.recv_buf[consumed:])
			resize(&p.recv_buf, remaining)
		}
	}
	return true
}
