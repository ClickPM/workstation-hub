// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import ui "../ui"

Discover_Request_Kind :: enum { None, List, Scan }

Discovered_Addr :: struct {
	addr: string,
	runtime_kind: Link_Kind,
	egress_interface: string,
}

Discovered_Device :: struct {
	spki_prefix: string,
	addrs: [dynamic]Discovered_Addr,
	new_addrs: [dynamic]Discovered_Addr,
	bound_host_id: string,
	bound_host_label: string,
}

Discover_Result :: struct {
	items: [dynamic]Discovered_Device,
	scanned_at_ms: u64,
	allowed_usb4_tb: bool,
	allowed_wired: bool,
}

Discover_State :: struct {
	result: Discover_Result,
	loaded: bool,
	pending: Discover_Request_Kind,
	request: [16]u8,
	auto_scan_after_list: bool,
}

Discover_Pair_State :: struct {
	active: bool,
	request: [16]u8,
	remaining: int,
	locked: bool,
	completed: bool,
	clear_code_requested: bool,
	message: string,
	message_error: bool,
}

Discover_Merge_State :: struct {
	active: bool,
	request: [16]u8,
	host_id: string,
	host_pin: string,
	endpoints: [dynamic]Endpoint_Candidate,
	message: string,
	message_error: bool,
}

discovered_addr_destroy :: proc(a: ^Discovered_Addr) {
	delete(a.addr)
	delete(a.egress_interface)
	a^ = {}
}

discovered_device_destroy :: proc(d: ^Discovered_Device) {
	delete(d.spki_prefix)
	for &a in d.addrs do discovered_addr_destroy(&a)
	delete(d.addrs)
	for &a in d.new_addrs do discovered_addr_destroy(&a)
	delete(d.new_addrs)
	delete(d.bound_host_id)
	delete(d.bound_host_label)
	d^ = {}
}

discover_result_destroy :: proc(r: ^Discover_Result) {
	for &d in r.items do discovered_device_destroy(&d)
	delete(r.items)
	r^ = {}
}

valid_spki_prefix :: proc(s: string) -> bool {
	if len(s) != 16 do return false
	for ch in s {
		if !(ch >= '0' && ch <= '9' || ch >= 'a' && ch <= 'f') do return false
	}
	return true
}

decode_discovered_addr :: proc(r: ^Cbor_Reader) -> (out: Discovered_Addr, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return
	defer if !ok do discovered_addr_destroy(&out)
	have_addr, have_kind := false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(r)
		if !key_ok do return
		switch key {
		case "addr":
			if have_addr do return
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 255, true) || !ui.valid_endpoint_addr(v) do return
			out.addr = clone_str(v)
			have_addr = true
		case "runtime_kind":
			if have_kind do return
			v, vok := cbor_read_text(r)
			if !vok do return
			out.runtime_kind = parse_link_kind(v)
			if out.runtime_kind != .Usb4_Tb && out.runtime_kind != .Wired do return
			have_kind = true
		case "egress_interface":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128) do return
			delete(out.egress_interface)
			out.egress_interface = clone_str(v)
		case:
			if !cbor_skip_item(r) do return
		}
	}
	ok = have_addr && have_kind
	return out, ok
}

decode_discovered_addr_list :: proc(r: ^Cbor_Reader, out: ^[dynamic]Discovered_Addr) -> bool {
	n, ok := cbor_read_array_len(r)
	if !ok || n < 0 || n > 32 do return false
	for _ in 0..<n {
		addr, addr_ok := decode_discovered_addr(r)
		if !addr_ok do return false
		append(out, addr)
	}
	return true
}

discovered_addr_equal :: proc(a, b: Discovered_Addr) -> bool {
	return a.addr == b.addr && a.runtime_kind == b.runtime_kind
}

