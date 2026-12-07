// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import "core:strings"
import win32 "core:sys/windows"
import ui "../ui"

Pending_Pair :: struct {
	active:  bool,
	req_id:  [16]u8,
	host_id: string,
	mode:    Stream_Display_Mode,
}

Live_Client :: struct {
	pipe:                 Pipe_Client,
	initialized:          bool,
	connected:            bool,
	tray_hidden:          bool,
	seq:                  u64,
	local_name:           string,
	hosts:                [dynamic]Host_Summary,
	channels:             [dynamic]Channel_Snapshot,
	displays:             [dynamic]Display_State,
	health:               [dynamic]Health_Entry,
	clipboard:            [dynamic]Clipboard_Host_State,
	policies:             [dynamic]Policy_State,
	events:               [dynamic]R5_Event,
	has_clipboard_topic:  bool,
	has_policies_topic:   bool,
	has_events_topic:     bool,
	clipboard_privacy_host: string,
	clipboard_privacy: ui.Clipboard_Permission_View,
	clipboard_privacy_pending: bool,
	clipboard_privacy_request: [16]u8,
	legacy_subscription_tried: bool,
	selected_host_id:     string,
	selected_nav:         ui.Nav,
	selected_stream_mode: ui.Stream_Mode,
	stream_mode_user_set: bool,
	pending_pair:         Pending_Pair,
	bootstrap:            Bootstrap_State,
	endpoint_view:        Endpoint_View_Session,
	discover:             Discover_State,
	discover_pair:        Discover_Pair_State,
	discover_merge:       Discover_Merge_State,
	clipboard_pull:       Clipboard_Pull_State,
	policy_editor:        Policy_Editor_State,
	policy_page_open:     bool,
	policy_preflight_visible: bool,
	dirty:                bool,
	test_send_fn:         proc(ctx: rawptr, frame: []u8) -> bool,
	test_send_ctx:        rawptr,
}

live_local_entries := [?]ui.Nav{.Display}
live_mac_entries := [?]ui.Nav{.Overview, .Display, .Stream, .Clipboard}
live_linux_entries := [?]ui.Nav{.Overview, .Display, .Stream}
live_linux_no_display_entries := [?]ui.Nav{.Overview, .Stream}

live_client_init :: proc(c: ^Live_Client, pipe_suffix: string = "", agent_exe: string = "") -> bool {
	c^ = {}
	c.bootstrap.step = -1
	c.local_name = local_hostname()
	c.selected_nav = .Display
	c.selected_stream_mode = .Windowed
	c.discover_pair.remaining = 3
	if !pipe_client_init(&c.pipe, pipe_suffix, agent_exe) {
		delete(c.local_name)
		c.local_name = ""
		return false
	}
	c.initialized = true
	return true
}

live_client_destroy :: proc(c: ^Live_Client) {
	if !c.initialized {
		return
	}
	live_client_clear_state(c)
	pipe_client_destroy(&c.pipe)
	delete(c.hosts)
	delete(c.channels)
	delete(c.displays)
	delete(c.health)
	delete(c.clipboard)
	delete(c.policies)
	delete(c.events)
	delete(c.clipboard_privacy_host)
	delete(c.selected_host_id)
	delete(c.local_name)
	c^ = {}
}

live_clear_clipboard_privacy :: proc(c: ^Live_Client) {
	delete(c.clipboard_privacy_host)
	c.clipboard_privacy_host = ""
	c.clipboard_privacy = .Unknown
	c.clipboard_privacy_pending = false
	c.clipboard_privacy_request = {}
}

live_client_clear_state :: proc(c: ^Live_Client) {
	c.connected = false
	c.seq = 0
	for &h in c.hosts do host_summary_destroy(&h)
	clear(&c.hosts)
	for &ch in c.channels do channel_snapshot_destroy(&ch)
	clear(&c.channels)
	for &d in c.displays do display_state_destroy(&d)
	clear(&c.displays)
	for &he in c.health do health_entry_destroy(&he)
	clear(&c.health)
	delete(c.pending_pair.host_id)
	c.pending_pair = {}
	live_clear_r5(c)
	live_clear_r6_discover(c)
	live_clear_r6_clipboard(c)
	live_clear_r6_policies(c)
	live_clear_clipboard_privacy(c)
	clear_bootstrap(&c.bootstrap)
	live_close_endpoints(c)
	c.dirty = true
}

live_client_set_hidden :: proc(c: ^Live_Client, hidden: bool) {
	if !c.initialized {
		return
	}
	c.tray_hidden = hidden
	if hidden {
		live_update_policy_preflight(c, false)
		// Zero polling while hidden in tray: cancel reconnect timer if disconnected.
		pipe_client_cancel_timer(&c.pipe)
	} else if !c.connected && !c.pipe.timer_armed {
		pipe_client_arm_timer(&c.pipe, 100)
	}
}

live_client_try_connect :: proc(c: ^Live_Client) -> bool {
	if !c.initialized {
		return false
	}
	if c.connected {
		return true
	}
	if pipe_client_connect(&c.pipe) {
		c.connected = true
		c.dirty = true
		if !pipe_client_start_read(&c.pipe, live_on_frame_cb, c) {
			live_client_handle_disconnect(c)
			return false
		}
		return true
	}
	if !c.tray_hidden {
		delay := c.pipe.backoff_ms
		c.pipe.backoff_ms = min(c.pipe.backoff_ms * 2, 5000)
		pipe_client_arm_timer(&c.pipe, delay)
	}
	return false
}

live_client_handle_disconnect :: proc(c: ^Live_Client) {
	pipe_client_disconnect(&c.pipe)
	live_client_clear_state(c)
	c.legacy_subscription_tried = false
	if !c.tray_hidden {
		delay := c.pipe.backoff_ms
		c.pipe.backoff_ms = min(c.pipe.backoff_ms * 2, 5000)
		pipe_client_arm_timer(&c.pipe, delay)
	}
}

