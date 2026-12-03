// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:testing"

endpoint_request_candidate_at :: proc(params: []u8, index: int) -> ([]u8, bool) {
	raw, ok := request_param_raw(params, "candidate_endpoints")
	if !ok do return nil, false
	r := cbor_reader_init(raw)
	count, aok := cbor_read_array_len(&r)
	if !aok || index < 0 || index >= count do return nil, false
	for i in 0..<count {
		item, iok := cbor_read_raw_slice(&r)
		if !iok do return nil, false
		if i == index do return item, true
	}
	return nil, false
}

endpoint_view_test_client :: proc() -> (c: Live_Client) {
	c.initialized = true
	c.connected = true
	c.selected_host_id = clone_str("mac-1")

	target := Host_Summary{
		id = clone_str("mac-1"),
		label = clone_str("Mac mini"),
		pinned_spki_sha256 = clone_str(BOOTSTRAP_TEST_PIN),
		os = .Macos,
		enabled = true,
		state = .Active,
	}
	saved := Endpoint_Summary{
		id = clone_str("tb"),
		priority = 1,
		addr = clone_str("192.0.2.10:7443"),
		bind_local_ip = clone_str("192.0.2.2"),
		kind_hint = .Wired,
	}
	append(&target.endpoints, saved)
	append(&c.hosts, target)
	via_host := Host_Summary{
		id = clone_str("via-1"),
		label = clone_str("Via host"),
		pinned_spki_sha256 = clone_str(BOOTSTRAP_OTHER_PIN),
		os = .Linux,
		enabled = true,
		state = .Active,
	}
	append(&c.hosts, via_host)
	return
}

endpoint_privacy_request_host :: proc(frame: []u8) -> (host_id: string, ok: bool) {
	method, delivery, params, decoded := decode_request_envelope(frame)
	if !decoded || method != "host.privacy_status" || delivery != "at_least_once" do return "", false
	host_id, ok = request_param_text(params, "host_id")
	return
}

onsite_result_fixture :: proc(host_id, item: string, include_item: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "host_id")
	cbor_write_text(&w, host_id)
	cbor_write_text(&w, "onsite_checklist")
	cbor_write_array(&w, 1 if include_item else 0)
	if include_item do cbor_write_text(&w, item)
	cbor_write_text(&w, "privacy")
	cbor_write_map(&w, 0)
	return w.buf[:]
}

@(test)
r5_endpoint_view_read_only_intent_and_close :: proc(t: ^testing.T) {
	c := endpoint_view_test_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	testing.expect(t, live_open_endpoints(&c))
	testing.expect_value(t, len(cap.frames), 1)
	if len(cap.frames) != 1 do return
	initial_host, initial_ok := endpoint_privacy_request_host(cap.frames[0])
	testing.expect(t, initial_ok && initial_host == "mac-1")
	testing.expect(t, c.endpoint_view.onsite_checking)

	live_client_handle_intent(&c, {kind = .Endpoints_Test, text = "198.51.100.20", via_id = "via-1", bind_ip = "192.0.2.2"})
	testing.expect_value(t, len(cap.frames), 2)
	if len(cap.frames) != 2 do return
	method, delivery, params, ok := decode_request_envelope(cap.frames[1])
	testing.expect(t, ok)
	testing.expect_value(t, method, "hosts.check")
	testing.expect_value(t, delivery, "at_least_once")
	host_id, host_ok := request_param_text(params, "host_id")
	testing.expect(t, host_ok && host_id == "mac-1")
	candidate, candidate_ok := endpoint_request_candidate_at(params, 1)
	testing.expect(t, candidate_ok)
	id, id_ok := request_param_text(candidate, "id")
	testing.expect(t, id_ok && id == "ws-ui-draft-0")
	addr, addr_ok := request_param_text(candidate, "addr")
	testing.expect(t, addr_ok && addr == "198.51.100.20")
	via, via_ok := request_param_text(candidate, "via_host")
	testing.expect(t, via_ok && via == "via-1")
	bind, bind_ok := request_param_text(candidate, "bind_local_ip")
	testing.expect(t, bind_ok && bind == "192.0.2.2")
	priority, priority_ok := request_param_uint(candidate, "priority")
	testing.expect(t, priority_ok && priority == 0)
	kind, kind_ok := request_param_text(candidate, "kind_hint")
	testing.expect(t, kind_ok && kind == "other")

	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	testing.expect_value(t, len(cap.frames), 2)

	req := c.endpoint_view.request
	testing.expect(t, c.endpoint_view.checking)
	live_close_endpoints(&c)
	testing.expect(t, !c.endpoint_view.checking)
	testing.expect(t, !c.endpoint_view.onsite_checking)
	testing.expect_value(t, len(c.endpoint_view.probe_id), 0)
	result := candidate_result_fixture(true, "mac-1", "ws-ui-draft-0", "via-1", "reachable", true, 3, true, "wired")
	live_handle_response(&c, Response_Envelope{method = "hosts.check", request_id = req, ok = true, result_raw = result})
	view := live_client_snapshot(&c)
	testing.expect(t, !view.onboarding.endpoint_available)
	testing.expect_value(t, len(view.onboarding.endpoints), 0)
	testing.expect(t, view.onboarding.draft.checked_addr == nil)
}

