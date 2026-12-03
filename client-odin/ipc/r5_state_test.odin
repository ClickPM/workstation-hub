// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:fmt"
import "core:testing"
import ui "../ui"

r5_test_cleanup :: proc(c: ^Live_Client) {
	live_client_clear_state(c)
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
}

write_empty_items :: proc(w: ^Cbor_Writer, name: string) {
	cbor_write_text(w,name)
	cbor_write_map(w,1)
	cbor_write_text(w,"items")
	cbor_write_array(w,0)
}

write_minimal_hosts :: proc(w: ^Cbor_Writer) {
	cbor_write_text(w,"hosts")
	cbor_write_map(w,1)
	cbor_write_text(w,"items")
	cbor_write_array(w,1)
	cbor_write_map(w,8)
	cbor_write_text(w,"id"); cbor_write_text(w,"mac-1")
	cbor_write_text(w,"label"); cbor_write_text(w,"Mac mini M4")
	cbor_write_text(w,"os"); cbor_write_text(w,"macos")
	cbor_write_text(w,"enabled"); cbor_write_bool(w,true)
	cbor_write_text(w,"pinned_spki_sha256"); cbor_write_text(w,"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
	cbor_write_text(w,"ssh_bootstrap_target"); cbor_write_text(w,"mac-mini")
	cbor_write_text(w,"state"); cbor_write_text(w,"active")
	cbor_write_text(w,"endpoints"); cbor_write_array(w,0)
}

write_host_value_pin :: proc(pin: string) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,8)
	cbor_write_text(&w,"id"); cbor_write_text(&w,"mac-1")
	cbor_write_text(&w,"label"); cbor_write_text(&w,"Mac mini M4")
	cbor_write_text(&w,"os"); cbor_write_text(&w,"macos")
	cbor_write_text(&w,"enabled"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"pinned_spki_sha256"); cbor_write_text(&w,pin)
	cbor_write_text(&w,"ssh_bootstrap_target"); cbor_write_text(&w,"mac-mini")
	cbor_write_text(&w,"state"); cbor_write_text(&w,"active")
	cbor_write_text(&w,"endpoints"); cbor_write_array(&w,0)
	return w.buf[:]
}

write_clipboard_snapshot_section :: proc(w: ^Cbor_Writer) {
	cbor_write_text(w,"clipboard")
	cbor_write_map(w,1)
	cbor_write_text(w,"items")
	cbor_write_array(w,1)
	cbor_write_map(w,6)
	cbor_write_text(w,"host_id"); cbor_write_text(w,"mac-1")
	cbor_write_text(w,"enabled"); cbor_write_bool(w,true)
	cbor_write_text(w,"text"); cbor_write_bool(w,true)
	cbor_write_text(w,"image"); cbor_write_bool(w,false)
	cbor_write_text(w,"supported"); cbor_write_bool(w,true)
	cbor_write_text(w,"recent")
	cbor_write_array(w,4)
	cbor_write_map(w,6)
	cbor_write_text(w,"kind"); cbor_write_text(w,"text")
	cbor_write_text(w,"direction"); cbor_write_text(w,"incoming")
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000000000)
	cbor_write_text(w,"total_bytes"); cbor_write_uint(w,2048)
	cbor_write_text(w,"hash_prefix"); cbor_write_text(w,"a1b2c3d4")
	cbor_write_text(w,"body"); cbor_write_text(w,"ADVERSARIAL-CONTENT-NEVER-COPY")
	cbor_write_map(w,5)
	cbor_write_text(w,"kind"); cbor_write_text(w,"text")
	cbor_write_text(w,"direction"); cbor_write_text(w,"outgoing")
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000000001)
	cbor_write_text(w,"total_bytes"); cbor_write_uint(w,10)
	cbor_write_text(w,"hash_prefix"); cbor_write_text(w,"A1B2C3D4")
	cbor_write_map(w,4)
	cbor_write_text(w,"kind"); cbor_write_text(w,"files")
	cbor_write_text(w,"direction"); cbor_write_text(w,"incoming")
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000000002)
	cbor_write_text(w,"total_bytes"); cbor_write_uint(w,99)
	cbor_write_map(w,4)
	cbor_write_text(w,"kind"); cbor_write_text(w,"text")
	cbor_write_text(w,"direction"); cbor_write_text(w,"sideways")
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000000003)
	cbor_write_text(w,"total_bytes"); cbor_write_uint(w,100)
}

write_policies_snapshot_section :: proc(w: ^Cbor_Writer) {
	cbor_write_text(w,"policies")
	cbor_write_map(w,1)
	cbor_write_text(w,"items")
	cbor_write_array(w,2)
	cbor_write_map(w,5)
	cbor_write_text(w,"id"); cbor_write_text(w,"usb-switch")
	cbor_write_text(w,"trigger"); cbor_write_text(w,"master_usb_arrived")
	cbor_write_text(w,"actions_count"); cbor_write_uint(w,1)
	cbor_write_text(w,"enabled"); cbor_write_bool(w,true)
	cbor_write_text(w,"actions"); cbor_write_array(w,1); cbor_write_text(w,"ddc_switch")
	cbor_write_map(w,5)
	cbor_write_text(w,"id"); cbor_write_text(w,"display-off-sleep")
	cbor_write_text(w,"trigger"); cbor_write_text(w,"master_display_off")
	cbor_write_text(w,"actions_count"); cbor_write_uint(w,1)
	cbor_write_text(w,"enabled"); cbor_write_bool(w,true)
	cbor_write_text(w,"actions"); cbor_write_array(w,1); cbor_write_text(w,"display_sleep")
}