// Returns waitable IPC handles for MsgWaitForMultipleObjectsEx:
// - When connected: ONLY read_event (zero polling, wakes immediately on snapshot/delta even in tray).
// - When disconnected & visible: ONLY reconnect_timer (backoff timer).
// - When disconnected & hidden in tray: 0 handles (zero CPU in tray).
live_client_wait_handle :: proc(c: ^Live_Client) -> (handle: win32.HANDLE, is_read: bool, has: bool) {
	if !c.initialized {
		return nil, false, false
	}
	if c.connected && pipe_client_is_connected(&c.pipe) {
		return c.pipe.read_event, true, true
	}
	if !c.tray_hidden && c.pipe.timer_armed {
		return c.pipe.reconnect_timer, false, true
	}
	return nil, false, false
}

live_client_on_read_ready :: proc(c: ^Live_Client) {
	if !c.initialized || !c.connected {
		return
	}
	if !pipe_client_poll_read(&c.pipe, live_on_frame_cb, c) {
		live_client_handle_disconnect(c)
		return
	}
	live_pump_bootstrap_pair(c)
}

live_client_on_timer_ready :: proc(c: ^Live_Client) {
	if !c.initialized || c.connected {
		return
	}
	c.pipe.timer_armed = false
	_ = live_client_try_connect(c)
}

@(private)
live_on_frame_cb :: proc(ctx: rawptr, payload: []u8) -> bool {
	c := (^Live_Client)(ctx)
	return live_client_handle_frame(c, payload)
}

@(private)
live_client_handle_frame :: proc(c: ^Live_Client, payload: []u8) -> bool {
	msg_type, ok := scan_message_type(payload)
	if !ok {
		return false
	}
	switch msg_type {
	case "state_snapshot":
		if !live_apply_snapshot(c, payload) {
			return false
		}
		c.dirty = true
	case "state_delta":
		if !live_apply_delta(c, payload) {
			return false
		}
		c.dirty = true
	case "resync_required":
		// Reset cached tables; the server immediately follows with a fresh StateSnapshot.
		for &h in c.hosts do host_summary_destroy(&h)
		clear(&c.hosts)
		for &ch in c.channels do channel_snapshot_destroy(&ch)
		clear(&c.channels)
		for &d in c.displays do display_state_destroy(&d)
		clear(&c.displays)
		for &he in c.health do health_entry_destroy(&he)
		clear(&c.health)
		live_clear_r5(c)
		live_clear_r6_discover(c)
		live_clear_r6_clipboard(c)
		// A resync is subscription-cache invalidation on the same live pipe, not a
		// disconnect: keep policy mutation/validation request associations alive so
		// their responses can still settle. True disconnects clear them below.
		live_clear_clipboard_privacy(c)
		live_invalidate_endpoint_evidence(c)
		c.seq = 0
		c.dirty = true
	case "bootstrap_progress":
		if !live_bootstrap_progress(c,payload) do return false
		c.dirty = true
	case "response":
		resp, rok := decode_response_envelope(payload)
		if !rok {
			return false
		}
		live_handle_response(c, resp)
		c.dirty = true
	case:
		// Forward-compatible: ignore unknown envelope types.
	}
	return true
}

@(private)
valid_spki_pin :: proc(s: string) -> bool {
	if len(s) != 64 do return false
	for ch in s {
		if !(ch >= '0' && ch <= '9' || ch >= 'a' && ch <= 'f') do return false
	}
	return true
}

@(private)
decode_clipboard_privacy_result :: proc(raw: []u8) -> (host_id, policy: string, has_policy, ok: bool) {
	r := cbor_reader_init(raw)
	n,mok := cbor_read_map_len(&r)
	if !mok do return {}, {}, false, false
	have_host, have_onsite := false, false
	for _ in 0..<n {
		key,kok := cbor_read_text(&r); if !kok do return {}, {}, false, false
		switch key {
		case "host_id":
			v,vok := cbor_read_text(&r); if !vok do return {}, {}, false, false
			host_id = v; have_host = true
		case "onsite_checklist":
			alen,aok := cbor_read_array_len(&r); if !aok do return {}, {}, false, false
			have_onsite = true
			for _ in 0..<alen {
				_,iok := cbor_read_text(&r); if !iok do return {}, {}, false, false
			}
		case "privacy":
			if r.pos < len(r.data) && r.data[r.pos] == 0xf6 {
				r.pos += 1
			} else {
				pn,pok := cbor_read_map_len(&r); if !pok do return {}, {}, false, false
				for _ in 0..<pn {
					pk,pkok := cbor_read_text(&r); if !pkok do return {}, {}, false, false
					if pk == "mac" {
						if r.pos < len(r.data) && r.data[r.pos] == 0xf6 {
							r.pos += 1
						} else {
							mn,mmok := cbor_read_map_len(&r); if !mmok do return {}, {}, false, false
							for _ in 0..<mn {
								mk,mkok := cbor_read_text(&r); if !mkok do return {}, {}, false, false
								if mk == "clipboard_access_policy" {
									if r.pos < len(r.data) && r.data[r.pos] == 0xf6 {
										r.pos += 1
									} else {
										v,vok := cbor_read_text(&r); if !vok do return {}, {}, false, false
										policy = v; has_policy = true
									}
								} else if !cbor_skip_item(&r) do return {}, {}, false, false
							}
						}
					} else if !cbor_skip_item(&r) do return {}, {}, false, false
				}
			}
		case:
			if !cbor_skip_item(&r) do return {}, {}, false, false
		}
	}
	return host_id, policy, has_policy, have_host && have_onsite
}

@(private)
live_handle_clipboard_privacy_response :: proc(c: ^Live_Client, resp: Response_Envelope) {
	if !c.clipboard_privacy_pending || resp.request_id != c.clipboard_privacy_request do return
	c.clipboard_privacy_pending = false
	c.clipboard_privacy = .Unknown
	if !resp.ok do return
	host_id,policy,has_policy,ok := decode_clipboard_privacy_result(resp.result_raw)
	host := find_host_summary(c,host_id)
	if !ok || host_id != c.clipboard_privacy_host || host == nil || host.os != .Macos || !host.enabled || !valid_spki_pin(host.pinned_spki_sha256) do return
	if has_policy {
		if policy == "always_allow" {
			c.clipboard_privacy = .Granted
		} else if policy == "always_deny" {
			c.clipboard_privacy = .Denied
		}
	}
}

