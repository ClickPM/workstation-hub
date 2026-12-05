// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import "core:time"
import ui "../ui"

Clipboard_Entry_State :: struct {
	kind: ui.Clipboard_Kind,
	direction: ui.Clipboard_Direction,
	timestamp_ms, total_bytes: u64,
	hash_prefix: [9]u8,
}

Clipboard_Host_State :: struct {
	host_id: string,
	enabled, text, image, supported, auto_fetch_files: bool,
	recent: [8]Clipboard_Entry_State,
	recent_len: int,
	pending_files: [dynamic]Clipboard_File_Offer_State,
}

Policy_Trigger :: enum { Unknown, Usb_Arrived, Display_Off, Session_Unlocked, Session_Locked, Lid_Closed }
Policy_Action :: enum { Ddc, Sleep, Wake, Hook, Unknown }
Policy_Actions :: distinct bit_set[Policy_Action]
Policy_Enable_Preflight :: enum { Unknown, Pending, Denied, Allowed }

Policy_State :: struct {
	enable_preflight: Policy_Enable_Preflight,
	enable_preflight_id: [16]u8,
	id: string,
	trigger: Policy_Trigger,
	actions: Policy_Actions,
	known_actions, has_enabled, enabled: bool,
	match_vid_pid: string,
	coalesce_ms: u64,
	has_coalesce_ms: bool,
	last_triggered_at: string,
	has_action_specs: bool,
	action_specs: [dynamic]Policy_Action_Spec,
}

R5_Event_Kind :: enum {
	Unknown,
	Channel_Online,
	Channel_Offline,
	Channel_Switched,
	Display_Changed,
	Clipboard_Received,
	Clipboard_Sent,
	Policy_Triggered,
	Host_Added,
	Config_Rejected,
}

R5_Event :: struct {
	id, timestamp_ms: u64,
	kind: R5_Event_Kind,
	clipboard_kind: ui.Clipboard_Kind,
	has_clipboard_kind, has_total_bytes: bool,
	total_bytes: u64,
}

Clipboard_Setting :: enum { Master, Text, Image, Auto_Fetch }

clipboard_host_state_destroy :: proc(h: ^Clipboard_Host_State) {
	delete(h.host_id)
	for &offer in h.pending_files do clipboard_file_offer_destroy(&offer)
	delete(h.pending_files)
	h^ = {}
}

policy_state_destroy :: proc(p: ^Policy_State) {
	delete(p.id)
	delete(p.match_vid_pid)
	delete(p.last_triggered_at)
	for &action in p.action_specs do policy_action_spec_destroy(&action)
	delete(p.action_specs)
	p^ = {}
}

live_clear_r5 :: proc(c: ^Live_Client) {
	for &h in c.clipboard do clipboard_host_state_destroy(&h)
	clear(&c.clipboard)
	for &p in c.policies do policy_state_destroy(&p)
	clear(&c.policies)
	clear(&c.events)
	c.has_clipboard_topic = false
	c.has_policies_topic = false
	c.has_events_topic = false
	c.policy_preflight_visible = false
}

valid_hash_prefix :: proc(s: string) -> bool {
	if len(s) != 8 do return false
	for i in 0..<8 {
		ch := s[i]
		if !(ch >= '0' && ch <= '9') && !(ch >= 'a' && ch <= 'f') do return false
	}
	return true
}

parse_clipboard_kind_wire :: proc(s: string) -> (ui.Clipboard_Kind, bool) {
	switch s {
	case "text": return .Text, true
	case "image": return .Image, true
	case "file": return .File, true
	}
	return .Text, false
}

decode_clipboard_entry :: proc(r: ^Cbor_Reader) -> (out: Clipboard_Entry_State, keep, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false, false
	have_kind, have_direction, have_ts, have_bytes: bool
	malformed := false
	unsupported := false
	for _ in 0..<n {
		key,kok := cbor_read_text(r)
		if !kok do return {}, false, false
		switch key {
		case "kind":
			v,vok := cbor_read_text(r); if !vok do return {}, false, false
			kind,kok2 := parse_clipboard_kind_wire(v)
			have_kind = true
			if !kok2 { unsupported = true } else { out.kind = kind }
		case "direction":
			v,vok := cbor_read_text(r); if !vok do return {}, false, false
			have_direction = true
			if v == "incoming" { out.direction = .Received } else if v == "outgoing" { out.direction = .Sent } else { unsupported = true }
		case "timestamp_ms":
			v,vok := cbor_read_uint(r); if !vok do return {}, false, false
			out.timestamp_ms = v; have_ts = true
		case "total_bytes":
			v,vok := cbor_read_uint(r); if !vok do return {}, false, false
			out.total_bytes = v; have_bytes = true
		case "hash_prefix":
			v,vok := cbor_read_text(r); if !vok do return {}, false, false
			if valid_hash_prefix(v) {
				for i in 0..<8 do out.hash_prefix[i] = v[i]
				out.hash_prefix[8] = 0
			}
		case:
			if !cbor_skip_item(r) do return {}, false, false
		}
	}
	if !have_kind || !have_direction || !have_ts || !have_bytes do malformed = true
	if malformed do return {}, false, false
	return out, !unsupported, true
}

