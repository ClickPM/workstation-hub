// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"
import "core:testing"
import win32 "core:sys/windows"
import ui "../ui"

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

@(private)
extract_request_method :: proc(frame: []u8) -> (string, bool) {
	if len(frame) <= 4 {
		return "", false
	}
	r := cbor_reader_init(frame[4:])
	n, mok := cbor_read_map_len(&r)
	if !mok do return "", false
	for _ in 0 ..< n {
		k, kok := cbor_read_text(&r)
		if !kok do return "", false
		if k == "method" {
			return cbor_read_text(&r)
		}
		if !cbor_skip_item(&r) do return "", false
	}
	return "", false
}

@(test)
test_ingest_bytes_handles_reentrant_disconnect_without_underflow :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)

	// Build two valid CBOR frames concatenated into one read chunk.
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 1)
	cbor_write_text(&w, "type")
	cbor_write_text(&w, "resync_required")
	f1, ok1 := frame_encode(w.buf[:], context.temp_allocator)
	testing.expect(t, ok1, "encode frame")

	chunk := make([dynamic]u8, 0, len(f1) * 2, context.temp_allocator)
	append(&chunk, ..f1)
	append(&chunk, ..f1)

	p: Pipe_Client
	p.pipe = win32.HANDLE(uintptr(1)) // non-INVALID sentinel (never closed in test)
	p.recv_buf = make([dynamic]u8, 0, 128)
	defer delete(p.recv_buf)

	Ctx :: struct {
		p:     ^Pipe_Client,
		calls: int,
	}
	ctx := Ctx{p = &p}

	on_frame :: proc(raw: rawptr, payload: []u8) -> bool {
		c := (^Ctx)(raw)
		c.calls += 1
		// Simulate re-entrant pipe_client_disconnect clearing recv_buf & invalidating handle.
		c.p.pipe = win32.INVALID_HANDLE_VALUE
		clear(&c.p.recv_buf)
		return true
	}

	ok := pipe_client_ingest_bytes(&p, chunk[:], on_frame, &ctx)
	testing.expect(t, !ok, "re-entrant disconnect during on_frame must abort ingestion cleanly")
	testing.expect_value(t, ctx.calls, 1)
	testing.expect_value(t, len(p.recv_buf), 0)
}

@(test)
test_resync_input_always_sends_display_list :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)

	c: Live_Client
	c.initialized = true
	c.connected = true
	c.local_name = clone_str("LOCAL")
	defer {
		live_client_clear_state(&c)
		delete(c.hosts)
		delete(c.channels)
		delete(c.displays)
		delete(c.health)
		delete(c.selected_host_id)
		delete(c.local_name)
	}

	// Populate a configured display with selected input; Resync_Input must NOT send display.set_vcp.
	inp1 := Display_Input{
		host_id    = clone_str("master-windows"),
		port_label = clone_str("USB-C"),
		vcp_code   = 0x60,
		vcp_value  = 16,
		selected   = true,
	}
	inp2 := Display_Input{
		host_id    = clone_str("mac-mini"),
		port_label = clone_str("HDMI-1"),
		vcp_code   = 0x60,
		vcp_value  = 17,
		selected   = false,
	}
	d := Display_State{
		key        = clone_str("master-windows:xmi27a1-66a124b6238499cd"),
		host_id    = clone_str("master-windows"),
		hpd        = true,
		ddc_capable = true,
		monitor_id = clone_str("main-4k"),
		edid_hash  = clone_str("xmi27a1-66a124b6238499cd"),
		label      = clone_str("工位主屏 4K"),
	}
	append(&d.inputs, inp1, inp2)
	append(&c.displays, d)

	Sent :: struct {
		methods: [dynamic]string,
	}
	sent := Sent{methods = make([dynamic]string, 0, 4, context.temp_allocator)}
	c.test_send_ctx = &sent
	c.test_send_fn = proc(raw: rawptr, frame: []u8) -> bool {
		s := (^Sent)(raw)
		if m, ok := extract_request_method(frame); ok {
			append(&s.methods, strings.clone(m, context.temp_allocator))
		}
		return true
	}

	live_client_handle_intent(&c, ui.Intent{kind = .Resync_Input})
	testing.expect_value(t, len(sent.methods), 1)
	if len(sent.methods) == 1 {
		testing.expect_value(t, sent.methods[0], "display.list")
	}
}

