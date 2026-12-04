// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"
import "core:testing"
import ui "../ui"

r6_test_offer_id :: [16]u8{0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15}

r6_clipboard_host_fixture :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 8)
	cbor_write_text(&w, "host_id"); cbor_write_text(&w, "mac-1")
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "text"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "image"); cbor_write_bool(&w, false)
	cbor_write_text(&w, "supported"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "auto_fetch_files"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "recent"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "kind"); cbor_write_text(&w, "file")
	cbor_write_text(&w, "direction"); cbor_write_text(&w, "incoming")
	cbor_write_text(&w, "timestamp_ms"); cbor_write_uint(&w, 1760000000000)
	cbor_write_text(&w, "total_bytes"); cbor_write_uint(&w, 2048)
	cbor_write_text(&w, "pending_files"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 9)
	cbor_write_text(&w, "offer_id"); id := r6_test_offer_id; cbor_write_bytes(&w, id[:])
	cbor_write_text(&w, "direction"); cbor_write_text(&w, "incoming")
	cbor_write_text(&w, "timestamp_ms"); cbor_write_uint(&w, 1760000001000)
	cbor_write_text(&w, "total_bytes"); cbor_write_uint(&w, 1024)
	cbor_write_text(&w, "file_count"); cbor_write_uint(&w, 1)
	cbor_write_text(&w, "display_name"); cbor_write_text(&w, "设计评审.pdf")
	cbor_write_text(&w, "entries"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "name"); cbor_write_text(&w, "设计评审.pdf")
	cbor_write_text(&w, "size"); cbor_write_uint(&w, 1024)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "pulling")
	cbor_write_text(&w, "bytes_done"); cbor_write_uint(&w, 512)
	return w.buf[:]
}

r6_clipboard_test_client :: proc() -> (c: Live_Client) {
	c = bootstrap_test_client()
	c.selected_host_id = clone_str("mac-1")
	append(&c.hosts, Host_Summary{
		id = clone_str("mac-1"),
		label = clone_str("Mac mini M4"),
		pinned_spki_sha256 = clone_str(BOOTSTRAP_TEST_PIN),
		os = .Macos,
		enabled = true,
		state = .Active,
	})
	return c
}

@(test)
r6_clipboard_file_offer_codec_and_projection :: proc(t: ^testing.T) {
	r := cbor_reader_init(r6_clipboard_host_fixture())
	row, ok := decode_clipboard_host(&r)
	testing.expect(t, ok && r.pos == len(r.data), "clipboard host decodes")
	defer clipboard_host_state_destroy(&row)
	testing.expect(t, row.auto_fetch_files, "auto fetch setting decoded")
	testing.expect_value(t, len(row.pending_files), 1)
	testing.expect_value(t, row.pending_files[0].offer_id, r6_test_offer_id)
	testing.expect_value(t, row.pending_files[0].display_name, "设计评审.pdf")
	testing.expect_value(t, len(row.pending_files[0].entries), 1)
	testing.expect_value(t, row.pending_files[0].entries[0].size, u64(1024))
	testing.expect_value(t, row.pending_files[0].state, Clipboard_File_State.Pulling)
	testing.expect_value(t, row.pending_files[0].bytes_done, u64(512))
	testing.expect_value(t, row.recent[0].kind, ui.Clipboard_Kind.File)

	c := r6_clipboard_test_client()
	defer r5_test_cleanup(&c)
	append(&c.clipboard, row)
	row = {}
	s := live_client_snapshot(&c)
	testing.expect(t, s.has_clipboard && s.clipboard_auto_fetch, "file card projected")
	testing.expect(t, s.clipboard_file_editable && s.clipboard_settings_file_editable, "file controls editable")
	testing.expect_value(t, len(s.clipboard_entries), 2)
	testing.expect_value(t, s.clipboard_entries[0].kind, ui.Clipboard_Kind.File)
	testing.expect_value(t, s.clipboard_entries[0].file_state, ui.Clipboard_File_State.Pulling)
	testing.expect_value(t, s.clipboard_entries[0].name, "设计评审.pdf")
	testing.expect_value(t, len(string(s.clipboard_entries[0].id)), 32)
	testing.expect(t, strings.contains(string(s.clipboard_entries[0].size), "50%"), "pull progress projected")
	testing.expect_value(t, s.clipboard_entries[1].file_state, ui.Clipboard_File_State.Completed)

	found_file := false
	for action in s.quick_actions {
		if action.kind == .Pull_File {
			found_file = true
			testing.expect_value(t, action.title, "拉取 设计评审.pdf")
			testing.expect(t, strings.contains(string(action.meta), "拉取中"), "quick action state")
			testing.expect_value(t, len(string(action.file_id)), 32)
		}
	}
	testing.expect(t, found_file, "quick switcher file action projected")
}

