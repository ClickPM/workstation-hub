// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import ui "../ui"

Policy_Action_Spec :: struct {
	kind: Policy_Action,
	monitor_id: string,
	target_host: string,
	host: string,
	name: string,
	delivery: string,
}

Policy_Rule_Spec :: struct {
	id: string,
	trigger: Policy_Trigger,
	enabled: bool,
	has_enabled: bool,
	match_vid_pid: string,
	coalesce_ms: u64,
	has_coalesce_ms: bool,
	actions: [dynamic]Policy_Action_Spec,
}

Policy_Validation_State :: enum { Unknown, Pending, Valid, Invalid }

Policy_Editor_State :: struct {
	selected_id: string,
	original_id: string,
	draft: Policy_Rule_Spec,
	debounce_text, vid_text, pid_text: string,
	is_new: bool,
	editable: bool,
	dirty: bool,
	validating: bool,
	validate_again: bool,
	validate_request: [16]u8,
	validation: Policy_Validation_State,
	message: string,
	requires_remote_sleep_auth: bool,
	remote_sleep_allowed: bool,
	has_remote_sleep_allowed: bool,
	saving: bool,
	deleting: bool,
	deleted_id: string,
	reloading: bool,
	request: [16]u8,
	sync_requested: bool,
}

policy_action_spec_destroy :: proc(a: ^Policy_Action_Spec) {
	delete(a.monitor_id)
	delete(a.target_host)
	delete(a.host)
	delete(a.name)
	delete(a.delivery)
	a^ = {}
}

policy_rule_spec_destroy :: proc(r: ^Policy_Rule_Spec) {
	delete(r.id)
	delete(r.match_vid_pid)
	for &action in r.actions do policy_action_spec_destroy(&action)
	delete(r.actions)
	r^ = {}
}

policy_editor_set_message :: proc(e: ^Policy_Editor_State, text: string) {
	delete(e.message)
	e.message = clone_str(text)
}

live_clear_r6_policies :: proc(c: ^Live_Client) {
	delete(c.policy_editor.selected_id)
	delete(c.policy_editor.original_id)
	policy_rule_spec_destroy(&c.policy_editor.draft)
	delete(c.policy_editor.debounce_text)
	delete(c.policy_editor.vid_text)
	delete(c.policy_editor.pid_text)
	delete(c.policy_editor.message)
	delete(c.policy_editor.deleted_id)
	c.policy_editor = {}
}

live_reset_r6_policy_sync :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	e.validating = false
	e.validate_again = false
	e.validate_request = {}
	e.saving = false
	e.deleting = false
	e.reloading = false
	e.request = {}
	delete(e.deleted_id)
	e.deleted_id = ""
	e.sync_requested = false
	if e.validation == .Pending do e.validation = .Unknown
}

live_policy_editor_set_open :: proc(c: ^Live_Client, open: bool) {
	c.policy_page_open = open
}

policy_trigger_wire_text :: proc(trigger: Policy_Trigger) -> string {
	switch trigger {
	case .Usb_Arrived: return "master_usb_arrived"
	case .Display_Off: return "master_display_off"
	case .Session_Unlocked: return "master_session_unlocked"
	case .Session_Locked: return "master_session_locked"
	case .Lid_Closed: return "master_lid_closed"
	case .Unknown: return ""
	}
	return ""
}

policy_action_text :: proc(kind: Policy_Action) -> string {
	switch kind {
	case .Ddc: return "ddc_switch"
	case .Sleep: return "display_sleep"
	case .Wake: return "display_wake"
	case .Hook: return "custom_hook"
	case .Unknown: return ""
	}
	return ""
}

parse_policy_action :: proc(s: string) -> Policy_Action {
	switch s {
	case "ddc_switch": return .Ddc
	case "display_sleep": return .Sleep
	case "display_wake": return .Wake
	case "custom_hook": return .Hook
	}
	return .Unknown
}

decode_policy_action_spec :: proc(r: ^Cbor_Reader) -> (out: Policy_Action_Spec, ok: bool) {
	defer if !ok do policy_action_spec_destroy(&out)
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return
	have_kind := false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(r)
		if !key_ok do return
		switch key {
		case "type":
			if have_kind do return
			v, vok := cbor_read_text(r)
			if !vok do return
			out.kind = parse_policy_action(v)
			have_kind = true
		case "monitor_id":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128, true) do return
			delete(out.monitor_id); out.monitor_id = clone_str(v)
		case "target_host":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128, true) do return
			delete(out.target_host); out.target_host = clone_str(v)
		case "host":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128, true) do return
			delete(out.host); out.host = clone_str(v)
		case "name":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 128) do return
			delete(out.name); out.name = clone_str(v)
		case "delivery":
			v, vok := cbor_read_text(r)
			if !vok || !valid_bounded_text(v, 32, true) do return
			delete(out.delivery); out.delivery = clone_str(v)
		case:
			if !cbor_skip_item(r) do return
		}
	}
	if !have_kind do return
	if out.kind == .Hook && out.delivery != "at_most_once" do return
	ok = true
	return out, true
}

