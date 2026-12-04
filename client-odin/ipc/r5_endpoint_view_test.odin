// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import "core:testing"
import ui "../ui"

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

endpoint_view_two_client :: proc() -> (c: Live_Client) {
	c = endpoint_view_test_client()
	append(&c.hosts[0].endpoints, Endpoint_Summary{
		id = clone_str("lan"),
		priority = 0,
		addr = clone_str("192.0.2.11:7443"),
		kind_hint = .Wifi,
	})
	return
}

endpoint_put_result_for_candidates :: proc(endpoints: []Endpoint_Candidate) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "host")
	cbor_write_map(&w, 7)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "mac-1")
	cbor_write_text(&w, "label"); cbor_write_text(&w, "Mac mini")
	cbor_write_text(&w, "pinned_spki_sha256"); cbor_write_text(&w, BOOTSTRAP_TEST_PIN)
	cbor_write_text(&w, "os"); cbor_write_text(&w, "macos")
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "active")
	cbor_write_text(&w, "endpoints"); cbor_write_array(&w, len(endpoints))
	for ep in endpoints {
		fields := 4
		if len(ep.via_host) > 0 do fields += 1
		if len(ep.bind_local_ip) > 0 do fields += 1
		cbor_write_map(&w, fields)
		cbor_write_text(&w, "id"); cbor_write_text(&w, ep.id)
		cbor_write_text(&w, "priority"); cbor_write_uint(&w, u64(ep.priority))
		cbor_write_text(&w, "addr"); cbor_write_text(&w, ep.addr)
		cbor_write_text(&w, "kind_hint"); cbor_write_text(&w, candidate_link_kind_text(ep.kind))
		if len(ep.via_host) > 0 {
			cbor_write_text(&w, "via_host"); cbor_write_text(&w, ep.via_host)
		}
		if len(ep.bind_local_ip) > 0 {
			cbor_write_text(&w, "bind_local_ip"); cbor_write_text(&w, ep.bind_local_ip)
		}
	}
	cbor_write_text(&w, "checks"); cbor_write_array(&w, len(endpoints))
	for ep in endpoints {
		cbor_write_map(&w, 3)
		cbor_write_text(&w, "endpoint_id"); cbor_write_text(&w, ep.id)
		cbor_write_text(&w, "addr"); cbor_write_text(&w, ep.addr)
		cbor_write_text(&w, "status"); cbor_write_text(&w, "timeout")
	}
	return w.buf[:]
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

endpoint_table_result_fixture :: proc(host_id: string, endpoints: []Endpoint_Candidate, include_marker, reachable: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2 if include_marker else 1)
	if include_marker {
		cbor_write_text(&w, "candidate_checked")
		cbor_write_bool(&w, true)
	}
	cbor_write_text(&w, "results")
	cbor_write_array(&w, 1)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "host_id")
	cbor_write_text(&w, host_id)
	cbor_write_text(&w, "endpoints")
	cbor_write_array(&w, len(endpoints))
	for ep, i in endpoints {
		fields := 5
		if len(ep.via_host) > 0 do fields += 1
		cbor_write_map(&w, fields)
		cbor_write_text(&w, "endpoint_id"); cbor_write_text(&w, ep.id)
		cbor_write_text(&w, "addr"); cbor_write_text(&w, ep.addr)
		cbor_write_text(&w, "status"); cbor_write_text(&w, "reachable" if reachable else "timeout")
		cbor_write_text(&w, "rtt_ms"); cbor_write_uint(&w, u64(i+3))
		cbor_write_text(&w, "runtime_kind"); cbor_write_text(&w, "wifi" if i%2 == 0 else "wired")
		if len(ep.via_host) > 0 {
			cbor_write_text(&w, "via_host"); cbor_write_text(&w, ep.via_host)
		}
	}
	return w.buf[:]
}

@(test)
r5_endpoint_addr_validation_rejects_invalid_drafts :: proc(t: ^testing.T) {
	for addr in ([]string{"mac.local", "10.0.0.1:0", "999.0.0.1", "10.0.0.1:65536", " 10.0.0.1", "[::1]", "[::1]:0", "0.0.0.0", "0.0.0.0:7443", "::", "[::]:7443"}) {
		testing.expect(t, !valid_endpoint_addr(addr), fmt.tprintf("invalid endpoint address must be rejected: %s", addr))
	}
	for addr in ([]string{"10.0.0.1", "10.0.0.1:7443", "::1", "[::1]:7443"}) {
		testing.expect(t, valid_endpoint_addr(addr), fmt.tprintf("valid endpoint address must be accepted: %s", addr))
	}

	c := endpoint_view_test_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t, live_open_endpoints(&c))
	for addr in ([]string{"mac.local", "10.0.0.1:0", "999.0.0.1", "0.0.0.0", "0.0.0.0:7443", "::", "[::]:7443"}) {
		live_client_handle_intent(&c, {kind=.Endpoints_Add, text=temp_cstr(addr)})
		testing.expect_value(t, len(c.endpoint_view.working_endpoints), 1)
	}
	live_client_handle_intent(&c, {kind=.Endpoints_Add, text="198.51.100.20:7443"})
	testing.expect_value(t, len(c.endpoint_view.working_endpoints), 2)
	testing.expect_value(t, c.endpoint_view.working_endpoints[1].addr, "198.51.100.20:7443")
}

