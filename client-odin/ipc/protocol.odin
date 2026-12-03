// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"

API_REVISION :: u32(1)

Local_Os :: enum {
	Macos,
	Linux,
	Windows,
	Unknown,
}

Link_Kind :: enum {
	Usb4_Tb,
	Wired,
	Wifi,
	Other,
	Unknown,
}

Channel_State :: enum {
	Connecting,
	Active,
	Disconnected,
	Disabled,
	Unknown,
}

Endpoint_Role :: enum {
	Active,
	Standby,
	Idle,
	Unknown,
}

Stream_Display_Mode :: enum {
	Windowed,
	Borderless,
	Unknown,
}

Stream_State :: enum {
	Idle,
	Pairing,
	Starting,
	Streaming,
	Failover,
	Stopping,
	Error,
	Unknown,
}

Health_Status :: enum {
	Healthy,
	Degraded,
	Down,
	Unknown,
}

Topic :: enum {
	Hosts,
	Channels,
	Displays,
	Transfers,
	Health,
	Clipboard,
	Policies,
	Events,
	Unknown,
}

Delta_Op_Kind :: enum {
	Upsert,
	Remove,
	Unknown,
}

Endpoint_Summary :: struct {
	id:               string,
	priority:         u32,
	addr:             string,
	via_host:         string,
	bind_local_ip:    string,
	kind_hint:        Link_Kind,
	has_runtime_kind: bool,
	runtime_kind:     Link_Kind,
	has_role:         bool,
	role:             Endpoint_Role,
	has_rtt_ms:       bool,
	rtt_ms:           u32,
}

Sunshine_Summary :: struct {
	running:         bool,
	paired:          bool,
	version:         string,
	encoder:         string,
	capture_backend: string,
}

Stream_Summary :: struct {
	state:             Stream_State,
	has_display_mode:  bool,
	display_mode:      Stream_Display_Mode,
	resolution:        string,
	has_fps:           bool,
	fps:               u32,
	endpoint_id:       string,
	addr:              string,
	moonlight_version: string,
	error:             string,
}

Host_Summary :: struct {
	id:                  string,
	label:               string,
	pinned_spki_sha256:  string,
	os:                  Local_Os,
	enabled:             bool,
	state:               Channel_State,
	endpoints:           [dynamic]Endpoint_Summary,
	active_endpoint_id:  string,
	standby_endpoint_id: string,
	has_rtt_ms:          bool,
	rtt_ms:              u32,
	os_version:          string,
	has_sunshine:        bool,
	sunshine:            Sunshine_Summary,
	has_stream:          bool,
	stream:              Stream_Summary,
}

Channel_Snapshot :: struct {
	host_id:             string,
	state:               Channel_State,
	active_endpoint_id:  string,
	standby_endpoint_id: string,
	forced_endpoint_id:  string,
	has_active_kind:     bool,
	active_kind:         Link_Kind,
	has_rtt_ms:          bool,
	rtt_ms:              u32,
}

Display_Input :: struct {
	host_id:    string,
	port_label: string,
	vcp_code:   u8,
	vcp_value:  u16,
	selected:   bool,
}

Display_State :: struct {
	key:                string,
	host_id:            string,
	hpd:                bool,
	ddc_capable:        bool,
	is_virtual:         bool,
	monitor_id:         string,
	edid_hash:          string,
	connector:          string,
	active_video_owner: string,
	label:              string,
	inputs:             [dynamic]Display_Input,
}

Outlets :: struct {
	tb:    bool,
	wired: bool,
	wifi:  bool,
}

Health_Entry :: struct {
	id:          string,
	status:      Health_Status,
	message:     string,
	hostname:    string,
	os_version:  string,
	has_outlets: bool,
	outlets:     Outlets,
}

Response_Envelope :: struct {
	request_id:  [16]u8,
	method:      string,
	ok:          bool,
	result_raw:  []u8,
	err_code:    string,
	err_message: string,
}

Stream_Pair_Result :: struct {
	paired:      bool,
	host_id:     string,
	endpoint_id: string,
	client_name: string,
}

// ---- Enum Parsers (unknown -> .Unknown) ----

