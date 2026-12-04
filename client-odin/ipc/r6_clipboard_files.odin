// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import ui "../ui"

Clipboard_File_State :: enum { Pending, Pulling, Completed, Failed, Expired, Unknown }

Clipboard_File_Entry_State :: struct {
	name: string,
	size: u64,
}

Clipboard_File_Offer_State :: struct {
	offer_id: [16]u8,
	direction: ui.Clipboard_Direction,
	timestamp_ms: u64,
	total_bytes: u64,
	file_count: u32,
	display_name: string,
	entries: [dynamic]Clipboard_File_Entry_State,
	state: Clipboard_File_State,
	bytes_done: u64,
	has_bytes_done: bool,
}

Clipboard_Pull_State :: struct {
	active: bool,
	request: [16]u8,
	host_id: string,
	offer_id: [16]u8,
}

clipboard_file_entry_destroy :: proc(e: ^Clipboard_File_Entry_State) {
	delete(e.name)
	e^ = {}
}

clipboard_file_offer_destroy :: proc(o: ^Clipboard_File_Offer_State) {
	delete(o.display_name)
	for &entry in o.entries do clipboard_file_entry_destroy(&entry)
	delete(o.entries)
	o^ = {}
}

parse_clipboard_file_state :: proc(s: string) -> Clipboard_File_State {
	switch s {
	case "pending": return .Pending
	case "pulling": return .Pulling
	case "completed": return .Completed
	case "failed": return .Failed
	case "expired": return .Expired
	}
	return .Unknown
}

clipboard_file_state_view :: proc(state: Clipboard_File_State) -> ui.Clipboard_File_State {
	switch state {
	case .Pending: return .Pending
	case .Pulling: return .Pulling
	case .Completed: return .Completed
	case .Failed: return .Failed
	case .Expired: return .Expired
	case .Unknown: return .Failed
	}
	return .Failed
}

decode_clipboard_file_offer :: proc(r: ^Cbor_Reader) -> (out: Clipboard_File_Offer_State, ok: bool) {
	defer if !ok do clipboard_file_offer_destroy(&out)
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return
	have_id, have_direction, have_ts, have_total, have_count, have_name, have_entries, have_state := false, false, false, false, false, false, false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(r)
		if !key_ok do return
		switch key {
		case "offer_id":
			if have_id do return
			v, vok := cbor_read_bytes(r)
			if !vok || len(v) != 16 do return
			copy(out.offer_id[:], v)
			have_id = true
		case "direction":
			if have_direction do return
			v, vok := cbor_read_text(r)
			if !vok do return
			have_direction = true
			if v == "incoming" {
				out.direction = .Received
			} else if v == "outgoing" {
				out.direction = .Sent
			} else {
				return
			}
		case "timestamp_ms":
			if have_ts do return
			v, vok := cbor_read_uint(r)
			if !vok do return
			out.timestamp_ms = v
			have_ts = true
		case "total_bytes":
			if have_total do return
			v, vok := cbor_read_uint(r)
			if !vok do return
			out.total_bytes = v
			have_total = true
		case "file_count":
			if have_count do return
			v, vok := cbor_read_uint(r)
			if !vok || v > u64(max(u32)) do return
			out.file_count = u32(v)
			have_count = true
		case "display_name":
			if have_name do return
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 256) do return
			out.display_name = clone_str(v)
			have_name = true
		case "entries":
			if have_entries do return
			count, entries_ok := cbor_read_array_len(r)
			if !entries_ok || count < 1 || count > 64 do return
			have_entries = true
			for _ in 0..<count {
				entry, entry_ok := decode_clipboard_file_entry(r)
				if !entry_ok do return
				append(&out.entries, entry)
			}
		case "state":
			if have_state do return
			v, vok := cbor_read_text(r)
			if !vok do return
			out.state = parse_clipboard_file_state(v)
			if out.state == .Unknown do return
			have_state = true
		case "bytes_done":
			if out.has_bytes_done do return
			v, vok := cbor_read_uint(r)
			if !vok do return
			out.bytes_done = v
			out.has_bytes_done = true
		case:
			if !cbor_skip_item(r) do return
		}
	}
	if !have_id || !have_direction || !have_ts || !have_total || !have_count || !have_name || !have_entries || !have_state do return
	if u64(out.file_count) != u64(len(out.entries)) do return
	if out.has_bytes_done && out.bytes_done > out.total_bytes do return
	ok = true
	return out, true
}