@(test)
r5_endpoint_save_error_tip_preserves_working_rows_and_clears_on_edit :: proc(t: ^testing.T) {
	c := endpoint_view_two_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t, live_open_endpoints(&c))
	live_client_handle_intent(&c, {kind=.Endpoints_Move, from_index=0, to_index=1})
	live_client_handle_intent(&c, {kind=.Endpoints_Save})
	req := c.endpoint_view.save_request
	live_handle_response(&c, Response_Envelope{method="hosts.put_endpoints", request_id=req, ok=false, err_code="invalid_params"})
	testing.expect_value(t, c.endpoint_view.save_error, .Invalid_Params)
	testing.expect_value(t, len(c.endpoint_view.working_endpoints), 2)
	view := live_client_snapshot(&c)
	testing.expect(t, view.onboarding.endpoint_save_tip != nil)
	testing.expect_value(t, string(view.onboarding.endpoint_save_tip), "参数冲突，请重新检查端点后保存")
	for frame in cap.frames {
		method, _, _, ok := decode_request_envelope(frame)
		if ok do testing.expect(t, method != "hosts.put")
	}

	live_client_handle_intent(&c, {kind=.Endpoints_Move, from_index=1, to_index=0})
	testing.expect_value(t, c.endpoint_view.save_error, .None)
	testing.expect(t, live_client_snapshot(&c).onboarding.endpoint_save_tip == nil)
	live_client_handle_intent(&c, {kind=.Endpoints_Save})
	req = c.endpoint_view.save_request
	live_handle_response(&c, Response_Envelope{method="hosts.put_endpoints", request_id=req, ok=false, err_code="not_supported"})
	testing.expect_value(t, c.endpoint_view.save_error, .Unsupported)
	testing.expect_value(t, string(live_client_snapshot(&c).onboarding.endpoint_save_tip), "当前 Agent 不支持保存端点，请升级后重试")
	live_close_endpoints(&c)
	testing.expect_value(t, c.endpoint_view.save_error, .None)
}