parse_local_os :: proc(s: string) -> Local_Os {
	switch s {
	case "macos":   return .Macos
	case "linux":   return .Linux
	case "windows": return .Windows
	}
	return .Unknown
}

parse_link_kind :: proc(s: string) -> Link_Kind {
	switch s {
	case "usb4_tb": return .Usb4_Tb
	case "wired":   return .Wired
	case "wifi":    return .Wifi
	case "other":   return .Other
	}
	return .Unknown
}

parse_channel_state :: proc(s: string) -> Channel_State {
	switch s {
	case "connecting":   return .Connecting
	case "active":       return .Active
	case "disconnected": return .Disconnected
	case "disabled":     return .Disabled
	}
	return .Unknown
}

parse_endpoint_role :: proc(s: string) -> Endpoint_Role {
	switch s {
	case "active":  return .Active
	case "standby": return .Standby
	case "idle":    return .Idle
	}
	return .Unknown
}

parse_stream_display_mode :: proc(s: string) -> Stream_Display_Mode {
	switch s {
	case "windowed":   return .Windowed
	case "borderless": return .Borderless
	}
	return .Unknown
}

stream_display_mode_str :: proc(m: Stream_Display_Mode) -> string {
	switch m {
	case .Windowed:   return "windowed"
	case .Borderless: return "borderless"
	case .Unknown:    return "windowed"
	}
	return "windowed"
}

parse_stream_state :: proc(s: string) -> Stream_State {
	switch s {
	case "idle":      return .Idle
	case "pairing":   return .Pairing
	case "starting":  return .Starting
	case "streaming": return .Streaming
	case "failover":  return .Failover
	case "stopping":  return .Stopping
	case "error":     return .Error
	}
	return .Unknown
}

parse_health_status :: proc(s: string) -> Health_Status {
	switch s {
	case "healthy":  return .Healthy
	case "degraded": return .Degraded
	case "down":     return .Down
	}
	return .Unknown
}

parse_topic :: proc(s: string) -> Topic {
	switch s {
	case "hosts":     return .Hosts
	case "channels":  return .Channels
	case "displays":  return .Displays
	case "transfers": return .Transfers
	case "health":    return .Health
	case "clipboard": return .Clipboard
	case "policies":  return .Policies
	case "events":    return .Events
	}
	return .Unknown
}

parse_delta_op_kind :: proc(s: string) -> Delta_Op_Kind {
	switch s {
	case "upsert": return .Upsert
	case "remove": return .Remove
	}
	return .Unknown
}

// ---- Destructors for heap-owned strings/arrays ----

endpoint_summary_destroy :: proc(e: ^Endpoint_Summary) {
	delete(e.id)
	delete(e.addr)
	delete(e.via_host)
	delete(e.bind_local_ip)
	e^ = {}
}

sunshine_summary_destroy :: proc(s: ^Sunshine_Summary) {
	delete(s.version)
	delete(s.encoder)
	delete(s.capture_backend)
	s^ = {}
}

stream_summary_destroy :: proc(s: ^Stream_Summary) {
	delete(s.resolution)
	delete(s.endpoint_id)
	delete(s.addr)
	delete(s.moonlight_version)
	delete(s.error)
	s^ = {}
}

host_summary_destroy :: proc(h: ^Host_Summary) {
	delete(h.id)
	delete(h.label)
	delete(h.pinned_spki_sha256)
	for &e in h.endpoints {
		endpoint_summary_destroy(&e)
	}
	delete(h.endpoints)
	delete(h.active_endpoint_id)
	delete(h.standby_endpoint_id)
	delete(h.os_version)
	sunshine_summary_destroy(&h.sunshine)
	stream_summary_destroy(&h.stream)
	h^ = {}
}

channel_snapshot_destroy :: proc(c: ^Channel_Snapshot) {
	delete(c.host_id)
	delete(c.active_endpoint_id)
	delete(c.standby_endpoint_id)
	delete(c.forced_endpoint_id)
	c^ = {}
}

display_input_destroy :: proc(inp: ^Display_Input) {
	delete(inp.host_id)
	delete(inp.port_label)
	inp^ = {}
}