@(test)
r6_clipboard_file_decoder_rejects_invalid_metadata :: proc(t: ^testing.T) {
	base := r6_clipboard_host_fixture()
	r := cbor_reader_init(base)
	row, ok := decode_clipboard_host(&r)
	testing.expect(t, ok, "valid fixture")
	clipboard_host_state_destroy(&row)

	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 7)
	cbor_write_text(&w, "host_id"); cbor_write_text(&w, "mac-1")
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "text"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "image"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "supported"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "recent"); cbor_write_array(&w, 0)
	cbor_write_text(&w, "pending_files"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 9)
	cbor_write_text(&w, "offer_id"); id := r6_test_offer_id; cbor_write_bytes(&w, id[:])
	cbor_write_text(&w, "direction"); cbor_write_text(&w, "incoming")
	cbor_write_text(&w, "timestamp_ms"); cbor_write_uint(&w, 1)
	cbor_write_text(&w, "total_bytes"); cbor_write_uint(&w, 10)
	cbor_write_text(&w, "file_count"); cbor_write_uint(&w, 2)
	cbor_write_text(&w, "display_name"); cbor_write_text(&w, "bad.zip")
	cbor_write_text(&w, "entries"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "name"); cbor_write_text(&w, "bad.zip")
	cbor_write_text(&w, "size"); cbor_write_uint(&w, 10)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "pending")
	cbor_write_text(&w, "bytes_done"); cbor_write_uint(&w, 11)
	br := cbor_reader_init(w.buf[:])
	bad, bad_ok := decode_clipboard_host(&br)
	testing.expect(t, !bad_ok, "mismatched file count and excess progress rejected")
	clipboard_host_state_destroy(&bad)
}

@(test)
r6_clipboard_pull_request_is_byte_string_and_deduplicated :: proc(t: ^testing.T) {
	c := r6_clipboard_test_client()
	defer r5_test_cleanup(&c)
	r := cbor_reader_init(r6_clipboard_host_fixture())
	row, ok := decode_clipboard_host(&r)
	testing.expect(t, ok, "clipboard fixture")
	row.pending_files[0].state = .Pending
	row.pending_files[0].has_bytes_done = false
	append(&c.clipboard, row)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Pull_File, host_index = 1, file_id = "000102030405060708090a0b0c0d0e0f"})
	testing.expect_value(t, len(cap.frames), 1)
	method, _, params, decoded := decode_request_envelope(cap.frames[0])
	testing.expect(t, decoded && method == "clipboard.pull", "pull method")
	host_id, _ := request_param_text(params, "host_id")
	testing.expect_value(t, host_id, "mac-1")
	offer_raw, offer_ok := request_param_raw(params, "offer_id")
	testing.expect(t, offer_ok, "offer id field present")
	if offer_ok {
		offer_reader := cbor_reader_init(offer_raw)
		offer_bytes, bytes_ok := cbor_read_bytes(&offer_reader)
		testing.expect(t, bytes_ok && len(offer_bytes) == 16, "offer id is 16-byte CBOR byte string")
		if len(offer_bytes) == 16 {
			for i in 0..<16 do testing.expect_value(t, offer_bytes[i], u8(i))
		}
	}
	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Pull_File, host_index = 1, file_id = "000102030405060708090a0b0c0d0e0f"})
	testing.expect_value(t, len(cap.frames), 1)

	result := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&result, 2)
	cbor_write_text(&result, "offer_id"); id := r6_test_offer_id; cbor_write_bytes(&result, id[:])
	cbor_write_text(&result, "status"); cbor_write_text(&result, "pulling")
	live_handle_response(&c, Response_Envelope{request_id = c.clipboard_pull.request, method = "clipboard.pull", ok = true, result_raw = result.buf[:]})
	testing.expect(t, !c.clipboard_pull.active, "pull no longer active")
	testing.expect_value(t, c.clipboard[0].pending_files[0].state, Clipboard_File_State.Pulling)
}