decode_clipboard_host :: proc(r: ^Cbor_Reader) -> (out: Clipboard_Host_State, ok: bool) {
	defer if !ok do clipboard_host_state_destroy(&out)
	n,map_ok := cbor_read_map_len(r)
	if !map_ok do return
	id: string
	have_id, have_enabled, have_text, have_image, have_supported, have_recent, have_pending: bool
	for _ in 0..<n {
		key,kok := cbor_read_text(r)
		if !kok do return
		switch key {
		case "host_id":
			v,vok := cbor_read_text(r); if !vok || len(v) == 0 do return
			id = v; have_id = true
		case "enabled":
			v,vok := cbor_read_bool(r); if !vok do return
			out.enabled = v; have_enabled = true
		case "text":
			v,vok := cbor_read_bool(r); if !vok do return
			out.text = v; have_text = true
		case "image":
			v,vok := cbor_read_bool(r); if !vok do return
			out.image = v; have_image = true
		case "supported":
			v,vok := cbor_read_bool(r); if !vok do return
			out.supported = v; have_supported = true
		case "recent":
			alen,aok := cbor_read_array_len(r); if !aok do return
			have_recent = true
			for _ in 0..<alen {
				entry,keep,eok := decode_clipboard_entry(r)
				if !eok do return
				if keep && out.recent_len < len(out.recent) {
					out.recent[out.recent_len] = entry
					out.recent_len += 1
				}
			}
		case "auto_fetch_files":
			v,vok := cbor_read_bool(r); if !vok do return
			out.auto_fetch_files = v
		case "pending_files":
			if have_pending do return
			alen,aok := cbor_read_array_len(r); if !aok || alen < 0 || alen > 64 || len(out.pending_files)+alen > 64 do return
			have_pending = true
			for _ in 0..<alen {
				offer,offer_ok := decode_clipboard_file_offer(r)
				if !offer_ok do return
				append(&out.pending_files,offer)
			}
		case:
			if !cbor_skip_item(r) do return
		}
	}
	ok = have_id && have_enabled && have_text && have_image && have_supported && have_recent
	if ok do out.host_id = clone_str(id)
	return out, ok
}

parse_policy_trigger :: proc(s: string) -> Policy_Trigger {
	switch s {
	case "master_usb_arrived": return .Usb_Arrived
	case "master_display_off": return .Display_Off
	case "master_session_unlocked": return .Session_Unlocked
	case "master_session_locked": return .Session_Locked
	case "master_lid_closed": return .Lid_Closed
	}
	return .Unknown
}

