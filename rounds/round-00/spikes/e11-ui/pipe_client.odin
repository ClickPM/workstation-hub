package e11ui

// Pipe client: overlapped ReadFile, frame parser, cbor decode, FNV replica.
import win32 "core:sys/windows"
import "core:encoding/cbor"
import "core:fmt"
import "core:os"
import "core:strings"

MAX_FRAME :: 1024 * 1024

PipeClient :: struct {
	handle:      win32.HANDLE,
	read_event:  win32.HANDLE,
	overlapped:  win32.OVERLAPPED,
	read_buf:    [4096]u8,
	pending:     bool,
	stream:      [dynamic]u8, // unparsed byte stream
	connected:   bool,
}

Host :: struct {
	id:     u64,
	name:   string,
	online: bool,
	rtt_ms: u64,
}

Replica :: struct {
	hosts:      map[u64]Host,
	seq:        u64,
	resyncs:    u64,
	deltas:     u64,
	got_snapshot: bool,
}

fnv1a :: proc(bytes: []u8) -> u64 {
	h: u64 = 0xcbf29ce484222325
	for b in bytes {
		h ~= u64(b)
		h = h * 0x100000001b3
	}
	return h
}

replica_hash :: proc(r: ^Replica) -> u64 {
	// hosts sorted by id: "{id}|{online?1:0}|{rtt_ms}\n"
	ids := make([dynamic]u64, 0, len(r.hosts), context.temp_allocator)
	for id in r.hosts {
		append(&ids, id)
	}
	// insertion sort (16 entries)
	for i in 1 ..< len(ids) {
		for j := i; j > 0 && ids[j] < ids[j - 1]; j -= 1 {
			ids[j], ids[j - 1] = ids[j - 1], ids[j]
		}
	}
	buf := strings.builder_make(context.temp_allocator)
	for id in ids {
		h := r.hosts[id]
		on := 0
		if h.online { on = 1 }
		fmt.sbprintf(&buf, "%d|%d|%d\n", id, on, h.rtt_ms)
	}
	return fnv1a(transmute([]u8)strings.to_string(buf))
}

pipe_connect :: proc(c: ^PipeClient, agent_path: string) -> bool {
	sid := current_user_sid()
	name := fmt.tprintf(`\\.\pipe\workstation-hub.%s`, sid)
	wname := win32.utf8_to_wstring(name)
	h := win32.CreateFileW(
		wname,
		win32.GENERIC_READ | win32.GENERIC_WRITE,
		0, nil, win32.OPEN_EXISTING,
		win32.FILE_FLAG_OVERLAPPED,
		nil,
	)
	if h == win32.INVALID_HANDLE_VALUE {
		log_line("pipe", "open failed")
		return false
	}
	// verify server image path
	server_pid: win32.DWORD
	if GetNamedPipeServerProcessId(h, &server_pid) {
		img, ok := process_image_path(server_pid)
		if ok {
			if !strings.equal_fold(img, agent_path) {
				log_line("pipe", fmt.tprintf("server image mismatch: %s want %s", img, agent_path))
				win32.CloseHandle(h)
				return false
			}
		}
	}
	c.handle = h
	c.read_event = win32.CreateEventW(nil, true, false, nil)
	c.overlapped.hEvent = c.read_event
	c.connected = true
	pipe_start_read(c)
	return true
}

pipe_start_read :: proc(c: ^PipeClient) {
	win32.ResetEvent(c.read_event)
	n: win32.DWORD
	c.overlapped.Offset = 0
	c.overlapped.OffsetHigh = 0
	ok := win32.ReadFile(c.handle, &c.read_buf[0], len(c.read_buf), &n, &c.overlapped)
	if ok {
		// completed synchronously; treat event as signaled via manual pump
		win32.SetEvent(c.read_event)
	}
	c.pending = true
}

