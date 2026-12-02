// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:testing"

@(test)
test_frame_header_bounds :: proc(t: ^testing.T) {
	_, ok0 := frame_parse_header({0, 0, 0, 0})
	testing.expect(t, !ok0, "zero-length frame must be rejected")

	n1, ok1 := frame_parse_header({0, 0, 0, 1})
	testing.expect(t, ok1 && n1 == 1, "1-byte frame header should parse")

	nmax, okmax := frame_parse_header({0, 0x10, 0, 0})
	testing.expect(t, okmax && nmax == MAX_FRAME_LEN, "1 MiB frame header should parse")

	_, okover := frame_parse_header({0, 0x10, 0, 1})
	testing.expect(t, !okover, "frame > 1 MiB must be rejected")
}

@(test)
test_cbor_rejects_indefinite_and_deep_nesting :: proc(t: ^testing.T) {
	// Indefinite-length map 0xbf ... 0xff must be rejected.
	indef_map := [?]u8{0xbf, 0xff}
	testing.expect(t, !validate_cbor_frame_payload(indef_map[:]), "indefinite map must be rejected")

	// Non-map top-level (array 0x80) must be rejected.
	arr := [?]u8{0x80}
	testing.expect(t, !validate_cbor_frame_payload(arr[:]), "non-map top-level must be rejected")

	// Trailing bytes after valid empty map 0xa0 must be rejected.
	trailing := [?]u8{0xa0, 0x00}
	testing.expect(t, !validate_cbor_frame_payload(trailing[:]), "trailing bytes must be rejected")

	// Nesting depth 32 (map containing 31 nested arrays) succeeds; depth 33 fails.
	w32 := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w32, 1)
	cbor_write_text(&w32, "a")
	for _ in 0 ..< 31 {
		cbor_write_array(&w32, 1)
	}
	cbor_write_uint(&w32, 1)
	testing.expect(t, validate_cbor_frame_payload(w32.buf[:]), "depth 32 should be accepted")

	w33 := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w33, 1)
	cbor_write_text(&w33, "a")
	for _ in 0 ..< 32 {
		cbor_write_array(&w33, 1)
	}
	cbor_write_uint(&w33, 1)
	testing.expect(t, !validate_cbor_frame_payload(w33.buf[:]), "depth 33 must be rejected")
}