r6_clipboard_late_pulling_preserves_terminal :: proc(t: ^testing.T, terminal: Clipboard_File_State) {
	c := r6_clipboard_test_client()
	defer r5_test_cleanup(&c)
	r := cbor_reader_init(r6_clipboard_host_fixture())
	row, ok := decode_clipboard_host(&r)
	testing.expect(t, ok, "clipboard fixture")
	row.pending_files[0].state = .Pending
	row.pending_files[0].has_bytes_done = false
	append(&c.clipboard, row)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Pull_File, host_index = 1, file_id = "000102030405060708090a0b0c0d0e0f"})
	testing.expect(t, c.clipboard_pull.active, "pull is in flight")
	c.clipboard[0].pending_files[0].state = terminal
	result := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&result, 2)
	cbor_write_text(&result, "offer_id"); id := r6_test_offer_id; cbor_write_bytes(&result, id[:])
	cbor_write_text(&result, "status"); cbor_write_text(&result, "pulling")
	live_handle_response(&c, Response_Envelope{request_id = c.clipboard_pull.request, method = "clipboard.pull", ok = true, result_raw = result.buf[:]})
	testing.expect(t, !c.clipboard_pull.active, "late response clears in-flight state")
	testing.expect_value(t, c.clipboard_pull.host_id, "")
	testing.expect_value(t, c.clipboard[0].pending_files[0].state, terminal)
}

@(test)
r6_clipboard_late_pulling_never_overwrites_terminal_states :: proc(t: ^testing.T) {
	r6_clipboard_late_pulling_preserves_terminal(t, .Completed)
	r6_clipboard_late_pulling_preserves_terminal(t, .Failed)
	r6_clipboard_late_pulling_preserves_terminal(t, .Expired)
}

@(test)
r6_clipboard_auto_fetch_is_mac_only_and_offline_can_only_disable :: proc(t: ^testing.T) {
	c := r6_clipboard_test_client()
	defer r5_test_cleanup(&c)
	c.hosts[0].state = .Disconnected
	row := Clipboard_Host_State{host_id = clone_str("mac-1"), enabled = true, text = true, image = true, supported = true, auto_fetch_files = true}
	append(&c.clipboard, row)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	s := live_client_snapshot(&c)
	testing.expect(t, s.clipboard_file_editable && s.clipboard_auto_fetch, "offline enabled file switch can be turned off")
	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Toggle_Auto_Fetch, enabled = false, clipboard_settings = true})
	testing.expect_value(t, len(cap.frames), 1)
	method, _, params, decoded := decode_request_envelope(cap.frames[0])
	testing.expect(t, decoded && method == "clipboard.settings", "settings method")
	value, has_value := request_param_bool(params, "auto_fetch_files")
	testing.expect(t, has_value && !value, "auto fetch false encoded")

	before := len(cap.frames)
	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Toggle_Auto_Fetch, enabled = true, clipboard_settings = true})
	testing.expect_value(t, len(cap.frames), before)

	c.hosts[0].os = .Linux
	c.hosts[0].state = .Active
	live_client_handle_intent(&c, ui.Intent{kind = .Clipboard_Toggle_Auto_Fetch, enabled = true, clipboard_settings = true})
	testing.expect_value(t, len(cap.frames), before)
}