decode_discovered_device :: proc(r: ^Cbor_Reader) -> (out: Discovered_Device, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return
	defer if !ok do discovered_device_destroy(&out)
	have_spki, have_addrs, have_new := false, false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(r)
		if !key_ok do return
		switch key {
		case "spki_prefix":
			if have_spki do return
			v, vok := cbor_read_text(r)
			if !vok || !valid_spki_prefix(v) do return
			out.spki_prefix = clone_str(v)
			have_spki = true
		case "addrs":
			if have_addrs do return
			if !decode_discovered_addr_list(r, &out.addrs) do return
			have_addrs = true
		case "new_addrs":
			if have_new do return
			if !decode_discovered_addr_list(r, &out.new_addrs) do return
			have_new = true
		case "bound_host_id":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128, true) do return
			delete(out.bound_host_id)
			out.bound_host_id = clone_str(v)
		case "bound_host_label":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128) do return
			delete(out.bound_host_label)
			out.bound_host_label = clone_str(v)
		case:
			if !cbor_skip_item(r) do return
		}
	}
	if !have_spki || !have_addrs || !have_new do return
	for fresh in out.new_addrs {
		found := false
		for known in out.addrs {
			if discovered_addr_equal(fresh, known) {
				found = true
				break
			}
		}
		if !found do return
	}
	ok = true
	return out, ok
}

decode_discover_result :: proc(raw: []u8) -> (out: Discover_Result, ok: bool) {
	defer if !ok do discover_result_destroy(&out)
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_items, have_allowed, have_scanned := false, false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "items":
			if have_items do return
			count, items_ok := cbor_read_array_len(&r)
			if !items_ok || count < 0 do return
			have_items = true
			for _ in 0..<count {
				device, device_ok := decode_discovered_device(&r)
				if !device_ok do return
				append(&out.items, device)
			}
		case "allowed_kinds":
			if have_allowed do return
			count, allowed_ok := cbor_read_array_len(&r)
			if !allowed_ok || count < 0 || count > 8 do return
			have_allowed = true
			for _ in 0..<count {
				v, vok := cbor_read_text(&r)
				if !vok do return
				switch v {
				case "usb4_tb": out.allowed_usb4_tb = true
				case "wired": out.allowed_wired = true
				case:
				}
			}
		case "scanned_at_ms":
			if have_scanned do return
			v, vok := cbor_read_uint(&r)
			if !vok do return
			out.scanned_at_ms = v
			have_scanned = true
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !have_items || !have_allowed || !have_scanned do return
	ok = true
	return out, true
}

encode_discover_list_frame :: proc(req_id: [16]u8, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 0)
	return encode_local_request_frame(req_id, "at_least_once", "discover.list", p.buf[:], allocator)
}

encode_discover_scan_frame :: proc(req_id: [16]u8, timeout_ms: u32 = 0, allocator := context.temp_allocator) -> ([]u8, bool) {
	if timeout_ms != 0 && (timeout_ms < 250 || timeout_ms > 5000) do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	if timeout_ms == 0 {
		cbor_write_map(&p, 0)
	} else {
		cbor_write_map(&p, 1)
		cbor_write_text(&p, "timeout_ms")
		cbor_write_uint(&p, u64(timeout_ms))
	}
	return encode_local_request_frame(req_id, "at_least_once", "discover.scan", p.buf[:], allocator)
}

normalize_pair_code :: proc(code: string) -> (out: [8]u8, ok: bool) {
	count := 0
	for i in 0..<len(code) {
		ch := code[i]
		if ch == '-' do continue
		if ch >= 'a' && ch <= 'z' do ch -= 32
		if strings_index_byte(ui.R6_Pair_Code_Alphabet, ch) < 0 do return
		if count >= len(out) do return
		out[count] = ch
		count += 1
	}
	ok = count == len(out)
	return out, ok
}

strings_index_byte :: proc(s: string, ch: u8) -> int {
	for i in 0..<len(s) {
		if s[i] == ch do return i
	}
	return -1
}