policy_rule_from_state :: proc(p: ^Policy_State) -> Policy_Rule_Spec {
	out := Policy_Rule_Spec{
		id = clone_str(p.id),
		trigger = p.trigger,
		enabled = p.enabled,
		has_enabled = p.has_enabled,
		match_vid_pid = clone_str(p.match_vid_pid),
		coalesce_ms = p.coalesce_ms,
		has_coalesce_ms = p.has_coalesce_ms,
	}
	for action in p.action_specs {
		append(&out.actions, Policy_Action_Spec{
			kind = action.kind,
			monitor_id = clone_str(action.monitor_id),
			target_host = clone_str(action.target_host),
			host = clone_str(action.host),
			name = clone_str(action.name),
			delivery = clone_str(action.delivery),
		})
	}
	return out
}

write_policy_rule :: proc(w: ^Cbor_Writer, rule: Policy_Rule_Spec) {
	count := 3
	if rule.has_enabled do count += 1
	if len(rule.match_vid_pid) > 0 do count += 1
	if rule.has_coalesce_ms do count += 1
	cbor_write_map(w, count)
	cbor_write_text(w, "id")
	cbor_write_text(w, rule.id)
	cbor_write_text(w, "trigger")
	cbor_write_text(w, policy_trigger_wire_text(rule.trigger))
	cbor_write_text(w, "actions")
	cbor_write_array(w, len(rule.actions))
	for action in rule.actions {
		switch action.kind {
		case .Ddc:
			cbor_write_map(w, 3)
			cbor_write_text(w, "type"); cbor_write_text(w, "ddc_switch")
			cbor_write_text(w, "monitor_id"); cbor_write_text(w, action.monitor_id)
			cbor_write_text(w, "target_host"); cbor_write_text(w, action.target_host)
		case .Sleep, .Wake:
			cbor_write_map(w, 2)
			cbor_write_text(w, "type"); cbor_write_text(w, policy_action_text(action.kind))
			cbor_write_text(w, "host"); cbor_write_text(w, action.host)
		case .Hook:
			cbor_write_map(w, 4)
			cbor_write_text(w, "type"); cbor_write_text(w, "custom_hook")
			cbor_write_text(w, "host"); cbor_write_text(w, action.host)
			cbor_write_text(w, "name"); cbor_write_text(w, action.name)
			cbor_write_text(w, "delivery"); cbor_write_text(w, "at_most_once")
		case .Unknown:
		}
	}
	if rule.has_enabled {
		cbor_write_text(w, "enabled")
		cbor_write_bool(w, rule.enabled)
	}
	if len(rule.match_vid_pid) > 0 {
		cbor_write_text(w, "match_vid_pid")
		cbor_write_text(w, rule.match_vid_pid)
	}
	if rule.has_coalesce_ms {
		cbor_write_text(w, "coalesce_ms")
		cbor_write_uint(w, rule.coalesce_ms)
	}
}

encode_policy_rule_frame :: proc(req_id: [16]u8, method: string, rule: Policy_Rule_Spec, original_id: string, allocator := context.temp_allocator) -> ([]u8, bool) {
	if method != "policy.validate" && method != "policy.put" do return nil, false
	if len(rule.id) == 0 || len(rule.id) > 64 || len(rule.actions) < 1 || len(rule.actions) > 32 do return nil, false
	for ch in rule.id {
		if !(ch >= 'a' && ch <= 'z' || ch >= 'A' && ch <= 'Z' || ch >= '0' && ch <= '9' || ch == '_' || ch == '.' || ch == '-') do return nil, false
	}
	if rule.trigger == .Unknown || rule.coalesce_ms > 3600000 do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	count := 1
	if len(original_id) > 0 do count += 1
	cbor_write_map(&p, count)
	cbor_write_text(&p, "rule")
	write_policy_rule(&p, rule)
	if len(original_id) > 0 {
		cbor_write_text(&p, "original_id")
		cbor_write_text(&p, original_id)
	}
	return encode_local_request_frame(req_id, "at_least_once", method, p.buf[:], allocator)
}

encode_policy_delete_frame :: proc(req_id: [16]u8, id: string, allocator := context.temp_allocator) -> ([]u8, bool) {
	if !candidate_text_bounded(id, 64) do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 1)
	cbor_write_text(&p, "id")
	cbor_write_text(&p, id)
	return encode_local_request_frame(req_id, "at_least_once", "policy.delete", p.buf[:], allocator)
}