// called when read_event is signaled; appends bytes to stream and re-arms
pipe_pump :: proc(c: ^PipeClient) {
	if !c.pending { return }
	n: win32.DWORD
	if win32.GetOverlappedResult(c.handle, &c.overlapped, &n, false) {
		for i in 0 ..< int(n) {
			append(&c.stream, c.read_buf[i])
		}
	} else {
		log_line("pipe", "overlapped result failed - server gone?")
		c.connected = false
		return
	}
	pipe_start_read(c)
}

pipe_write_frame :: proc(c: ^PipeClient, payload: []u8) -> bool {
	hdr: [4]u8
	ln := u32(len(payload))
	hdr[0] = u8(ln >> 24)
	hdr[1] = u8(ln >> 16)
	hdr[2] = u8(ln >> 8)
	hdr[3] = u8(ln)
	if !pipe_write_sync(c, hdr[:]) { return false }
	if !pipe_write_sync(c, payload) { return false }
	return true
}

pipe_write_sync :: proc(c: ^PipeClient, data: []u8) -> bool {
	ev := win32.CreateEventW(nil, true, false, nil)
	defer win32.CloseHandle(ev)
	ov: win32.OVERLAPPED
	ov.hEvent = ev
	n: win32.DWORD
	ok := win32.WriteFile(c.handle, &data[0], u32(len(data)), &n, &ov)
	if !ok {
		if win32.GetLastError() != win32.ERROR_IO_PENDING { return false }
		win32.WaitForSingleObject(ev, win32.INFINITE)
		if !win32.GetOverlappedResult(c.handle, &ov, &n, false) { return false }
	}
	return true
}

// try to extract one frame from the stream; returns payload or nil
pipe_next_frame :: proc(c: ^PipeClient) -> []u8 {
	if len(c.stream) < 4 { return nil }
	ln := u32(c.stream[0]) << 24 | u32(c.stream[1]) << 16 | u32(c.stream[2]) << 8 | u32(c.stream[3])
	if ln > MAX_FRAME {
		log_line("pipe", "oversize frame - dropping connection")
		c.connected = false
		return nil
	}
	if len(c.stream) < int(4 + ln) { return nil }
	payload := make([]u8, ln)
	copy(payload, c.stream[4 : 4 + ln])
	rest := len(c.stream) - int(4 + ln)
	for i in 0 ..< rest {
		c.stream[i] = c.stream[int(4 + ln) + i]
	}
	resize(&c.stream, rest)
	return payload
}

// --- cbor encoding of outbound messages (hand-rolled, definite maps) ---

cbor_hdr :: proc(buf: ^[dynamic]u8, major: u8, val: u64) {
	if val < 24 {
		append(buf, u8(major << 5) | u8(val))
	} else if val < 256 {
		append(buf, u8(major<<5) | 24, u8(val))
	} else if val < 65536 {
		append(buf, u8(major<<5) | 25, u8(val >> 8), u8(val))
	} else {
		append(buf, u8(major<<5) | 26, u8(val >> 24), u8(val >> 16), u8(val >> 8), u8(val))
	}
}

cbor_text :: proc(buf: ^[dynamic]u8, s: string) {
	cbor_hdr(buf, 3, u64(len(s)))
	for i in 0 ..< len(s) {
		append(buf, s[i])
	}
}

cbor_uint :: proc(buf: ^[dynamic]u8, v: u64) {
	cbor_hdr(buf, 0, v)
}

hello_frame :: proc(kind: string) -> []u8 {
	buf := make([dynamic]u8, 0, 64)
	cbor_hdr(&buf, 5, 4) // map(4)
	cbor_text(&buf, "t"); cbor_text(&buf, "hello")
	cbor_text(&buf, "api_revision"); cbor_uint(&buf, 1)
	cbor_text(&buf, "client_kind"); cbor_text(&buf, kind)
	cbor_text(&buf, "pid"); cbor_uint(&buf, u64(os.get_pid()))
	return buf[:]
}

subscribe_frame :: proc() -> []u8 {
	buf := make([dynamic]u8, 0, 32)
	cbor_hdr(&buf, 5, 2)
	cbor_text(&buf, "t"); cbor_text(&buf, "subscribe")
	cbor_text(&buf, "topics")
	cbor_hdr(&buf, 4, 1) // array(1)
	cbor_text(&buf, "hosts")
	return buf[:]
}