encode_pair_cpace_frame :: proc(
	req_id: [16]u8,
	spki_prefix: string,
	addrs: []string,
	code: [8]u8,
	label, host_id: string,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	if !valid_spki_prefix(spki_prefix) || len(addrs) < 1 || len(addrs) > 32 do return nil, false
	for addr in addrs {
		if !valid_bounded_text(addr, 255, true) || !ui.valid_endpoint_addr(addr) do return nil, false
	}
	if len(label) > 0 && !valid_bounded_text(label, 128) do return nil, false
	if len(host_id) > 0 {
		if len(host_id) > 64 || !valid_bounded_text(host_id, 64, true) do return nil, false
		for ch in host_id {
			if !(ch >= 'a' && ch <= 'z' || ch >= 'A' && ch <= 'Z' || ch >= '0' && ch <= '9' || ch == '_' || ch == '.' || ch == '-') do return nil, false
		}
	}
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	count := 3
	if len(label) > 0 do count += 1
	if len(host_id) > 0 do count += 1
	cbor_write_map(&p, count)
	cbor_write_text(&p, "spki_prefix")
	cbor_write_text(&p, spki_prefix)
	cbor_write_text(&p, "addrs")
	cbor_write_array(&p, len(addrs))
	for addr in addrs do cbor_write_text(&p, addr)
	cbor_write_text(&p, "code")
	code_copy := code
	cbor_write_text(&p, string(code_copy[:]))
	if len(label) > 0 {
		cbor_write_text(&p, "label")
		cbor_write_text(&p, label)
	}
	if len(host_id) > 0 {
		cbor_write_text(&p, "host_id")
		cbor_write_text(&p, host_id)
	}
	return encode_local_request_frame(req_id, "at_least_once", "hosts.pair_cpace", p.buf[:], allocator)
}

Pair_Cpace_Status :: enum { Unknown, Paired, Rejected }

Pair_Cpace_Result :: struct {
	status: Pair_Cpace_Status,
	host: Host_Summary,
	remaining_attempts: int,
	has_remaining: bool,
	code: string,
	message: string,
}

pair_cpace_result_destroy :: proc(r: ^Pair_Cpace_Result) {
	host_summary_destroy(&r.host)
	delete(r.code)
	delete(r.message)
	r^ = {}
}

decode_pair_cpace_result :: proc(raw: []u8) -> (out: Pair_Cpace_Result, ok: bool) {
	defer if !ok do pair_cpace_result_destroy(&out)
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_status, have_host := false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "status":
			if have_status do return
			v, vok := cbor_read_text(&r)
			if !vok do return
			have_status = true
			if v == "paired" {
				out.status = .Paired
			} else if v == "rejected" {
				out.status = .Rejected
			} else {
				return
			}
		case "host":
			if have_host do return
			host_raw, host_ok := cbor_read_raw_slice(&r)
			if !host_ok do return
			hr := cbor_reader_init(host_raw)
			host, decoded_ok := decode_host_summary(&hr)
			if !decoded_ok || hr.pos != len(hr.data) do return
			out.host = host
			have_host = true
		case "remaining_attempts":
			if out.has_remaining do return
			v, vok := cbor_read_uint(&r)
			if !vok || v > 3 do return
			out.remaining_attempts = int(v)
			out.has_remaining = true
		case "code":
			v, vok := cbor_read_text(&r)
			if !vok || !valid_bounded_text(v, 64, true) do return
			delete(out.code)
			out.code = clone_str(v)
		case "message":
			v, vok := cbor_read_text(&r)
			if !vok || !valid_bounded_text(v, 512) do return
			delete(out.message)
			out.message = clone_str(v)
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !have_status do return
	if out.status == .Paired && (!have_host || len(out.host.id) == 0 || !valid_spki_pin(out.host.pinned_spki_sha256)) do return
	if out.status == .Rejected && have_host do return
	ok = true
	return out, true
}

discover_pair_set_message :: proc(c: ^Live_Client, text: string) {
	delete(c.discover_pair.message)
	c.discover_pair.message = clone_str(text)
}

