// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:testing"

candidate_result_fixture :: proc(
	include_marker: bool,
	result_host_id, result_endpoint_id, result_via, status: string,
	include_rtt: bool,
	rtt: u64,
	include_kind: bool,
	kind: string,
) -> []u8 {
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
	cbor_write_text(&w, result_host_id)
	cbor_write_text(&w, "endpoints")
	cbor_write_array(&w, 1)
	endpoint_fields := 3
	if len(result_via) > 0 do endpoint_fields += 1
	if include_rtt do endpoint_fields += 1
	if include_kind do endpoint_fields += 1
	cbor_write_map(&w, endpoint_fields)
	cbor_write_text(&w, "endpoint_id")
	cbor_write_text(&w, result_endpoint_id)
	cbor_write_text(&w, "addr")
	cbor_write_text(&w, "192.0.2.10:7443")
	cbor_write_text(&w, "status")
	cbor_write_text(&w, status)
	if len(result_via) > 0 {
		cbor_write_text(&w, "via_host")
		cbor_write_text(&w, result_via)
	}
	if include_rtt {
		cbor_write_text(&w, "rtt_ms")
		cbor_write_uint(&w, rtt)
	}
	if include_kind {
		cbor_write_text(&w, "runtime_kind")
		cbor_write_text(&w, kind)
	}
	return w.buf[:]
}

first_encoded_candidate :: proc(params: []u8) -> ([]u8, bool) {
	raw, ok := request_param_raw(params, "candidate_endpoints")
	if !ok do return nil, false
	r := cbor_reader_init(raw)
	count, aok := cbor_read_array_len(&r)
	if !aok || count != 1 do return nil, false
	return cbor_read_raw_slice(&r)
}

request_param_array_len :: proc(params: []u8, want: string) -> (int, bool) {
	raw, ok := request_param_raw(params, want)
	if !ok do return 0, false
	r := cbor_reader_init(raw)
	return cbor_read_array_len(&r)
}

request_param_array_at :: proc(params: []u8, want: string, index: int) -> ([]u8, bool) {
	raw, ok := request_param_raw(params, want)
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

put_result_fixture :: proc(host_id, pin: string, include_checks := true) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2 if include_checks else 1)
	cbor_write_text(&w, "host")
	cbor_write_map(&w, 7)
	cbor_write_text(&w, "id"); cbor_write_text(&w, host_id)
	cbor_write_text(&w, "label"); cbor_write_text(&w, "Mac mini")
	cbor_write_text(&w, "pinned_spki_sha256"); cbor_write_text(&w, pin)
	cbor_write_text(&w, "os"); cbor_write_text(&w, "macos")
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, true)
	cbor_write_text(&w, "state"); cbor_write_text(&w, "active")
	cbor_write_text(&w, "endpoints"); cbor_write_array(&w, 2)
	cbor_write_map(&w, 5)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "lan")
	cbor_write_text(&w, "priority"); cbor_write_uint(&w, 0)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.0.2.10:7443")
	cbor_write_text(&w, "kind_hint"); cbor_write_text(&w, "wired")
	cbor_write_text(&w, "bind_local_ip"); cbor_write_text(&w, "192.0.2.2")
	cbor_write_map(&w, 5)
	cbor_write_text(&w, "id"); cbor_write_text(&w, "tb")
	cbor_write_text(&w, "priority"); cbor_write_uint(&w, 1)
	cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.0.2.11:7443")
	cbor_write_text(&w, "kind_hint"); cbor_write_text(&w, "wifi")
	cbor_write_text(&w, "via_host"); cbor_write_text(&w, "via-1")
	if include_checks {
		cbor_write_text(&w, "checks"); cbor_write_array(&w, 2)
		cbor_write_map(&w, 3)
		cbor_write_text(&w, "endpoint_id"); cbor_write_text(&w, "lan")
		cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.0.2.10:7443")
		cbor_write_text(&w, "status"); cbor_write_text(&w, "reachable")
		cbor_write_map(&w, 3)
		cbor_write_text(&w, "endpoint_id"); cbor_write_text(&w, "tb")
		cbor_write_text(&w, "addr"); cbor_write_text(&w, "192.0.2.11:7443")
		cbor_write_text(&w, "status"); cbor_write_text(&w, "timeout")
	}
	return w.buf[:]
}