write_events_snapshot_section :: proc(w: ^Cbor_Writer) {
	cbor_write_text(w,"events")
	cbor_write_map(w,1)
	cbor_write_text(w,"items")
	cbor_write_array(w,2)
	cbor_write_map(w,3)
	cbor_write_text(w,"id"); cbor_write_uint(w,1)
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000000000)
	cbor_write_text(w,"kind"); cbor_write_text(w,"channel_online")
	cbor_write_map(w,6)
	cbor_write_text(w,"id"); cbor_write_uint(w,2)
	cbor_write_text(w,"timestamp_ms"); cbor_write_uint(w,1760000001000)
	cbor_write_text(w,"kind"); cbor_write_text(w,"clipboard_received")
	cbor_write_text(w,"clipboard_kind"); cbor_write_text(w,"text")
	cbor_write_text(w,"total_bytes"); cbor_write_uint(w,2048)
	cbor_write_text(w,"html"); cbor_write_text(w,"<script>never-copy</script>")
}

build_r5_snapshot :: proc(with_r5: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,10 if with_r5 else 7)
	cbor_write_text(&w,"type"); cbor_write_text(&w,"state_snapshot")
	cbor_write_text(&w,"seq"); cbor_write_uint(&w,1)
	write_minimal_hosts(&w)
	write_empty_items(&w,"channels")
	write_empty_items(&w,"displays")
	write_empty_items(&w,"transfers")
	write_empty_items(&w,"health")
	if with_r5 {
		write_clipboard_snapshot_section(&w)
		write_policies_snapshot_section(&w)
		write_events_snapshot_section(&w)
	}
	return w.buf[:]
}

write_clipboard_value :: proc(enabled,text,image: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,6)
	cbor_write_text(&w,"host_id"); cbor_write_text(&w,"mac-1")
	cbor_write_text(&w,"enabled"); cbor_write_bool(&w,enabled)
	cbor_write_text(&w,"text"); cbor_write_bool(&w,text)
	cbor_write_text(&w,"image"); cbor_write_bool(&w,image)
	cbor_write_text(&w,"supported"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"recent"); cbor_write_array(&w,0)
	return w.buf[:]
}

write_policy_value :: proc(id: string, enabled: bool, sleep: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,5)
	cbor_write_text(&w,"id"); cbor_write_text(&w,id)
	cbor_write_text(&w,"trigger"); cbor_write_text(&w,"master_display_off" if sleep else "master_usb_arrived")
	cbor_write_text(&w,"actions_count"); cbor_write_uint(&w,1)
	cbor_write_text(&w,"enabled"); cbor_write_bool(&w,enabled)
	cbor_write_text(&w,"actions"); cbor_write_array(&w,1)
	cbor_write_text(&w,"display_sleep" if sleep else "ddc_switch")
	return w.buf[:]
}

write_event_value :: proc(id,timestamp: u64, kind: string) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,3)
	cbor_write_text(&w,"id"); cbor_write_uint(&w,id)
	cbor_write_text(&w,"timestamp_ms"); cbor_write_uint(&w,timestamp)
	cbor_write_text(&w,"kind"); cbor_write_text(&w,kind)
	return w.buf[:]
}

write_delta_one :: proc(seq: u64, topic, op, key: string, value: []u8) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,3)
	cbor_write_text(&w,"type"); cbor_write_text(&w,"state_delta")
	cbor_write_text(&w,"seq"); cbor_write_uint(&w,seq)
	cbor_write_text(&w,"ops"); cbor_write_array(&w,1)
	if len(value) > 0 {
		cbor_write_map(&w,4)
	} else {
		cbor_write_map(&w,3)
	}
	cbor_write_text(&w,"topic"); cbor_write_text(&w,topic)
	cbor_write_text(&w,"op"); cbor_write_text(&w,op)
	cbor_write_text(&w,"key"); cbor_write_text(&w,key)
	if len(value) > 0 {
		cbor_write_text(&w,"value")
		append(&w.buf, ..value)
	}
	return w.buf[:]
}