encode_policy_reload_frame :: proc(req_id: [16]u8, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 0)
	return encode_local_request_frame(req_id, "at_least_once", "policy.reload", p.buf[:], allocator)
}

Policy_Validate_Result :: struct {
	valid: bool,
	errors: [dynamic]string,
	requires_remote_sleep_auth: bool,
	remote_sleep_allowed: bool,
	has_remote_sleep_allowed: bool,
}

policy_validate_result_destroy :: proc(r: ^Policy_Validate_Result) {
	for err in r.errors do delete(err)
	delete(r.errors)
	r^ = {}
}

decode_policy_validate_result :: proc(raw: []u8) -> (out: Policy_Validate_Result, ok: bool) {
	defer if !ok do policy_validate_result_destroy(&out)
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return
	have_valid, have_errors, have_requires := false, false, false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return
		switch key {
		case "valid":
			if have_valid do return
			v, vok := cbor_read_bool(&r); if !vok do return
			out.valid = v; have_valid = true
		case "errors":
			if have_errors do return
			count, errors_ok := cbor_read_array_len(&r)
			if !errors_ok || count < 0 || count > 64 do return
			have_errors = true
			for _ in 0..<count {
				v, vok := cbor_read_text(&r)
				if !vok || !valid_bounded_text(v, 512) do return
				append(&out.errors, clone_str(v))
			}
		case "requires_remote_sleep_auth":
			if have_requires do return
			v, vok := cbor_read_bool(&r); if !vok do return
			out.requires_remote_sleep_auth = v; have_requires = true
		case "remote_sleep_allowed":
			if out.has_remote_sleep_allowed do return
			v, vok := cbor_read_bool(&r); if !vok do return
			out.remote_sleep_allowed = v; out.has_remote_sleep_allowed = true
		case:
			if !cbor_skip_item(&r) do return
		}
	}
	ok = r.pos == len(r.data) && have_valid && have_errors && have_requires
	return out, ok
}

decode_policy_delete_result :: proc(raw: []u8) -> (deleted: bool, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return false, false
	have_deleted := false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return false, false
		if key == "deleted" {
			if have_deleted do return false, false
			v, vok := cbor_read_bool(&r); if !vok do return false, false
			deleted = v; have_deleted = true
		} else if !cbor_skip_item(&r) do return false, false
	}
	return deleted, have_deleted && r.pos == len(r.data)
}

decode_policy_reload_result :: proc(raw: []u8) -> (rules_loaded: u32, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return 0, false
	have_count := false
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return 0, false
		if key == "rules_loaded" {
			if have_count do return 0, false
			v, vok := cbor_read_uint(&r)
			if !vok || v > u64(max(u32)) do return 0, false
			rules_loaded = u32(v); have_count = true
		} else if !cbor_skip_item(&r) do return 0, false
	}
	return rules_loaded, have_count && r.pos == len(r.data)
}

policy_ddc_host_at :: proc(c: ^Live_Client, index: int) -> string {
	if index == 0 do return "master-windows"
	idx := index-1
	if idx >= 0 && idx < len(c.hosts) do return c.hosts[idx].id
	return ""
}

policy_remote_host_at :: proc(c: ^Live_Client, index: int) -> string {
	if index >= 0 && index < len(c.hosts) do return c.hosts[index].id
	return ""
}

policy_display_at :: proc(c: ^Live_Client, index: int) -> string {
	if index < 0 do return ""
	remaining := index
	for display in c.displays {
		if len(display.monitor_id) == 0 do continue
		if remaining == 0 do return display.monitor_id
		remaining -= 1
	}
	return ""
}

policy_ddc_host_index :: proc(c: ^Live_Client, id: string) -> int {
	if id == "master-windows" do return 0
	for host, i in c.hosts {
		if host.id == id do return i+1
	}
	return 0
}

policy_remote_host_index :: proc(c: ^Live_Client, id: string) -> int {
	for host, i in c.hosts {
		if host.id == id do return i
	}
	return 0
}

policy_display_index :: proc(c: ^Live_Client, id: string) -> int {
	index := 0
	for display in c.displays {
		if len(display.monitor_id) == 0 do continue
		if display.monitor_id == id do return index
		index += 1
	}
	return 0
}

policy_new_draft :: proc(c: ^Live_Client) -> Policy_Rule_Spec {
	draft := Policy_Rule_Spec{
		trigger = .Usb_Arrived,
		enabled = true,
		has_enabled = true,
		coalesce_ms = 0,
		has_coalesce_ms = true,
	}
	append(&draft.actions, Policy_Action_Spec{
		kind = .Ddc,
		monitor_id = clone_str(policy_display_at(c, 0)),
		target_host = clone_str(policy_ddc_host_at(c, 0)),
	})
	return draft
}