@(test)
r5_endpoint_candidate_check_request_codec :: proc(t: ^testing.T) {
	endpoints := [?]Endpoint_Candidate{{
		id = "tb",
		addr = "192.0.2.10:7443",
		via_host = "mac-mini",
		bind_local_ip = "192.0.2.2",
		priority = 10,
		kind = .Usb4_Tb,
	}}
	req := gen_request_id()
	frame, ok := encode_candidate_check_frame(req, "mac-1", endpoints[:], context.temp_allocator)
	testing.expect(t, ok)
	testing.expect(t, validate_cbor_frame_payload(frame[4:]))
	method, delivery, params, decoded := decode_request_envelope(frame)
	testing.expect(t, decoded)
	testing.expect_value(t, method, "hosts.check")
	testing.expect_value(t, delivery, "at_least_once")
	host_id, host_ok := request_param_text(params, "host_id")
	testing.expect(t, host_ok && host_id == "mac-1")
	candidate, candidate_ok := first_encoded_candidate(params)
	testing.expect(t, candidate_ok)
	id, id_ok := request_param_text(candidate, "id")
	testing.expect(t, id_ok && id == "tb")
	addr, addr_ok := request_param_text(candidate, "addr")
	testing.expect(t, addr_ok && addr == "192.0.2.10:7443")
	via, via_ok := request_param_text(candidate, "via_host")
	testing.expect(t, via_ok && via == "mac-mini")
	bind, bind_ok := request_param_text(candidate, "bind_local_ip")
	testing.expect(t, bind_ok && bind == "192.0.2.2")
	kind_text, kind_ok := request_param_text(candidate, "kind_hint")
	testing.expect(t, kind_ok && kind_text == "usb4_tb")
	priority, priority_ok := request_param_uint(candidate, "priority")
	testing.expect(t, priority_ok && priority == 10)

	empty_host_frame, empty_host_ok := encode_candidate_check_frame(req, "", endpoints[:], context.temp_allocator)
	testing.expect(t, !empty_host_ok && len(empty_host_frame) == 0)
	too_many := make([]Endpoint_Candidate, 33, context.temp_allocator)
	too_many_frame, too_many_ok := encode_candidate_check_frame(req, "mac-1", too_many, context.temp_allocator)
	testing.expect(t, !too_many_ok && len(too_many_frame) == 0)
}