discover_merge_set_message :: proc(m: ^Discover_Merge_State, text: string) {
	delete(m.message)
	m.message = clone_str(text)
}

live_clear_r6_discover :: proc(c: ^Live_Client) {
	discover_result_destroy(&c.discover.result)
	c.discover.loaded = false
	c.discover.pending = .None
	c.discover.request = {}
	c.discover.auto_scan_after_list = false
	delete(c.discover_pair.message)
	c.discover_pair = {}
	delete(c.discover_merge.host_id)
	delete(c.discover_merge.host_pin)
	clear_endpoint_candidates(&c.discover_merge.endpoints)
	delete(c.discover_merge.message)
	c.discover_merge = {}
}

live_send_discover_list :: proc(c: ^Live_Client) {
	if !c.connected || c.discover.pending != .None do return
	req := gen_request_id()
	frame, ok := encode_discover_list_frame(req, context.temp_allocator)
	if !ok do return
	c.discover.pending = .List
	c.discover.request = req
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_discover_open :: proc(c: ^Live_Client) {
	if !c.connected || c.discover.pending != .None do return
	if !c.discover.loaded {
		c.discover.auto_scan_after_list = true
	}
	live_send_discover_list(c)
}

live_discover_scan :: proc(c: ^Live_Client) {
	if !c.connected || c.discover.pending != .None do return
	req := gen_request_id()
	frame, ok := encode_discover_scan_frame(req, 0, context.temp_allocator)
	if !ok do return
	c.discover.pending = .Scan
	c.discover.request = req
	c.discover.auto_scan_after_list = false
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_handle_discover_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	if resp.method != "discover.list" && resp.method != "discover.scan" do return false
	if c.discover.pending == .None || resp.request_id != c.discover.request do return false
	wanted := c.discover.pending
	auto_scan := c.discover.auto_scan_after_list
	c.discover.pending = .None
	c.discover.request = {}
	c.discover.auto_scan_after_list = false
	if resp.ok {
		result, ok := decode_discover_result(resp.result_raw)
		if ok {
			discover_result_destroy(&c.discover.result)
			c.discover.result = result
			c.discover.loaded = true
		}
	}
	c.dirty = true
	if wanted == .List && auto_scan && resp.ok && c.discover.loaded && len(c.discover.result.items) == 0 && c.discover.result.scanned_at_ms == 0 {
		live_discover_scan(c)
	}
	return true
}

live_discover_pair_window_reopened :: proc(c: ^Live_Client) {
	if c.discover_pair.active do return
	if c.discover_pair.locked {
		c.discover_pair.locked = false
		c.discover_pair.remaining = 3
	}
	c.discover_pair.clear_code_requested = false
	delete(c.discover_pair.message)
	c.discover_pair.message = ""
	c.discover_pair.message_error = false
	c.dirty = true
}

live_discover_pair_cpace :: proc(c: ^Live_Client, intent: ui.Intent) {
	if !c.connected || c.discover_pair.active || c.discover_pair.locked do return
	if c.discover_pair.remaining <= 0 do c.discover_pair.remaining = 3
	if intent.discover_index < 0 || intent.discover_index >= len(c.discover.result.items) do return
	device := &c.discover.result.items[intent.discover_index]
	if intent.discover_spki_prefix == nil || string(intent.discover_spki_prefix) != device.spki_prefix do return
	if len(device.bound_host_id) > 0 || len(device.addrs) == 0 || intent.text == nil do return
	code, ok := normalize_pair_code(string(intent.text))
	if !ok do return
	addrs := make([]string, len(device.addrs), context.temp_allocator)
	for addr, i in device.addrs do addrs[i] = addr.addr
	label := ""
	if intent.discover_alias != nil do label = string(intent.discover_alias)
	req := gen_request_id()
	frame, frame_ok := encode_pair_cpace_frame(req, device.spki_prefix, addrs, code, label, "", context.temp_allocator)
	if !frame_ok do return
	c.discover_pair.active = true
	c.discover_pair.request = req
	c.discover_pair.completed = false
	delete(c.discover_pair.message)
	c.discover_pair.message = ""
	c.discover_pair.message_error = false
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_take_discover_pair_code_clear :: proc(c: ^Live_Client) -> bool {
	if !c.discover_pair.clear_code_requested do return false
	c.discover_pair.clear_code_requested = false
	return true
}

live_take_discover_pair_completed :: proc(c: ^Live_Client) -> bool {
	if !c.discover_pair.completed do return false
	c.discover_pair.completed = false
	return true
}

live_pair_rejected_message :: proc(code: string) -> string {
	switch code {
	case "pair_locked": return "尝试次数已用尽，请在 Mac 本机重新打开配对窗口"
	case "pair_window_closed": return "配对窗口已关闭，请在 Mac 本机重新打开"
	case "pin_rejected": return "配对码无效或已过期，请重试"
	case: return "配对被拒绝，请重试"
	}
}

live_handle_pair_cpace_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	if resp.method != "hosts.pair_cpace" || !c.discover_pair.active || resp.request_id != c.discover_pair.request do return false
	c.discover_pair.active = false
	c.discover_pair.request = {}
	if !resp.ok {
		discover_pair_set_message(c, "配对请求失败，请稍后重试")
		c.discover_pair.message_error = true
		c.dirty = true
		return true
	}
	result, ok := decode_pair_cpace_result(resp.result_raw)
	if !ok {
		discover_pair_set_message(c, "配对响应无效，请稍后重试")
		c.discover_pair.message_error = true
		c.dirty = true
		return true
	}
	defer pair_cpace_result_destroy(&result)
	if result.status == .Paired {
		replaced := false
		for i in 0..<len(c.hosts) {
			if c.hosts[i].id == result.host.id {
				host_summary_destroy(&c.hosts[i])
				c.hosts[i] = result.host
				result.host = {}
				replaced = true
				break
			}
		}
		if !replaced do append(&c.hosts, result.host)
		result.host = {}
		c.discover_pair.completed = true
		c.discover_pair.locked = false
		c.discover_pair.remaining = 3
		discover_pair_set_message(c, "配对成功")
		c.discover_pair.message_error = false
		live_send_discover_list(c)
	} else {
		if result.has_remaining {
			c.discover_pair.remaining = result.remaining_attempts
		} else if result.code != "pair_locked" && c.discover_pair.remaining > 0 {
			c.discover_pair.remaining -= 1
		}
		if result.code == "pair_locked" do c.discover_pair.remaining = 0
		c.discover_pair.locked = c.discover_pair.remaining == 0
		if c.discover_pair.locked do c.discover_pair.clear_code_requested = true
		discover_pair_set_message(c, live_pair_rejected_message(result.code))
		c.discover_pair.message_error = true
	}
	c.dirty = true
	return true
}

live_handle_r6_discover_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	if live_handle_discover_response(c, resp) do return true
	if live_handle_pair_cpace_response(c, resp) do return true
	if live_handle_discover_merge_response(c, resp) do return true
	return false
}