@(test)
r5_snapshot_projection_metadata_and_absence :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	snap := build_r5_snapshot(true)
	testing.expect(t,validate_cbor_frame_payload(snap),"snapshot cbor valid")
	testing.expect(t,live_client_handle_frame(&c,snap),"snapshot should decode")
	testing.expect(t,c.has_clipboard_topic && c.has_policies_topic && c.has_events_topic,"topics present")
	testing.expect_value(t,len(c.clipboard),1)
	testing.expect_value(t,c.clipboard[0].recent_len,2)
	testing.expect_value(t,c.clipboard[0].recent[0].kind,ui.Clipboard_Kind.Text)
	testing.expect_value(t,c.clipboard[0].recent[0].total_bytes,u64(2048))
	testing.expect_value(t,c.clipboard[0].recent[1].hash_prefix[0],u8(0))
	testing.expect_value(t,len(c.policies),2)
	testing.expect_value(t,len(c.events),2)
	testing.expect_value(t,c.events[0].id,u64(2))
	testing.expect_value(t,c.events[1].id,u64(1))

	s := live_client_snapshot(&c)
	testing.expect(t,s.has_clipboard,"clipboard card projected")
	testing.expect_value(t,len(s.clipboard_entries),2)
	testing.expect_value(t,len(string(s.clipboard_entries[0].hash_prefix)),8)
	testing.expect_value(t,s.clipboard_entries[0].size,"2.0 KiB")
	testing.expect(t,s.clipboard_entries[1].hash_prefix == nil,"invalid hash omitted")
	testing.expect(t,s.clipboard_settings_editable,"settings host editable")
	testing.expect_value(t,len(s.policies),2)
	testing.expect(t,s.policies[0].can_enable,"ddc rule can toggle")
	testing.expect(t,s.policies[1].display_sleep,"sleep rule marked display sleep")
	testing.expect(t,!s.policies[1].can_enable,"sleep rule cannot be enabled")
	testing.expect_value(t,len(s.events),2)
	testing.expect_value(t,s.events[0].summary,"已接收剪贴板 · 文本 · 2.0 KiB")
	testing.expect_value(t,s.events[1].summary,"信道已上线")
	testing.expect_value(t,s.events[0].time,"08:53:21")

	// Missing optional topics in a full snapshot are supported absence and clear the tables.
	old_snap := build_r5_snapshot(false)
	testing.expect(t,live_client_handle_frame(&c,old_snap),"old snapshot should decode")
	testing.expect_value(t,len(c.clipboard),0)
	testing.expect_value(t,len(c.policies),0)
	testing.expect_value(t,len(c.events),0)
	testing.expect(t,!c.has_clipboard_topic && !c.has_policies_topic && !c.has_events_topic,"topic flags cleared")
	old_projection := live_client_snapshot(&c)
	testing.expect(t,len(old_projection.hosts) > 0,"old snapshot still projects host views")

	// Re-add rows and ensure the resync path clears them too.
	snap2 := build_r5_snapshot(true)
	testing.expect(t,live_client_handle_frame(&c,snap2),"snapshot reapply")
	resync := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&resync,2)
	cbor_write_text(&resync,"type"); cbor_write_text(&resync,"resync_required")
	cbor_write_text(&resync,"reason"); cbor_write_text(&resync,"test")
	testing.expect(t,live_client_handle_frame(&c,resync.buf[:]),"resync should decode")
	cbor_writer_destroy(&resync)
	testing.expect_value(t,len(c.clipboard),0)
	testing.expect_value(t,len(c.policies),0)
	testing.expect_value(t,len(c.events),0)
}

@(test)
r5_delta_update_remove_order_and_bounds :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"initial snapshot")

	// Topic op_key is authoritative; mismatched payload ids are rejected.
	bad_clip := write_clipboard_value(false,false,true)
	bad_frame := write_delta_one(2,"clipboard","upsert","other-host",bad_clip)
	testing.expect(t,!live_client_handle_frame(&c,bad_frame),"clipboard key mismatch rejected")
	testing.expect(t,c.clipboard[0].enabled,"rejected clipboard upsert did not mutate")

	clip := write_clipboard_value(false,false,true)
	frame := write_delta_one(2,"clipboard","upsert","mac-1",clip)
	testing.expect(t,live_client_handle_frame(&c,frame),"clipboard update")
	testing.expect(t,!c.clipboard[0].enabled && !c.clipboard[0].text && c.clipboard[0].image,"clipboard update values")

	pol := write_policy_value("usb-switch",false,false)
	frame2 := write_delta_one(3,"policies","upsert","usb-switch",pol)
	testing.expect(t,live_client_handle_frame(&c,frame2),"policy update")
	testing.expect(t,!c.policies[0].enabled,"policy update value")

	ev := write_event_value(3,1760000002000,"display_changed")
	frame3 := write_delta_one(4,"events","upsert","3",ev)
	testing.expect(t,live_client_handle_frame(&c,frame3),"event update")
	testing.expect_value(t,len(c.events),3)
	testing.expect_value(t,c.events[0].id,u64(3))
	testing.expect_value(t,c.events[1].id,u64(2))

	testing.expect(t,live_client_handle_frame(&c,write_delta_one(5,"clipboard","remove","mac-1",nil)),"clipboard remove")
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(6,"policies","remove","usb-switch",nil)),"policy remove")
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(7,"events","remove","3",nil)),"event remove")
	testing.expect_value(t,len(c.clipboard),0)
	testing.expect_value(t,len(c.policies),1)
	testing.expect_value(t,len(c.events),2)
	testing.expect_value(t,c.events[0].id,u64(2))

	// Bound is enforced even when removals for old events never arrive.
	for id in u64(100)..<u64(170) {
		row := R5_Event{id=id,timestamp_ms=1760000000000+id,kind=.Channel_Online}
		key := fmt.tprintf("%d",id)
		testing.expect(t,store_r5_event(&c,row,key),"event store")
	}
	testing.expect_value(t,len(c.events),64)
	testing.expect_value(t,c.events[0].id,u64(169))
	testing.expect_value(t,c.events[63].id,u64(106))
	projected := live_client_snapshot(&c)
	testing.expect_value(t,len(projected.events),5)
	testing.expect_value(t,projected.events[0].time,"08:53:20")
}

Captured_Frames :: struct {
	frames: [dynamic][]u8,
}

capture_test_send :: proc(ctx: rawptr, frame: []u8) -> bool {
	cap := (^Captured_Frames)(ctx)
	buf := make([]u8,len(frame),context.temp_allocator)
	copy(buf,frame)
	append(&cap.frames,buf)
	return true
}

Decoded_R5_Request :: struct {
	method, delivery, host_id, id: string,
	has_enabled, enabled, has_text, text, has_image, image: bool,
	topic_count: int,
	topics: [8]string,
	ok: bool,
}