display_state_destroy :: proc(d: ^Display_State) {
	delete(d.key)
	delete(d.host_id)
	delete(d.monitor_id)
	delete(d.edid_hash)
	delete(d.connector)
	delete(d.active_video_owner)
	delete(d.label)
	for &inp in d.inputs {
		display_input_destroy(&inp)
	}
	delete(d.inputs)
	d^ = {}
}

health_entry_destroy :: proc(h: ^Health_Entry) {
	delete(h.id)
	delete(h.message)
	delete(h.hostname)
	delete(h.os_version)
	h^ = {}
}

// ---- Encoders (snake_case keys, omit optional None) ----

encode_local_hello_frame :: proc(pid: u32, allocator := context.temp_allocator) -> ([]u8, bool) {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "type")
	cbor_write_text(&w, "local_hello")
	cbor_write_text(&w, "api_revision")
	cbor_write_uint(&w, u64(API_REVISION))
	cbor_write_text(&w, "client_kind")
	cbor_write_text(&w, "ui")
	cbor_write_text(&w, "pid")
	cbor_write_uint(&w, u64(pid))
	return frame_encode(w.buf[:], allocator)
}

encode_local_request_frame :: proc(
	req_id: [16]u8,
	delivery: string,
	method: string,
	params_raw: []u8 = nil,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	has_params := len(params_raw) > 0
	cbor_write_map(&w, 5 if has_params else 4)
	cbor_write_text(&w, "type")
	cbor_write_text(&w, "request")
	cbor_write_text(&w, "request_id")
	req_copy := req_id
	cbor_write_bytes(&w, req_copy[:])
	cbor_write_text(&w, "delivery")
	cbor_write_text(&w, delivery)
	cbor_write_text(&w, "method")
	cbor_write_text(&w, method)
	if has_params {
		cbor_write_text(&w, "params")
		cbor_write_raw(&w, params_raw)
	}
	return frame_encode(w.buf[:], allocator)
}

encode_subscribe_frame :: proc(req_id: [16]u8, allocator := context.temp_allocator, legacy: bool = false) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 1)
	cbor_write_text(&p, "topics")
	cbor_write_array(&p, 5 if legacy else 8)
	cbor_write_text(&p, "hosts")
	cbor_write_text(&p, "channels")
	cbor_write_text(&p, "displays")
	cbor_write_text(&p, "transfers")
	cbor_write_text(&p, "health")
	if !legacy {
		cbor_write_text(&p, "clipboard")
		cbor_write_text(&p, "policies")
		cbor_write_text(&p, "events")
	}
	return encode_local_request_frame(req_id, "at_least_once", "state.subscribe", p.buf[:], allocator)
}

encode_hosts_check_frame :: proc(req_id: [16]u8, host_id: string = "", allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	if len(host_id) > 0 {
		cbor_write_map(&p, 1)
		cbor_write_text(&p, "host_id")
		cbor_write_text(&p, host_id)
	} else {
		cbor_write_map(&p, 0)
	}
	return encode_local_request_frame(req_id, "at_least_once", "hosts.check", p.buf[:], allocator)
}

encode_display_list_frame :: proc(req_id: [16]u8, host_id: string = "", allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	if len(host_id) > 0 {
		cbor_write_map(&p, 1)
		cbor_write_text(&p, "host_id")
		cbor_write_text(&p, host_id)
	} else {
		cbor_write_map(&p, 0)
	}
	return encode_local_request_frame(req_id, "at_least_once", "display.list", p.buf[:], allocator)
}

encode_display_set_vcp_frame :: proc(
	req_id: [16]u8,
	edid_hash: string,
	code: u8,
	value: u16,
	host_id: string = "",
	force_resync: bool = false,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	n := 3
	if len(host_id) > 0 do n += 1
	if force_resync do n += 1
	cbor_write_map(&p, n)
	cbor_write_text(&p, "edid_hash")
	cbor_write_text(&p, edid_hash)
	cbor_write_text(&p, "code")
	cbor_write_uint(&p, u64(code))
	cbor_write_text(&p, "value")
	cbor_write_uint(&p, u64(value))
	if len(host_id) > 0 {
		cbor_write_text(&p, "host_id")
		cbor_write_text(&p, host_id)
	}
	if force_resync {
		cbor_write_text(&p, "force_resync")
		cbor_write_bool(&p, true)
	}
	return encode_local_request_frame(req_id, "at_least_once", "display.set_vcp", p.buf[:], allocator)
}