@(private)
live_handle_response :: proc(c: ^Live_Client, resp: Response_Envelope) {
	if live_endpoint_save_response(c,resp) do return
	if live_endpoint_check_response(c,resp) do return
	if live_endpoint_onsite_response(c,resp) do return
	if live_handle_policy_preflight_response(c,resp) do return
	if live_handle_r6_discover_response(c,resp) do return
	if live_handle_r6_clipboard_response(c,resp) do return
	if live_handle_r6_policy_response(c,resp) do return
	if !resp.ok && resp.method == "state.subscribe" && resp.err_code == "invalid_params" && !c.legacy_subscription_tried {
		c.legacy_subscription_tried = true
		frame, ok := encode_subscribe_frame(gen_request_id(), context.temp_allocator, true)
		live_send_frame(c, frame, ok)
		return
	}
	if resp.method == "hosts.bootstrap" {
		live_handle_bootstrap_response(c,resp)
		return
	}
	if resp.method == "host.privacy_status" {
		live_handle_clipboard_privacy_response(c,resp)
		return
	}
	if c.pending_pair.active && resp.request_id == c.pending_pair.req_id {
		host_id := strings.clone(c.pending_pair.host_id, context.temp_allocator)
		mode := c.pending_pair.mode
		delete(c.pending_pair.host_id)
		c.pending_pair = {}

		if resp.ok && !live_bootstrap_in_flight(c) {
			pr, pok := decode_stream_pair_result(resp.result_raw)
			if pok && pr.paired {
				live_send_stream_start(c, host_id, mode)
			}
		}
	}
}

@(private)
live_apply_snapshot :: proc(c: ^Live_Client, payload: []u8) -> bool {
	r := cbor_reader_init(payload)
	n, mok := cbor_read_map_len(&r)
	if !mok do return false

	new_seq: u64
	hosts_raw, channels_raw, displays_raw, health_raw, clipboard_raw, policies_raw, events_raw: []u8
	for _ in 0 ..< n {
		key, kok := cbor_read_text(&r)
		if !kok do return false
		switch key {
		case "type", "transfers":
			if !cbor_skip_item(&r) do return false
		case "seq":
			v, vok := cbor_read_uint(&r); if !vok do return false
			new_seq = v
		case "hosts":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			hosts_raw = v
		case "channels":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			channels_raw = v
		case "displays":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			displays_raw = v
		case "health":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			health_raw = v
		case "clipboard":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			clipboard_raw = v
		case "policies":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			policies_raw = v
		case "events":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			events_raw = v
		case:
			if !cbor_skip_item(&r) do return false
		}
	}

	for &h in c.hosts do host_summary_destroy(&h)
	clear(&c.hosts)
	for &ch in c.channels do channel_snapshot_destroy(&ch)
	clear(&c.channels)
	for &d in c.displays do display_state_destroy(&d)
	clear(&c.displays)
	for &he in c.health do health_entry_destroy(&he)
	clear(&c.health)
	live_clear_r5(c)
	live_clear_clipboard_privacy(c)

	if len(hosts_raw) > 0 && !decode_snapshot_hosts(hosts_raw, &c.hosts) do return false
	if len(channels_raw) > 0 && !decode_snapshot_channels(channels_raw, &c.channels) do return false
	if len(displays_raw) > 0 && !decode_snapshot_displays(displays_raw, &c.displays) do return false
	if len(health_raw) > 0 && !decode_snapshot_health(health_raw, &c.health) do return false
	if len(clipboard_raw) > 0 {
		c.has_clipboard_topic = true
		if !decode_r5_section(c,.Clipboard,clipboard_raw) do return false
	}
	if len(policies_raw) > 0 {
		c.has_policies_topic = true
		if !decode_r5_section(c,.Policies,policies_raw) do return false
	}
	if len(events_raw) > 0 {
		c.has_events_topic = true
		if !decode_r5_section(c,.Events,events_raw) do return false
	}

	c.seq = new_seq
	live_ensure_valid_selection(c)
	live_reconcile_endpoint_view(c)
	live_policy_editor_reconcile_snapshot(c)
	return true
}

@(private)
decode_snapshot_hosts :: proc(raw: []u8, out: ^[dynamic]Host_Summary) -> bool {
	r := cbor_reader_init(raw)
	n, mok := cbor_read_map_len(&r); if !mok do return false
	for _ in 0 ..< n {
		k, kok := cbor_read_text(&r); if !kok do return false
		if k == "items" {
			alen, aok := cbor_read_array_len(&r); if !aok do return false
			for _ in 0 ..< alen {
				h, hok := decode_host_summary(&r); if !hok do return false
				append(out, h)
			}
		} else {
			if !cbor_skip_item(&r) do return false
		}
	}
	return true
}

@(private)
decode_snapshot_channels :: proc(raw: []u8, out: ^[dynamic]Channel_Snapshot) -> bool {
	r := cbor_reader_init(raw)
	n, mok := cbor_read_map_len(&r); if !mok do return false
	for _ in 0 ..< n {
		k, kok := cbor_read_text(&r); if !kok do return false
		if k == "items" {
			alen, aok := cbor_read_array_len(&r); if !aok do return false
			for _ in 0 ..< alen {
				ch, cok := decode_channel_snapshot(&r); if !cok do return false
				append(out, ch)
			}
		} else {
			if !cbor_skip_item(&r) do return false
		}
	}
	return true
}