policy_editor_load_state :: proc(c: ^Live_Client, p: ^Policy_State) {
	if p == nil do return
	e := &c.policy_editor
	policy_rule_spec_destroy(&e.draft)
	delete(e.original_id)
	e.draft = policy_rule_from_state(p)
	delete(e.selected_id)
	e.selected_id = clone_str(p.id)
	delete(e.debounce_text); e.debounce_text = clone_str(fmt.tprintf("%d", p.coalesce_ms))
	vid, pid := split_vid_pid(p.match_vid_pid)
	delete(e.vid_text); e.vid_text = clone_str(vid)
	delete(e.pid_text); e.pid_text = clone_str(pid)
	e.original_id = clone_str(p.id)
	e.is_new = false
	e.editable = p.has_action_specs
	e.dirty = false
	e.validating = false
	e.validate_again = false
	e.validate_request = {}
	e.validation = .Unknown
	if !p.has_action_specs {
		policy_editor_set_message(e, "当前 Agent 未提供完整规则，无法编辑")
	} else {
		delete(e.message)
		e.message = ""
	}
	e.requires_remote_sleep_auth = false
	e.remote_sleep_allowed = false
	e.has_remote_sleep_allowed = false
	e.sync_requested = true
	c.dirty = true
}

policy_editor_new :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	policy_rule_spec_destroy(&e.draft)
	delete(e.selected_id)
	delete(e.original_id)
	delete(e.message)
	e.draft = policy_new_draft(c)
	delete(e.debounce_text); e.debounce_text = clone_str("0")
	delete(e.vid_text); e.vid_text = ""
	delete(e.pid_text); e.pid_text = ""
	e.selected_id = ""
	e.original_id = ""
	e.is_new = true
	e.editable = true
	e.dirty = true
	e.validating = false
	e.validate_again = false
	e.validate_request = {}
	e.validation = .Unknown
	e.message = ""
	e.requires_remote_sleep_auth = false
	e.remote_sleep_allowed = false
	e.has_remote_sleep_allowed = false
	e.sync_requested = true
	c.dirty = true
}

live_policy_editor_degrade_deleted :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	live_reset_r6_policy_sync(c)
	delete(e.selected_id)
	e.selected_id = ""
	delete(e.original_id)
	e.original_id = ""
	e.is_new = true
	e.editable = true
	e.dirty = true
	e.validation = .Unknown
	policy_editor_set_message(e, "原规则已被远端删除，草稿已保留；保存将创建新规则")
	e.sync_requested = true
	c.dirty = true
}

live_policy_editor_preserve_dirty :: proc(c: ^Live_Client) -> bool {
	e := &c.policy_editor
	if !e.dirty do return false
	// A snapshot taken during an in-flight save may legitimately omit the old
	// id (for example after a rename). Wait for the matching put response before
	// deciding that the remote deleted the draft's target.
	if e.saving do return true
	if e.is_new || find_policy(c, e.selected_id) != nil do return true
	live_policy_editor_degrade_deleted(c)
	return true
}

live_policy_editor_open :: proc(c: ^Live_Client) {
	if !c.connected do return
	if live_policy_editor_preserve_dirty(c) do return
	if len(c.policy_editor.selected_id) > 0 {
		if p := find_policy(c, c.policy_editor.selected_id); p != nil {
			policy_editor_load_state(c, p)
			return
		}
	}
	if len(c.policies) > 0 {
		policy_editor_load_state(c, &c.policies[0])
	} else {
		policy_editor_new(c)
	}
}

live_policy_editor_reconcile_snapshot :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if e.dirty {
		live_policy_editor_preserve_dirty(c)
		e.sync_requested = true
		c.dirty = true
		return
	}
	if c.policy_page_open {
		live_policy_editor_open(c)
		return
	}
	if len(e.selected_id) > 0 {
		if p := find_policy(c, e.selected_id); p != nil {
			policy_editor_load_state(c, p)
		} else {
			live_clear_r6_policies(c)
		}
	}
}

live_policy_editor_ack_sync :: proc(c: ^Live_Client) -> bool {
	if !c.policy_editor.sync_requested do return false
	c.policy_editor.sync_requested = false
	return true
}

policy_editor_changed :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	e.dirty = true
	e.validation = .Unknown
	delete(e.message)
	e.message = ""
	e.requires_remote_sleep_auth = false
	e.remote_sleep_allowed = false
	e.has_remote_sleep_allowed = false
	if e.validating {
		e.validate_again = true
	} else {
		live_policy_editor_validate(c)
	}
	c.dirty = true
}

policy_copy_field :: proc(dst: ^string, src: cstring) {
	delete(dst^)
	dst^ = clone_str(string(src)) if src != nil else ""
}