decode_r5_request :: proc(frame: []u8) -> (out: Decoded_R5_Request) {
	if len(frame) <= 4 do return out
	r := cbor_reader_init(frame[4:])
	n,ok := cbor_read_map_len(&r)
	if !ok do return out
	params_raw: []u8
	for _ in 0..<n {
		key,kok := cbor_read_text(&r); if !kok do return out
		if key == "method" {
			v,vok := cbor_read_text(&r); if !vok do return out
			out.method = v
		} else if key == "delivery" {
			v,vok := cbor_read_text(&r); if !vok do return out
			out.delivery = v
		} else if key == "params" {
			v,vok := cbor_read_raw_slice(&r); if !vok do return out
			params_raw = v
		} else if !cbor_skip_item(&r) do return out
	}
	pr := cbor_reader_init(params_raw)
	pn,pok := cbor_read_map_len(&pr); if !pok do return out
	for _ in 0..<pn {
		key,kok := cbor_read_text(&pr); if !kok do return out
		switch key {
		case "host_id":
			v,vok := cbor_read_text(&pr); if !vok do return out
			out.host_id = v
		case "id":
			v,vok := cbor_read_text(&pr); if !vok do return out
			out.id = v
		case "enabled":
			v,vok := cbor_read_bool(&pr); if !vok do return out
			out.enabled = v; out.has_enabled = true
		case "text":
			v,vok := cbor_read_bool(&pr); if !vok do return out
			out.text = v; out.has_text = true
		case "image":
			v,vok := cbor_read_bool(&pr); if !vok do return out
			out.image = v; out.has_image = true
		case "topics":
			alen,aok := cbor_read_array_len(&pr); if !aok do return out
			out.topic_count = alen
			for i in 0..<alen {
				v,vok := cbor_read_text(&pr); if !vok do return out
				if i < len(out.topics) do out.topics[i] = v
			}
		case:
			if !cbor_skip_item(&pr) do return out
		}
	}
	out.ok = true
	return out
}

@(test)
r5_intent_rpc_targets_and_sleep_guard :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"initial snapshot")
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),1)
	req := decode_r5_request(cap.frames[0])
	testing.expect(t,req.ok,"clipboard request decodes")
	testing.expect_value(t,req.method,"clipboard.settings")
	testing.expect_value(t,req.delivery,"at_least_once")
	testing.expect_value(t,req.host_id,"mac-1")
	testing.expect(t,req.has_enabled && !req.enabled && !req.has_text && !req.has_image,"master fields exact")
	testing.expect(t,c.clipboard[0].enabled,"clipboard cache not optimistically mutated")

	live_client_handle_intent(&c,{kind=.Clipboard_Text,enabled=true,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),2)
	req2 := decode_r5_request(cap.frames[1])
	testing.expect_value(t,req2.method,"clipboard.settings")
	testing.expect_value(t,req2.host_id,"mac-1")
	testing.expect(t,req2.has_text && req2.text && !req2.has_enabled && !req2.has_image,"text fields exact")

	live_client_handle_intent(&c,{kind=.Clipboard_Image,enabled=true})
	testing.expect_value(t,len(cap.frames),3)
	card_req := decode_r5_request(cap.frames[2])
	testing.expect_value(t,card_req.method,"clipboard.settings")
	testing.expect_value(t,card_req.host_id,"mac-1")
	testing.expect(t,card_req.has_image && card_req.image && !card_req.has_enabled && !card_req.has_text,"card image target exact")

	before := len(cap.frames)
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=true,rule_id="display-off-sleep"})
	testing.expect_value(t,len(cap.frames),before)
	testing.expect(t,c.policies[1].enabled,"blocked sleep enable did not mutate cache")

	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=false,rule_id="display-off-sleep"})
	testing.expect_value(t,len(cap.frames),before+1)
	req3 := decode_r5_request(cap.frames[before])
	testing.expect_value(t,req3.method,"policy.set_enabled")
	testing.expect_value(t,req3.delivery,"at_least_once")
	testing.expect_value(t,req3.id,"display-off-sleep")
	testing.expect(t,req3.has_enabled && !req3.enabled,"sleep disable fields exact")

	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=false,rule_id="usb-switch"})
	testing.expect_value(t,len(cap.frames),before+2)
	req4 := decode_r5_request(cap.frames[before+1])
	testing.expect_value(t,req4.method,"policy.set_enabled")
	testing.expect_value(t,req4.id,"usb-switch")
	testing.expect(t,req4.has_enabled && !req4.enabled,"normal policy disable exact")
	testing.expect(t,c.policies[0].enabled,"normal policy cache not optimistically mutated")

	before2 := len(cap.frames)
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=true,rule_id="missing-rule"})
	testing.expect_value(t,len(cap.frames),before2)
}