decode_policy_state :: proc(r: ^Cbor_Reader) -> (out: Policy_State, ok: bool) {
	defer if !ok do policy_state_destroy(&out)
	n,map_ok := cbor_read_map_len(r)
	if !map_ok do return
	id: string
	have_id, have_trigger, have_count: bool
	declared_actions: u64
	seen_actions := -1
	seen_action_specs := -1
	action_specs_invalid := false
	for _ in 0..<n {
		key,kok := cbor_read_text(r)
		if !kok do return
		switch key {
		case "id":
			v,vok := cbor_read_text(r); if !vok || len(v) == 0 do return
			id = v; have_id = true
		case "trigger":
			v,vok := cbor_read_text(r); if !vok do return
			out.trigger = parse_policy_trigger(v); have_trigger = true
		case "actions_count":
			v,vok := cbor_read_uint(r); if !vok do return
			declared_actions = v; have_count = true
		case "enabled":
			v,vok := cbor_read_bool(r); if !vok do return
			out.enabled = v; out.has_enabled = true
		case "match_vid_pid":
			v,vok := cbor_read_text(r); if !vok || !valid_bounded_text(v,64) do return
			delete(out.match_vid_pid); out.match_vid_pid = clone_str(v)
		case "coalesce_ms":
			v,vok := cbor_read_uint(r); if !vok do return
			out.coalesce_ms = v; out.has_coalesce_ms = true
		case "last_triggered_at":
			v,vok := cbor_read_text(r); if !vok || !valid_bounded_text(v,64) do return
			delete(out.last_triggered_at); out.last_triggered_at = clone_str(v)
		case "action_specs":
			if seen_action_specs >= 0 do return
			alen,aok := cbor_read_array_len(r); if !aok || alen < 0 || alen > 32 do return
			seen_action_specs = alen
			out.has_action_specs = alen > 0
			for _ in 0..<alen {
				action,aok := decode_policy_action_spec(r)
				if !aok do return
				if action.kind == .Unknown {
					out.has_action_specs = false
					out.known_actions = false
					action_specs_invalid = true
					policy_action_spec_destroy(&action)
				} else {
					append(&out.action_specs,action)
				}
			}
		case "actions":
			alen,aok := cbor_read_array_len(r); if !aok do return
			out.known_actions = true
			seen_actions = alen
			for _ in 0..<alen {
				v,vok := cbor_read_text(r); if !vok do return
				switch v {
				case "ddc_switch": out.actions |= Policy_Actions{.Ddc}
				case "display_sleep": out.actions |= Policy_Actions{.Sleep}
				case "display_wake": out.actions |= Policy_Actions{.Wake}
				case "custom_hook": out.actions |= Policy_Actions{.Hook}
				case: out.known_actions = false
				}
			}
		case:
			if !cbor_skip_item(r) do return
		}
	}
	if seen_actions >= 0 && (seen_actions == 0 || u64(seen_actions) != declared_actions) {
		out.known_actions = false
		out.actions = {}
	}
	if seen_action_specs >= 0 && (seen_action_specs == 0 || u64(seen_action_specs) != declared_actions) {
		action_specs_invalid = true
		out.has_action_specs = false
		out.known_actions = false
		out.actions = {}
		for &action in out.action_specs do policy_action_spec_destroy(&action)
		clear(&out.action_specs)
	}
	if action_specs_invalid {
		out.has_action_specs = false
		out.known_actions = false
		out.actions = {}
		for &action in out.action_specs do policy_action_spec_destroy(&action)
		clear(&out.action_specs)
	}
	if out.has_action_specs {
		out.actions = {}
		out.known_actions = true
		for action in out.action_specs {
			switch action.kind {
			case .Ddc: out.actions |= Policy_Actions{.Ddc}
			case .Sleep: out.actions |= Policy_Actions{.Sleep}
			case .Wake: out.actions |= Policy_Actions{.Wake}
			case .Hook: out.actions |= Policy_Actions{.Hook}
			case .Unknown:
			}
		}
	}
	ok = have_id && have_trigger && have_count
	if ok do out.id = clone_str(id)
	return out, ok
}

parse_r5_event_kind :: proc(s: string) -> R5_Event_Kind {
	switch s {
	case "channel_online": return .Channel_Online
	case "channel_offline": return .Channel_Offline
	case "channel_switched": return .Channel_Switched
	case "display_changed": return .Display_Changed
	case "clipboard_received": return .Clipboard_Received
	case "clipboard_sent": return .Clipboard_Sent
	case "policy_triggered": return .Policy_Triggered
	case "host_added": return .Host_Added
	case "config_rejected": return .Config_Rejected
	}
	return .Unknown
}

decode_r5_event :: proc(r: ^Cbor_Reader) -> (out: R5_Event, ok: bool) {
	n,map_ok := cbor_read_map_len(r)
	if !map_ok do return
	have_id, have_ts, have_kind: bool
	for _ in 0..<n {
		key,kok := cbor_read_text(r)
		if !kok do return
		switch key {
		case "id":
			v,vok := cbor_read_uint(r); if !vok do return
			out.id = v; have_id = true
		case "timestamp_ms":
			v,vok := cbor_read_uint(r); if !vok do return
			out.timestamp_ms = v; have_ts = true
		case "kind":
			v,vok := cbor_read_text(r); if !vok do return
			out.kind = parse_r5_event_kind(v); have_kind = true
		case "clipboard_kind":
			v,vok := cbor_read_text(r); if !vok do return
			kind,kok2 := parse_clipboard_kind_wire(v)
			if kok2 {
				out.clipboard_kind = kind
				out.has_clipboard_kind = true
			}
		case "total_bytes":
			v,vok := cbor_read_uint(r); if !vok do return
			out.total_bytes = v; out.has_total_bytes = true
		case:
			if !cbor_skip_item(r) do return
		}
	}
	ok = have_id && have_ts && have_kind && out.id != 0
	return out, ok
}

strict_decimal_u64 :: proc(s: string) -> (u64, bool) {
	if len(s) == 0 do return 0, false
	v: u64
	for i in 0..<len(s) {
		ch := s[i]
		if ch < '0' || ch > '9' do return 0, false
		digit := u64(ch-'0')
		if v > (max(u64)-digit)/10 do return 0, false
		v = v*10+digit
	}
	return v, true
}