policy_editor_wire_rule :: proc(c: ^Live_Client) -> (Policy_Rule_Spec, bool) {
	e := &c.policy_editor
	out := policy_rule_from_draft(e.draft)
	coalesce, ok := strict_decimal_u64(e.debounce_text)
	if !ok || coalesce > 3600000 do return out, false
	out.coalesce_ms = coalesce
	out.has_coalesce_ms = true
	if out.trigger == .Usb_Arrived {
		delete(out.match_vid_pid)
		out.match_vid_pid = clone_str(fmt.tprintf("VID_%s&PID_%s", e.vid_text, e.pid_text))
	} else {
		delete(out.match_vid_pid)
		out.match_vid_pid = ""
	}
	return out, true
}

policy_rule_from_draft :: proc(draft: Policy_Rule_Spec) -> Policy_Rule_Spec {
	out := Policy_Rule_Spec{
		id = clone_str(draft.id),
		trigger = draft.trigger,
		enabled = draft.enabled,
		has_enabled = draft.has_enabled,
		match_vid_pid = clone_str(draft.match_vid_pid),
		coalesce_ms = draft.coalesce_ms,
		has_coalesce_ms = draft.has_coalesce_ms,
	}
	for action in draft.actions {
		append(&out.actions, Policy_Action_Spec{
			kind = action.kind,
			monitor_id = clone_str(action.monitor_id),
			target_host = clone_str(action.target_host),
			host = clone_str(action.host),
			name = clone_str(action.name),
			delivery = clone_str(action.delivery),
		})
	}
	return out
}

live_policy_editor_validate :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if !c.connected || !e.editable || e.saving || e.deleting || e.reloading do return
	if e.validating {
		e.validate_again = true
		return
	}
	rule, parsed := policy_editor_wire_rule(c)
	if !parsed {
		policy_rule_spec_destroy(&rule)
		e.validation = .Invalid
		delete(e.message); e.message = clone_str("防抖必须是 0..3600000 的毫秒数")
		c.dirty = true
		return
	}
	req := gen_request_id()
	frame, ok := encode_policy_rule_frame(req, "policy.validate", rule, e.original_id, context.temp_allocator)
	policy_rule_spec_destroy(&rule)
	if !ok {
		e.validation = .Invalid
		policy_editor_set_message(e, "规则参数无效")
		c.dirty = true
		return
	}
	e.validating = true
	e.validate_again = false
	e.validate_request = req
	e.validation = .Pending
	delete(e.message)
	e.message = ""
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_policy_editor_select :: proc(c: ^Live_Client, index: int) {
	if index < 0 || index >= len(c.policies) do return
	policy_editor_load_state(c, &c.policies[index])
}

live_policy_editor_reset :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if e.is_new {
		policy_editor_new(c)
		return
	}
	if p := find_policy(c, e.selected_id); p != nil do policy_editor_load_state(c, p)
}

live_policy_editor_update :: proc(c: ^Live_Client, intent: ui.Intent) {
	e := &c.policy_editor
	if !e.editable || e.saving || e.deleting || e.reloading do return
	#partial switch intent.policy_field {
	case .Id:
		policy_copy_field(&e.draft.id, intent.text)
	case .Debounce:
		policy_copy_field(&e.debounce_text, intent.text)
	case .Vid:
		policy_copy_field(&e.vid_text, intent.text)
	case .Pid:
		policy_copy_field(&e.pid_text, intent.text)
	case .Enabled:
		e.draft.enabled = intent.enabled
		e.draft.has_enabled = true
	case .Hook_Name:
		if intent.action_index >= 0 && intent.action_index < len(e.draft.actions) {
			policy_copy_field(&e.draft.actions[intent.action_index].name, intent.text)
		}
	}
	policy_editor_changed(c)
}

live_policy_editor_set_trigger :: proc(c: ^Live_Client, trigger: ui.Policy_Trigger) {
	e := &c.policy_editor
	if !e.editable || e.saving || e.deleting || e.reloading do return
	if int(trigger) < 0 || int(trigger) > int(ui.Policy_Trigger.Lid_Closed) do return
	e.draft.trigger = Policy_Trigger(int(trigger)+1)
	policy_editor_changed(c)
}

live_policy_editor_add_action :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if !e.editable || len(e.draft.actions) >= 32 do return
	append(&e.draft.actions, Policy_Action_Spec{
		kind = .Ddc,
		monitor_id = clone_str(policy_display_at(c, 0)),
		target_host = clone_str(policy_ddc_host_at(c, 0)),
	})
	policy_editor_changed(c)
}

