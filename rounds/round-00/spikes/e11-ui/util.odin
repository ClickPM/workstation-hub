package e11ui

import win32 "core:sys/windows"
import "core:fmt"
import "core:os"
import "core:strings"
import "core:strconv"

log_dir :: proc() -> string {
	la := os.get_env("LOCALAPPDATA", context.temp_allocator)
	dir := fmt.tprintf(`%s\WorkstationHubSpike\logs`, la)
	os.make_directory(dir)
	return dir
}

log_line :: proc(who, msg: string) {
	path := fmt.tprintf(`%s\ui.log`, log_dir())
	f, err := os.open(path, os.O_WRONLY | os.O_CREATE | os.O_APPEND)
	if err == nil {
		fmt.fprintf(f, "%v [%s] %s\n", precise_us(), who, msg)
		os.close(f)
	}
}

// JSONL latency/event log required by the spike spec
jlog :: proc(ev: string, fields: string) {
	path := fmt.tprintf(`%s\ui.jsonl`, log_dir())
	f, err := os.open(path, os.O_WRONLY | os.O_CREATE | os.O_APPEND)
	if err == nil {
		fmt.fprintf(f, `{{"t_us":%d,"ev":"%s"%s}}`, precise_us(), ev, fields)
		os.write_string(f, "\n")
		os.close(f)
	}
}

current_user_sid :: proc() -> string {
	token: win32.HANDLE
	if !win32.OpenProcessToken(win32.GetCurrentProcess(), win32.TOKEN_QUERY, &token) {
		return ""
	}
	defer win32.CloseHandle(token)
	buf: [256]u8
	ret_len: win32.DWORD
	if !win32.GetTokenInformation(token, .TokenUser, &buf[0], len(buf), &ret_len) {
		return ""
	}
	tu := cast(^win32.TOKEN_USER)&buf[0]
	sid_str: win32.wstring
	if win32.ConvertSidToStringSidW(cast(^win32.SID)tu.User.Sid, &sid_str) {
		out, _ := win32.wstring_to_utf8(sid_str, -1)
		return out
	}
	return ""
}

process_image_path :: proc(pid: win32.DWORD) -> (string, bool) {
	h := win32.OpenProcess(win32.PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
	if h == nil { return "", false }
	defer win32.CloseHandle(h)
	buf: [1024]u16
	size := win32.DWORD(len(buf))
	if QueryFullProcessImageNameW(h, 0, cast(win32.wstring)&buf[0], &size) {
		s, _ := win32.wstring_to_utf8(cast(win32.wstring)&buf[0], int(size))
		return s, true
	}
	return "", false
}

parse_i64 :: proc(s: string) -> i64 {
	v, ok := strconv.parse_i64(s)
	if !ok { return 0 }
	return v
}

mkdirp :: proc(dir: string) {
	// create base then full path; ignore errors (exist is fine)
	la := os.get_env("LOCALAPPDATA", context.temp_allocator)
	os.make_directory(fmt.tprintf(`%s\WorkstationHubSpike`, la))
	os.make_directory(dir)
}

env_get :: proc(name: string) -> string {
	return os.get_env(name, context.temp_allocator)
}