store_clipboard_host :: proc(c: ^Live_Client, row: Clipboard_Host_State, op_key: string) -> bool {
	if len(op_key) == 0 || row.host_id != op_key do return false
	for i in 0..<len(c.clipboard) {
		if c.clipboard[i].host_id == row.host_id {
			clipboard_host_state_destroy(&c.clipboard[i])
			c.clipboard[i] = row
			return true
		}
	}
	append(&c.clipboard,row)
	return true
}

store_policy_state :: proc(c: ^Live_Client, row: Policy_State, op_key: string) -> bool {
	if len(op_key) == 0 || row.id != op_key do return false
	for i in 0..<len(c.policies) {
		if c.policies[i].id == row.id {
			policy_state_destroy(&c.policies[i])
			c.policies[i] = row
			return true
		}
	}
	append(&c.policies,row)
	return true
}

store_r5_event :: proc(c: ^Live_Client, row: R5_Event, op_key: string) -> bool {
	key_id,key_ok := strict_decimal_u64(op_key)
	if !key_ok || key_id != row.id || row.id == 0 do return false
	for i in 0..<len(c.events) {
		if c.events[i].id == row.id {
			c.events[i] = row
			return true
		}
	}
	pos := len(c.events)
	for e,i in c.events {
		if row.id > e.id { pos = i; break }
	}
	append(&c.events,row)
	for i := len(c.events)-1; i > pos; i -= 1 do c.events[i] = c.events[i-1]
	c.events[pos] = row
	for len(c.events) > 64 do ordered_remove(&c.events,len(c.events)-1)
	return true
}

remove_r5_row :: proc(c: ^Live_Client, topic: Topic, op_key: string) {
	#partial switch topic {
	case .Clipboard:
		for i in 0..<len(c.clipboard) {
			if c.clipboard[i].host_id == op_key {
				clipboard_host_state_destroy(&c.clipboard[i])
				ordered_remove(&c.clipboard,i)
				return
			}
		}
	case .Policies:
		for i in 0..<len(c.policies) {
			if c.policies[i].id == op_key {
				policy_state_destroy(&c.policies[i])
				ordered_remove(&c.policies,i)
				if c.policy_editor.selected_id == op_key && !c.policy_editor.dirty do live_policy_editor_open(c)
				return
			}
		}
	case .Events:
		id,ok := strict_decimal_u64(op_key)
		if !ok do return
		for i in 0..<len(c.events) {
			if c.events[i].id == id {
				ordered_remove(&c.events,i)
				return
			}
		}
	case:
	}
}

decode_r5_section :: proc(c: ^Live_Client, topic: Topic, raw: []u8) -> bool {
	r := cbor_reader_init(raw)
	n,map_ok := cbor_read_map_len(&r)
	if !map_ok do return false
	have_items := false
	for _ in 0..<n {
		key,kok := cbor_read_text(&r)
		if !kok do return false
		if key == "items" {
			alen,aok := cbor_read_array_len(&r); if !aok do return false
			have_items = true
			for _ in 0..<alen {
				#partial switch topic {
				case .Clipboard:
					row,rok := decode_clipboard_host(&r)
					if !rok do return false
					append(&c.clipboard,row)
				case .Policies:
					row,rok := decode_policy_state(&r)
					if !rok do return false
					append(&c.policies,row)
				case .Events:
					row,rok := decode_r5_event(&r)
					if !rok do return false
					key := fmt.tprintf("%d",row.id)
					if !store_r5_event(c,row,key) do return false
				case:
					if !cbor_skip_item(&r) do return false
				}
			}
		} else if !cbor_skip_item(&r) do return false
	}
	return have_items
}

live_apply_r5_op :: proc(c: ^Live_Client, topic: Topic, op: Delta_Op_Kind, op_key: string, val_raw: []u8) -> bool {
	if topic == .Clipboard do c.has_clipboard_topic = true
	if topic == .Policies do c.has_policies_topic = true
	if topic == .Events do c.has_events_topic = true
	if op == .Remove {
		remove_r5_row(c,topic,op_key)
		return true
	}
	if op != .Upsert || len(val_raw) == 0 do return false
	r := cbor_reader_init(val_raw)
	#partial switch topic {
	case .Clipboard:
		row,ok := decode_clipboard_host(&r)
		if !ok do return false
		if !store_clipboard_host(c,row,op_key) {
			clipboard_host_state_destroy(&row)
			return false
		}
	case .Policies:
		row,ok := decode_policy_state(&r)
		if !ok do return false
		if !store_policy_state(c,row,op_key) {
			policy_state_destroy(&row)
			return false
		}
			if !c.policy_editor.is_new && c.policy_editor.selected_id == op_key && !c.policy_editor.dirty {
				if p := find_policy(c,op_key); p != nil do policy_editor_load_state(c,p)
			}
	case .Events:
		row,ok := decode_r5_event(&r)
		if !ok do return false
		if !store_r5_event(c,row,op_key) do return false
	case:
		return false
	}
	return true
}