live_project_discover :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	if !c.connected || !c.discover.loaded do return
	s.discover.service = "_workstation-hub._udp.local."
	s.discover.thunderbolt = c.discover.result.allowed_usb4_tb
	s.discover.ethernet = c.discover.result.allowed_wired
	if agent := find_agent_health(c); agent != nil && agent.has_outlets {
		s.discover.wifi = agent.outlets.wifi
	}
	unbound := 0
	for device in c.discover.result.items {
		if len(device.bound_host_id) == 0 do unbound += 1
	}
	s.discover.unbound_label = temp_cstr(fmt.tprintf("%d", unbound))
	s.discover.scanning = c.discover.pending == .Scan
	s.discover.pairing = c.discover_pair.active
	s.discover.pair_attempts_remaining = c.discover_pair.remaining
	s.discover.pair_message = temp_cstr(c.discover_pair.message)
	s.discover.pair_message_error = c.discover_pair.message_error
	s.discover.merge_in_flight = c.discover_merge.active
	s.discover.merge_message = temp_cstr(c.discover_merge.message)
	s.discover.merge_message_error = c.discover_merge.message_error
	if len(c.discover.result.items) == 0 do return
	devices := make([]ui.Discover_Device_View, len(c.discover.result.items), context.temp_allocator)
	for device, i in c.discover.result.items {
		addresses := make([]ui.Discover_Address_View, len(device.addrs), context.temp_allocator)
		for addr, j in device.addrs {
			is_new := false
			for fresh in device.new_addrs {
				if discovered_addr_equal(addr, fresh) {
					is_new = true
					break
				}
			}
			addresses[j] = ui.Discover_Address_View{
				address = temp_cstr(addr.addr),
				link = map_link_kind(addr.runtime_kind),
				is_new = is_new,
			}
		}
		name: cstring
		if len(device.bound_host_label) > 0 {
			name = temp_cstr(device.bound_host_label)
		} else if host := find_host_summary(c, device.bound_host_id); host != nil {
			name = temp_cstr(host.label if len(host.label) > 0 else host.id)
		}
		devices[i] = ui.Discover_Device_View{
			spki = temp_cstr(fmt.tprintf("%s…", device.spki_prefix)),
			spki_prefix = temp_cstr(device.spki_prefix),
			name = name,
			bound = len(device.bound_host_id) > 0,
			addresses = addresses,
		}
	}
	s.discover.devices = devices
}

