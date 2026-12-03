// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import ui "../ui"

Endpoint_View_Session :: struct {
	host_id, host_pin: string,
	request: [16]u8,
	checking: bool,
	probe_id, addr, via, bind: string,
	result: Candidate_Check,
	onsite_request: [16]u8,
	onsite_checking: bool,
	onsite_rows: [16]string,
	onsite_count: int,
}

clear_endpoint_probe :: proc(e: ^Endpoint_View_Session) {
	delete(e.probe_id)
	delete(e.addr)
	delete(e.via)
	delete(e.bind)
	e.request = {}
	e.checking = false
	e.probe_id = ""
	e.addr = ""
	e.via = ""
	e.bind = ""
	e.result = {}
}

clear_onsite :: proc(e: ^Endpoint_View_Session) {
	for i in 0..<e.onsite_count do delete(e.onsite_rows[i])
	e.onsite_rows = {}
	e.onsite_count = 0
	e.onsite_request = {}
	e.onsite_checking = false
}

live_close_endpoints :: proc(c: ^Live_Client) {
	e := &c.endpoint_view
	clear_endpoint_probe(e)
	clear_onsite(e)
	delete(e.host_id)
	delete(e.host_pin)
	e^ = {}
}

live_invalidate_endpoint_evidence :: proc(c: ^Live_Client) {
	e := &c.endpoint_view
	clear_endpoint_probe(e)
	clear_onsite(e)
	c.dirty = true
}

live_bind_endpoint_host :: proc(c: ^Live_Client, h: ^Host_Summary) -> bool {
	if h == nil || !h.enabled || !valid_spki_pin(h.pinned_spki_sha256) do return false
	live_close_endpoints(c)
	c.endpoint_view.host_id = clone_str(h.id)
	c.endpoint_view.host_pin = clone_str(h.pinned_spki_sha256)
	c.dirty = true
	live_request_onsite(c)
	return true
}

live_open_endpoints :: proc(c: ^Live_Client, host_index := -1) -> bool {
	if !c.initialized || !c.connected || live_bootstrap_in_flight(c) do return false
	h: ^Host_Summary
	if host_index < 0 {
		h = find_selected_remote_host(c)
	} else {
		idx := host_index-1
		if idx < 0 || idx >= len(c.hosts) do return false
		h = &c.hosts[idx]
	}
	return live_bind_endpoint_host(c,h)
}

live_open_bootstrapped_endpoints :: proc(c: ^Live_Client) -> bool {
	b := &c.bootstrap
	if !c.initialized || !c.connected do return false
	if b.endpoint_handoff_done || b.phase != .Complete || b.dry_run || b.cancel_requested do return false
	if len(b.host_id) == 0 || len(b.host_pin) == 0 || !valid_spki_pin(b.host_pin) do return false
	h := find_host_summary(c,b.host_id)
	if h == nil || h.pinned_spki_sha256 != b.host_pin do return false
	if !live_bind_endpoint_host(c,h) do return false
	b.endpoint_handoff_done = true
	return true
}

live_endpoint_host :: proc(c: ^Live_Client) -> ^Host_Summary {
	e := &c.endpoint_view
	if !c.connected || len(e.host_id) == 0 || !valid_spki_pin(e.host_pin) do return nil
	h := find_host_summary(c,e.host_id)
	if h == nil || !h.enabled || h.pinned_spki_sha256 != e.host_pin do return nil
	return h
}

endpoint_intent_text :: proc(s: cstring) -> string {
	if s == nil do return ""
	return string(s)
}

endpoint_bind_known :: proc(h: ^Host_Summary, bind: string) -> bool {
	for ep in h.endpoints {
		if ep.bind_local_ip == bind do return true
	}
	return false
}

endpoint_draft_identity :: proc(h: ^Host_Summary) -> (id: string, priority: u32, ok: bool) {
	for i in 0..=32 {
		candidate_id := fmt.tprintf("ws-ui-draft-%d",i)
		used := false
		for ep in h.endpoints {
			if ep.id == candidate_id || ep.priority == u32(i) {
				used = true
				break
			}
		}
		if !used do return candidate_id,u32(i),true
	}
	return "",0,false
}

live_request_onsite :: proc(c: ^Live_Client) {
	if live_bootstrap_in_flight(c) do return
	h := live_endpoint_host(c)
	if h == nil do return
	e := &c.endpoint_view
	if e.onsite_checking do return
	clear_onsite(e)
	req := gen_request_id()
	frame,ok := encode_host_privacy_status_frame(req,h.id,context.temp_allocator)
	if !ok do return
	e.onsite_request = req
	e.onsite_checking = true
	c.dirty = true
	live_send_frame(c,frame,ok)
}