@(test)
test_channel_snapshot_clears_stale_host_endpoints_and_rtt :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)

	c: Live_Client
	c.initialized = true
	c.connected = true
	c.local_name = clone_str("LOCAL")
	c.selected_host_id = clone_str("mac-mini")
	c.selected_nav = .Overview
	defer {
		live_client_clear_state(&c)
		delete(c.hosts)
		delete(c.channels)
		delete(c.displays)
		delete(c.health)
		delete(c.selected_host_id)
		delete(c.local_name)
	}

	h := Host_Summary{
		id                  = clone_str("mac-mini"),
		label               = clone_str("Mac mini M4"),
		os                  = .Macos,
		enabled             = true,
		state               = .Active,
		active_endpoint_id  = clone_str("tb"),
		standby_endpoint_id = clone_str("lan"),
		has_rtt_ms          = true,
		rtt_ms              = 1,
	}
	append(
		&h.endpoints,
		Endpoint_Summary{
			id         = clone_str("tb"),
			priority   = 1,
			addr       = clone_str("10.0.0.2:7443"),
			kind_hint  = .Usb4_Tb,
			has_role   = true,
			role       = .Active,
			has_rtt_ms = true,
			rtt_ms     = 1,
		},
		Endpoint_Summary{
			id         = clone_str("lan"),
			priority   = 2,
			addr       = clone_str("192.168.100.169:7443"),
			kind_hint  = .Wired,
			has_role   = true,
			role       = .Standby,
			has_rtt_ms = true,
			rtt_ms     = 3,
		},
	)
	append(&c.hosts, h)

	// Case 1: ch != nil with empty active/standby and no RTT must clear stale host endpoints.
	append(
		&c.channels,
		Channel_Snapshot{
			host_id = clone_str("mac-mini"),
			state   = .Disconnected,
		},
	)
	snap1 := live_client_snapshot(&c)
	testing.expect_value(t, string(snap1.active.address_rtt), "")
	testing.expect_value(t, string(snap1.standby.address_rtt), "")

	// Case 2: ch != nil with active="lan", empty standby, no RTT must show bare LAN IP and empty standby.
	delete(c.channels[0].active_endpoint_id)
	c.channels[0].state = .Active
	c.channels[0].active_endpoint_id = clone_str("lan")
	snap2 := live_client_snapshot(&c)
	testing.expect_value(t, string(snap2.active.address_rtt), "192.168.100.169")
	testing.expect_value(t, string(snap2.standby.address_rtt), "")
}

