// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

Endpoint_Candidate :: struct {
	id, addr, via_host, bind_local_ip: string,
	priority:                        u32,
	kind:                            Link_Kind,
}

Candidate_Check :: struct {
	reachable, has_kind: bool,
	kind:              Link_Kind,
	rtt_ms:            u32,
}

Put_Endpoints_Result :: struct {
	host: Host_Summary,
}

endpoint_candidate_from_summary :: proc(ep: Endpoint_Summary) -> Endpoint_Candidate {
	return {
		id = ep.id,
		addr = ep.addr,
		via_host = ep.via_host,
		bind_local_ip = ep.bind_local_ip,
		priority = ep.priority,
		kind = ep.kind_hint,
	}
}

candidate_link_kind_text :: proc(kind: Link_Kind) -> string {
	switch kind {
	case .Usb4_Tb: return "usb4_tb"
	case .Wired:   return "wired"
	case .Wifi:    return "wifi"
	case .Other, .Unknown: return "other"
	}
	return "other"
}

write_endpoint_candidate :: proc(w: ^Cbor_Writer, ep: Endpoint_Candidate) {
	count := 4
	if len(ep.via_host) > 0 do count += 1
	if len(ep.bind_local_ip) > 0 do count += 1
	cbor_write_map(w, count)
	cbor_write_text(w, "id")
	cbor_write_text(w, ep.id)
	cbor_write_text(w, "addr")
	cbor_write_text(w, ep.addr)
	cbor_write_text(w, "priority")
	cbor_write_uint(w, u64(ep.priority))
	cbor_write_text(w, "kind_hint")
	cbor_write_text(w, candidate_link_kind_text(ep.kind))
	if len(ep.via_host) > 0 {
		cbor_write_text(w, "via_host")
		cbor_write_text(w, ep.via_host)
	}
	if len(ep.bind_local_ip) > 0 {
		cbor_write_text(w, "bind_local_ip")
		cbor_write_text(w, ep.bind_local_ip)
	}
}

encode_put_endpoints_frame :: proc(
	req_id: [16]u8,
	host_id, expected_spki_sha256: string,
	expected_endpoints, endpoints: []Endpoint_Candidate,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	if !candidate_text_bounded(host_id, 128) || !valid_spki_pin(expected_spki_sha256) {
		return nil, false
	}
	if len(expected_endpoints) > 32 || len(endpoints) < 1 || len(endpoints) > 32 {
		return nil, false
	}
	for ep in expected_endpoints {
		if !valid_put_endpoint_candidate(ep) do return nil, false
	}
	for ep in endpoints {
		if !valid_put_endpoint_candidate(ep) do return nil, false
	}

	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 4)
	cbor_write_text(&p, "id")
	cbor_write_text(&p, host_id)
	cbor_write_text(&p, "expected_spki_sha256")
	cbor_write_text(&p, expected_spki_sha256)
	cbor_write_text(&p, "expected_endpoints")
	cbor_write_array(&p, len(expected_endpoints))
	for ep in expected_endpoints {
		write_endpoint_candidate(&p, ep)
	}
	cbor_write_text(&p, "endpoints")
	cbor_write_array(&p, len(endpoints))
	for ep in endpoints {
		write_endpoint_candidate(&p, ep)
	}
	return encode_local_request_frame(
		req_id,
		"at_least_once",
		"hosts.put_endpoints",
		p.buf[:],
		allocator,
	)
}

valid_put_endpoint_candidate :: proc(ep: Endpoint_Candidate) -> bool {
	if !candidate_text_bounded(ep.id, 128) || !candidate_text_bounded(ep.addr, 255) {
		return false
	}
	if len(ep.via_host) > 0 && !candidate_text_bounded(ep.via_host, 128) do return false
	if len(ep.bind_local_ip) > 0 && !candidate_text_bounded(ep.bind_local_ip, 128) do return false
	return ep.kind != .Unknown
}