encode_clipboard_settings_frame :: proc(req_id: [16]u8, host_id: string, key: Clipboard_Setting, value: bool, allocator := context.temp_allocator) -> ([]u8, bool) {
	if len(host_id) == 0 do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p,2)
	cbor_write_text(&p,"host_id")
	cbor_write_text(&p,host_id)
	switch key {
	case .Master: cbor_write_text(&p,"enabled")
	case .Text: cbor_write_text(&p,"text")
	case .Image: cbor_write_text(&p,"image")
	case .Auto_Fetch: cbor_write_text(&p,"auto_fetch_files")
	}
	cbor_write_bool(&p,value)
	return encode_local_request_frame(req_id,"at_least_once","clipboard.settings",p.buf[:],allocator)
}

encode_policy_set_enabled_frame :: proc(req_id: [16]u8, id: string, enabled: bool, allocator := context.temp_allocator) -> ([]u8, bool) {
	if len(id) == 0 do return nil, false
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p,2)
	cbor_write_text(&p,"id")
	cbor_write_text(&p,id)
	cbor_write_text(&p,"enabled")
	cbor_write_bool(&p,enabled)
	return encode_local_request_frame(req_id,"at_least_once","policy.set_enabled",p.buf[:],allocator)
}

find_host_summary :: proc(c: ^Live_Client, id: string) -> ^Host_Summary {
	for &h in c.hosts {
		if h.id == id do return &h
	}
	return nil
}

find_clipboard_row :: proc(c: ^Live_Client, id: string) -> ^Clipboard_Host_State {
	for &h in c.clipboard {
		if h.host_id == id do return &h
	}
	return nil
}

configured_enabled_mac :: proc(c: ^Live_Client, host_id: string) -> bool {
	h := find_host_summary(c,host_id)
	return h != nil && h.os == .Macos && h.enabled
}

selected_clipboard_host :: proc(c: ^Live_Client) -> ^Clipboard_Host_State {
	if len(c.selected_host_id) == 0 || c.selected_host_id == "master-windows" do return nil
	return find_clipboard_row(c,c.selected_host_id)
}

settings_clipboard_host :: proc(c: ^Live_Client) -> ^Clipboard_Host_State {
	if h := find_host_summary(c,c.selected_host_id); h != nil && h.os == .Macos {
		return find_clipboard_row(c,c.selected_host_id)
	}
	count := 0
	host_id: string
	for host in c.hosts {
		if host.os == .Macos && host.enabled {
			count += 1
			host_id = host.id
		}
	}
	if count != 1 do return nil
	return find_clipboard_row(c,host_id)
}

format_bytes :: proc(v: u64) -> string {
	if v < 1024 do return fmt.tprintf("%d B",v)
	if v < 1024*1024 do return fmt.tprintf("%.1f KiB",f64(v)/1024)
	return fmt.tprintf("%.1f MiB",f64(v)/(1024*1024))
}

format_clipboard_age :: proc(timestamp_ms: u64) -> string {
	// ws-local timestamps are Unix milliseconds.
	now_ms := u64(time.to_unix_nanoseconds(time.now())/1_000_000)
	delta_ms := now_ms-timestamp_ms if now_ms > timestamp_ms else 0
	sec := delta_ms/1000
	if sec < 60 do return fmt.tprintf("%d 秒",sec)
	minutes := sec/60
	if minutes < 60 do return fmt.tprintf("%d 分钟",minutes)
	hours := minutes/60
	if hours < 24 do return fmt.tprintf("%d 小时",hours)
	return fmt.tprintf("%d 天",hours/24)
}

format_event_time :: proc(timestamp_ms: u64) -> string {
	// ws-local timestamps are Unix milliseconds.
	sec := timestamp_ms/1000
	h := (sec/3600)%24
	m := (sec/60)%60
	s := sec%60
	return fmt.tprintf("%02d:%02d:%02d",h,m,s)
}

policy_trigger_text :: proc(trigger: Policy_Trigger) -> cstring {
	switch trigger {
	case .Usb_Arrived: return "USB Hub 到达"
	case .Display_Off: return "本机熄屏"
	case .Session_Unlocked: return "本机解锁"
	case .Session_Locked: return "本机锁屏"
	case .Lid_Closed: return "本机合盖"
	case .Unknown: return "未知触发器"
	}
	return "未知触发器"
}