@(test)
r5_endpoint_put_endpoints_request_codec :: proc(t: ^testing.T) {
	pin := BOOTSTRAP_TEST_PIN
	baseline := [?]Endpoint_Candidate{
		{id = "lan", addr = "192.0.2.10:7443", bind_local_ip = "192.0.2.2", priority = 0, kind = .Wired},
		{id = "tb", addr = "192.0.2.11:7443", via_host = "via-1", priority = 1, kind = .Wifi},
	}
	replacement := [?]Endpoint_Candidate{
		{id = "tb", addr = "192.0.2.11:7443", via_host = "via-1", priority = 0, kind = .Wifi},
		{id = "lan", addr = "192.0.2.10:7443", bind_local_ip = "192.0.2.2", priority = 1, kind = .Wired},
	}
	req := gen_request_id()
	frame, ok := encode_put_endpoints_frame(req, "mac-1", pin, baseline[:], replacement[:], context.temp_allocator)
	testing.expect(t, ok)
	testing.expect(t, validate_cbor_frame_payload(frame[4:]))
	method, delivery, params, decoded := decode_request_envelope(frame)
	testing.expect(t, decoded)
	testing.expect_value(t, method, "hosts.put_endpoints")
	testing.expect_value(t, delivery, "at_least_once")
	host_id, host_ok := request_param_text(params, "id")
	testing.expect(t, host_ok && host_id == "mac-1")
	got_pin, pin_ok := request_param_text(params, "expected_spki_sha256")
	testing.expect(t, pin_ok && got_pin == pin)
	baseline_count, baseline_ok := request_param_array_len(params, "expected_endpoints")
	testing.expect(t, baseline_ok && baseline_count == 2)
	new_count, new_ok := request_param_array_len(params, "endpoints")
	testing.expect(t, new_ok && new_count == 2)
	old_first, old_first_ok := request_param_array_at(params, "expected_endpoints", 0)
	testing.expect(t, old_first_ok)
	old_id, old_id_ok := request_param_text(old_first, "id")
	testing.expect(t, old_id_ok && old_id == "lan")
	new_first, new_first_ok := request_param_array_at(params, "endpoints", 0)
	testing.expect(t, new_first_ok)
	new_id, new_id_ok := request_param_text(new_first, "id")
	testing.expect(t, new_id_ok && new_id == "tb")
	new_priority, new_priority_ok := request_param_uint(new_first, "priority")
	testing.expect(t, new_priority_ok && new_priority == 0)

	empty_baseline := [?]Endpoint_Candidate{}
	_, empty_baseline_ok := encode_put_endpoints_frame(req, "mac-1", pin, empty_baseline[:], replacement[:1], context.temp_allocator)
	testing.expect(t, empty_baseline_ok)
	_, empty_new_ok := encode_put_endpoints_frame(req, "mac-1", pin, baseline[:], nil, context.temp_allocator)
	testing.expect(t, !empty_new_ok)
	_, upper_pin_ok := encode_put_endpoints_frame(req, "mac-1", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", baseline[:], replacement[:], context.temp_allocator)
	testing.expect(t, !upper_pin_ok)
	too_many := make([]Endpoint_Candidate, 33, context.temp_allocator)
	_, too_many_ok := encode_put_endpoints_frame(req, "mac-1", pin, too_many, replacement[:], context.temp_allocator)
	testing.expect(t, !too_many_ok)
	unknown_kind := replacement
	unknown_kind[0].kind = .Unknown
	_, unknown_kind_ok := encode_put_endpoints_frame(req, "mac-1", pin, baseline[:], unknown_kind[:], context.temp_allocator)
	testing.expect(t, !unknown_kind_ok)
}

@(test)
r5_endpoint_put_endpoints_result_strict_validation :: proc(t: ^testing.T) {
	pin := BOOTSTRAP_TEST_PIN
	expected := [?]Endpoint_Candidate{
		{id = "lan", addr = "192.0.2.10:7443", bind_local_ip = "192.0.2.2", priority = 0, kind = .Wired},
		{id = "tb", addr = "192.0.2.11:7443", via_host = "via-1", priority = 1, kind = .Wifi},
	}
	result, ok := decode_put_endpoints_result(put_result_fixture("mac-1", pin), "mac-1", pin, expected[:])
	testing.expect(t, ok)
	if ok {
		defer host_summary_destroy(&result.host)
		testing.expect_value(t, result.host.id, "mac-1")
		testing.expect_value(t, len(result.host.endpoints), 2)
	}
	_, wrong_host_ok := decode_put_endpoints_result(put_result_fixture("mac-2", pin), "mac-1", pin, expected[:])
	testing.expect(t, !wrong_host_ok)
	_, wrong_pin_ok := decode_put_endpoints_result(put_result_fixture("mac-1", BOOTSTRAP_OTHER_PIN), "mac-1", pin, expected[:])
	testing.expect(t, !wrong_pin_ok)
	_, missing_checks_ok := decode_put_endpoints_result(put_result_fixture("mac-1", pin, false), "mac-1", pin, expected[:])
	testing.expect(t, !missing_checks_ok)
	_, wrong_count_ok := decode_put_endpoints_result(put_result_fixture("mac-1", pin), "mac-1", pin, expected[:1])
	testing.expect(t, !wrong_count_ok)
}

@(test)
r5_endpoint_candidate_result_strict_matching :: proc(t: ^testing.T) {
	raw := candidate_result_fixture(true, "mac-1", "tb", "mac-mini", "reachable", true, 0, true, "wired")
	check, ok := decode_candidate_result(raw, "mac-1", "tb", "mac-mini")
	testing.expect(t, ok)
	testing.expect(t, check.reachable)
	testing.expect_value(t, check.rtt_ms, u32(0))
	testing.expect(t, check.has_kind)
	testing.expect_value(t, check.kind, Link_Kind.Wired)

	missing_marker := candidate_result_fixture(false, "mac-1", "tb", "mac-mini", "reachable", true, 0, true, "wired")
	_, marker_ok := decode_candidate_result(missing_marker, "mac-1", "tb", "mac-mini")
	testing.expect(t, !marker_ok)

	wrong_via := candidate_result_fixture(true, "mac-1", "tb", "other-host", "reachable", true, 0, true, "wired")
	_, via_ok := decode_candidate_result(wrong_via, "mac-1", "tb", "mac-mini")
	testing.expect(t, !via_ok)

	wrong_id := candidate_result_fixture(true, "mac-1", "lan", "mac-mini", "reachable", true, 0, true, "wired")
	_, id_ok := decode_candidate_result(wrong_id, "mac-1", "tb", "mac-mini")
	testing.expect(t, !id_ok)

	failed := candidate_result_fixture(true, "mac-1", "tb", "mac-mini", "timeout", true, 12, true, "wired")
	failed_check, failed_ok := decode_candidate_result(failed, "mac-1", "tb", "mac-mini")
	testing.expect(t, failed_ok)
	testing.expect(t, !failed_check.reachable)
	testing.expect(t, !failed_check.has_kind)
	testing.expect_value(t, failed_check.rtt_ms, u32(0))
}