encode_host_privacy_status_frame :: proc(req_id: [16]u8, host_id: string, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p,1)
	cbor_write_text(&p,"host_id")
	cbor_write_text(&p,host_id)
	return encode_local_request_frame(req_id,"at_least_once","host.privacy_status",p.buf[:],allocator)
}

encode_stream_pair_frame :: proc(req_id: [16]u8, host_id: string, timeout_s: u32 = 0, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	has_timeout := timeout_s >= 1 && timeout_s <= 30
	cbor_write_map(&p, 2 if has_timeout else 1)
	cbor_write_text(&p, "host_id")
	cbor_write_text(&p, host_id)
	if has_timeout {
		cbor_write_text(&p, "timeout_s")
		cbor_write_uint(&p, u64(timeout_s))
	}
	return encode_local_request_frame(req_id, "at_most_once", "stream.pair", p.buf[:], allocator)
}

encode_stream_start_frame :: proc(
	req_id: [16]u8,
	host_id: string,
	display_mode: Stream_Display_Mode,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 2)
	cbor_write_text(&p, "host_id")
	cbor_write_text(&p, host_id)
	cbor_write_text(&p, "display_mode")
	cbor_write_text(&p, stream_display_mode_str(display_mode))
	return encode_local_request_frame(req_id, "at_least_once", "stream.start", p.buf[:], allocator)
}

encode_stream_stop_frame :: proc(
	req_id: [16]u8,
	host_id: string,
	end_remote_session: bool = false,
	allocator := context.temp_allocator,
) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p, 2)
	cbor_write_text(&p, "host_id")
	cbor_write_text(&p, host_id)
	cbor_write_text(&p, "end_remote_session")
	cbor_write_bool(&p, end_remote_session)
	return encode_local_request_frame(req_id, "at_least_once", "stream.stop", p.buf[:], allocator)
}

// ---- Decoders (ignore unknown keys, unknown enum -> .Unknown) ----

clone_str :: proc(s: string) -> string {
	return strings.clone(s)
}

decode_endpoint_summary :: proc(r: ^Cbor_Reader) -> (out: Endpoint_Summary, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do endpoint_summary_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.id); out.id = clone_str(v)
		case "priority":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.priority = u32(v)
		case "addr":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.addr); out.addr = clone_str(v)
		case "via_host":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.via_host); out.via_host = clone_str(v)
		case "bind_local_ip":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.bind_local_ip); out.bind_local_ip = clone_str(v)
		case "kind_hint":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.kind_hint = parse_link_kind(v)
		case "runtime_kind":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.has_runtime_kind = true
			out.runtime_kind = parse_link_kind(v)
		case "role":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.has_role = true
			out.role = parse_endpoint_role(v)
		case "rtt_ms":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.has_rtt_ms = true
			out.rtt_ms = u32(v)
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_sunshine_summary :: proc(r: ^Cbor_Reader) -> (out: Sunshine_Summary, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do sunshine_summary_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "running":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.running = v
		case "paired":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.paired = v
		case "version":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.version); out.version = clone_str(v)
		case "encoder":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.encoder); out.encoder = clone_str(v)
		case "capture_backend":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.capture_backend); out.capture_backend = clone_str(v)
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_stream_summary :: proc(r: ^Cbor_Reader) -> (out: Stream_Summary, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do stream_summary_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "state":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.state = parse_stream_state(v)
		case "display_mode":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.has_display_mode = true
			out.display_mode = parse_stream_display_mode(v)
		case "resolution":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.resolution); out.resolution = clone_str(v)
		case "fps":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.has_fps = true
			out.fps = u32(v)
		case "endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.endpoint_id); out.endpoint_id = clone_str(v)
		case "addr":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.addr); out.addr = clone_str(v)
		case "moonlight_version":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.moonlight_version); out.moonlight_version = clone_str(v)
		case "error":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.error); out.error = clone_str(v)
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_host_summary :: proc(r: ^Cbor_Reader) -> (out: Host_Summary, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do host_summary_destroy(&out)
	pin: string
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.id); out.id = clone_str(v)
		case "label":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.label); out.label = clone_str(v)
		case "pinned_spki_sha256":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			pin = v
		case "os":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.os = parse_local_os(v)
		case "enabled":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.enabled = v
		case "state":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.state = parse_channel_state(v)
		case "endpoints":
			alen, aok := cbor_read_array_len(r); if !aok do return {}, false
			for _ in 0 ..< alen {
				ep, ep_ok := decode_endpoint_summary(r)
				if !ep_ok do return {}, false
				append(&out.endpoints, ep)
			}
		case "active_endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.active_endpoint_id); out.active_endpoint_id = clone_str(v)
		case "standby_endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.standby_endpoint_id); out.standby_endpoint_id = clone_str(v)
		case "rtt_ms":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.has_rtt_ms = true
			out.rtt_ms = u32(v)
		case "os_version":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.os_version); out.os_version = clone_str(v)
		case "sunshine":
			sunshine_summary_destroy(&out.sunshine)
			v, vok := decode_sunshine_summary(r); if !vok do return {}, false
			out.has_sunshine = true
			out.sunshine = v
		case "stream":
			stream_summary_destroy(&out.stream)
			v, vok := decode_stream_summary(r); if !vok do return {}, false
			out.has_stream = true
			out.stream = v
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	if len(pin) > 0 do out.pinned_spki_sha256 = clone_str(pin)
	ok = true
	return out, true
}