@(private)
decode_snapshot_displays :: proc(raw: []u8, out: ^[dynamic]Display_State) -> bool {
	r := cbor_reader_init(raw)
	n, mok := cbor_read_map_len(&r); if !mok do return false
	for _ in 0 ..< n {
		k, kok := cbor_read_text(&r); if !kok do return false
		if k == "items" {
			alen, aok := cbor_read_array_len(&r); if !aok do return false
			for _ in 0 ..< alen {
				d, dok := decode_display_state(&r); if !dok do return false
				append(out, d)
			}
		} else {
			if !cbor_skip_item(&r) do return false
		}
	}
	return true
}

@(private)
decode_snapshot_health :: proc(raw: []u8, out: ^[dynamic]Health_Entry) -> bool {
	r := cbor_reader_init(raw)
	n, mok := cbor_read_map_len(&r); if !mok do return false
	for _ in 0 ..< n {
		k, kok := cbor_read_text(&r); if !kok do return false
		if k == "items" {
			alen, aok := cbor_read_array_len(&r); if !aok do return false
			for _ in 0 ..< alen {
				he, heok := decode_health_entry(&r); if !heok do return false
				append(out, he)
			}
		} else {
			if !cbor_skip_item(&r) do return false
		}
	}
	return true
}

@(private)
live_apply_delta :: proc(c: ^Live_Client, payload: []u8) -> bool {
	r := cbor_reader_init(payload)
	n, mok := cbor_read_map_len(&r); if !mok do return false
	new_seq: u64
	ops_raw: []u8
	for _ in 0 ..< n {
		key, kok := cbor_read_text(&r); if !kok do return false
		switch key {
		case "type":
			if !cbor_skip_item(&r) do return false
		case "seq":
			v, vok := cbor_read_uint(&r); if !vok do return false
			new_seq = v
		case "ops":
			v, vok := cbor_read_raw_slice(&r); if !vok do return false
			ops_raw = v
		case:
			if !cbor_skip_item(&r) do return false
		}
	}
	if new_seq <= c.seq && c.seq != 0 {
		return true
	}
	if len(ops_raw) > 0 {
		or := cbor_reader_init(ops_raw)
		alen, aok := cbor_read_array_len(&or); if !aok do return false
		for _ in 0 ..< alen {
			if !live_apply_delta_op(c, &or) do return false
		}
	}
	c.seq = new_seq
	live_ensure_valid_selection(c)
	live_reconcile_endpoint_view(c)
	return true
}

@(private)
live_apply_delta_op :: proc(c: ^Live_Client, r: ^Cbor_Reader) -> bool {
	n, mok := cbor_read_map_len(r); if !mok do return false
	topic: Topic = .Unknown
	op: Delta_Op_Kind = .Unknown
	op_key: string
	val_raw: []u8
	for _ in 0 ..< n {
		k, kok := cbor_read_text(r); if !kok do return false
		switch k {
		case "topic":
			v, vok := cbor_read_text(r); if !vok do return false
			topic = parse_topic(v)
		case "op":
			v, vok := cbor_read_text(r); if !vok do return false
			op = parse_delta_op_kind(v)
		case "key":
			v, vok := cbor_read_text(r); if !vok do return false
			op_key = v
		case "value":
			v, vok := cbor_read_raw_slice(r); if !vok do return false
			val_raw = v
		case:
			if !cbor_skip_item(r) do return false
		}
	}

	switch topic {
	case .Hosts:
		if op == .Remove {
			if c.clipboard_privacy_host == op_key do live_clear_clipboard_privacy(c)
			for i := 0; i < len(c.hosts); i += 1 {
				if c.hosts[i].id == op_key {
					host_summary_destroy(&c.hosts[i])
					ordered_remove(&c.hosts, i)
					break
				}
			}
		} else if op == .Upsert && len(val_raw) > 0 {
			vr := cbor_reader_init(val_raw)
			h, hok := decode_host_summary(&vr); if !hok do return false
			invalidate_privacy := false
			if c.clipboard_privacy_host == h.id {
				pin_differs := false
				if prior := find_host_summary(c,h.id); prior != nil {
					pin_differs = prior.pinned_spki_sha256 != h.pinned_spki_sha256
				}
				invalidate_privacy = !h.enabled || h.os != .Macos || pin_differs
			}
			replaced := false
			for i := 0; i < len(c.hosts); i += 1 {
				if c.hosts[i].id == h.id {
					host_summary_destroy(&c.hosts[i])
					c.hosts[i] = h
					replaced = true
					break
				}
			}
			if !replaced do append(&c.hosts, h)
			if invalidate_privacy do live_clear_clipboard_privacy(c)
		}
	case .Channels:
		if op == .Remove {
			for i := 0; i < len(c.channels); i += 1 {
				if c.channels[i].host_id == op_key {
					channel_snapshot_destroy(&c.channels[i])
					ordered_remove(&c.channels, i)
					break
				}
			}
		} else if op == .Upsert && len(val_raw) > 0 {
			vr := cbor_reader_init(val_raw)
			ch, cok := decode_channel_snapshot(&vr); if !cok do return false
			replaced := false
			for i := 0; i < len(c.channels); i += 1 {
				if c.channels[i].host_id == ch.host_id {
					channel_snapshot_destroy(&c.channels[i])
					c.channels[i] = ch
					replaced = true
					break
				}
			}
			if !replaced do append(&c.channels, ch)
		}
	case .Displays:
		if op == .Remove {
			for i := 0; i < len(c.displays); i += 1 {
				if c.displays[i].key == op_key {
					display_state_destroy(&c.displays[i])
					ordered_remove(&c.displays, i)
					break
				}
			}
		} else if op == .Upsert && len(val_raw) > 0 {
			vr := cbor_reader_init(val_raw)
			d, dok := decode_display_state(&vr); if !dok do return false
			if len(op_key) > 0 {
				delete(d.key)
				d.key = clone_str(op_key)
			}
			replaced := false
			for i := 0; i < len(c.displays); i += 1 {
				if c.displays[i].key == d.key {
					display_state_destroy(&c.displays[i])
					c.displays[i] = d
					replaced = true
					break
				}
			}
			if !replaced do append(&c.displays, d)
		}
	case .Health:
		if op == .Remove {
			for i := 0; i < len(c.health); i += 1 {
				if c.health[i].id == op_key {
					health_entry_destroy(&c.health[i])
					ordered_remove(&c.health, i)
					break
				}
			}
		} else if op == .Upsert && len(val_raw) > 0 {
			vr := cbor_reader_init(val_raw)
			he, heok := decode_health_entry(&vr); if !heok do return false
			replaced := false
			for i := 0; i < len(c.health); i += 1 {
				if c.health[i].id == he.id {
					health_entry_destroy(&c.health[i])
					c.health[i] = he
					replaced = true
					break
				}
			}
			if !replaced do append(&c.health, he)
		}
	case .Clipboard, .Policies, .Events:
		if !live_apply_r5_op(c,topic,op,op_key,val_raw) do return false
	case .Transfers, .Unknown:
	}
	return true
}