live_policy_editor_remove_action :: proc(c: ^Live_Client, index: int) {
	e := &c.policy_editor
	if !e.editable || index < 0 || index >= len(e.draft.actions) do return
	policy_action_spec_destroy(&e.draft.actions[index])
	ordered_remove(&e.draft.actions, index)
	policy_editor_changed(c)
}

live_policy_editor_set_action :: proc(c: ^Live_Client, index: int, kind: ui.Policy_Action_Kind) {
	e := &c.policy_editor
	if !e.editable || index < 0 || index >= len(e.draft.actions) do return
	if int(kind) < 0 || int(kind) > int(ui.Policy_Action_Kind.Custom_Hook) do return
	action := &e.draft.actions[index]
	policy_action_spec_destroy(action)
	action_kind: Policy_Action
	switch kind {
	case .Ddc_Switch: action_kind = .Ddc
	case .Display_Wake: action_kind = .Wake
	case .Display_Sleep: action_kind = .Sleep
	case .Custom_Hook: action_kind = .Hook
	}
	action^ = Policy_Action_Spec{kind = action_kind}
	switch action.kind {
	case .Ddc:
		action.monitor_id = clone_str(policy_display_at(c, 0))
		action.target_host = clone_str(policy_ddc_host_at(c, 0))
	case .Sleep, .Wake:
		action.host = clone_str(policy_remote_host_at(c, 0))
	case .Hook:
		action.host = clone_str(policy_remote_host_at(c, 0))
		action.delivery = clone_str("at_most_once")
	case .Unknown:
	}
	policy_editor_changed(c)
}

live_policy_editor_set_host :: proc(c: ^Live_Client, index, choice: int) {
	e := &c.policy_editor
	if !e.editable || index < 0 || index >= len(e.draft.actions) do return
	action := &e.draft.actions[index]
	if action.kind == .Ddc {
		policy_copy_field(&action.target_host, nil)
		action.target_host = clone_str(policy_ddc_host_at(c, choice))
	} else {
		policy_copy_field(&action.host, nil)
		action.host = clone_str(policy_remote_host_at(c, choice))
	}
	policy_editor_changed(c)
}

live_policy_editor_set_display :: proc(c: ^Live_Client, index, choice: int) {
	e := &c.policy_editor
	if !e.editable || index < 0 || index >= len(e.draft.actions) do return
	action := &e.draft.actions[index]
	if action.kind != .Ddc do return
	policy_copy_field(&action.monitor_id, nil)
	action.monitor_id = clone_str(policy_display_at(c, choice))
	policy_editor_changed(c)
}

live_policy_editor_put :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if !c.connected || !e.editable || e.saving || e.deleting || e.reloading do return
	rule, parsed := policy_editor_wire_rule(c)
	if !parsed {
		policy_rule_spec_destroy(&rule)
		e.validation = .Invalid
		delete(e.message); e.message = clone_str("防抖必须是 0..3600000 的毫秒数，草稿已保留")
		c.dirty = true
		return
	}
	req := gen_request_id()
	frame, ok := encode_policy_rule_frame(req, "policy.put", rule, e.original_id, context.temp_allocator)
	policy_rule_spec_destroy(&rule)
	if !ok {
		e.validation = .Invalid
		policy_editor_set_message(e, "规则参数无效，草稿已保留")
		c.dirty = true
		return
	}
	e.saving = true
	e.request = req
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_policy_editor_delete :: proc(c: ^Live_Client, index: int) {
	e := &c.policy_editor
	if !c.connected || e.saving || e.deleting || e.reloading || index < 0 || index >= len(c.policies) do return
	req := gen_request_id()
	frame, ok := encode_policy_delete_frame(req, c.policies[index].id, context.temp_allocator)
	if !ok do return
	delete(e.deleted_id)
	e.deleted_id = clone_str(c.policies[index].id)
	e.deleting = true
	e.request = req
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_policy_editor_reload :: proc(c: ^Live_Client) {
	e := &c.policy_editor
	if !c.connected || e.saving || e.deleting || e.reloading do return
	req := gen_request_id()
	frame, ok := encode_policy_reload_frame(req, context.temp_allocator)
	if !ok do return
	e.reloading = true
	e.request = req
	c.dirty = true
	live_send_frame(c, frame, true)
}

live_handle_r6_policy_intent :: proc(c: ^Live_Client, intent: ui.Intent) {
	#partial switch intent.kind {
	case .Open_Settings_Policy_New:
		policy_editor_new(c)
	case .Policy_Select:
		live_policy_editor_select(c, intent.policy_index)
	case .Policy_Draft_Reset:
		live_policy_editor_reset(c)
	case .Policy_Draft_Update:
		live_policy_editor_update(c, intent)
	case .Policy_Draft_Set_Trigger:
		live_policy_editor_set_trigger(c, intent.policy_trigger)
	case .Policy_Draft_Add_Action:
		live_policy_editor_add_action(c)
	case .Policy_Draft_Remove_Action:
		live_policy_editor_remove_action(c, intent.action_index)
	case .Policy_Draft_Set_Action:
		live_policy_editor_set_action(c, intent.action_index, intent.policy_action)
	case .Policy_Draft_Set_Host:
		live_policy_editor_set_host(c, intent.action_index, intent.host_index)
	case .Policy_Draft_Set_Display:
		live_policy_editor_set_display(c, intent.action_index, intent.host_index)
	case .Policy_Validate:
		live_policy_editor_validate(c)
	case .Policy_Put:
		live_policy_editor_put(c)
	case .Policy_Delete:
		live_policy_editor_delete(c, intent.policy_index)
	case .Policy_Reload:
		live_policy_editor_reload(c)
	case:
	}
}