@(test)
test_has_tb_respects_channel_active_kind_and_double_play_guard :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)

	c: Live_Client
	c.initialized = true
	c.connected = true
	c.local_name = clone_str("LOCAL")
	c.selected_host_id = clone_str("mac-mini")
	c.selected_nav = .Overview
	defer {
		live_client_clear_state(&c)
		delete(c.hosts)
		delete(c.channels)
		delete(c.displays)
		delete(c.health)
		delete(c.selected_host_id)
		delete(c.local_name)
	}

	h := Host_Summary{
		id           = clone_str("mac-mini"),
		label        = clone_str("Mac mini M4"),
		os           = .Macos,
		enabled      = true,
		state        = .Active,
		has_sunshine = true,
		sunshine     = Sunshine_Summary{running = true, paired = false},
		has_stream   = true,
		stream       = Stream_Summary{state = .Idle},
	}
	append(
		&h.endpoints,
		Endpoint_Summary{
			id        = clone_str("tb"),
			priority  = 1,
			addr      = clone_str("10.0.0.2:7443"),
			kind_hint = .Usb4_Tb,
		},
		Endpoint_Summary{
			id        = clone_str("lan"),
			priority  = 2,
			addr      = clone_str("192.168.100.169:7443"),
			kind_hint = .Wired,
		},
	)
	append(&c.hosts, h)
	append(
		&c.channels,
		Channel_Snapshot{
			host_id         = clone_str("mac-mini"),
			state           = .Active,
			has_active_kind = true,
			active_kind     = .Wired,
		},
	)

	// When ch.has_active_kind is Wired, sidebar bolt must be false despite TB endpoint configured.
	snap_wired := live_client_snapshot(&c)
	testing.expect_value(t, snap_wired.hosts[1].thunderbolt, false)

	// When ch.active_kind switches to Usb4_Tb, sidebar bolt must become true.
	c.channels[0].active_kind = .Usb4_Tb
	snap_tb := live_client_snapshot(&c)
	testing.expect_value(t, snap_tb.hosts[1].thunderbolt, true)

	// When ch != nil and Active, but !ch.has_active_kind, must NOT fall back to h.endpoints.
	c.channels[0].has_active_kind = false
	snap_no_kind := live_client_snapshot(&c)
	testing.expect_value(t, snap_no_kind.hosts[1].thunderbolt, false)

	// When host is offline/non-Active (even if active_kind was Usb4_Tb & TB endpoints configured), bolt must be false.
	c.channels[0].has_active_kind = true
	c.channels[0].active_kind = .Usb4_Tb
	c.channels[0].state = .Disconnected
	snap_offline := live_client_snapshot(&c)
	testing.expect_value(t, snap_offline.hosts[1].thunderbolt, false)

	// Also when ch == nil and host is Connecting with TB endpoints, bolt must be false.
	channel_snapshot_destroy(&c.channels[0])
	clear(&c.channels)
	c.hosts[0].state = .Connecting
	snap_connecting := live_client_snapshot(&c)
	testing.expect_value(t, snap_connecting.hosts[1].thunderbolt, false)
	c.hosts[0].state = .Active

	// Double-Play guard: second Play while pending_pair.active must not send a second stream.pair.
	Sent :: struct {
		methods: [dynamic]string,
	}
	sent := Sent{methods = make([dynamic]string, 0, 4, context.temp_allocator)}
	c.test_send_ctx = &sent
	c.test_send_fn = proc(raw: rawptr, frame: []u8) -> bool {
		s := (^Sent)(raw)
		if m, ok := extract_request_method(frame); ok {
			append(&s.methods, strings.clone(m, context.temp_allocator))
		}
		return true
	}

	live_client_handle_intent(&c, ui.Intent{kind = .Play})
	testing.expect(t, c.pending_pair.active, "first Play must set pending_pair.active")
	live_client_handle_intent(&c, ui.Intent{kind = .Play})
	testing.expect_value(t, len(sent.methods), 1)
	if len(sent.methods) == 1 {
		testing.expect_value(t, sent.methods[0], "stream.pair")
	}
}

@(test)
test_linux_entries_omit_display_without_matching_input :: proc(t: ^testing.T) {
	defer free_all(context.temp_allocator)

	c: Live_Client
	c.initialized = true
	c.connected = true
	c.local_name = clone_str("LOCAL")
	defer {
		live_client_clear_state(&c)
		delete(c.hosts)
		delete(c.channels)
		delete(c.displays)
		delete(c.health)
		delete(c.selected_host_id)
		delete(c.local_name)
	}

	append(
		&c.hosts,
		Host_Summary{
			id      = clone_str("arch-130"),
			label   = clone_str("Arch Linux 130"),
			os      = .Linux,
			enabled = true,
			state   = .Active,
		},
	)

	// No display input for arch-130 -> entries must be {.Overview, .Stream} (no .Display).
	snap_no_disp := live_client_snapshot(&c)
	testing.expect_value(t, len(snap_no_disp.hosts[1].entries), 2)
	if len(snap_no_disp.hosts[1].entries) == 2 {
		testing.expect_value(t, snap_no_disp.hosts[1].entries[0], ui.Nav.Overview)
		testing.expect_value(t, snap_no_disp.hosts[1].entries[1], ui.Nav.Stream)
	}

	// Add a display input belonging to arch-130 -> entries must include .Display.
	d := Display_State{
		key       = clone_str("master-windows:xmi27a1"),
		host_id   = clone_str("master-windows"),
		edid_hash = clone_str("xmi27a1"),
	}
	append(
		&d.inputs,
		Display_Input{
			host_id    = clone_str("arch-130"),
			port_label = clone_str("DP-1"),
			vcp_code   = 0x60,
			vcp_value  = 15,
		},
	)
	append(&c.displays, d)

	snap_with_disp := live_client_snapshot(&c)
	testing.expect_value(t, len(snap_with_disp.hosts[1].entries), 3)
	if len(snap_with_disp.hosts[1].entries) == 3 {
		testing.expect_value(t, snap_with_disp.hosts[1].entries[0], ui.Nav.Overview)
		testing.expect_value(t, snap_with_disp.hosts[1].entries[1], ui.Nav.Display)
		testing.expect_value(t, snap_with_disp.hosts[1].entries[2], ui.Nav.Stream)
	}
}