decode_onsite_pending :: proc(raw: []u8, host_id: string) -> (items: [16]string, count: int, ok: bool) {
	if len(host_id) == 0 do return
	r := cbor_reader_init(raw)
	n,map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	seen_host,seen_items,host_matches: bool
	for _ in 0..<n {
		key,key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "host_id":
			if seen_host do return
			v,vok := cbor_read_text(&r); if !vok do return
			seen_host = true
			host_matches = v == host_id
		case "onsite_checklist":
			if seen_items do return
			seen_items = true
			alen,aok := cbor_read_array_len(&r); if !aok || alen > 16 do return
			for _ in 0..<alen {
				v,vok := cbor_read_text(&r); if !vok || !valid_bounded_text(v,1024) do return
				items[count] = v
				count += 1
			}
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	if r.pos != len(r.data) || !seen_host || !host_matches || !seen_items do return
	ok = true
	return
}

live_endpoint_onsite_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	e := &c.endpoint_view
	if resp.method != "host.privacy_status" || !e.onsite_checking || e.onsite_request != resp.request_id do return false
	clear_onsite(e)
	if resp.ok && live_endpoint_host(c) != nil {
		items,count,ok := decode_onsite_pending(resp.result_raw,e.host_id)
		if ok {
			for i in 0..<count {
				e.onsite_rows[i] = clone_str(items[i])
			}
			e.onsite_count = count
		}
	}
	c.dirty = true
	return true
}

live_reconcile_endpoint_view :: proc(c: ^Live_Client) {
	if len(c.endpoint_view.host_id) == 0 do return
	if live_endpoint_host(c) == nil do live_close_endpoints(c)
}

live_endpoint_test :: proc(c: ^Live_Client, intent: ui.Intent) {
	if !c.connected || live_bootstrap_in_flight(c) do return
	h := live_endpoint_host(c)
	if h == nil do return
	e := &c.endpoint_view
	if e.checking do return

	addr := endpoint_intent_text(intent.text)
	if intent.text == nil {
		clear_endpoint_probe(e)
		e.request = gen_request_id()
		e.checking = true
		frame,ok := encode_hosts_check_frame(e.request,h.id,context.temp_allocator)
		if !ok do clear_endpoint_probe(e)
		live_send_frame(c,frame,ok)
		c.dirty = true
		return
	}

	via := endpoint_intent_text(intent.via_id)
	bind := endpoint_intent_text(intent.bind_ip)
	valid := valid_bounded_text(addr,255,true) && len(h.endpoints) < 32
	if valid && len(via) > 0 {
		via_host := find_host_summary(c,via)
		valid = via_host != nil && via_host.id != h.id
	}
	if valid && len(bind) > 0 do valid = endpoint_bind_known(h,bind)
	if !valid {
		clear_endpoint_probe(e)
		c.dirty = true
		return
	}

	draft_id,draft_priority,id_ok := endpoint_draft_identity(h)
	if !id_ok {
		clear_endpoint_probe(e)
		c.dirty = true
		return
	}
	specs := make([]Endpoint_Candidate,len(h.endpoints)+1,context.temp_allocator)
	for ep,i in h.endpoints {
		specs[i] = endpoint_candidate_from_summary(ep)
	}
	specs[len(h.endpoints)] = Endpoint_Candidate{
		id = draft_id,
		addr = addr,
		via_host = via,
		bind_local_ip = bind,
		priority = draft_priority,
		kind = .Other,
	}

	clear_endpoint_probe(e)
	e.request = gen_request_id()
	e.checking = true
	e.probe_id = clone_str(draft_id)
	e.addr = clone_str(addr)
	e.via = clone_str(via)
	e.bind = clone_str(bind)
	frame,ok := encode_candidate_check_frame(e.request,h.id,specs,context.temp_allocator)
	if !ok {
		clear_endpoint_probe(e)
	} else {
		c.dirty = true
	}
	live_send_frame(c,frame,ok)
}

live_endpoint_draft_reset :: proc(c: ^Live_Client) {
	clear_endpoint_probe(&c.endpoint_view)
	c.dirty = true
}

live_endpoint_check_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	e := &c.endpoint_view
	if resp.method != "hosts.check" || !e.checking || resp.request_id != e.request do return false
	e.checking = false
	e.result = {}
	if resp.ok && len(e.probe_id) > 0 && live_endpoint_host(c) != nil {
		check,ok := decode_candidate_result(resp.result_raw,e.host_id,e.probe_id,e.via)
		if ok do e.result = check
	}
	c.dirty = true
	return true
}

endpoint_view_link :: proc(kind: Link_Kind) -> (ui.Link, bool) {
	switch kind {
	case .Usb4_Tb: return .Thunderbolt,true
	case .Wired: return .Ethernet,true
	case .Wifi: return .Wifi,true
	case .Other, .Unknown: return .None,false
	}
	return .None,false
}