policy_editor_store_summary :: proc(c: ^Live_Client, summary: Policy_State) {
	for i in 0..<len(c.policies) {
		if c.policies[i].id == summary.id {
			policy_state_destroy(&c.policies[i])
			c.policies[i] = summary
			return
		}
	}
	append(&c.policies, summary)
}

live_handle_r6_policy_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	e := &c.policy_editor
	if resp.method == "policy.validate" && e.validating && resp.request_id == e.validate_request {
		e.validating = false
		e.validate_request = {}
		if resp.ok {
			result, ok := decode_policy_validate_result(resp.result_raw)
			if ok {
				e.validation = .Valid if result.valid else .Invalid
				e.requires_remote_sleep_auth = result.requires_remote_sleep_auth
				e.remote_sleep_allowed = result.remote_sleep_allowed
				e.has_remote_sleep_allowed = result.has_remote_sleep_allowed
				if result.valid {
					delete(e.message)
					e.message = ""
				} else if len(result.errors) > 0 {
					delete(e.message); e.message = clone_str(result.errors[0])
				} else {
					policy_editor_set_message(e, "规则校验失败")
				}
			} else {
				e.validation = .Invalid
				policy_editor_set_message(e, "校验响应无效")
			}
			policy_validate_result_destroy(&result)
		} else {
			e.validation = .Invalid
			if resp.err_code == "not_supported" || resp.err_code == "unknown_method" {
				policy_editor_set_message(e, "当前 Agent 不支持规则校验")
			} else {
				policy_editor_set_message(e, "规则校验请求失败")
			}
		}
		if e.validate_again {
			e.validate_again = false
			live_policy_editor_validate(c)
		}
		c.dirty = true
		return true
	}
	if resp.method == "policy.put" && e.saving && resp.request_id == e.request {
		e.saving = false
		e.request = {}
		if resp.ok {
			r := cbor_reader_init(resp.result_raw)
			summary, ok := decode_policy_state(&r)
			if ok && r.pos == len(r.data) {
				policy_editor_store_summary(c, summary)
				policy_editor_load_state(c, find_policy(c, summary.id))
			} else {
				policy_state_destroy(&summary)
				e.validation = .Invalid
				policy_editor_set_message(e, "保存响应无效，草稿已保留")
				if c.seq != 0 do live_policy_editor_reconcile_snapshot(c)
			}
		} else {
			e.validation = .Invalid
			if resp.err_code == "not_supported" {
				policy_editor_set_message(e, "保存失败：当前 Agent 不支持或远端熄屏未授权，草稿已保留")
			} else {
				policy_editor_set_message(e, "保存失败，草稿已保留")
			}
			// A post-resync snapshot can confirm that the edited rule was
			// deleted remotely. Only downgrade that dirty existing draft;
			// ordinary save failures must keep their message and clean baseline.
			if e.dirty && !e.is_new && c.seq != 0 && find_policy(c, e.original_id) == nil {
				live_policy_editor_reconcile_snapshot(c)
			}
		}
		c.dirty = true
		return true
	}
	if resp.method == "policy.delete" && e.deleting && resp.request_id == e.request {
		deleted_id := e.deleted_id
		e.deleting = false
		e.request = {}
		if resp.ok {
			deleted, ok := decode_policy_delete_result(resp.result_raw)
			if ok && deleted {
				for i in 0..<len(c.policies) {
					if c.policies[i].id == deleted_id {
						policy_state_destroy(&c.policies[i])
						ordered_remove(&c.policies, i)
						break
					}
				}
				if e.selected_id == deleted_id {
					delete(e.selected_id)
					e.selected_id = ""
				}
			}
		}
		delete(e.deleted_id)
		e.deleted_id = ""
		live_policy_editor_open(c)
		c.dirty = true
		return true
	}
	if resp.method == "policy.reload" && e.reloading && resp.request_id == e.request {
		e.reloading = false
		e.request = {}
		if resp.ok {
			_, _ = decode_policy_reload_result(resp.result_raw)
			live_policy_editor_open(c)
		} else {
			policy_editor_set_message(e, "重载失败，已保留当前规则")
		}
		c.dirty = true
		return true
	}
	return false
}