@(private)
live_ensure_valid_selection :: proc(c: ^Live_Client) {
	if len(c.selected_host_id) == 0 && len(c.hosts) > 0 {
		// Default to first configured remote host (prefer macOS, else first host).
		pick := 0
		for h, i in c.hosts {
			if h.os == .Macos {
				pick = i
				break
			}
		}
		c.selected_host_id = clone_str(c.hosts[pick].id)
		c.selected_nav = .Overview
		if !c.stream_mode_user_set && c.hosts[pick].has_stream && c.hosts[pick].stream.has_display_mode {
			c.selected_stream_mode = .Borderless if c.hosts[pick].stream.display_mode == .Borderless else .Windowed
		}
		return
	}
	if len(c.selected_host_id) > 0 && c.selected_host_id != "master-windows" {
		found := false
		for h in c.hosts {
			if h.id == c.selected_host_id {
				found = true
				break
			}
		}
		if !found {
			delete(c.selected_host_id)
			c.selected_host_id = ""
			c.selected_nav = .Display
		}
	}
}

// ---- Outbound RPC Helpers ----

@(private)
live_send_frame :: proc(c: ^Live_Client, frame: []u8, ok: bool) {
	if !ok || !c.connected {
		return
	}
	if c.test_send_fn != nil {
		if !c.test_send_fn(c.test_send_ctx, frame) {
			live_client_handle_disconnect(c)
		}
		return
	}
	if !pipe_client_write_frame(&c.pipe, frame) {
		live_client_handle_disconnect(c)
	}
}

@(private)
live_send_stream_start :: proc(c: ^Live_Client, host_id: string, mode: Stream_Display_Mode) {
	frame, ok := encode_stream_start_frame(gen_request_id(), host_id, mode, context.temp_allocator)
	live_send_frame(c, frame, ok)
}

@(private)
find_configured_display :: proc(c: ^Live_Client) -> ^Display_State {
	for &d in c.displays {
		if len(d.inputs) > 0 {
			return &d
		}
	}
	for &d in c.displays {
		if len(d.edid_hash) > 0 {
			return &d
		}
	}
	return nil
}

@(private)
find_selected_remote_host :: proc(c: ^Live_Client) -> ^Host_Summary {
	if len(c.selected_host_id) == 0 || c.selected_host_id == "master-windows" {
		return nil
	}
	for &h in c.hosts {
		if h.id == c.selected_host_id {
			return &h
		}
	}
	return nil
}

live_request_clipboard_privacy :: proc(c: ^Live_Client) {
	if !c.initialized do return
	live_clear_clipboard_privacy(c)
	target: string
	selected_host := find_host_summary(c,c.selected_host_id)
	if selected_host != nil && selected_host.os == .Macos {
		if selected_host.enabled do target = c.selected_host_id
	} else {
		count := 0
		host_id: string
		for host in c.hosts {
			if host.os == .Macos && host.enabled {
				count += 1
				host_id = host.id
			}
		}
		if count == 1 do target = host_id
	}
	if len(target) == 0 || !c.connected || live_bootstrap_in_flight(c) do return
	target_host := find_host_summary(c,target)
	if target_host == nil || !valid_spki_pin(target_host.pinned_spki_sha256) do return
	req_id := gen_request_id()
	c.clipboard_privacy_host = clone_str(target)
	c.clipboard_privacy = .Unknown
	c.clipboard_privacy_request = req_id
	c.clipboard_privacy_pending = true
	frame,ok := encode_host_privacy_status_frame(req_id,target,context.temp_allocator)
	live_send_frame(c,frame,ok)
}

