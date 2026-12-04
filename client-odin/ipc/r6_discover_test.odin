// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"
import "core:testing"
import ui "../ui"

r6_discover_fixture :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "items")
	cbor_write_array(&w, 2)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "spki_prefix"); cbor_write_text(&w, "0123456789abcdef")
	cbor_write_text(&w, "addrs"); cbor_write_array(&w, 2)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "10.0.0.4:7443")
	cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "usb4_tb")
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.168.100.142:7443")
	cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "egress_interface"); cbor_write_text(&w, "Ethernet")
	cbor_write_text(&w, "new_addrs"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.168.100.142:7443")
	cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "wired")
	cbor_write_map(&w, 5)
	cbor_write_text(&w, "spki_prefix"); cbor_write_text(&w, "fedcba9876543210")
	cbor_write_text(&w, "addrs"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.168.100.171:7443")
	cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "new_addrs"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.168.100.171:7443")
	cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "bound_host_id"); cbor_write_text(&w, "mac-1")
	cbor_write_text(&w, "bound_host_label"); cbor_write_text(&w, "Mac mini M4")
	cbor_write_text(&w, "allowed_kinds"); cbor_write_array(&w, 2)
	cbor_write_text(&w, "usb4_tb"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "scanned_at_ms"); cbor_write_uint(&w, 1760000000123)
	return w.buf[:]
}

@(test)
r6_discover_scan_list_codec_and_projection :: proc(t: ^testing.T) {
	scan, ok := encode_discover_scan_frame(gen_request_id(), 1500, context.temp_allocator)
	testing.expect(t, ok, "scan frame encodes")
	method, delivery, params, decoded := decode_request_envelope(scan)
	testing.expect(t, decoded, "scan envelope decodes")
	testing.expect_value(t, method, "discover.scan")
	testing.expect_value(t, delivery, "at_least_once")
	timeout, has_timeout := request_param_uint(params, "timeout_ms")
	testing.expect(t, has_timeout && timeout == 1500, "scan timeout encoded")
	_, bad_ok := encode_discover_scan_frame(gen_request_id(), 249, context.temp_allocator)
	testing.expect(t, !bad_ok, "invalid scan timeout rejected")

	list, list_ok := encode_discover_list_frame(gen_request_id(), context.temp_allocator)
	testing.expect(t, list_ok, "list frame encodes")
	list_method, _, list_params, list_decoded := decode_request_envelope(list)
	testing.expect(t, list_decoded && list_method == "discover.list", "list method")
	map_len, map_ok := request_param_map_len(list_params)
	testing.expect(t, map_ok && map_len == 0, "list params empty")

	result, result_ok := decode_discover_result(r6_discover_fixture())
	testing.expect(t, result_ok, "discover result decodes")
	testing.expect_value(t, len(result.items), 2)
	testing.expect(t, result.allowed_usb4_tb && result.allowed_wired, "allowed kinds")
	testing.expect_value(t, result.items[0].spki_prefix, "0123456789abcdef")
	testing.expect_value(t, len(result.items[0].addrs), 2)
	testing.expect_value(t, len(result.items[0].new_addrs), 1)
	testing.expect_value(t, result.items[1].bound_host_id, "mac-1")

	c := bootstrap_test_client()
	defer r5_test_cleanup(&c)
	c.discover.result = result
	c.discover.loaded = true
	append(&c.hosts, Host_Summary{id = clone_str("mac-1"), label = clone_str("Mac mini M4"), os = .Macos, enabled = true})
	s := live_client_snapshot(&c)
	testing.expect_value(t, s.discover.unbound_label, "1")
	testing.expect_value(t, len(s.discover.devices), 2)
	testing.expect(t, !s.discover.devices[0].bound && s.discover.devices[1].bound, "bound projection")
	testing.expect_value(t, s.discover.devices[1].name, "Mac mini M4")
	testing.expect(t, s.discover.devices[0].addresses[1].is_new, "new address projected")
	testing.expect_value(t, s.discover.devices[0].addresses[0].link, ui.Link.Thunderbolt)
	testing.expect_value(t, s.discover.devices[0].addresses[1].link, ui.Link.Ethernet)
}