policy_choice_label :: proc(label, id: string) -> string {
	return label if len(label) > 0 else id
}

live_project_r6_policies :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	if !c.connected do return
	e := &c.policy_editor
	displays := make([]ui.Policy_Choice_View, len(c.displays), context.temp_allocator)
	display_count := 0
	for display in c.displays {
		if len(display.monitor_id) == 0 do continue
		displays[display_count] = ui.Policy_Choice_View{
			id = temp_cstr(display.monitor_id),
			label = temp_cstr(policy_choice_label(display.label, display.monitor_id)),
		}
		display_count += 1
	}
	ddc_hosts := make([]ui.Policy_Choice_View, len(c.hosts)+1, context.temp_allocator)
	ddc_hosts[0] = ui.Policy_Choice_View{id = "master-windows", label = "本机"}
	for host, i in c.hosts {
		ddc_hosts[i+1] = ui.Policy_Choice_View{id = temp_cstr(host.id), label = temp_cstr(policy_choice_label(host.label, host.id))}
	}
	remote_hosts := make([]ui.Policy_Choice_View, len(c.hosts), context.temp_allocator)
	for host, i in c.hosts {
		remote_hosts[i] = ui.Policy_Choice_View{id = temp_cstr(host.id), label = temp_cstr(policy_choice_label(host.label, host.id))}
	}
	view := &s.policy_editor
	view.display_choices = displays[:display_count]
	view.ddc_host_choices = ddc_hosts
	view.remote_host_choices = remote_hosts
	view.id = temp_cstr(e.draft.id)
	view.trigger = ui.Policy_Trigger(clamp(int(e.draft.trigger)-1, 0, int(ui.Policy_Trigger.Lid_Closed)))
	view.enabled = e.draft.enabled
	view.is_new = e.is_new
	view.editable = e.editable
	view.busy = e.saving || e.deleting || e.reloading
	view.validation_message = temp_cstr(e.message)
	view.requires_remote_sleep_auth = e.requires_remote_sleep_auth
	view.remote_sleep_allowed = e.remote_sleep_allowed
	switch e.validation {
	case .Valid: view.validation = .Valid
	case .Invalid: view.validation = .Invalid
	case .Unknown, .Pending: view.validation = .Unknown
	}
	view.debounce_ms = temp_cstr(e.debounce_text)
	view.condition = view.debounce_ms
	if e.draft.trigger == .Usb_Arrived {
		view.vid = temp_cstr(e.vid_text)
		view.pid = temp_cstr(e.pid_text)
		view.condition = nil
	} else {
		view.vid = ""
		view.pid = ""
	}
	selected_index := 0
	for p, i in c.policies {
		if p.id == e.selected_id {
			selected_index = i
			break
		}
	}
	view.selected_index = selected_index
	actions := make([]ui.Policy_Action_View, len(e.draft.actions), context.temp_allocator)
	for action, i in e.draft.actions {
		switch action.kind {
		case .Ddc: actions[i].kind = .Ddc_Switch
		case .Wake: actions[i].kind = .Display_Wake
		case .Sleep: actions[i].kind = .Display_Sleep
		case .Hook: actions[i].kind = .Custom_Hook
		case .Unknown: actions[i].kind = .Ddc_Switch
		}
		actions[i].display_index = policy_display_index(c, action.monitor_id)
		actions[i].host_index = policy_remote_host_index(c, action.host)
		if action.kind == .Ddc {
			actions[i].host_index = policy_ddc_host_index(c, action.target_host)
			if actions[i].display_index < display_count do actions[i].display = displays[actions[i].display_index].label
			if actions[i].host_index < len(ddc_hosts) do actions[i].host = ddc_hosts[actions[i].host_index].label
		} else {
			if actions[i].host_index < len(remote_hosts) do actions[i].host = remote_hosts[actions[i].host_index].label
		}
		actions[i].hook_name = temp_cstr(action.name)
	}
	view.actions = actions
}

split_vid_pid :: proc(text: string) -> (vid, pid: string) {
	if len(text) == 0 do return "", ""
	// Accept both the canonical VID_XXXX&PID_XXXX form and the editor's XXXX/XXXX pair.
	for i in 0..<len(text) {
		if text[i] == '&' && i >= 4 && i+5 <= len(text) {
			return text[max(0, i-4):i], text[i+5:min(len(text), i+9)]
		}
	}
	if len(text) == 9 && text[4] == ':' do return text[:4], text[5:]
	if len(text) == 4 do return text, ""
	return "", ""
}