endpoint_addr_key :: proc(addr: string) -> string {
	if strings_has_suffix_port(addr) do return addr
	if strings_contains_bracket(addr) do return fmt.tprintf("%s:7443", addr)
	return fmt.tprintf("%s:7443", addr)
}

strings_has_suffix_port :: proc(addr: string) -> bool {
	if strings_has_prefix(addr, "[") {
		return strings_index_byte(addr, ']') >= 0 && strings_index_byte(addr, ':') > strings_index_byte(addr, ']')
	}
	return strings_count_char(addr, ':') == 1
}

strings_contains_bracket :: proc(addr: string) -> bool {
	return strings_index_byte(addr, '[') >= 0
}

strings_count_char :: proc(s: string, ch: u8) -> int {
	count := 0
	for i in 0..<len(s) {
		if s[i] == ch do count += 1
	}
	return count
}

strings_has_prefix :: proc(s, prefix: string) -> bool {
	if len(prefix) == 0 || len(s) < len(prefix) do return len(prefix) == 0
	for i in 0..<len(prefix) {
		if s[i] != prefix[i] do return false
	}
	return true
}

endpoint_candidate_id_present :: proc(endpoints: []Endpoint_Candidate, id: string) -> bool {
	for ep in endpoints {
		if ep.id == id do return true
	}
	return false
}

endpoint_candidate_addr_present :: proc(endpoints: []Endpoint_Candidate, addr: string) -> bool {
	key := endpoint_addr_key(addr)
	for ep in endpoints {
		if endpoint_addr_key(ep.addr) == key do return true
	}
	return false
}

live_clear_discover_merge_message :: proc(c: ^Live_Client) {
	delete(c.discover_merge.message)
	c.discover_merge.message = ""
	c.discover_merge.message_error = false
}