@(test)
r6_pair_cpace_reject_attempts_and_secret_clear :: proc(t: ^testing.T) {
	overlay: ui.Overlay_View
	code := "K7M9-Q4P2"
	for i in 0..<len(code) do overlay.discover_pair_code[i] = code[i]
	ui.discover_select_pair_device(&overlay, 0, "0123456789abcdef")
	testing.expect(t, overlay.discover_pair_open, "pair card opened")
	ui.discover_select_pair_device(&overlay, 1, "fedcba9876543210")
	testing.expect_value(t, overlay.discover_pair_code[0], u8(0))
	ui.discover_close_pair(&overlay)
	testing.expect(t, !overlay.discover_pair_open, "pair card closed")

	c := bootstrap_test_client()
	defer r5_test_cleanup(&c)
	result, ok := decode_discover_result(r6_discover_fixture())
	testing.expect(t, ok, "fixture decodes")
	c.discover.result = result
	c.discover.loaded = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_discover_pair_cpace(&c, ui.Intent{kind = .Discover_Pair_Cpace, discover_index = 0, discover_spki_prefix = "fedcba9876543210", text = "K7M9-Q4P2"})
	testing.expect_value(t, len(cap.frames), 0)
	live_discover_pair_cpace(&c, ui.Intent{kind = .Discover_Pair_Cpace, discover_index = 0, discover_spki_prefix = "0123456789abcdef", text = "K7M9-Q4P2", discover_alias = "工作站-2"})
	testing.expect_value(t, len(cap.frames), 1)
	method, _, params, decoded := decode_request_envelope(cap.frames[0])
	testing.expect(t, decoded && method == "hosts.pair_cpace", "pair request method")
	sent_code, has_code := request_param_text(params, "code")
	testing.expect(t, has_code && sent_code == "K7M9Q4P2", "pair code normalized")
	spki, has_spki := request_param_text(params, "spki_prefix")
	testing.expect(t, has_spki && spki == "0123456789abcdef", "pair spki")
	label, has_label := request_param_text(params, "label")
	testing.expect(t, has_label && label == "工作站-2", "pair label")

	rejected := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&rejected, 4)
	cbor_write_text(&rejected, "status"); cbor_write_text(&rejected, "rejected")
	cbor_write_text(&rejected, "remaining_attempts"); cbor_write_uint(&rejected, 2)
	cbor_write_text(&rejected, "code"); cbor_write_text(&rejected, "pin_rejected")
	cbor_write_text(&rejected, "message"); cbor_write_text(&rejected, "K7M9-Q4P2 must never be shown")
	live_handle_response(&c, Response_Envelope{request_id = c.discover_pair.request, method = "hosts.pair_cpace", ok = true, result_raw = rejected.buf[:]})
	testing.expect_value(t, c.discover_pair.remaining, 2)
	testing.expect(t, !c.discover_pair.active && c.discover_pair.message_error, "rejected state")
	testing.expect(t, strings.index(c.discover_pair.message, "K7M9") < 0, "safe rejection message excludes code")

	live_discover_pair_cpace(&c, ui.Intent{kind = .Discover_Pair_Cpace, discover_index = 0, discover_spki_prefix = "0123456789abcdef", text = "K7M9-Q4P2"})
	locked := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&locked, 3)
	cbor_write_text(&locked, "status"); cbor_write_text(&locked, "rejected")
	cbor_write_text(&locked, "remaining_attempts"); cbor_write_uint(&locked, 0)
	cbor_write_text(&locked, "code"); cbor_write_text(&locked, "pair_locked")
	live_handle_response(&c, Response_Envelope{request_id = c.discover_pair.request, method = "hosts.pair_cpace", ok = true, result_raw = locked.buf[:]})
	testing.expect(t, c.discover_pair.locked && c.discover_pair.remaining == 0, "pair locked at zero")
	testing.expect(t, c.discover_pair.clear_code_requested, "lock requests code buffer clear")
	testing.expect(t, live_take_discover_pair_code_clear(&c), "code clear request consumed")
	s := live_client_snapshot(&c)
	testing.expect_value(t, s.discover.pair_attempts_remaining, 0)
}