policy_trigger_icon :: proc(trigger: Policy_Trigger) -> ui.Icon {
	switch trigger {
	case .Usb_Arrived: return .Usb
	case .Display_Off: return .Moon
	case .Session_Unlocked: return .Unlock
	case .Session_Locked: return .Lock
	case .Lid_Closed: return .Laptop
	case .Unknown: return .Warning
	}
	return .Warning
}

policy_action_projection :: proc(actions: Policy_Actions, known: bool) -> (cstring, ui.Icon) {
	count := 0
	last: Policy_Action
	for a in Policy_Action {
		if a in actions { count += 1; last = a }
	}
	if !known {
		if count > 0 do return "多项动作", .Sliders
		return "未知动作", .Warning
	}
	if count == 1 {
		switch last {
		case .Ddc: return "切换显示输入", .Monitor
		case .Sleep: return "远端熄屏", .Moon
		case .Wake: return "唤醒远端", .Sun
		case .Hook: return "自定义动作", .Adjustments
		case .Unknown: return "未知动作", .Warning
		}
	}
	if count > 1 do return "多项动作", .Sliders
	return "未知动作", .Warning
}

project_clipboard :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	row := selected_clipboard_host(c)
	row_host := find_host_summary(c,c.selected_host_id)
	if row != nil && row_host != nil && row_host.os == .Macos && c.connected {
		configured := configured_enabled_mac(c,row.host_id)
		editable := row.supported && configured
		s.has_clipboard = true
		s.clipboard_master = row.enabled
		s.clipboard_text = row.text
		s.clipboard_image = row.image
		s.clipboard_auto_fetch = row.auto_fetch_files
		s.clipboard_editable = editable
		s.clipboard_text_editable = configured && row.enabled && (row.supported || row.text)
		s.clipboard_image_editable = configured && row.enabled && (row.supported || row.image)
		s.clipboard_file_editable = clipboard_file_editable(c,row)
		entries := make([]ui.Clipboard_Entry_View,row.recent_len+len(row.pending_files),context.temp_allocator)
		written := 0
		for offer in row.pending_files {
			entries[written] = clipboard_file_offer_view(offer)
			written += 1
		}
		for i in 0..<row.recent_len {
			entry := row.recent[i]
			hash: cstring
			if entry.hash_prefix[0] != 0 do hash = temp_cstr(string(entry.hash_prefix[:8]))
			entries[written] = {
				kind = entry.kind,
				direction = entry.direction,
				size = temp_cstr(format_bytes(entry.total_bytes)),
				age = temp_cstr(format_clipboard_age(entry.timestamp_ms)),
				hash_prefix = hash,
			}
			if entry.kind == .File {
				entries[written].name = "文件"
				entries[written].file_state = .Completed
			}
			written += 1
		}
		s.clipboard_entries = entries[:written]
	}

	chosen := settings_clipboard_host(c)
	configured := chosen != nil && configured_enabled_mac(c,chosen.host_id)
	s.clipboard_settings_editable = c.connected && configured && (chosen.supported || chosen.enabled)
	s.clipboard_settings_master = chosen.enabled if chosen != nil else false
	s.clipboard_settings_text = chosen.text if chosen != nil else false
	s.clipboard_settings_image = chosen.image if chosen != nil else false
	s.clipboard_settings_auto_fetch = chosen.auto_fetch_files if chosen != nil else false
	s.clipboard_settings_file_editable = clipboard_file_editable(c,chosen)
	if chosen != nil {
		s.clipboard_settings_text_editable = s.clipboard_settings_editable && chosen.enabled && (chosen.supported || chosen.text)
		s.clipboard_settings_image_editable = s.clipboard_settings_editable && chosen.enabled && (chosen.supported || chosen.image)
	}
	if chosen != nil {
		host := find_host_summary(c,chosen.host_id)
		label := chosen.host_id
		if host != nil && len(host.label) > 0 do label = host.label
		s.clipboard_peer = temp_cstr(label)
	} else {
		s.clipboard_peer = "未配置"
	}

	first_unsupported: ^Clipboard_Host_State
	for &row2 in c.clipboard {
		if !row2.supported && find_host_summary(c,row2.host_id) != nil && (chosen == nil || row2.host_id != chosen.host_id) {
			first_unsupported = &row2
			break
		}
	}
	count := 0
	if chosen != nil do count += 1
	if first_unsupported != nil do count += 1
	if count > 0 {
		views := make([]ui.Clipboard_Host_View,count,context.temp_allocator)
		idx := 0
		if chosen != nil {
			host := find_host_summary(c,chosen.host_id)
			label := chosen.host_id
			if host != nil && len(host.label) > 0 do label = host.label
			permission := c.clipboard_privacy if c.clipboard_privacy_host == chosen.host_id else ui.Clipboard_Permission_View.Unknown
			views[idx] = {name=temp_cstr(label),supported=chosen.supported,text=chosen.enabled && chosen.text,image=chosen.enabled && chosen.image,file=chosen.enabled && chosen.auto_fetch_files,permission=permission}
			idx += 1
		}
		if first_unsupported != nil {
			host := find_host_summary(c,first_unsupported.host_id)
			label := first_unsupported.host_id
			if host != nil && len(host.label) > 0 do label = host.label
			views[idx] = {name=temp_cstr(label),supported=false,text=false,image=false,file=false,permission=.Unknown}
		}
		s.clipboard_hosts = views
	}
}