encode_candidate_check_frame :: proc(
	req_id: [16]u8,
	host_id: string,
	endpoints: []Endpoint_Candidate,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	if len(host_id) == 0 || len(endpoints) < 1 || len(endpoints) > 32 {
		return nil, false
	}
	for ep in endpoints {
		if ep.kind == .Unknown do return nil, false
	}
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 2)
	cbor_write_text(&p, "host_id")
	cbor_write_text(&p, host_id)
	cbor_write_text(&p, "candidate_endpoints")
	cbor_write_array(&p, len(endpoints))
	for ep in endpoints {
		write_endpoint_candidate(&p, ep)
	}
	return encode_local_request_frame(req_id, "at_least_once", "hosts.check", p.buf[:], allocator)
}

candidate_text_bounded :: proc(s: string, max_len: int) -> bool {
	if len(s) == 0 || len(s) > max_len do return false
	for ch in s {
		if ch < 0x20 || ch == 0x7f do return false
	}
	return true
}


decode_put_endpoints_result :: proc(
	raw: []u8,
	expected_host_id, expected_spki_sha256: string,
	expected_endpoints: []Endpoint_Candidate,
) -> (out: Put_Endpoints_Result, ok: bool) {
	if !candidate_text_bounded(expected_host_id, 128) || !valid_spki_pin(expected_spki_sha256) {
		return
	}
	if len(expected_endpoints) < 1 || len(expected_endpoints) > 32 do return
	defer if !ok do host_summary_destroy(&out.host)
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_host, have_checks: bool
	check_ids: [32]string
	check_count := 0
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "host":
			if have_host do return
			have_host = true
			host_raw, host_ok := cbor_read_raw_slice(&r)
			if !host_ok do return
			host_reader := cbor_reader_init(host_raw)
			host, decoded_host_ok := decode_host_summary(&host_reader)
			if !decoded_host_ok do return
			out.host = host
			if host_reader.pos != len(host_reader.data) do return
		case "checks":
			if have_checks do return
			have_checks = true
			count, checks_ok := cbor_read_array_len(&r)
			if !checks_ok || count != len(expected_endpoints) do return
			for _ in 0..<count {
				item, item_ok := cbor_read_raw_slice(&r)
				if !item_ok do return
				id, id_ok := put_endpoint_check_id(item)
				if !id_ok do return
				check_ids[check_count] = id
				check_count += 1
			}
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !have_host || !have_checks do return
	if out.host.id != expected_host_id || out.host.pinned_spki_sha256 != expected_spki_sha256 {
		return
	}
	if !out.host.enabled || len(out.host.endpoints) != len(expected_endpoints) do return
	for expected in expected_endpoints {
		matches := 0
		for ep in out.host.endpoints {
			if ep.id == expected.id && ep.priority == expected.priority do matches += 1
		}
		if matches != 1 do return
		check_matches := 0
		for id in check_ids[:check_count] {
			if id == expected.id do check_matches += 1
		}
		if check_matches != 1 do return
	}
	ok = true
	return
}

put_endpoint_check_id :: proc(raw: []u8) -> (id: string, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_id, have_addr, have_status: bool
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "endpoint_id":
			if have_id do return
			v, vok := cbor_read_text(&r)
			if !vok || !candidate_text_bounded(v, 128) do return
			id = v
			have_id = true
		case "addr":
			if have_addr do return
			v, vok := cbor_read_text(&r)
			if !vok || !candidate_text_bounded(v, 255) do return
			have_addr = true
		case "status":
			if have_status do return
			v, vok := cbor_read_text(&r)
			if !vok || !candidate_text_bounded(v, 64) do return
			have_status = true
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	ok = r.pos == len(r.data) && have_id && have_addr && have_status
	return
}