decode_channel_snapshot :: proc(r: ^Cbor_Reader) -> (out: Channel_Snapshot, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do channel_snapshot_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "host_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.host_id); out.host_id = clone_str(v)
		case "state":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.state = parse_channel_state(v)
		case "active_endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.active_endpoint_id); out.active_endpoint_id = clone_str(v)
		case "standby_endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.standby_endpoint_id); out.standby_endpoint_id = clone_str(v)
		case "forced_endpoint_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.forced_endpoint_id); out.forced_endpoint_id = clone_str(v)
		case "active_kind":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.has_active_kind = true
			out.active_kind = parse_link_kind(v)
		case "rtt_ms":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.has_rtt_ms = true
			out.rtt_ms = u32(v)
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_display_input :: proc(r: ^Cbor_Reader) -> (out: Display_Input, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do display_input_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "host_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.host_id); out.host_id = clone_str(v)
		case "port_label":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.port_label); out.port_label = clone_str(v)
		case "vcp_code":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.vcp_code = u8(v)
		case "vcp_value":
			v, vok := cbor_read_uint(r); if !vok do return {}, false
			out.vcp_value = u16(v)
		case "selected":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.selected = v
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_display_state :: proc(r: ^Cbor_Reader) -> (out: Display_State, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do display_state_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "host_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.host_id); out.host_id = clone_str(v)
		case "hpd":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.hpd = v
		case "ddc_capable":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.ddc_capable = v
		case "is_virtual":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.is_virtual = v
		case "monitor_id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.monitor_id); out.monitor_id = clone_str(v)
		case "edid_hash":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.edid_hash); out.edid_hash = clone_str(v)
		case "connector":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.connector); out.connector = clone_str(v)
		case "active_video_owner":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.active_video_owner); out.active_video_owner = clone_str(v)
		case "label":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.label); out.label = clone_str(v)
		case "inputs":
			alen, aok := cbor_read_array_len(r); if !aok do return {}, false
			for _ in 0 ..< alen {
				inp, iok := decode_display_input(r)
				if !iok do return {}, false
				append(&out.inputs, inp)
			}
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	// Derive canonical delta key "<host_id>:<edid_hash_or_connector>" when not set by delta op.
	suffix := out.edid_hash if len(out.edid_hash) > 0 else out.connector
	out.key = strings.concatenate({out.host_id, ":", suffix})
	ok = true
	return out, true
}