@(test)
r5_endpoint_table_probe_projects_results_and_invalidates_on_edit :: proc(t: ^testing.T) {
	c := endpoint_view_two_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t, live_open_endpoints(&c))
	live_client_handle_intent(&c, {kind=.Endpoints_Move, from_index=0, to_index=1})
	live_client_handle_intent(&c, {kind=.Endpoints_Test})
	testing.expect(t, c.endpoint_view.table_probe)
	req := c.endpoint_view.request
	raw := endpoint_table_result_fixture("mac-1", c.endpoint_view.working_endpoints[:], true, true)
	live_handle_response(&c, Response_Envelope{method="hosts.check", request_id=req, ok=true, result_raw=raw})
	view := live_client_snapshot(&c)
	if len(view.onboarding.endpoints) == 2 {
		testing.expect_value(t, string(view.onboarding.endpoints[0].rtt), "3 ms")
		testing.expect_value(t, string(view.onboarding.endpoints[1].rtt), "4 ms")
		testing.expect(t, view.onboarding.endpoints[0].has_link)
		testing.expect(t, view.onboarding.endpoints[1].has_link)
	}

	live_client_handle_intent(&c, {kind=.Endpoints_Move, from_index=1, to_index=0})
	for present in c.endpoint_view.table_check_mask do testing.expect(t, !present)
	view = live_client_snapshot(&c)
	for row in view.onboarding.endpoints do testing.expect(t, row.rtt == nil)

	live_client_handle_intent(&c, {kind=.Endpoints_Test})
	req = c.endpoint_view.request
	raw = endpoint_table_result_fixture("mac-1", c.endpoint_view.working_endpoints[:], false, true)
	live_handle_response(&c, Response_Envelope{method="hosts.check", request_id=req, ok=true, result_raw=raw})
	view = live_client_snapshot(&c)
	for row in view.onboarding.endpoints do testing.expect(t, row.rtt == nil)

	live_client_handle_intent(&c, {kind=.Endpoints_Test})
	req = c.endpoint_view.request
	raw = endpoint_table_result_fixture("mac-1", c.endpoint_view.working_endpoints[:], true, false)
	live_handle_response(&c, Response_Envelope{method="hosts.check", request_id=req, ok=true, result_raw=raw})
	view = live_client_snapshot(&c)
	for row in view.onboarding.endpoints do testing.expect(t, row.rtt == nil)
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
r5_endpoint_edit_move_add_save_and_refresh :: proc(t: ^testing.T) {
	c := endpoint_view_two_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	testing.expect(t, live_open_endpoints(&c))
	testing.expect_value(t, len(c.endpoint_view.baseline_endpoints), 2)
	testing.expect_value(t, c.endpoint_view.baseline_endpoints[0].id, "lan")
	testing.expect(t, !c.endpoint_view.dirty)

	live_client_handle_intent(&c, {kind = .Endpoints_Move, from_index = 0, to_index = 1})
	testing.expect(t, c.endpoint_view.dirty)
	testing.expect_value(t, c.endpoint_view.working_endpoints[0].id, "tb")
	testing.expect_value(t, c.endpoint_view.working_endpoints[0].priority, u32(0))
	testing.expect_value(t, c.endpoint_view.working_endpoints[1].priority, u32(1))

	live_client_handle_intent(&c, {kind = .Endpoints_Add, text = "198.51.100.20", via_id = "via-1", bind_ip = "192.0.2.2"})
	testing.expect_value(t, len(c.endpoint_view.working_endpoints), 3)
	testing.expect_value(t, c.endpoint_view.working_endpoints[2].priority, u32(2))
	testing.expect(t, c.endpoint_view.working_endpoints[2].id != "tb" && c.endpoint_view.working_endpoints[2].id != "lan")
	testing.expect_value(t, c.endpoint_view.working_endpoints[2].addr, "198.51.100.20")

	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	testing.expect(t, c.endpoint_view.saving)
	testing.expect_value(t, len(cap.frames), 2)
	if len(cap.frames) != 2 do return
	method, delivery, params, ok := decode_request_envelope(cap.frames[1])
	testing.expect(t, ok)
	testing.expect_value(t, method, "hosts.put_endpoints")
	testing.expect_value(t, delivery, "at_least_once")
	baseline_count, baseline_ok := request_param_array_len(params, "expected_endpoints")
	testing.expect(t, baseline_ok && baseline_count == 2)
	old_first, old_first_ok := request_param_array_at(params, "expected_endpoints", 0)
	testing.expect(t, old_first_ok)
	old_id, old_id_ok := request_param_text(old_first, "id")
	testing.expect(t, old_id_ok && old_id == "lan")
	new_count, new_ok := request_param_array_len(params, "endpoints")
	testing.expect(t, new_ok && new_count == 3)
	new_first, new_first_ok := request_param_array_at(params, "endpoints", 0)
	testing.expect(t, new_first_ok)
	new_id, new_id_ok := request_param_text(new_first, "id")
	testing.expect(t, new_id_ok && new_id == "tb")

	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	testing.expect_value(t, len(cap.frames), 2)
	req := c.endpoint_view.save_request
	live_handle_response(&c, Response_Envelope{method = "hosts.put_endpoints", request_id = req, ok = false, err_code = "invalid_params"})
	testing.expect(t, !c.endpoint_view.saving)
	testing.expect(t, c.endpoint_view.dirty)
	testing.expect_value(t, c.endpoint_view.host_id, "mac-1")
	testing.expect_value(t, len(cap.frames), 2)

	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	testing.expect_value(t, len(cap.frames), 3)
	req = c.endpoint_view.save_request
	live_handle_response(&c, Response_Envelope{method = "hosts.put_endpoints", request_id = req, ok = true, result_raw = endpoint_put_result_for_candidates(c.endpoint_view.working_endpoints[:])})
	testing.expect(t, !c.endpoint_view.saving)
	testing.expect(t, !c.endpoint_view.dirty)
	testing.expect_value(t, len(c.endpoint_view.baseline_endpoints), 3)
	testing.expect_value(t, len(c.endpoint_view.working_endpoints), 3)
	testing.expect_value(t, c.endpoint_view.baseline_endpoints[0].id, "tb")
	testing.expect_value(t, c.endpoint_view.working_endpoints[2].addr, "198.51.100.20")
	for frame in cap.frames {
		m, _, _, decoded := decode_request_envelope(frame)
		if decoded do testing.expect(t, m != "hosts.put")
	}
}