@(test)
r5_offline_enabled_mac_clipboard_can_only_be_turned_off :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	c.selected_host_id = clone_str("mac-1")
	defer r5_test_cleanup(&c)
	append(&c.hosts, Host_Summary{id=clone_str("mac-1"),label=clone_str("Mac mini M4"),os=.Macos,enabled=true,state=.Disconnected})
	append(&c.clipboard, Clipboard_Host_State{host_id=clone_str("mac-1"),enabled=true,text=true,image=true,supported=false})
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	s := live_client_snapshot(&c)
	testing.expect(t, s.clipboard_text_editable && s.clipboard_image_editable, "offline enabled overview sub-switches can be turned off")
	testing.expect(t, s.clipboard_settings_editable, "offline enabled master switch can be turned off")
	testing.expect(t, s.clipboard_settings_text_editable && s.clipboard_settings_image_editable, "offline enabled settings sub-switches can be turned off")

	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),1)
	if len(cap.frames) == 1 {
		req := decode_r5_request(cap.frames[0])
		testing.expect_value(t,req.method,"clipboard.settings")
		testing.expect(t,req.has_enabled && !req.enabled,"offline master disable is sent")
	}
	live_client_handle_intent(&c,{kind=.Clipboard_Text,enabled=false,clipboard_settings=true})
	live_client_handle_intent(&c,{kind=.Clipboard_Image,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),3)
	if len(cap.frames) == 3 {
		text_req := decode_r5_request(cap.frames[1])
		image_req := decode_r5_request(cap.frames[2])
		testing.expect(t,text_req.has_text && !text_req.text,"offline enabled text disable is sent")
		testing.expect(t,image_req.has_image && !image_req.image,"offline enabled image disable is sent")
	}

	c.clipboard[0].enabled = false
	c.clipboard[0].text = false
	c.clipboard[0].image = false
	s = live_client_snapshot(&c)
	testing.expect(t,!s.clipboard_settings_editable,"offline disabled master cannot be enabled")
	testing.expect(t,!s.clipboard_text_editable && !s.clipboard_image_editable,"offline disabled overview sub-switches cannot be enabled")
	before := len(cap.frames)
	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=true,clipboard_settings=true})
	live_client_handle_intent(&c,{kind=.Clipboard_Text,enabled=true,clipboard_settings=true})
	live_client_handle_intent(&c,{kind=.Clipboard_Image,enabled=true,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),before)

	c.clipboard[0].enabled = true
	s = live_client_snapshot(&c)
	testing.expect(t,!s.clipboard_settings_text_editable && !s.clipboard_settings_image_editable,"offline closed sub-switches cannot be enabled")
	before = len(cap.frames)
	live_client_handle_intent(&c,{kind=.Clipboard_Text,enabled=true,clipboard_settings=true})
	live_client_handle_intent(&c,{kind=.Clipboard_Image,enabled=true,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),before)
}

@(test)
r5_subscribe_modern_and_legacy_fallback_once :: proc(t: ^testing.T) {
	modern, mok := encode_subscribe_frame(gen_request_id(),context.temp_allocator,false)
	testing.expect(t,mok,"modern subscribe encodes")
	modern_req := decode_r5_request(modern)
	testing.expect(t,modern_req.ok && modern_req.method == "state.subscribe","modern subscribe decodes")
	testing.expect_value(t,modern_req.topic_count,8)
	expected_modern := [?]string{"hosts","channels","displays","transfers","health","clipboard","policies","events"}
	for want,i in expected_modern do testing.expect_value(t,modern_req.topics[i],want)
	legacy, lok := encode_subscribe_frame(gen_request_id(),context.temp_allocator,true)
	testing.expect(t,lok,"legacy subscribe encodes")
	legacy_req := decode_r5_request(legacy)
	testing.expect_value(t,legacy_req.topic_count,5)
	for i in 0..<5 do testing.expect_value(t,legacy_req.topics[i],expected_modern[i])

	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	resp := Response_Envelope{method="state.subscribe",ok=false,err_code="invalid_params"}
	live_handle_response(&c,resp)
	testing.expect_value(t,len(cap.frames),1)
	retry := decode_r5_request(cap.frames[0])
	testing.expect(t,retry.ok && retry.method == "state.subscribe","fallback frame decodes")
	testing.expect_value(t,retry.topic_count,5)
	live_handle_response(&c,resp)
	testing.expect_value(t,len(cap.frames),1)
}

@(test)
r5_settings_host_single_fallback_and_ambiguous_guard :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"initial snapshot")
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	delete(c.selected_host_id)
	c.selected_host_id = clone_str("master-windows")
	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),1)
	req := decode_r5_request(cap.frames[0])
	testing.expect_value(t,req.host_id,"mac-1")
	settings_projection := live_client_snapshot(&c)
	testing.expect(t,!settings_projection.has_clipboard && !settings_projection.clipboard_master,"local card remains absent/zero")
	testing.expect(t,settings_projection.clipboard_settings_master && settings_projection.clipboard_settings_text && !settings_projection.clipboard_settings_image,"settings uses chosen row state")
	c.connected = false
	disconnected_projection := live_client_snapshot(&c)
	testing.expect(t,!disconnected_projection.clipboard_settings_editable,"disconnected settings noneditable")
	c.connected = true

	append(&c.hosts,Host_Summary{id=clone_str("mac-2"),label=clone_str("Mac second"),os=.Macos,enabled=true,state=.Active})
	append(&c.clipboard,Clipboard_Host_State{host_id=clone_str("mac-2"),enabled=true,text=true,image=true,supported=true})
	before := len(cap.frames)
	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),before)
	s := live_client_snapshot(&c)
	testing.expect(t,!s.clipboard_settings_editable,"ambiguous settings target noneditable")

	for &row in c.clipboard do clipboard_host_state_destroy(&row)
	clear(&c.clipboard)
	append(&c.clipboard,Clipboard_Host_State{host_id=clone_str("mac-2"),enabled=true,text=true,image=true,supported=true})
	delete(c.selected_host_id)
	c.selected_host_id = clone_str("mac-1")
	before_missing := len(cap.frames)
	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),before_missing)
	missing_projection := live_client_snapshot(&c)
	testing.expect(t,!missing_projection.clipboard_settings_editable,"selected Mac missing row is noneditable")
}

write_policy_missing_runtime :: proc(id: string, with_actions: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,4 if with_actions else 3)
	cbor_write_text(&w,"id"); cbor_write_text(&w,id)
	cbor_write_text(&w,"trigger"); cbor_write_text(&w,"master_usb_arrived")
	cbor_write_text(&w,"actions_count"); cbor_write_uint(&w,1)
	if with_actions {
		cbor_write_text(&w,"actions"); cbor_write_array(&w,1); cbor_write_text(&w,"ddc_switch")
	}
	return w.buf[:]
}