@(test)
r6_merge_endpoints_preserves_baseline_and_never_hosts_put :: proc(t: ^testing.T) {
	c := bootstrap_test_client()
	defer r5_test_cleanup(&c)
	host := Host_Summary{
		id = clone_str("mac-1"),
		label = clone_str("Mac mini M4"),
		pinned_spki_sha256 = clone_str(BOOTSTRAP_TEST_PIN),
		os = .Macos,
		enabled = true,
		state = .Active,
	}
	append(&host.endpoints, Endpoint_Summary{id = clone_str("tb-1"), addr = clone_str("10.0.0.3:7443"), priority = 0, kind_hint = .Usb4_Tb})
	append(&c.hosts, host)
	device := Discovered_Device{spki_prefix = clone_str("fedcba9876543210"), bound_host_id = clone_str("mac-1"), bound_host_label = clone_str("Mac mini M4")}
	append(&device.addrs, Discovered_Addr{addr = clone_str("10.0.0.3:7443"), runtime_kind = .Usb4_Tb})
	append(&device.addrs, Discovered_Addr{addr = clone_str("192.168.100.171:7443"), runtime_kind = .Wired})
	append(&device.new_addrs, Discovered_Addr{addr = clone_str("192.168.100.171:7443"), runtime_kind = .Wired})
	append(&c.discover.result.items, device)
	c.discover.loaded = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_discover_merge(&c, 0)
	testing.expect_value(t, len(cap.frames), 1)
	method, _, params, decoded := decode_request_envelope(cap.frames[0])
	testing.expect(t, decoded && method == "hosts.put_endpoints", "merge uses baseline-safe RPC")
	testing.expect(t, method != "hosts.put", "never falls back to hosts.put")
	pin, pin_ok := request_param_text(params, "expected_spki_sha256")
	testing.expect(t, pin_ok && pin == BOOTSTRAP_TEST_PIN, "current pin is baseline")
	expected_len, expected_ok := request_param_array_len(params, "expected_endpoints")
	new_len, new_ok := request_param_array_len(params, "endpoints")
	testing.expect(t, expected_ok && expected_len == 1, "old endpoint table captured")
	testing.expect(t, new_ok && new_len == 2, "new address appended")
	first, first_ok := request_param_array_at(params, "endpoints", 0)
	testing.expect(t, first_ok, "first endpoint present")
	first_addr, _ := request_param_text(first, "addr")
	first_priority, _ := request_param_uint(first, "priority")
	testing.expect_value(t, first_addr, "10.0.0.3:7443")
	testing.expect_value(t, first_priority, u64(0))
	second, second_ok := request_param_array_at(params, "endpoints", 1)
	testing.expect(t, second_ok, "second endpoint present")
	second_addr, _ := request_param_text(second, "addr")
	second_priority, _ := request_param_uint(second, "priority")
	testing.expect_value(t, second_addr, "192.168.100.171:7443")
	testing.expect_value(t, second_priority, u64(1))

	live_handle_response(&c, Response_Envelope{request_id = c.discover_merge.request, method = "hosts.put_endpoints", ok = false, err_code = "invalid_params"})
	testing.expect(t, !c.discover_merge.active && c.discover_merge.message_error, "merge failure retained")
	testing.expect_value(t, len(c.discover.result.items[0].new_addrs), 1)
	testing.expect_value(t, len(c.discover_merge.endpoints), 2)
}