decode_clipboard_file_entry :: proc(r: ^Cbor_Reader) -> (out: Clipboard_File_Entry_State, ok: bool) {
	defer if !ok do clipboard_file_entry_destroy(&out)
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return
	have_name, have_size := false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(r)
		if !key_ok do return
		switch key {
		case "name":
			if have_name do return
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 255) do return
			out.name = clone_str(v)
			have_name = true
		case "size":
			if have_size do return
			v, vok := cbor_read_uint(r)
			if !vok do return
			out.size = v
			have_size = true
		case:
			if !cbor_skip_item(r) do return
		}
	}
	ok = have_name && have_size
	return out, true
}

clipboard_offer_id_hex :: proc(id: [16]u8) -> string {
	digits := "0123456789abcdef"
	out := make([]u8, 32, context.temp_allocator)
	for i in 0..<16 {
		out[i*2] = digits[id[i] >> 4]
		out[i*2+1] = digits[id[i] & 0x0f]
	}
	return string(out[:])
}

parse_offer_id_hex :: proc(s: string) -> (out: [16]u8, ok: bool) {
	if len(s) != 32 do return
	for i in 0..<16 {
		hi, hi_ok := hex_nibble(s[i*2])
		lo, lo_ok := hex_nibble(s[i*2+1])
		if !hi_ok || !lo_ok do return
		out[i] = hi << 4 | lo
	}
	return out, true
}

hex_nibble :: proc(ch: u8) -> (u8, bool) {
	switch {
	case ch >= '0' && ch <= '9':
		return ch-u8('0'), true
	case ch >= 'a' && ch <= 'f':
		return ch-u8('a')+10, true
	case ch >= 'A' && ch <= 'F':
		return ch-u8('A')+10, true
	case:
		return 0, false
	}
}

clipboard_file_size_text :: proc(offer: Clipboard_File_Offer_State) -> string {
	if offer.has_bytes_done && offer.state == .Pulling && offer.total_bytes > 0 {
		percent := int((f64(offer.bytes_done)*100)/f64(offer.total_bytes))
		return fmt.tprintf("%s / %s · %d%%", format_bytes(offer.bytes_done), format_bytes(offer.total_bytes), percent)
	}
	return format_bytes(offer.total_bytes)
}

clipboard_file_offer_view :: proc(offer: Clipboard_File_Offer_State) -> ui.Clipboard_Entry_View {
	return ui.Clipboard_Entry_View{
		kind = .File,
		direction = offer.direction,
		size = temp_cstr(clipboard_file_size_text(offer)),
		age = temp_cstr(format_clipboard_age(offer.timestamp_ms)),
		id = temp_cstr(clipboard_offer_id_hex(offer.offer_id)),
		name = temp_cstr(offer.display_name),
		file_state = clipboard_file_state_view(offer.state),
	}
}

clipboard_find_offer :: proc(row: ^Clipboard_Host_State, id: [16]u8) -> ^Clipboard_File_Offer_State {
	if row == nil do return nil
	for &offer in row.pending_files {
		if offer.offer_id == id do return &offer
	}
	return nil
}

clipboard_pending_file_for_host :: proc(row: ^Clipboard_Host_State) -> ^Clipboard_File_Offer_State {
	if row == nil do return nil
	for &offer in row.pending_files {
		if offer.state == .Pending || offer.state == .Pulling do return &offer
	}
	return nil
}

clipboard_file_state_terminal :: proc(state: Clipboard_File_State) -> bool {
	return state == .Completed || state == .Failed || state == .Expired
}

clipboard_host_online :: proc(c: ^Live_Client, host_id: string) -> bool {
	if channel := find_channel_for_host(c, host_id); channel != nil do return channel.state == .Active
	if host := find_host_summary(c, host_id); host != nil do return host.state == .Active
	return false
}