live_client_handle_intent :: proc(c: ^Live_Client, intent: ui.Intent) {
	if !c.initialized {
		return
	}
	if live_bootstrap_in_flight(c) {
		if intent.kind == .Bootstrap_Cancel do live_handle_bootstrap_intent(c,intent)
		return
	}
	#partial switch intent.kind {
	case .Bootstrap_Open, .Bootstrap_Start, .Bootstrap_Confirm, .Bootstrap_Reject, .Bootstrap_Cancel:
		live_handle_bootstrap_intent(c,intent)
	case .Start_Agent:
		if !c.connected {
			_ = launch_agent_exe(c.pipe.agent_exe)
			c.pipe.backoff_ms = 500
			pipe_client_arm_timer(&c.pipe, 300)
		}
	case .Select_Host:
		if intent.host_index == 0 {
			delete(c.selected_host_id)
			c.selected_host_id = clone_str("master-windows")
			c.selected_nav = .Display
		} else {
			idx := intent.host_index - 1
			if idx >= 0 && idx < len(c.hosts) {
				if c.selected_host_id != c.hosts[idx].id {
					delete(c.selected_host_id)
					c.selected_host_id = clone_str(c.hosts[idx].id)
					c.selected_nav = .Overview
				}
			}
		}
		c.dirty = true
	case .Select_Nav:
		if intent.host_index == 0 {
			delete(c.selected_host_id)
			c.selected_host_id = clone_str("master-windows")
			c.selected_nav = .Display
		} else {
			idx := intent.host_index - 1
			if idx >= 0 && idx < len(c.hosts) {
				delete(c.selected_host_id)
				c.selected_host_id = clone_str(c.hosts[idx].id)
				c.selected_nav = intent.nav
			}
		}
		c.dirty = true
	case .Stream_Mode:
		c.selected_stream_mode = intent.mode
		c.stream_mode_user_set = true
		c.dirty = true
	case .Test_Endpoints:
		if !c.connected do return
		frame, ok := encode_hosts_check_frame(gen_request_id(), "", context.temp_allocator)
		live_send_frame(c, frame, ok)
	case .Endpoints_Test:
		live_endpoint_test(c,intent)
	case .Endpoints_Move:
		live_endpoint_move(c,intent)
	case .Endpoints_Add:
		live_endpoint_add(c,intent)
	case .Endpoints_Save:
		live_endpoint_save(c)
	case .Endpoints_Draft_Reset:
		live_endpoint_draft_reset(c)
	case .Onsite_Recheck:
		live_request_onsite(c)
	case .Select_Input:
		if !c.connected do return
		disp := find_configured_display(c)
		if disp == nil || len(disp.edid_hash) == 0 do return
		if intent.input_index < 0 || intent.input_index >= len(disp.inputs) do return
		inp := disp.inputs[intent.input_index]
		// Omit host_id and force_resync=true so ws-agent always probes active_only owner
		// before writing DDC, avoiding stale-cache short-circuits or wrong-host writes.
		frame, ok := encode_display_set_vcp_frame(
			gen_request_id(),
			disp.edid_hash,
			inp.vcp_code,
			inp.vcp_value,
			"",
			true,
			context.temp_allocator,
		)
		live_send_frame(c, frame, ok)
	case .Resync_Input:
		if !c.connected do return
		frame, ok := encode_display_list_frame(gen_request_id(), "", context.temp_allocator)
		live_send_frame(c, frame, ok)
	case .Play:
		if !c.connected do return
		h := find_selected_remote_host(c)
		if h == nil do return
		st := h.stream.state if h.has_stream else Stream_State.Idle
		if st == .Streaming || st == .Starting || st == .Failover {
			frame, ok := encode_stream_stop_frame(gen_request_id(), h.id, false, context.temp_allocator)
			live_send_frame(c, frame, ok)
		} else if st == .Pairing || st == .Stopping {
			return
		} else {
			mode := Stream_Display_Mode.Borderless if c.selected_stream_mode == .Borderless else Stream_Display_Mode.Windowed
			if h.has_sunshine && h.sunshine.paired {
				live_send_stream_start(c, h.id, mode)
			} else {
				if c.pending_pair.active {
					return
				}
				req_id := gen_request_id()
				delete(c.pending_pair.host_id)
				c.pending_pair = Pending_Pair{
					active  = true,
					req_id  = req_id,
					host_id = clone_str(h.id),
					mode    = mode,
				}
				frame, ok := encode_stream_pair_frame(req_id, h.id, 30, context.temp_allocator)
				live_send_frame(c, frame, ok)
			}
		}
	case .Quick_Action:
		a := intent.quick_action
		#partial switch a.kind {
		case .Input:
			disp := find_configured_display(c)
			if disp == nil || !disp.ddc_capable do return
			if a.input_index < 0 || a.input_index >= len(disp.inputs) do return
			expected := "master-windows"
			if a.host_index != 0 {
				idx := a.host_index-1
				if idx < 0 || idx >= len(c.hosts) || !c.hosts[idx].enabled do return
				expected = c.hosts[idx].id
			}
			if disp.inputs[a.input_index].host_id != expected do return
			live_client_handle_intent(c,{kind=.Select_Input,input_index=a.input_index})
		case .Stream:
			idx := a.host_index-1
			if idx < 0 || idx >= len(c.hosts) do return
			h := &c.hosts[idx]
			if !h.enabled do return
			st := h.stream.state if h.has_stream else Stream_State.Idle
			live_client_handle_intent(c,{kind=.Select_Nav,host_index=a.host_index,nav=.Stream})
			if st != .Starting && st != .Streaming && st != .Failover {
				live_client_handle_intent(c,{kind=.Play})
			}
		case .Checklist:
		}
	case .Clipboard_Master, .Clipboard_Text, .Clipboard_Image, .Clipboard_Toggle_Auto_Fetch, .Clipboard_Pull_File, .Set_Policy:
		live_handle_r5_intent(c,intent)
	case .Discover_Scan:
		live_discover_scan(c)
	case .Discover_Merge_Endpoints:
		live_discover_merge(c,intent.discover_index)
	case .Discover_Pair_Cpace:
		live_discover_pair_cpace(c,intent)
	case .Policy_Select, .Policy_Reload, .Policy_Validate, .Policy_Put, .Policy_Delete, .Policy_Draft_Reset, .Policy_Draft_Update, .Policy_Draft_Set_Trigger, .Policy_Draft_Add_Action, .Policy_Draft_Remove_Action, .Policy_Draft_Set_Action, .Policy_Draft_Set_Host, .Policy_Draft_Set_Display, .Open_Settings_Policy_New:
		live_handle_r6_policy_intent(c,intent)
	case:
	}
}

// ---- Projection to Read-Only ui.Ui_State (temporary per-frame strings) ----

@(private)
temp_cstr :: proc(s: string) -> cstring {
	c, err := strings.clone_to_cstring(s, context.temp_allocator)
	if err != nil {
		return ""
	}
	return c
}

@(private)
map_link_kind :: proc(k: Link_Kind) -> ui.Link {
	switch k {
	case .Usb4_Tb: return .Thunderbolt
	case .Wired:   return .Ethernet
	case .Wifi:    return .Wifi
	case .Other, .Unknown: return .Ethernet
	}
	return .Ethernet
}

@(private)
strip_port :: proc(addr: string) -> string {
	// Strip ":7443" style port suffix for IPv4 or "[ipv6]:port" for clean pill display.
	if strings.has_prefix(addr, "[") {
		if end := strings.index(addr, "]"); end > 1 {
			return addr[1:end]
		}
		return addr
	}
	if colon := strings.last_index(addr, ":"); colon > 0 && strings.count(addr, ":") == 1 {
		return addr[:colon]
	}
	return addr
}