// --- inbound message application ---

cbor_text_of :: proc(v: cbor.Value) -> (string, bool) {
	if t, ok := v.(^cbor.Text); ok {
		return string(t^), true
	}
	return "", false
}

cbor_uint_of :: proc(v: cbor.Value) -> (u64, bool) {
	#partial switch x in v {
	case u8:  return u64(x), true
	case u16: return u64(x), true
	case u32: return u64(x), true
	case u64: return x, true
	}
	return 0, false
}

cbor_map_get :: proc(v: cbor.Value, key: string) -> (cbor.Value, bool) {
	if m, ok := v.(^cbor.Map); ok {
		for e in m^ {
			if k, ok2 := e.key.(^cbor.Text); ok2 && string(k^) == key {
				return e.value, true
			}
		}
	}
	return nil, false
}

apply_message :: proc(r: ^Replica, payload: []u8) -> (kind: string, t_us: u64) {
	v, err := cbor.decode_from_string(string(payload), allocator = context.temp_allocator)
	if err != nil { return "", 0 }
	vt, ok := cbor_map_get(v, "t")
	if !ok { return "", 0 }
	ts, _ := cbor_text_of(vt)
	switch ts {
	case "snapshot":
		clear(&r.hosts)
		if hv, ok2 := cbor_map_get(v, "hosts"); ok2 {
			if arr, ok3 := hv.(^cbor.Array); ok3 {
				for item in arr^ {
					idv, _ := cbor_map_get(item, "id")
					nmv, _ := cbor_map_get(item, "name")
					onv, _ := cbor_map_get(item, "online")
					rtv, _ := cbor_map_get(item, "rtt_ms")
					id, _ := cbor_uint_of(idv)
					nm, _ := cbor_text_of(nmv)
					rtt, _ := cbor_uint_of(rtv)
					online := false
					if b, okb := onv.(bool); okb { online = b }
					r.hosts[id] = Host{id = id, name = strings.clone(nm), online = online, rtt_ms = rtt}
				}
			}
		}
		if sv, ok4 := cbor_map_get(v, "seq"); ok4 {
			r.seq, _ = cbor_uint_of(sv)
		}
		r.got_snapshot = true
		return "snapshot", 0
	case "delta":
		if opsv, ok2 := cbor_map_get(v, "ops"); ok2 {
			if arr, ok3 := opsv.(^cbor.Array); ok3 {
				for item in arr^ {
					idv, _ := cbor_map_get(item, "id")
					onv, _ := cbor_map_get(item, "online")
					rtv, _ := cbor_map_get(item, "rtt_ms")
					id, _ := cbor_uint_of(idv)
					rtt, _ := cbor_uint_of(rtv)
					online := false
					if b, okb := onv.(bool); okb { online = b }
					h := r.hosts[id]
					h.id = id
					if h.name == "" {
						h.name = fmt.tprintf("host-%d", id)
					}
					h.online = online
					h.rtt_ms = rtt
					r.hosts[id] = h
				}
			}
		}
		if sv, ok4 := cbor_map_get(v, "seq"); ok4 {
			r.seq, _ = cbor_uint_of(sv)
		}
		tus := u64(0)
		if tv, ok5 := cbor_map_get(v, "t_us"); ok5 {
			tus, _ = cbor_uint_of(tv)
		}
		r.deltas += 1
		return "delta", tus
	case "resync_required":
		r.resyncs += 1
		clear(&r.hosts)
		return "resync", 0
	}
	return "", 0
}

// precise time in microseconds (same epoch/units as the server t_us)
precise_us :: proc() -> u64 {
	ft: win32.FILETIME
	win32.GetSystemTimePreciseAsFileTime(&ft)
	return (u64(ft.dwHighDateTime) << 32 | u64(ft.dwLowDateTime)) / 10
}