clipboard_file_editable :: proc(c: ^Live_Client, row: ^Clipboard_Host_State) -> bool {
	if row == nil || !configured_enabled_mac(c, row.host_id) || !row.enabled do return false
	return (clipboard_host_online(c, row.host_id) && row.supported) || row.auto_fetch_files
}

live_clear_r6_clipboard :: proc(c: ^Live_Client) {
	delete(c.clipboard_pull.host_id)
	c.clipboard_pull = {}
}

encode_clipboard_pull_frame :: proc(req_id: [16]u8, host_id: string, offer_id: [16]u8, allocator := context.temp_allocator) -> ([]u8, bool) {
	if !candidate_text_bounded(host_id, 128) do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 2)
	cbor_write_text(&p, "host_id")
	cbor_write_text(&p, host_id)
	cbor_write_text(&p, "offer_id")
	offer_copy := offer_id
	cbor_write_bytes(&p, offer_copy[:])
	return encode_local_request_frame(req_id, "at_least_once", "clipboard.pull", p.buf[:], allocator)
}

Clipboard_Pull_Result :: struct {
	offer_id: [16]u8,
	status: Clipboard_File_State,
}

decode_clipboard_pull_result :: proc(raw: []u8) -> (out: Clipboard_Pull_Result, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_id, have_status := false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "offer_id":
			if have_id do return
			v, vok := cbor_read_bytes(&r)
			if !vok || len(v) != 16 do return
			copy(out.offer_id[:], v)
			have_id = true
		case "status":
			if have_status do return
			v, vok := cbor_read_text(&r)
			if !vok do return
			have_status = true
			if v == "pulling" {
				out.status = .Pulling
			} else if v == "completed" {
				out.status = .Completed
			} else {
				return
			}
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	ok = r.pos == len(r.data) && have_id && have_status
	return out, ok
}

live_clipboard_pull :: proc(c: ^Live_Client, intent: ui.Intent) {
	if !c.connected || c.clipboard_pull.active || intent.file_id == nil do return
	host_id := c.selected_host_id
	if intent.host_index > 0 {
		idx := intent.host_index-1
		if idx < 0 || idx >= len(c.hosts) do return
		host_id = c.hosts[idx].id
	}
	if len(host_id) == 0 || host_id == "master-windows" do return
	host := find_host_summary(c, host_id)
	if host == nil || host.os != .Macos || !host.enabled do return
	row := find_clipboard_row(c, host_id)
	if row == nil || !row.supported do return
	offer_id, ok := parse_offer_id_hex(string(intent.file_id))
	if !ok do return
	offer := clipboard_find_offer(row, offer_id)
	if offer == nil || (offer.state != .Pending && offer.state != .Failed) do return
	req := gen_request_id()
	frame, frame_ok := encode_clipboard_pull_frame(req, host_id, offer_id, context.temp_allocator)
	if !frame_ok do return
	c.clipboard_pull.active = true
	c.clipboard_pull.request = req
	delete(c.clipboard_pull.host_id)
	c.clipboard_pull.host_id = clone_str(host_id)
	c.clipboard_pull.offer_id = offer_id
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_handle_r6_clipboard_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	if resp.method != "clipboard.pull" || !c.clipboard_pull.active || resp.request_id != c.clipboard_pull.request do return false
	host_id := c.clipboard_pull.host_id
	offer_id := c.clipboard_pull.offer_id
	if resp.ok {
		result, ok := decode_clipboard_pull_result(resp.result_raw)
		if ok && result.offer_id == offer_id {
			if row := find_clipboard_row(c, host_id); row != nil {
				if offer := clipboard_find_offer(row, offer_id); offer != nil {
					if result.status != .Pulling || !clipboard_file_state_terminal(offer.state) {
						offer.state = result.status
					}
				}
			}
		}
	}
	delete(c.clipboard_pull.host_id)
	c.clipboard_pull = {}
	c.dirty = true
	return true
}