@(test)
r5_policy_missing_runtime_state_is_read_only :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"initial snapshot")
	missing := write_policy_missing_runtime("missing-enabled",true)
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(2,"policies","upsert","missing-enabled",missing)),"missing enabled upsert")
	missing_actions := write_policy_missing_runtime("missing-actions",false)
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(3,"policies","upsert","missing-actions",missing_actions)),"missing actions upsert")
	s := live_client_snapshot(&c)
	found := false
	for row in s.policies {
		if string(row.id) == "missing-enabled" {
			found = true
			testing.expect(t,!row.enabled && !row.can_enable && !row.display_sleep,"missing enabled row read-only")
		}
	}
	found_actions := false
	for row in s.policies {
		if string(row.id) == "missing-actions" {
			found_actions = true
			testing.expect(t,!row.enabled && !row.can_enable && !row.display_sleep,"missing actions row read-only")
		}
	}
	testing.expect(t,found && found_actions,"missing runtime rows projected")

	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=true,rule_id="missing-enabled"})
	testing.expect_value(t,len(cap.frames),0)
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=true,rule_id="missing-actions"})
	testing.expect_value(t,len(cap.frames),0)
}

@(test)
r5_clipboard_recent_cap_eight :: proc(t: ^testing.T) {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,6)
	cbor_write_text(&w,"host_id"); cbor_write_text(&w,"mac-1")
	cbor_write_text(&w,"enabled"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"text"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"image"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"supported"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"recent"); cbor_write_array(&w,10)
	for i in 0..<10 {
		cbor_write_map(&w,4)
		cbor_write_text(&w,"kind"); cbor_write_text(&w,"text")
		cbor_write_text(&w,"direction"); cbor_write_text(&w,"incoming")
		cbor_write_text(&w,"timestamp_ms"); cbor_write_uint(&w,1760000000000+u64(i))
		cbor_write_text(&w,"total_bytes"); cbor_write_uint(&w,u64(10+i))
	}
	r := cbor_reader_init(w.buf[:])
	row,ok := decode_clipboard_host(&r)
	testing.expect(t,ok,"host decodes")
	defer clipboard_host_state_destroy(&row)
	testing.expect_value(t,row.recent_len,8)
	testing.expect_value(t,row.recent[7].total_bytes,u64(17))
}

@(test)
r5_policy_unknown_mixed_action_does_not_lie :: proc(t: ^testing.T) {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,5)
	cbor_write_text(&w,"id"); cbor_write_text(&w,"mixed-unknown")
	cbor_write_text(&w,"trigger"); cbor_write_text(&w,"master_display_off")
	cbor_write_text(&w,"actions_count"); cbor_write_uint(&w,2)
	cbor_write_text(&w,"enabled"); cbor_write_bool(&w,true)
	cbor_write_text(&w,"actions"); cbor_write_array(&w,2)
	cbor_write_text(&w,"display_sleep")
	cbor_write_text(&w,"future_action")
	r := cbor_reader_init(w.buf[:])
	row,ok := decode_policy_state(&r)
	testing.expect(t,ok,"mixed policy decodes")
	testing.expect(t,!row.known_actions && (.Sleep in row.actions),"unknown retained conservatively")

	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,store_policy_state(&c,row,"mixed-unknown"),"store mixed policy")
	c.has_policies_topic = true
	s := live_client_snapshot(&c)
	testing.expect_value(t,len(s.policies),1)
	testing.expect_value(t,s.policies[0].action,"多项动作")
	testing.expect(t,s.policies[0].display_sleep && !s.policies[0].can_enable,"mixed sleep warning retained")

	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=true,rule_id="mixed-unknown"})
	testing.expect_value(t,len(cap.frames),0)
	live_client_handle_intent(&c,{kind=.Set_Policy,enabled=false,rule_id="mixed-unknown"})
	testing.expect_value(t,len(cap.frames),1)
	if len(cap.frames) == 1 {
		req := decode_r5_request(cap.frames[0])
		testing.expect_value(t,req.method,"policy.set_enabled")
		testing.expect_value(t,req.id,"mixed-unknown")
		testing.expect(t,req.has_enabled && !req.enabled,"unknown-action disable exact")
	}
}