@(test)
r5_endpoint_edit_state_probe_uses_working_list_and_blocks_save :: proc(t: ^testing.T) {
	c := endpoint_view_two_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t, live_open_endpoints(&c))
	live_client_handle_intent(&c, {kind = .Endpoints_Move, from_index = 0, to_index = 1})
	live_client_handle_intent(&c, {kind = .Endpoints_Test})
	testing.expect_value(t, len(cap.frames), 2)
	if len(cap.frames) != 2 do return
	method, _, params, ok := decode_request_envelope(cap.frames[1])
	testing.expect(t, ok)
	testing.expect_value(t, method, "hosts.check")
	count, count_ok := request_param_array_len(params, "candidate_endpoints")
	testing.expect(t, count_ok && count == 2)
	first, first_ok := request_param_array_at(params, "candidate_endpoints", 0)
	testing.expect(t, first_ok)
	id, id_ok := request_param_text(first, "id")
	testing.expect(t, id_ok && id == "tb")
	testing.expect(t, c.endpoint_view.checking)
	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	testing.expect_value(t, len(cap.frames), 2)
	live_handle_response(&c, Response_Envelope{method = "hosts.check", request_id = c.endpoint_view.request, ok = false, err_code = "internal"})
	testing.expect(t, !c.endpoint_view.checking)
	testing.expect(t, c.endpoint_view.dirty)

	live_client_handle_intent(&c, {kind = .Endpoints_Test, text = "198.51.100.20", via_id = "via-1", bind_ip = "192.0.2.2"})
	testing.expect_value(t, len(cap.frames), 3)
	if len(cap.frames) != 3 do return
	method, _, params, ok = decode_request_envelope(cap.frames[2])
	testing.expect(t, ok && method == "hosts.check")
	count, count_ok = request_param_array_len(params, "candidate_endpoints")
	testing.expect(t, count_ok && count == 3)
	last, last_ok := request_param_array_at(params, "candidate_endpoints", 2)
	testing.expect(t, last_ok)
	addr, addr_ok := request_param_text(last, "addr")
	testing.expect(t, addr_ok && addr == "198.51.100.20")
}

@(test)
r5_endpoint_projection_attaches_runtime_only_to_exact_working_endpoint :: proc(t: ^testing.T) {
	c := endpoint_view_two_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	c.hosts[0].endpoints[1].has_runtime_kind = true
	c.hosts[0].endpoints[1].runtime_kind = .Wifi
	c.hosts[0].endpoints[1].has_rtt_ms = true
	c.hosts[0].endpoints[1].rtt_ms = 7
	c.hosts[0].endpoints[1].has_role = true
	c.hosts[0].endpoints[1].role = .Active
	testing.expect(t, live_open_endpoints(&c))
	view := live_client_snapshot(&c)
	testing.expect(t, view.onboarding.endpoint_editable)
	testing.expect_value(t, len(view.onboarding.endpoints), 2)
	if len(view.onboarding.endpoints) != 2 do return
	testing.expect(t, view.onboarding.endpoints[0].rtt != nil)
	testing.expect_value(t, string(view.onboarding.endpoints[0].rtt), "7 ms")
	delete(c.endpoint_view.working_endpoints[0].addr)
	c.endpoint_view.working_endpoints[0].addr = clone_str("198.51.100.30:7443")
	c.endpoint_view.dirty = true
	view = live_client_snapshot(&c)
	if len(view.onboarding.endpoints) != 2 do return
	testing.expect(t, view.onboarding.endpoints[0].rtt == nil)
	testing.expect(t, !view.onboarding.endpoints[0].has_link)
	testing.expect_value(t, view.onboarding.endpoints[0].role, ui.Endpoint_Role_View.None)
}

@(test)
r5_endpoint_save_failure_closes_when_host_identity_disappears :: proc(t: ^testing.T) {
	c := endpoint_view_test_client()
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t, live_open_endpoints(&c))
	live_client_handle_intent(&c, {kind = .Endpoints_Save})
	req := c.endpoint_view.save_request
	delete(c.hosts[0].pinned_spki_sha256)
	c.hosts[0].pinned_spki_sha256 = clone_str(BOOTSTRAP_OTHER_PIN)
	live_handle_response(&c, Response_Envelope{method = "hosts.put_endpoints", request_id = req, ok = false, err_code = "invalid_params"})
	testing.expect_value(t, len(c.endpoint_view.host_id), 0)
	testing.expect_value(t, len(c.endpoint_view.baseline_endpoints), 0)
	testing.expect_value(t, len(c.endpoint_view.working_endpoints), 0)
	testing.expect(t, !c.endpoint_view.saving)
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