@(private)
format_endpoint_pill :: proc(ep: Endpoint_Summary, fallback_rtt: u32, has_fallback_rtt: bool, authoritative_rtt := false) -> ui.Endpoint_View {
	host_ip := strip_port(ep.addr)
	has_rtt: bool
	rtt: u32
	if authoritative_rtt {
		has_rtt = has_fallback_rtt
		rtt = fallback_rtt
	} else {
		has_rtt = ep.has_rtt_ms || has_fallback_rtt
		rtt = ep.rtt_ms if ep.has_rtt_ms else fallback_rtt
	}
	text: string
	if has_rtt {
		text = fmt.tprintf("%s · %d ms", host_ip, rtt)
	} else {
		text = host_ip
	}
	lk := ep.runtime_kind if ep.has_runtime_kind else ep.kind_hint
	return ui.Endpoint_View{
		address_rtt = temp_cstr(text),
		link        = map_link_kind(lk),
	}
}

@(private)
host_has_display_input :: proc(c: ^Live_Client, host_id: string) -> bool {
	for d in c.displays {
		for inp in d.inputs {
			if inp.host_id == host_id {
				return true
			}
		}
	}
	return false
}

@(private)
find_channel_for_host :: proc(c: ^Live_Client, host_id: string) -> ^Channel_Snapshot {
	for &ch in c.channels {
		if ch.host_id == host_id {
			return &ch
		}
	}
	return nil
}

@(private)
find_agent_health :: proc(c: ^Live_Client) -> ^Health_Entry {
	for &he in c.health {
		if he.id == "agent" {
			return &he
		}
	}
	return nil
}

@(private)
host_label_by_id :: proc(c: ^Live_Client, id: string) -> string {
	if id == "master-windows" {
		return "本机"
	}
	for h in c.hosts {
		if h.id == id {
			return h.label if len(h.label) > 0 else h.id
		}
	}
	return id
}

@(private)
live_project_quick_actions :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	if !c.connected do return
	max_actions := len(c.hosts)*3
	disp := find_configured_display(c)
	input_count := 0
	if disp != nil && disp.ddc_capable do input_count = len(disp.inputs)
	max_actions += input_count
	if max_actions == 0 do return
	actions := make([]ui.Quick_Action_View,max_actions,context.temp_allocator)
	count := 0
	if disp != nil && disp.ddc_capable {
		for inp,input_index in disp.inputs {
			host_index := -1
			if inp.host_id == "master-windows" {
				host_index = 0
			} else {
				for h,i in c.hosts {
					if h.enabled && h.id == inp.host_id { host_index = i+1; break }
				}
			}
			if host_index < 0 do continue
			actions[count] = {
				kind = .Input,
				host_index = host_index,
				input_index = input_index,
				title = temp_cstr(fmt.tprintf("显示器切到 %s",host_label_by_id(c,inp.host_id))),
				current = inp.selected,
			}
			count += 1
		}
	}
	for h,i in c.hosts {
		if !h.enabled do continue
		actions[count] = {
			kind = .Stream,
			host_index = i+1,
			title = temp_cstr(fmt.tprintf("串流 %s",h.label if len(h.label)>0 else h.id)),
		}
		count += 1
		if row := find_clipboard_row(c,h.id); row != nil && row.supported && row.enabled {
			if offer := clipboard_pending_file_for_host(row); offer != nil {
				state_text := "待拉取" if offer.state == .Pending else "拉取中"
				actions[count] = {
					kind = .Pull_File,
					host_index = i+1,
					title = temp_cstr(fmt.tprintf("拉取 %s",offer.display_name)),
					meta = temp_cstr(fmt.tprintf("%s · %s",clipboard_file_size_text(offer^),state_text)),
					file_id = temp_cstr(clipboard_offer_id_hex(offer.offer_id)),
				}
				count += 1
			}
		}
		if valid_spki_pin(h.pinned_spki_sha256) {
			actions[count] = {
				kind = .Checklist,
				host_index = i+1,
				title = temp_cstr(fmt.tprintf("%s · 现场清单",h.label if len(h.label)>0 else h.id)),
			}
			count += 1
		}
	}
	s.quick_actions = actions[:count]
}