decode_outlets :: proc(r: ^Cbor_Reader) -> (out: Outlets, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "tb":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.tb = v
		case "wired":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.wired = v
		case "wifi":
			v, vok := cbor_read_bool(r); if !vok do return {}, false
			out.wifi = v
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	return out, true
}

decode_health_entry :: proc(r: ^Cbor_Reader) -> (out: Health_Entry, ok: bool) {
	n, map_ok := cbor_read_map_len(r)
	if !map_ok do return {}, false
	defer if !ok do health_entry_destroy(&out)
	for _ in 0 ..< n {
		key, kok := cbor_read_text(r)
		if !kok do return {}, false
		switch key {
		case "id":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.id); out.id = clone_str(v)
		case "status":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			out.status = parse_health_status(v)
		case "message":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.message); out.message = clone_str(v)
		case "hostname":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.hostname); out.hostname = clone_str(v)
		case "os_version":
			v, vok := cbor_read_text(r); if !vok do return {}, false
			delete(out.os_version); out.os_version = clone_str(v)
		case "outlets":
			v, vok := decode_outlets(r); if !vok do return {}, false
			out.has_outlets = true
			out.outlets = v
		case:
			if !cbor_skip_item(r) do return {}, false
		}
	}
	ok = true
	return out, true
}

decode_stream_pair_result :: proc(raw: []u8) -> (out: Stream_Pair_Result, ok: bool) {
	r := cbor_reader_init(raw)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return {}, false
	for _ in 0 ..< n {
		key, kok := cbor_read_text(&r)
		if !kok do return {}, false
		switch key {
		case "paired":
			v, vok := cbor_read_bool(&r); if !vok do return {}, false
			out.paired = v
		case "host_id":
			v, vok := cbor_read_text(&r); if !vok do return {}, false
			out.host_id = v
		case "endpoint_id":
			v, vok := cbor_read_text(&r); if !vok do return {}, false
			out.endpoint_id = v
		case "client_name":
			v, vok := cbor_read_text(&r); if !vok do return {}, false
			out.client_name = v
		case:
			if !cbor_skip_item(&r) do return {}, false
		}
	}
	return out, true
}

decode_response_envelope :: proc(payload: []u8) -> (out: Response_Envelope, ok: bool) {
	r := cbor_reader_init(payload)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return {}, false
	has_req := false
	has_result := false
	has_error := false
	for _ in 0 ..< n {
		key, kok := cbor_read_text(&r)
		if !kok do return {}, false
		switch key {
		case "type":
			if !cbor_skip_item(&r) do return {}, false
		case "request_id":
			b, bok := cbor_read_bytes(&r)
			if !bok || len(b) != 16 do return {}, false
			copy(out.request_id[:], b)
			has_req = true
		case "method":
			v, vok := cbor_read_text(&r); if !vok do return {}, false
			out.method = v
		case "result":
			raw, rok := cbor_read_raw_slice(&r); if !rok do return {}, false
			out.result_raw = raw
			has_result = true
		case "error":
			en, eok := cbor_read_map_len(&r); if !eok do return {}, false
			for _ in 0 ..< en {
				ek, ekok := cbor_read_text(&r); if !ekok do return {}, false
				switch ek {
				case "code":
					v, vok := cbor_read_text(&r); if !vok do return {}, false
					out.err_code = v
				case "message":
					v, vok := cbor_read_text(&r); if !vok do return {}, false
					out.err_message = v
				case:
					if !cbor_skip_item(&r) do return {}, false
				}
			}
			has_error = true
		case:
			if !cbor_skip_item(&r) do return {}, false
		}
	}
	if !has_req || (has_result == has_error) {
		return {}, false
	}
	out.ok = has_result
	return out, true
}

scan_message_type :: proc(payload: []u8) -> (string, bool) {
	r := cbor_reader_init(payload)
	n, map_ok := cbor_read_map_len(&r)
	if !map_ok do return "", false
	for _ in 0 ..< n {
		key, kok := cbor_read_text(&r)
		if !kok do return "", false
		if key == "type" {
			return cbor_read_text(&r)
		}
		if !cbor_skip_item(&r) do return "", false
	}
	return "", false
}