@(test)
test_request_encoders_and_snapshot_delta_resync :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)
	req_id := [16]u8{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16}

	f_hello, ok_h := encode_local_hello_frame(4242, context.temp_allocator)
	testing.expect(t, ok_h && len(f_hello) > 4, "hello frame encodes")
	mt, ok_mt := scan_message_type(f_hello[4:])
	testing.expect(t, ok_mt && mt == "local_hello", "hello type scans")

	f_sub, ok_s := encode_subscribe_frame(req_id, context.temp_allocator)
	testing.expect(t, ok_s && len(f_sub) > 4, "subscribe frame encodes")

	f_pair, ok_p := encode_stream_pair_frame(req_id, "mac-mini", 30, context.temp_allocator)
	testing.expect(t, ok_p && len(f_pair) > 4, "stream.pair frame encodes")

	f_start, ok_st := encode_stream_start_frame(req_id, "mac-mini", .Borderless, context.temp_allocator)
	testing.expect(t, ok_st && len(f_start) > 4, "stream.start frame encodes")

	f_stop, ok_sp := encode_stream_stop_frame(req_id, "mac-mini", false, context.temp_allocator)
	testing.expect(t, ok_sp && len(f_stop) > 4, "stream.stop frame encodes")

	f_vcp, ok_v := encode_display_set_vcp_frame(req_id, "edid-123", 0x60, 17, "", true, context.temp_allocator)
	testing.expect(t, ok_v && len(f_vcp) > 4, "display.set_vcp frame encodes")

	// Build a synthetic StateSnapshot CBOR payload and verify Live_Client decodes & projects it.
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 7)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "state_snapshot")
	cbor_write_text(&w, "seq"); cbor_write_uint(&w, 7)

	cbor_write_text(&w, "hosts")
	cbor_write_map(&w, 1)
	cbor_write_text(&w, "items")
	cbor_write_array(&w, 1)
	cbor_write_map(&w, 11)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "mac-mini")
	cbor_write_text(&w, "label"); cbor_write_text(&w, "Mac mini M4")
	cbor_write_text(&w, "os"); cbor_write_text(&w, "macos")
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "active")
	cbor_write_text(&w, "endpoints")
	cbor_write_array(&w, 2)
	cbor_write_map(&w, 6)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "tb")
	cbor_write_text(&w, "priority"); cbor_write_uint(&w, 1)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "10.0.0.2:7443")
	cbor_write_text(&w, "kind_hint"); cbor_write_text(&w, "usb4_tb")
	cbor_write_text(&w, "role"); cbor_write_text(&w, "active")
	cbor_write_text(&w, "rtt_ms"); cbor_write_uint(&w, 1)
	cbor_write_map(&w, 6)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "lan")
	cbor_write_text(&w, "priority"); cbor_write_uint(&w, 2)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.168.100.169:7443")
	cbor_write_text(&w, "kind_hint"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "role"); cbor_write_text(&w, "standby")
	cbor_write_text(&w, "rtt_ms"); cbor_write_uint(&w, 2)
	cbor_write_text(&w, "active_endpoint_id"); cbor_write_text(&w, "tb")
	cbor_write_text(&w, "standby_endpoint_id"); cbor_write_text(&w, "lan")
	cbor_write_text(&w, "os_version"); cbor_write_text(&w, "macOS 27.2.1")
	cbor_write_text(&w, "sunshine")
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "running"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "paired"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "version"); cbor_write_text(&w, "v2026.1128")
	cbor_write_text(&w, "stream")
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "idle")
	cbor_write_text(&w, "resolution"); cbor_write_text(&w, "2880x1800")
	cbor_write_text(&w, "fps"); cbor_write_uint(&w, 120)
	cbor_write_text(&w, "moonlight_version"); cbor_write_text(&w, "6.2.0")

	cbor_write_text(&w, "channels"); cbor_write_map(&w, 1); cbor_write_text(&w, "items"); cbor_write_array(&w, 0)
	cbor_write_text(&w, "displays"); cbor_write_map(&w, 1); cbor_write_text(&w, "items"); cbor_write_array(&w, 0)
	cbor_write_text(&w, "transfers"); cbor_write_map(&w, 1); cbor_write_text(&w, "items"); cbor_write_array(&w, 0)
	cbor_write_text(&w, "health")
	cbor_write_map(&w, 1); cbor_write_text(&w, "items"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 5)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "agent")
	cbor_write_text(&w, "status"); cbor_write_text(&w, "healthy")
	cbor_write_text(&w, "hostname"); cbor_write_text(&w, "CKROG14AIR")
	cbor_write_text(&w, "os_version"); cbor_write_text(&w, "Windows 11")
	cbor_write_text(&w, "outlets")
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "tb"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "wired"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "wifi"); cbor_write_bool(&w, false)

	testing.expect(t, validate_cbor_frame_payload(w.buf[:]), "synthetic snapshot valid")

	client: Live_Client
	client.connected = true
	client.local_name = clone_str("LOCAL")
	defer {
		live_client_clear_state(&client)
		delete(client.hosts)
		delete(client.channels)
		delete(client.displays)
		delete(client.health)
		delete(client.selected_host_id)
		delete(client.local_name)
	}

	testing.expect(t, live_client_handle_frame(&client, w.buf[:]), "snapshot applies")
	testing.expect_value(t, client.seq, u64(7))
	testing.expect_value(t, len(client.hosts), 1)
	snap := live_client_snapshot(&client)
	testing.expect_value(t, len(snap.hosts), 2)
	testing.expect_value(t, snap.outlets[0], true)
	testing.expect_value(t, snap.outlets[1], true)
	testing.expect_value(t, snap.outlets[2], false)
	testing.expect_value(t, snap.has_channels, true)
	testing.expect_value(t, snap.has_stream, true)

	// ResyncRequired must clear cached state cleanly.
	wr := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&wr, 1)
	cbor_write_text(&wr, "type"); cbor_write_text(&wr, "resync_required")
	testing.expect(t, live_client_handle_frame(&client, wr.buf[:]), "resync_required applies")
	testing.expect_value(t, len(client.hosts), 0)
	testing.expect_value(t, client.seq, u64(0))
}

@(test)
test_windows_pipe_init_and_path_normalize :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)
	host := local_hostname(context.temp_allocator)
	testing.expect(t, len(host) > 0, "local_hostname should be non-empty")

	sid, sid_ok := current_user_sid(context.temp_allocator)
	testing.expect(t, sid_ok && len(sid) > 5, "current_user_sid should succeed")

	exe, exe_ok := default_agent_exe_path(context.temp_allocator)
	testing.expect(t, exe_ok && len(exe) > 0, "default_agent_exe_path should succeed")

	c: Live_Client
	init_ok := live_client_init(&c, "selftest")
	defer live_client_destroy(&c)
	testing.expect(t, init_ok, "live_client_init should succeed")
	testing.expect(t, len(c.local_name) > 0, "c.local_name should be populated")

	n1 := normalize_windows_path("\\\\?\\D:/App/WS-Agent.exe", context.temp_allocator)
	n2 := normalize_windows_path("d:\\app\\ws-agent.exe", context.temp_allocator)
	testing.expect_value(t, n1, n2)
}