project_policies :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	if !c.connected || !c.has_policies_topic || len(c.policies) == 0 do return
	rows := make([]ui.Policy_Row_View,len(c.policies),context.temp_allocator)
	for p,i in c.policies {
		action_text,action_icon := policy_action_projection(p.actions,p.known_actions)
		sleep := .Sleep in p.actions
		rows[i] = {
			id = temp_cstr(p.id),
			trigger = policy_trigger_text(p.trigger),
			action = action_text,
			trigger_icon = policy_trigger_icon(p.trigger),
			action_icon = action_icon,
			enabled = p.has_enabled && p.enabled,
			can_enable = p.has_enabled && p.known_actions && (!sleep || p.enable_preflight == .Allowed),
			display_sleep = sleep,
			custom_hook = .Hook in p.actions,
			last_triggered = temp_cstr(p.last_triggered_at),
		}
	}
	s.has_policies = true
	s.policies = rows
}

event_base_text :: proc(kind: R5_Event_Kind) -> cstring {
	switch kind {
	case .Channel_Online: return "信道已上线"
	case .Channel_Offline: return "信道已离线"
	case .Channel_Switched: return "活动端点已切换"
	case .Display_Changed: return "视频源已变更"
	case .Clipboard_Received: return "已接收剪贴板"
	case .Clipboard_Sent: return "已发送剪贴板"
	case .Policy_Triggered: return "策略已触发"
	case .Host_Added: return "主机已添加"
	case .Config_Rejected: return "配置已拒绝"
	case .Unknown: return "未知事件"
	}
	return "未知事件"
}

event_category :: proc(kind: R5_Event_Kind) -> ui.Event_Category {
	switch kind {
	case .Channel_Online, .Channel_Offline, .Channel_Switched: return .Channel
	case .Display_Changed: return .Display
	case .Clipboard_Received, .Clipboard_Sent: return .Clipboard
	case .Policy_Triggered: return .Policy
	case .Host_Added: return .Host
	case .Config_Rejected, .Unknown: return .Warning
	}
	return .Warning
}

project_events :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	if !c.connected || !c.has_events_topic || len(c.events) == 0 do return
	count := min(len(c.events),5)
	rows := make([]ui.Event_Row_View,count,context.temp_allocator)
	written := 0
	for e in c.events {
		if written >= count do break
		if e.kind == .Unknown do continue
		summary := string(event_base_text(e.kind))
		if e.kind == .Clipboard_Received || e.kind == .Clipboard_Sent {
			if e.has_clipboard_kind && e.has_total_bytes {
				kind_text := "文本" if e.clipboard_kind == .Text else ("图片" if e.clipboard_kind == .Image else "文件")
				summary = fmt.tprintf("%s · %s · %s",summary,kind_text,format_bytes(e.total_bytes))
			} else if e.has_total_bytes {
				summary = fmt.tprintf("%s · %s",summary,format_bytes(e.total_bytes))
			} else if e.has_clipboard_kind {
				kind_text := "文本" if e.clipboard_kind == .Text else ("图片" if e.clipboard_kind == .Image else "文件")
				summary = fmt.tprintf("%s · %s",summary,kind_text)
			}
		}
		rows[written] = {
			category = event_category(e.kind),
			time = temp_cstr(format_event_time(e.timestamp_ms)),
			summary = temp_cstr(summary),
		}
		written += 1
	}
	if written > 0 {
		s.has_events = true
		s.events = rows[:written]
	}
}

live_project_r5 :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	project_clipboard(c,s)
	project_policies(c,s)
	live_project_r6_policies(c,s)
	project_events(c,s)
}

find_policy :: proc(c: ^Live_Client, id: string) -> ^Policy_State {
	for &p in c.policies {
		if p.id == id do return &p
	}
	return nil
}