@(test)
r5_quick_actions_projection_and_routing :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	c.local_name = clone_str("LOCAL")
	c.selected_host_id = clone_str("mac-1")
	defer r5_test_cleanup(&c)
	append(&c.hosts,Host_Summary{
		id=clone_str("mac-1"),label=clone_str("Mac mini M4"),os=.Macos,enabled=true,state=.Active,
		pinned_spki_sha256=clone_str(BOOTSTRAP_TEST_PIN),
		has_sunshine=true,sunshine=Sunshine_Summary{running=true,paired=true},
		has_stream=true,stream=Stream_Summary{state=.Idle},
	})
	d := Display_State{key=clone_str("display-1"),edid_hash=clone_str("edid"),ddc_capable=true,label=clone_str("工位主屏")}
	append(&d.inputs,
		Display_Input{host_id=clone_str("master-windows"),port_label=clone_str("USB-C"),vcp_code=0x60,vcp_value=0x0f,selected=true},
		Display_Input{host_id=clone_str("mac-1"),port_label=clone_str("HDMI-1"),vcp_code=0x60,vcp_value=0x11,selected=false},
	)
	append(&c.displays,d)

	s := live_client_snapshot(&c)
	testing.expect_value(t,len(s.quick_actions),4)
	testing.expect_value(t,s.quick_actions[0].kind,ui.Quick_Action_Kind.Input)
	testing.expect_value(t,s.quick_actions[0].host_index,0)
	testing.expect(t,s.quick_actions[0].current,"local input current")
	testing.expect_value(t,s.quick_actions[1].host_index,1)
	testing.expect_value(t,s.quick_actions[1].input_index,1)
	testing.expect_value(t,s.quick_actions[2].kind,ui.Quick_Action_Kind.Stream)
	testing.expect_value(t,string(s.quick_actions[2].title),"串流 Mac mini M4")
	testing.expect_value(t,s.quick_actions[3].kind,ui.Quick_Action_Kind.Checklist)
	testing.expect_value(t,s.quick_actions[3].host_index,1)
	testing.expect_value(t,string(s.quick_actions[3].title),"Mac mini M4 · 现场清单")
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	testing.expect(t,live_open_endpoints(&c,s.quick_actions[3].host_index),"checklist quick action binds endpoint view")
	testing.expect_value(t,c.endpoint_view.host_id,"mac-1")
	live_close_endpoints(&c)
	clear(&cap.frames)
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=s.quick_actions[1]})
	testing.expect_value(t,len(cap.frames),1)
	if len(cap.frames) == 1 {
		req := decode_quick_request(cap.frames[0])
		testing.expect(t,req.ok && req.method == "display.set_vcp","valid input routes to display.set_vcp")
		testing.expect_value(t,req.edid_hash,"edid")
		testing.expect_value(t,req.code,u64(0x60))
		testing.expect_value(t,req.value,u64(0x11))
		testing.expect(t,!req.has_host_id,"input quick action omits explicit host_id")
	}
	bad := s.quick_actions[1]
	bad.host_index = 0
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=bad})
	bad = s.quick_actions[1]
	bad.input_index = 9
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=bad})
	testing.expect_value(t,len(cap.frames),1)

	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=s.quick_actions[2]})
	testing.expect_value(t,len(cap.frames),2)
	if len(cap.frames) == 2 {
		req := decode_quick_request(cap.frames[1])
		testing.expect(t,req.ok && req.method == "stream.start","valid stream routes to stream.start")
		testing.expect_value(t,req.host_id,"mac-1")
		testing.expect(t,req.has_display_mode && req.display_mode == "windowed","stream.start display mode exact")
	}
	testing.expect_value(t,c.selected_host_id,"mac-1")
	testing.expect_value(t,c.selected_nav,ui.Nav.Stream)

	c.hosts[0].stream.state = .Streaming
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=s.quick_actions[2]})
	testing.expect_value(t,len(cap.frames),2)
	bad_stream := s.quick_actions[2]
	bad_stream.host_index = 4
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=bad_stream})
	testing.expect_value(t,len(cap.frames),2)

	c.hosts[0].enabled = false
	live_client_handle_intent(&c,{kind=.Quick_Action,quick_action=s.quick_actions[1]})
	testing.expect_value(t,len(cap.frames),2)
	disabled_projection := live_client_snapshot(&c)
	testing.expect_value(t,len(disabled_projection.quick_actions),1)
	testing.expect_value(t,disabled_projection.quick_actions[0].host_index,0)

	c.hosts[0].enabled = true
	delete(c.hosts[0].pinned_spki_sha256)
	c.hosts[0].pinned_spki_sha256 = clone_str("invalid-pin")
	untrusted_projection := live_client_snapshot(&c)
	for action in untrusted_projection.quick_actions do testing.expect(t, action.kind != .Checklist)
}

privacy_result_frame :: proc(host_id,policy: string, include_policy: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&w)
	cbor_write_map(&w,3)
	cbor_write_text(&w,"host_id"); cbor_write_text(&w,host_id)
	cbor_write_text(&w,"onsite_checklist"); cbor_write_array(&w,0)
	cbor_write_text(&w,"privacy")
	cbor_write_map(&w,1)
	cbor_write_text(&w,"mac")
	cbor_write_map(&w,1 if include_policy else 0)
	if include_policy {
		cbor_write_text(&w,"clipboard_access_policy"); cbor_write_text(&w,policy)
	}
	return w.buf[:]
}