endpoint_view_label :: proc(label, id: string) -> string {
	if valid_bounded_text(label,128) do return label
	return id
}

endpoint_role_view :: proc(ep: Endpoint_Summary) -> ui.Endpoint_Role_View {
	if !ep.has_role do return .None
	switch ep.role {
	case .Active: return .Active
	case .Standby: return .Standby
	case .Idle, .Unknown: return .None
	}
	return .None
}

live_project_endpoint_view :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	h := live_endpoint_host(c)
	if h == nil do return
	e := &c.endpoint_view
	s.onboarding.has_spki = true
	s.onboarding.host_name = temp_cstr(endpoint_view_label(h.label,h.id))
	s.onboarding.has_sunshine = h.has_sunshine && h.sunshine.paired
	s.onboarding.endpoint_available = true
	s.onboarding.endpoint_editable = false
	s.onboarding.endpoint_checking = e.checking
	s.onboarding.onsite_available = !e.onsite_checking

	rows := make([]ui.Endpoint_Row_View,len(h.endpoints),context.temp_allocator)
	priorities := make([]u32,len(h.endpoints),context.temp_allocator)
	for ep,i in h.endpoints {
		priorities[i] = ep.priority
		via_text := "—"
		if len(ep.via_host) > 0 {
			via_text = ep.via_host
			if via_host := find_host_summary(c,ep.via_host); via_host != nil do via_text = endpoint_view_label(via_host.label,via_host.id)
		}
		bind_text := "—"
		if len(ep.bind_local_ip) > 0 do bind_text = ep.bind_local_ip
		rows[i] = ui.Endpoint_Row_View{
			id = temp_cstr(ep.id),
			address = temp_cstr(ep.addr),
			via = temp_cstr(via_text),
			binding = temp_cstr(bind_text),
			role = endpoint_role_view(ep),
		}
		if ep.has_runtime_kind {
			link,has_link := endpoint_view_link(ep.runtime_kind)
			rows[i].link = link
			rows[i].has_link = has_link
		}
		if ep.has_rtt_ms do rows[i].rtt = temp_cstr(fmt.tprintf("%d ms",ep.rtt_ms))
	}
	for i in 1..<len(rows) {
		row := rows[i]
		priority := priorities[i]
		j := i
		for j > 0 && priorities[j-1] > priority {
			rows[j] = rows[j-1]
			priorities[j] = priorities[j-1]
			j -= 1
		}
		rows[j] = row
		priorities[j] = priority
	}
	s.onboarding.endpoints = rows

	via_choices := make([]ui.Endpoint_Choice_View,len(c.hosts),context.temp_allocator)
	via_count := 0
	via_choices[via_count] = {id = nil,label = "无"}
	via_count += 1
	for other in c.hosts {
		if other.id == h.id || via_count >= len(via_choices) do continue
		via_choices[via_count] = {
			id = temp_cstr(other.id),
			label = temp_cstr(endpoint_view_label(other.label,other.id)),
		}
		via_count += 1
	}
	s.onboarding.via_choices = via_choices[:via_count]

	bind_choices := make([]ui.Endpoint_Choice_View,32,context.temp_allocator)
	bind_count := 0
	bind_choices[bind_count] = {id = nil,label = "自动"}
	bind_count += 1
	for ep in h.endpoints {
		if len(ep.bind_local_ip) == 0 || bind_count >= 32 do continue
		duplicate := false
		for j in 1..<bind_count {
			if string(bind_choices[j].id) == ep.bind_local_ip {
				duplicate = true
				break
			}
		}
		if duplicate do continue
		bind_choices[bind_count] = {
			id = temp_cstr(ep.bind_local_ip),
			label = temp_cstr(ep.bind_local_ip),
		}
		bind_count += 1
	}
	s.onboarding.bind_choices = bind_choices[:bind_count]

	onsite_rows := make([]ui.Onsite_Row_View,e.onsite_count,context.temp_allocator)
	for title,i in e.onsite_rows[:e.onsite_count] {
		onsite_rows[i] = {title = temp_cstr(title),ready = false}
	}
	s.onboarding.onsite = onsite_rows

	if len(e.probe_id) > 0 {
		s.onboarding.draft.checked_addr = temp_cstr(e.addr)
		s.onboarding.draft.checked_via = temp_cstr(e.via) if len(e.via) > 0 else nil
		s.onboarding.draft.checked_bind = temp_cstr(e.bind) if len(e.bind) > 0 else nil
		if e.result.reachable {
			s.onboarding.draft.reachable = true
			s.onboarding.draft.rtt = temp_cstr(fmt.tprintf("%d ms",e.result.rtt_ms))
			if e.result.has_kind {
				link,has_link := endpoint_view_link(e.result.kind)
				s.onboarding.draft.link = link
				s.onboarding.draft.has_link = has_link
			}
		}
	}
}