live_update_policy_preflight :: proc(c: ^Live_Client, visible: bool) {
	if !visible {
		if c.policy_preflight_visible {
			for &p in c.policies {
				p.enable_preflight = .Unknown
				p.enable_preflight_id = {}
			}
			c.policy_preflight_visible = false
		}
		return
	}
	if !c.connected || live_bootstrap_in_flight(c) do return
	c.policy_preflight_visible = true
	for p in c.policies {
		if p.enable_preflight == .Pending do return
	}
	for &p in c.policies[:min(len(c.policies), ui.Policy_Max_Rows)] {
		if !p.has_enabled || p.enabled || !p.known_actions || !(.Sleep in p.actions) || p.enable_preflight != .Unknown do continue
		req_id := gen_request_id()
		params := cbor_writer_init(context.temp_allocator)
		defer cbor_writer_destroy(&params)
		cbor_write_map(&params, 1)
		cbor_write_text(&params, "id")
		cbor_write_text(&params, p.id)
		frame, ok := encode_local_request_frame(req_id, "at_least_once", "policy.check_enable", params.buf[:], context.temp_allocator)
		p.enable_preflight = .Pending if ok else .Denied
		p.enable_preflight_id = req_id
		live_send_frame(c, frame, ok)
		return
	}
}

policy_preflight_result :: proc(raw: []u8, rule_id: string) -> bool {
	r := cbor_reader_init(raw)
	n, ok := cbor_read_map_len(&r)
	if !ok do return false
	have_id, have_allowed, allowed: bool
	for _ in 0..<n {
		key, key_ok := cbor_read_text(&r)
		if !key_ok do return false
		switch key {
		case "id":
			id, id_ok := cbor_read_text(&r)
			if have_id || !id_ok || id != rule_id do return false
			have_id = true
		case "allowed":
			value, value_ok := cbor_read_bool(&r)
			if have_allowed || !value_ok do return false
			have_allowed = true
			allowed = value
		case:
			if !cbor_skip_item(&r) do return false
		}
	}
	return have_id && have_allowed && allowed && r.pos == len(r.data)
}

live_handle_policy_preflight_response :: proc(c: ^Live_Client, resp: Response_Envelope) -> bool {
	if resp.method != "policy.check_enable" do return false
	for &p in c.policies {
		if p.enable_preflight != .Pending || p.enable_preflight_id != resp.request_id do continue
		p.enable_preflight = .Allowed if resp.ok && policy_preflight_result(resp.result_raw, p.id) else .Denied
		p.enable_preflight_id = {}
		break
	}
	return true
}

clipboard_write_host :: proc(c: ^Live_Client, settings_source, enabled: bool) -> ^Clipboard_Host_State {
	row := settings_clipboard_host(c) if settings_source else selected_clipboard_host(c)
	if row == nil || !configured_enabled_mac(c,row.host_id) do return nil
	if !row.supported && (enabled || !row.enabled) do return nil
	return row
}

live_handle_r5_intent :: proc(c: ^Live_Client, intent: ui.Intent) {
	if !c.connected do return
	#partial switch intent.kind {
	case .Clipboard_Master, .Clipboard_Text, .Clipboard_Image, .Clipboard_Toggle_Auto_Fetch:
		row := clipboard_write_host(c,intent.clipboard_settings,intent.enabled)
		if row == nil do return
		setting: Clipboard_Setting
		#partial switch intent.kind {
		case .Clipboard_Master: setting = .Master
		case .Clipboard_Text:
			if !row.enabled do return
			setting = .Text
		case .Clipboard_Image:
			if !row.enabled do return
			setting = .Image
		case .Clipboard_Toggle_Auto_Fetch:
			if intent.enabled && !clipboard_host_online(c,row.host_id) do return
			setting = .Auto_Fetch
		}
		frame,ok := encode_clipboard_settings_frame(gen_request_id(),row.host_id,setting,intent.enabled,context.temp_allocator)
		live_send_frame(c,frame,ok)
	case .Clipboard_Pull_File:
		live_clipboard_pull(c,intent)
	case .Set_Policy:
		if intent.rule_id == nil do return
		id := string(intent.rule_id)
		rule := find_policy(c,id)
		if rule == nil || !rule.has_enabled do return
		sleep := .Sleep in rule.actions
		if intent.enabled && (!rule.known_actions || (sleep && rule.enable_preflight != .Allowed)) do return
		frame,ok := encode_policy_set_enabled_frame(gen_request_id(),id,intent.enabled,context.temp_allocator)
		if ok && sleep && intent.enabled do rule.enable_preflight = .Denied
		live_send_frame(c,frame,ok)
	case:
	}
}