live_client_snapshot :: proc(c: ^Live_Client) -> ui.Ui_State {
	s: ui.Ui_State
	s.agent_connected = c.connected
	s.onboarding_available = false

	agent_health := find_agent_health(c)
	local_name := c.local_name
	local_os := "Windows 11"
	if agent_health != nil {
		if len(agent_health.hostname) > 0 do local_name = agent_health.hostname
		if len(agent_health.os_version) > 0 do local_os = agent_health.os_version
		if agent_health.has_outlets {
			s.outlets = {agent_health.outlets.tb, agent_health.outlets.wired, agent_health.outlets.wifi}
		}
	}

	host_count := 1 + len(c.hosts)
	hosts := make([]ui.Host_View, host_count, context.temp_allocator)
	hosts[0] = ui.Host_View{
		id          = .Local,
		name        = temp_cstr(local_name),
		os          = temp_cstr(local_os),
		online      = false,
		thunderbolt = false,
		entries     = live_local_entries[:],
	}

	sel_idx := 0
	for h, i in c.hosts {
		ch := find_channel_for_host(c, h.id)
		eff_state := ch.state if ch != nil else h.state
		has_tb := false
		if eff_state == .Active {
			if ch != nil {
				has_tb = ch.has_active_kind && ch.active_kind == .Usb4_Tb
			} else {
				for ep in h.endpoints {
					is_active := (len(h.active_endpoint_id) > 0 && ep.id == h.active_endpoint_id) ||
					             (len(h.active_endpoint_id) == 0 && ep.has_role && ep.role == .Active)
					if is_active {
						k := ep.runtime_kind if ep.has_runtime_kind else ep.kind_hint
						has_tb = k == .Usb4_Tb
						break
					}
				}
			}
		}
		os_label := h.os_version
		if len(os_label) == 0 {
			switch h.os {
			case .Macos:   os_label = "macOS"
			case .Linux:   os_label = "Linux"
			case .Windows: os_label = "Windows"
			case .Unknown: os_label = "Unknown"
			}
		}
		glyph := ui.Host_Id.Mac if h.os == .Macos else ui.Host_Id.Arch
		entries: []ui.Nav
		if h.os == .Macos {
			entries = live_mac_entries[:]
		} else if h.os == .Linux && !host_has_display_input(c, h.id) {
			entries = live_linux_no_display_entries[:]
		} else {
			entries = live_linux_entries[:]
		}
		hosts[i + 1] = ui.Host_View{
			id          = glyph,
			name        = temp_cstr(h.label if len(h.label) > 0 else h.id),
			os          = temp_cstr(os_label),
			online      = eff_state == .Active,
			thunderbolt = has_tb,
			entries     = entries,
		}
		if h.id == c.selected_host_id {
			sel_idx = i + 1
		}
	}

	s.hosts = hosts
	s.selected_index = sel_idx
	s.selected = hosts[sel_idx].id
	s.nav = .Display if sel_idx == 0 else c.selected_nav

	// Display projection
	disp := find_configured_display(c)
	if disp != nil {
		dname := disp.label
		if len(dname) == 0 do dname = disp.monitor_id
		if len(dname) == 0 do dname = "显示器"
		s.display_name = temp_cstr(dname)

		if len(disp.inputs) > 0 {
			inps := make([]ui.Display_Input_View, len(disp.inputs), context.temp_allocator)
			source_label := "未知"
			host_has_input := sel_idx == 0
			sel_host_key := "master-windows" if sel_idx == 0 else c.hosts[sel_idx - 1].id
			for inp, idx in disp.inputs {
				lbl := host_label_by_id(c, inp.host_id)
				inps[idx] = ui.Display_Input_View{
					label    = temp_cstr(lbl),
					port     = temp_cstr(inp.port_label),
					selected = inp.selected,
				}
				if inp.selected {
					source_label = lbl
				}
				if inp.host_id == sel_host_key {
					host_has_input = true
				}
			}
			s.inputs = inps
			s.display_source = temp_cstr(source_label)
			s.has_display = host_has_input
		}
	} else {
		s.display_name = "显示器"
	}

	// Remote host channels + stream projection
	if sel_idx > 0 {
		h := &c.hosts[sel_idx - 1]
		ch := find_channel_for_host(c, h.id)
		active_id := ch.active_endpoint_id if ch != nil else h.active_endpoint_id
		standby_id := ch.standby_endpoint_id if ch != nil else h.standby_endpoint_id
		has_rtt := ch.has_rtt_ms if ch != nil else h.has_rtt_ms
		rtt_val := ch.rtt_ms if ch != nil else h.rtt_ms

		active_found := false
		standby_found := false
		for ep in h.endpoints {
			if !active_found && ((len(active_id) > 0 && ep.id == active_id) || (ch == nil && len(active_id) == 0 && ep.has_role && ep.role == .Active)) {
				s.active = format_endpoint_pill(ep, rtt_val, has_rtt, ch != nil)
				active_found = true
			} else if !standby_found && ((len(standby_id) > 0 && ep.id == standby_id) || (ch == nil && len(standby_id) == 0 && ep.has_role && ep.role == .Standby)) {
				s.standby = format_endpoint_pill(ep, 0, false, ch != nil)
				standby_found = true
			}
		}
		if ch == nil && !active_found && len(h.endpoints) > 0 {
			s.active = format_endpoint_pill(h.endpoints[0], rtt_val, has_rtt, false)
			active_found = true
			if !standby_found && len(h.endpoints) > 1 {
				s.standby = format_endpoint_pill(h.endpoints[1], 0, false, false)
				standby_found = true
			}
		}
		s.has_channels = c.connected && len(h.endpoints) > 0

		// Stream card
		s.has_stream = c.connected
		s.stream_mode = c.selected_stream_mode
		if h.has_stream {
			if len(h.stream.resolution) > 0 && h.stream.has_fps {
				s.stream_resolution = temp_cstr(fmt.tprintf("%s · %d Hz", h.stream.resolution, h.stream.fps))
			} else if len(h.stream.resolution) > 0 {
				s.stream_resolution = temp_cstr(h.stream.resolution)
			} else {
				s.stream_resolution = "—"
			}
			if len(h.stream.moonlight_version) > 0 {
				s.moonlight = temp_cstr(fmt.tprintf("moonlight-qt %s", h.stream.moonlight_version))
			} else {
				s.moonlight = "moonlight-qt"
			}
			switch h.stream.state {
			case .Streaming, .Starting, .Failover:
				s.stream_action_tip = "停止串流"
			case .Pairing:
				s.stream_action_tip = "正在配对"
			case .Stopping:
				s.stream_action_tip = "正在停止"
			case .Idle, .Error, .Unknown:
				s.stream_action_tip = "开始串流"
			}
		} else {
			s.stream_resolution = "—"
			s.moonlight = "moonlight-qt"
			s.stream_action_tip = "开始串流"
		}

		if h.has_sunshine {
			if h.sunshine.running {
				base := fmt.tprintf("Sunshine %s", h.sunshine.version) if len(h.sunshine.version) > 0 else "Sunshine 运行中"
				if !h.sunshine.paired {
					s.sunshine = temp_cstr(fmt.tprintf("%s · 未配对", base))
				} else {
					s.sunshine = temp_cstr(base)
				}
			} else {
				s.sunshine = "Sunshine 未运行"
			}
		} else {
			s.sunshine = "Sunshine 未知"
		}
	}

	live_project_quick_actions(c,&s)
	live_project_r5(c,&s)
	live_project_discover(c,&s)
	live_project_bootstrap(c,&s)
	live_project_endpoint_view(c,&s)
	return s
}