live_discover_merge :: proc(c: ^Live_Client, index: int) {
	if !c.connected || c.discover_merge.active || index < 0 || index >= len(c.discover.result.items) do return
	device := &c.discover.result.items[index]
	if len(device.bound_host_id) == 0 do return
	host := find_host_summary(c, device.bound_host_id)
	if host == nil || !host.enabled || !valid_spki_pin(host.pinned_spki_sha256) do return
	live_clear_discover_merge_message(c)
	clear_endpoint_candidates(&c.discover_merge.endpoints)
	delete(c.discover_merge.host_id)
	delete(c.discover_merge.host_pin)
	c.discover_merge.host_id = ""
	c.discover_merge.host_pin = ""
	if len(device.new_addrs) == 0 {
		discover_merge_set_message(&c.discover_merge, "没有新的端点地址")
		c.discover_merge.message_error = false
		c.dirty = true
		return
	}
	expected := endpoint_candidates_from_host(host)
	sort_endpoint_candidates(&expected)
	merged := clone_endpoint_candidates(expected[:])
	next_priority: u32
	for ep in expected do next_priority = max(next_priority, ep.priority+1)
	added := 0
	for addr in device.new_addrs {
		if endpoint_candidate_addr_present(merged[:], addr.addr) do continue
		if len(merged) >= 32 {
			clear_endpoint_candidates(&expected)
			clear_endpoint_candidates(&merged)
			discover_merge_set_message(&c.discover_merge, "端点表已满，无法合并新地址")
			c.discover_merge.message_error = true
			c.dirty = true
			return
		}
		id := fmt.tprintf("discovered-%d", next_priority)
		suffix := 0
		for endpoint_candidate_id_present(merged[:], id) {
			suffix += 1
			id = fmt.tprintf("discovered-%d-%d", next_priority, suffix)
		}
		append(&merged, Endpoint_Candidate{
			id = clone_str(id),
			addr = clone_str(addr.addr),
			via_host = "",
			bind_local_ip = "",
			priority = next_priority,
			kind = addr.runtime_kind,
		})
		next_priority += 1
		added += 1
	}
	if added == 0 {
		clear_endpoint_candidates(&expected)
		clear_endpoint_candidates(&merged)
		discover_merge_set_message(&c.discover_merge, "没有新的端点地址")
		c.discover_merge.message_error = false
		c.dirty = true
		return
	}
	req := gen_request_id()
	frame, ok := encode_put_endpoints_frame(req, host.id, host.pinned_spki_sha256, expected[:], merged[:], context.temp_allocator)
	clear_endpoint_candidates(&expected)
	if !ok {
		clear_endpoint_candidates(&merged)
		discover_merge_set_message(&c.discover_merge, "合并请求参数无效，未修改端点")
		c.discover_merge.message_error = true
		c.dirty = true
		return
	}
	c.discover_merge.active = true
	c.discover_merge.request = req
	c.discover_merge.host_id = clone_str(host.id)
	c.discover_merge.host_pin = clone_str(host.pinned_spki_sha256)
	c.discover_merge.endpoints = merged
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_handle_discover_merge_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	m := &c.discover_merge
	if resp.method != "hosts.put_endpoints" || !m.active || resp.request_id != m.request do return false
	m.active = false
	m.request = {}
	if resp.ok {
		result, ok := decode_put_endpoints_result(resp.result_raw, m.host_id, m.host_pin, m.endpoints[:])
		if ok {
			for i in 0..<len(c.hosts) {
				if c.hosts[i].id == result.host.id {
					host_summary_destroy(&c.hosts[i])
					c.hosts[i] = result.host
					result.host = {}
					break
				}
			}
			discover_merge_set_message(m, "新地址已合并到端点")
			m.message_error = false
			live_send_discover_list(c)
		} else {
			discover_merge_set_message(m, "合并响应无效，未保存的地址已保留")
			m.message_error = true
		}
		host_summary_destroy(&result.host)
	} else {
		switch resp.err_code {
		case "invalid_params": discover_merge_set_message(m, "主机或端点基线已变化，请刷新发现后重试")
		case "unknown_method", "not_supported": discover_merge_set_message(m, "当前 Agent 不支持合并端点，请升级后重试")
		case: discover_merge_set_message(m, "合并失败，未保存的地址已保留")
		}
		m.message_error = true
	}
	c.dirty = true
	return true
}