@(test)
r5_endpoint_onsite_read_only_correlation :: proc(t: ^testing.T) {
	c := endpoint_view_test_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	testing.expect(t, live_open_endpoints(&c))
	testing.expect_value(t, len(cap.frames), 1)
	if len(cap.frames) != 1 do return
	initial_host, initial_ok := endpoint_privacy_request_host(cap.frames[0])
	testing.expect(t, initial_ok && initial_host == "mac-1")
	initial_req := c.endpoint_view.onsite_request
	testing.expect(t, c.endpoint_view.onsite_checking)
	pending_view := live_client_snapshot(&c)
	testing.expect(t, !pending_view.onboarding.onsite_available)

	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = initial_req, ok = true, result_raw = onsite_result_fixture("mac-2", "ignored", true)})
	testing.expect(t, !c.endpoint_view.onsite_checking)
	testing.expect_value(t, c.endpoint_view.onsite_count, 0)

	live_client_handle_intent(&c, {kind = .Onsite_Recheck})
	testing.expect_value(t, len(cap.frames), 2)
	if len(cap.frames) != 2 do return
	recheck_host, recheck_ok := endpoint_privacy_request_host(cap.frames[1])
	testing.expect(t, recheck_ok && recheck_host == "mac-1")
	recheck_req := c.endpoint_view.onsite_request
	testing.expect(t, c.endpoint_view.onsite_checking)

	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = initial_req, ok = true, result_raw = onsite_result_fixture("mac-1", "stale", true)})
	testing.expect(t, c.endpoint_view.onsite_checking)
	testing.expect_value(t, c.endpoint_view.onsite_count, 0)

	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = recheck_req, ok = true, result_raw = onsite_result_fixture("mac-1", "关闭 logind 合盖挂起", true)})
	testing.expect(t, !c.endpoint_view.onsite_checking)
	testing.expect_value(t, c.endpoint_view.onsite_count, 1)
	view := live_client_snapshot(&c)
	testing.expect_value(t, len(view.onboarding.onsite), 1)
	if len(view.onboarding.onsite) == 1 {
		row := view.onboarding.onsite[0]
		testing.expect(t, row.title != nil && string(row.title) == "关闭 logind 合盖挂起")
		testing.expect(t, !row.ready)
		testing.expect(t, row.command == nil)
	}
	testing.expect(t, !view.onboarding.onsite_has_total)
	testing.expect(t, view.onboarding.onsite_available)

	live_client_handle_intent(&c, {kind = .Onsite_Recheck})
	testing.expect_value(t, len(cap.frames), 3)
	empty_req := c.endpoint_view.onsite_request
	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = empty_req, ok = true, result_raw = onsite_result_fixture("mac-1", "", false)})
	testing.expect_value(t, c.endpoint_view.onsite_count, 0)
	empty_view := live_client_snapshot(&c)
	testing.expect_value(t, len(empty_view.onboarding.onsite), 0)
	testing.expect(t, !empty_view.onboarding.onsite_has_total)

	live_client_handle_intent(&c, {kind = .Onsite_Recheck})
	testing.expect_value(t, len(cap.frames), 4)
	late_req := c.endpoint_view.onsite_request
	testing.expect(t, c.endpoint_view.onsite_checking)

	live_request_clipboard_privacy(&c)
	testing.expect_value(t, len(cap.frames), 5)
	testing.expect(t, c.clipboard_privacy_pending)
	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = c.clipboard_privacy_request, ok = true, result_raw = privacy_result_frame("mac-1", "always_allow", true)})
	testing.expect(t, c.clipboard_privacy == .Granted)
	testing.expect(t, c.endpoint_view.onsite_checking)

	live_close_endpoints(&c)
	live_handle_response(&c, Response_Envelope{method = "host.privacy_status", request_id = late_req, ok = true, result_raw = onsite_result_fixture("mac-1", "late", true)})
	testing.expect_value(t, c.endpoint_view.onsite_count, 0)
	closed_view := live_client_snapshot(&c)
	testing.expect_value(t, len(closed_view.onboarding.onsite), 0)
	testing.expect(t, !closed_view.onboarding.onsite_available)
}