scan_candidate_endpoint :: proc(raw: []u8, expected_id, expected_via: string) -> (id_matches, matched: bool, check: Candidate_Check, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	id, status, via: string
	has_id, has_status, has_via, has_rtt_field, has_runtime_field: bool
	rtt_value: u64
	runtime_kind: Link_Kind = .Unknown
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "endpoint_id":
			if has_id do return
			v, vok := cbor_read_text(&r); if !vok || !candidate_text_bounded(v, 128) do return
			id = v; has_id = true
		case "status":
			if has_status do return
			v, vok := cbor_read_text(&r); if !vok || !candidate_text_bounded(v, 64) do return
			status = v; has_status = true
		case "via_host":
			if has_via do return
			v, vok := cbor_read_text(&r); if !vok || !candidate_text_bounded(v, 128) do return
			via = v; has_via = true
		case "rtt_ms":
			if has_rtt_field do return
			v, vok := cbor_read_uint(&r); if !vok || v > u64(max(u32)) do return
			rtt_value = v; has_rtt_field = true
		case "runtime_kind":
			if has_runtime_field do return
			v, vok := cbor_read_text(&r); if !vok || len(v) > 32 do return
			runtime_kind = parse_link_kind(v); has_runtime_field = true
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !has_id || !has_status do return
	if id != expected_id {
		ok = true
		return
	}
	id_matches = true
	if via != expected_via {
		ok = true
		return
	}
	matched = true
	if status == "reachable" {
		if !has_rtt_field do return
		check.reachable = true
		check.rtt_ms = u32(rtt_value)
		if has_runtime_field && runtime_kind != .Unknown {
			check.has_kind = true
			check.kind = runtime_kind
		}
	}
	ok = true
	return
}

scan_candidate_host_result :: proc(raw: []u8, host_id, endpoint_id, via_host: string) -> (check: Candidate_Check, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	seen_host, seen_endpoints: bool
	host_matches := false
	id_matches := 0
	matches := 0
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "host_id":
			if seen_host do return
			v, vok := cbor_read_text(&r); if !vok || !candidate_text_bounded(v, 128) do return
			seen_host = true
			host_matches = v == host_id
		case "endpoints":
			if seen_endpoints do return
			seen_endpoints = true
			count, aok := cbor_read_array_len(&r); if !aok || count < 1 || count > 32 do return
			for _ in 0..<count {
				item, iok := cbor_read_raw_slice(&r); if !iok do return
				ep_id_matches, matched, ep_check, ep_ok := scan_candidate_endpoint(item, endpoint_id, via_host)
				if !ep_ok do return
				if ep_id_matches do id_matches += 1
				if matched {
					matches += 1
					check = ep_check
				}
			}
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !seen_host || !seen_endpoints || !host_matches || id_matches != 1 || matches != 1 do return
	return check, true
}

decode_candidate_result :: proc(raw: []u8, host_id, endpoint_id, via_host: string) -> (out: Candidate_Check, ok: bool) {
	if !candidate_text_bounded(host_id, 128) || !candidate_text_bounded(endpoint_id, 128) do return
	if len(via_host) > 0 && !candidate_text_bounded(via_host, 128) do return
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_marker, marker, have_results: bool
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "candidate_checked":
			if have_marker do return
			v, vok := cbor_read_bool(&r); if !vok do return
			have_marker = true
			marker = v
		case "results":
			if have_results do return
			have_results = true
			count, aok := cbor_read_array_len(&r); if !aok || count != 1 do return
			item, iok := cbor_read_raw_slice(&r); if !iok do return
			result_check, result_ok := scan_candidate_host_result(item, host_id, endpoint_id, via_host)
			if !result_ok do return
			out = result_check
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !have_marker || !marker || !have_results do return
	return out, true
}

decode_candidate_table_result :: proc(
	raw: []u8,
	host_id: string,
	endpoints: []Endpoint_Candidate,
) -> (checks: [32]Candidate_Check, mask: [32]bool, ok: bool) {
	if !candidate_text_bounded(host_id, 128) || len(endpoints) < 1 || len(endpoints) > 32 do return
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_marker, have_results: bool
	host_raw: []u8
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "candidate_checked":
			if have_marker do return
			marker, marker_ok := cbor_read_bool(&r)
			if !marker_ok || !marker do return
			have_marker = true
		case "results":
			if have_results do return
			have_results = true
			count, results_ok := cbor_read_array_len(&r)
			if !results_ok || count != 1 do return
			item, item_ok := cbor_read_raw_slice(&r)
			if !item_ok do return
			host_raw = item
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !have_marker || !have_results do return
	for ep, i in endpoints {
		check, check_ok := scan_candidate_host_result(host_raw, host_id, ep.id, ep.via_host)
		if !check_ok do return
		checks[i] = check
		mask[i] = true
	}
	ok = true
	return
}