@(test)
r5_privacy_query_correlation_cache_and_invalidation :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	defer r5_test_cleanup(&c)
	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"initial snapshot")
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_request_clipboard_privacy(&c)
	testing.expect_value(t,len(cap.frames),1)
	req := decode_r5_request(cap.frames[0])
	testing.expect(t,req.ok,"privacy request decodes")
	testing.expect_value(t,req.method,"host.privacy_status")
	testing.expect_value(t,req.delivery,"at_least_once")
	testing.expect_value(t,req.host_id,"mac-1")
	testing.expect(t,c.clipboard_privacy_pending,"privacy request pending")
	testing.expect_value(t,c.clipboard_privacy_host,"mac-1")
	testing.expect_value(t,c.clipboard_privacy,ui.Clipboard_Permission_View.Unknown)

	wrong_req: [16]u8
	live_handle_response(&c,Response_Envelope{request_id=wrong_req,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-1","always_allow",true)})
	testing.expect(t,c.clipboard_privacy_pending && c.clipboard_privacy == .Unknown,"wrong request correlation ignored")
	live_handle_response(&c,Response_Envelope{request_id=c.clipboard_privacy_request,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-2","always_allow",true)})
	testing.expect(t,!c.clipboard_privacy_pending && c.clipboard_privacy == .Unknown,"wrong host correlation not granted")

	live_request_clipboard_privacy(&c)
	testing.expect_value(t,len(cap.frames),2)
	live_handle_response(&c,Response_Envelope{request_id=c.clipboard_privacy_request,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-1","always_allow",true)})
	testing.expect_value(t,c.clipboard_privacy,ui.Clipboard_Permission_View.Granted)
	projection := live_client_snapshot(&c)
	testing.expect_value(t,len(projection.clipboard_hosts),1)
	testing.expect_value(t,projection.clipboard_hosts[0].permission,ui.Clipboard_Permission_View.Granted)

	replaced_pin := "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(2,"hosts","upsert","mac-1",write_host_value_pin(replaced_pin))),"same-id host replacement")
	testing.expect(t,c.clipboard_privacy == .Unknown && len(c.clipboard_privacy_host) == 0 && !c.clipboard_privacy_pending,"changed pin invalidates granted privacy")

	live_request_clipboard_privacy(&c)
	live_handle_response(&c,Response_Envelope{request_id=c.clipboard_privacy_request,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-1","always_deny",true)})
	testing.expect_value(t,c.clipboard_privacy,ui.Clipboard_Permission_View.Denied)
	live_request_clipboard_privacy(&c)
	live_handle_response(&c,Response_Envelope{request_id=c.clipboard_privacy_request,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-1","sometimes",true)})
	testing.expect_value(t,c.clipboard_privacy,ui.Clipboard_Permission_View.Unknown)
	live_request_clipboard_privacy(&c)
	live_handle_response(&c,Response_Envelope{request_id=c.clipboard_privacy_request,method="host.privacy_status",ok=true,result_raw=privacy_result_frame("mac-1","",false)})
	testing.expect_value(t,c.clipboard_privacy,ui.Clipboard_Permission_View.Unknown)

	live_request_clipboard_privacy(&c)
	testing.expect(t,c.clipboard_privacy_pending,"pending before host removal")
	testing.expect(t,live_client_handle_frame(&c,write_delta_one(3,"hosts","remove","mac-1",nil)),"host removal delta")
	testing.expect(t,!c.clipboard_privacy_pending && len(c.clipboard_privacy_host) == 0,"host removal invalidates privacy")

	testing.expect(t,live_client_handle_frame(&c,build_r5_snapshot(true)),"snapshot readded")
	live_request_clipboard_privacy(&c)
	live_client_clear_state(&c)
	testing.expect(t,!c.clipboard_privacy_pending && len(c.clipboard_privacy_host) == 0 && c.clipboard_privacy == .Unknown,"disconnect cleanup invalidates privacy")
}

Decoded_Quick_Request :: struct {
	method, host_id, edid_hash, display_mode: string,
	code: u64,
	value: u64,
	has_host_id, has_display_mode: bool,
	ok: bool,
}

decode_quick_request :: proc(frame: []u8) -> (out: Decoded_Quick_Request) {
	if len(frame) <= 4 do return out
	r := cbor_reader_init(frame[4:])
	n,ok := cbor_read_map_len(&r)
	if !ok do return out
	params_raw: []u8
	for _ in 0..<n {
		key,kok := cbor_read_text(&r); if !kok do return out
		if key == "method" {
			v,vok := cbor_read_text(&r); if !vok do return out
			out.method = v
		} else if key == "params" {
			v,vok := cbor_read_raw_slice(&r); if !vok do return out
			params_raw = v
		} else if !cbor_skip_item(&r) do return out
	}
	pr := cbor_reader_init(params_raw)
	pn,pok := cbor_read_map_len(&pr); if !pok do return out
	for _ in 0..<pn {
		key,kok := cbor_read_text(&pr); if !kok do return out
		switch key {
		case "host_id":
			v,vok := cbor_read_text(&pr); if !vok do return out
			out.host_id = v; out.has_host_id = true
		case "edid_hash":
			v,vok := cbor_read_text(&pr); if !vok do return out
			out.edid_hash = v
		case "code":
			v,vok := cbor_read_uint(&pr); if !vok do return out
			out.code = v
		case "value":
			v,vok := cbor_read_uint(&pr); if !vok do return out
			out.value = v
		case "display_mode":
			v,vok := cbor_read_text(&pr); if !vok do return out
			out.display_mode = v; out.has_display_mode = true
		case:
			if !cbor_skip_item(&pr) do return out
		}
	}
	out.ok = true
	return out
}

@(test)
r5_selected_mac_missing_row_never_targets_other_row :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	c.selected_host_id = clone_str("mac-1")
	defer r5_test_cleanup(&c)
	append(&c.hosts,Host_Summary{id=clone_str("mac-1"),label=clone_str("Mac mini M4"),os=.Macos,enabled=true,state=.Active})
	append(&c.clipboard,Clipboard_Host_State{host_id=clone_str("mac-2"),enabled=true,text=true,image=true,supported=true})
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	live_client_handle_intent(&c,{kind=.Clipboard_Master,enabled=false,clipboard_settings=true})
	testing.expect_value(t,len(cap.frames),0)
	s := live_client_snapshot(&c)
	testing.expect(t,!s.clipboard_settings_editable,"selected Mac row missing")
	testing.expect(t,!s.has_clipboard,"selected Mac card absent without own row")
}


@(test)
r5_privacy_selected_disabled_mac_does_not_fallback :: proc(t: ^testing.T) {
	c: Live_Client
	c.connected = true
	c.initialized = true
	c.selected_host_id = clone_str("mac-1")
	defer r5_test_cleanup(&c)
	append(&c.hosts,
		Host_Summary{id=clone_str("mac-1"),label=clone_str("Mac selected"),os=.Macos,enabled=false,state=.Disconnected},
		Host_Summary{id=clone_str("mac-2"),label=clone_str("Mac other"),os=.Macos,enabled=true,state=.Active},
	)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap
	live_request_clipboard_privacy(&c)
	testing.expect_value(t,len(cap.frames),0)
	testing.expect(t,!c.clipboard_privacy_pending && len(c.clipboard_privacy_host) == 0,"disabled selected Mac has no privacy target")
}
