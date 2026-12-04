// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"
import "core:time"
import ui "../ui"

Bootstrap_Key :: struct {
	host, kind, fingerprint, known_hosts_line: string,
	port: u16,
}

Bootstrap_State :: struct {
	phase: ui.Ssh_Phase,
	step: int,
	awaiting, cancel_requested: bool,
	request: [16]u8,
	ssh_target: string,
	dry_run, pair_after_install: bool,
	key: Bootstrap_Key,
	host_id, host_pin: string,
	pair_deadline: time.Time,
	notice: cstring,
	pair_pending: bool,
	seen_steps: u8,
	endpoint_handoff_done: bool,
}

clear_bootstrap_key :: proc(k: ^Bootstrap_Key) {
	delete(k.host); delete(k.kind); delete(k.fingerprint); delete(k.known_hosts_line)
	k^ = {}
}

clear_bootstrap :: proc(b: ^Bootstrap_State) {
	delete(b.ssh_target); delete(b.host_id); delete(b.host_pin)
	clear_bootstrap_key(&b.key)
	b^ = {}
	b.step = -1
}

live_bootstrap_in_flight :: proc(c: ^Live_Client) -> bool {
	return c.bootstrap.awaiting
}

bootstrap_copy_command :: proc(cmd: cstring) -> bool {
	switch string(cmd) {
	case "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub",
	     "ssh-keygen -lf /etc/ssh/ssh_host_rsa_key.pub",
	     "ssh-keygen -lf /etc/ssh/ssh_host_ecdsa_key.pub":
		return true
	}
	return false
}

bootstrap_command_for_kind :: proc(kind: string) -> cstring {
	switch kind {
	case "ssh-ed25519": return "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub"
	case "ssh-rsa": return "ssh-keygen -lf /etc/ssh/ssh_host_rsa_key.pub"
	case "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521": return "ssh-keygen -lf /etc/ssh/ssh_host_ecdsa_key.pub"
	}
	return nil
}

encode_hosts_bootstrap_frame :: proc(req_id: [16]u8, target: string, dry_run, pair_after: bool, key: ^Bootstrap_Key, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p,5 if key != nil else 4)
	cbor_write_text(&p,"ssh_target"); cbor_write_text(&p,target)
	cbor_write_text(&p,"dry_run"); cbor_write_bool(&p,dry_run)
	cbor_write_text(&p,"no_sunshine_pair"); cbor_write_bool(&p,!pair_after)
	cbor_write_text(&p,"progress"); cbor_write_bool(&p,true)
	if key != nil {
		cbor_write_text(&p,"confirm_host_key")
		cbor_write_map(&p,5)
		cbor_write_text(&p,"host"); cbor_write_text(&p,key.host)
		cbor_write_text(&p,"port"); cbor_write_uint(&p,u64(key.port))
		cbor_write_text(&p,"key_type"); cbor_write_text(&p,key.kind)
		cbor_write_text(&p,"sha256_fingerprint"); cbor_write_text(&p,key.fingerprint)
		cbor_write_text(&p,"known_hosts_line"); cbor_write_text(&p,key.known_hosts_line)
	}
	return encode_local_request_frame(req_id,"at_most_once","hosts.bootstrap",p.buf[:],allocator)
}

encode_cancel_bootstrap_frame :: proc(req_id: [16]u8, allocator := context.temp_allocator) -> ([]u8, bool) {
	p := cbor_writer_init(context.temp_allocator)
	defer cbor_writer_destroy(&p)
	cbor_write_map(&p,0)
	return encode_local_request_frame(req_id,"at_most_once","hosts.cancel_bootstrap",p.buf[:],allocator)
}

valid_bounded_text :: proc(s: string, max_len: int, ascii_only := false) -> bool {
	if len(s)==0 || len(s)>max_len do return false
	for ch in s {
		if ch < 0x20 || ch == 0x7f || (ascii_only && ch > 0x7e) do return false
	}
	return true
}

valid_bootstrap_key :: proc(host,kind,fingerprint,line: string, port: u64) -> bool {
	if !valid_bounded_text(host,255,true) || port==0 || port>65535 do return false
	switch kind {
	case "ssh-ed25519","ecdsa-sha2-nistp256","ecdsa-sha2-nistp384","ecdsa-sha2-nistp521","ssh-rsa":
	case: return false
	}
	if !strings.has_prefix(fingerprint,"SHA256:") || len(fingerprint)<=7 || len(fingerprint)>128 do return false
	for ch in fingerprint[7:] {
		if !(ch>='A'&&ch<='Z'||ch>='a'&&ch<='z'||ch>='0'&&ch<='9'||ch=='+'||ch=='/'||ch=='=') do return false
	}
	return valid_bounded_text(line,2048,true) && !strings.contains(line,"\n") && !strings.contains(line,"\r")
}

live_bootstrap_fail :: proc(c: ^Live_Client, notice: cstring) {
	clear_bootstrap_key(&c.bootstrap.key)
	c.bootstrap.phase = .Failed
	c.bootstrap.step = -1
	c.bootstrap.awaiting = false
	c.bootstrap.notice = notice
	c.dirty = true
}


live_handle_bootstrap_intent :: proc(c: ^Live_Client, intent: ui.Intent) {
	b := &c.bootstrap
	#partial switch intent.kind {
	case .Bootstrap_Open:
		if !b.awaiting { clear_bootstrap(b); b.phase=.Idle; b.step=-1; c.dirty=true }
	case .Bootstrap_Start:
		if b.awaiting || !(b.phase==.Idle||b.phase==.Failed||b.phase==.Cancelled||b.phase==.Complete) do return
		target := string(intent.text)
		if len(target)==0 || len(target)>511 || !c.connected do return
		clear_bootstrap(b)
		b.ssh_target=clone_str(target); b.dry_run=!intent.install_daemon; b.pair_after_install=intent.install_daemon&&intent.pair_sunshine
		b.request=gen_request_id(); b.phase=.Running; b.step=-1; b.awaiting=true
		frame,ok:=encode_hosts_bootstrap_frame(b.request,b.ssh_target,b.dry_run,b.pair_after_install,nil,context.temp_allocator)
		if !ok { b.awaiting=false; b.phase=.Failed; b.notice="引导未完成" }
		live_send_frame(c,frame,ok); c.dirty=true
	case .Bootstrap_Confirm:
		if b.awaiting || b.phase!=.Needs_Confirmation || !c.connected do return
		key:=b.key; b.request=gen_request_id(); b.phase=.Running; b.step=-1; b.awaiting=true; b.seen_steps=0
		frame,ok:=encode_hosts_bootstrap_frame(b.request,b.ssh_target,b.dry_run,b.pair_after_install,&key,context.temp_allocator)
		clear_bootstrap_key(&b.key)
		if !ok { b.awaiting=false; b.phase=.Failed; b.notice="引导未完成" }
		live_send_frame(c,frame,ok); c.dirty=true
	case .Bootstrap_Reject:
		if b.phase==.Needs_Confirmation && !b.awaiting {
			clear_bootstrap_key(&b.key); delete(b.ssh_target); b.ssh_target=""
			b.phase=.Cancelled; b.step=-1; b.notice="引导已取消"; c.dirty=true
		}
	case .Bootstrap_Cancel:
		if b.phase==.Needs_Confirmation && !b.awaiting {
			live_handle_bootstrap_intent(c,{kind=.Bootstrap_Reject})
		} else if b.phase==.Running && b.awaiting && !b.cancel_requested {
			b.cancel_requested=true
			frame,ok:=encode_cancel_bootstrap_frame(gen_request_id(),context.temp_allocator)
			live_send_frame(c,frame,ok); c.dirty=true
		}
	}
}

live_bootstrap_progress :: proc(c: ^Live_Client, payload: []u8) -> bool {
	r:=cbor_reader_init(payload); n,ok:=cbor_read_map_len(&r); if !ok do return false
	req:[16]u8; have_req,have_id,have_step:bool; step:u64
	for _ in 0..<n {
		k,kok:=cbor_read_text(&r); if !kok do return false
		switch k {
		case "type": if !cbor_skip_item(&r) do return false
		case "request_id": v,vok:=cbor_read_bytes(&r); if !vok||len(v)!=16 do return false; copy(req[:],v); have_req=true
		case "bootstrap_id": v,vok:=cbor_read_text(&r); if !vok||len(v)==0 do return false; have_id=true
		case "step": v,vok:=cbor_read_uint(&r); if !vok||v>7 do return false; step=v; have_step=true
		case: if !cbor_skip_item(&r) do return false
		}
	}
	if !have_req||!have_id||!have_step do return false
	b:=&c.bootstrap
	if !b.awaiting || req!=b.request || int(step)<=b.step do return true
	b.step=int(step); b.seen_steps |= u8(1) << u8(step); c.dirty=true
	return true
}

decode_bootstrap_result :: proc(raw: []u8) -> (status,host_id,pin,host,kind,fingerprint,line:string,port:u64,ok:bool) {
	r:=cbor_reader_init(raw); n,mok:=cbor_read_map_len(&r); if !mok do return
	for _ in 0..<n {
		k,kok:=cbor_read_text(&r); if !kok do return
		switch k {
		case "status": v,vok:=cbor_read_text(&r); if !vok do return; status=v
		case "host_id": v,vok:=cbor_read_text(&r); if !vok do return; host_id=v
		case "pinned_spki_sha256": v,vok:=cbor_read_text(&r); if !vok do return; pin=v
		case "host": v,vok:=cbor_read_text(&r); if !vok do return; host=v
		case "key_type": v,vok:=cbor_read_text(&r); if !vok do return; kind=v
		case "sha256_fingerprint": v,vok:=cbor_read_text(&r); if !vok do return; fingerprint=v
		case "known_hosts_line": v,vok:=cbor_read_text(&r); if !vok do return; line=v
		case "port": v,vok:=cbor_read_uint(&r); if !vok do return; port=v
		case: if !cbor_skip_item(&r) do return
		}
	}
	ok=len(status)>0
	return
}

live_handle_bootstrap_response :: proc(c: ^Live_Client, resp: Response_Envelope) {
	b := &c.bootstrap
	if resp.method != "hosts.bootstrap" || !b.awaiting || resp.request_id != b.request do return
	b.awaiting=false
	if !resp.ok {
		b.phase=.Failed; b.step=-1; b.notice="部署安装包不可用" if resp.err_code=="not_supported" else "引导未完成"; c.dirty=true; return
	}
	status,host_id,pin,host,kind,fingerprint,line,port,ok := decode_bootstrap_result(resp.result_raw)
	if !ok { live_bootstrap_fail(c,"引导未完成"); return }
	switch status {
	case "host_key_confirmation_required":
		if b.cancel_requested {
			b.phase=.Cancelled; b.step=-1; b.notice="引导已取消"
		} else if !valid_bootstrap_key(host,kind,fingerprint,line,port) {
			live_bootstrap_fail(c,"引导未完成"); return
		} else {
			b.key.host=clone_str(host); b.key.kind=clone_str(kind); b.key.fingerprint=clone_str(fingerprint); b.key.known_hosts_line=clone_str(line); b.key.port=u16(port)
			b.phase=.Needs_Confirmation; b.step=1; b.notice=nil; b.seen_steps=0x03
		}
	case "completed":
		if b.dry_run || !valid_bounded_text(host_id,128) || !valid_spki_pin(pin) {
			live_bootstrap_fail(c,"引导未完成"); return
		} else {
			delete(b.host_id); delete(b.host_pin)
			b.host_id=clone_str(host_id); b.host_pin=clone_str(pin)
			b.phase=.Complete; b.step=8; b.notice="安装完成"; b.seen_steps=0xff
			b.pair_pending=b.pair_after_install && !b.cancel_requested
			b.pair_deadline=time.time_add(time.now(),15*time.Second)
		}
	case "dry_run_ok":
		if !b.dry_run { live_bootstrap_fail(c,"引导未完成"); return }
		b.phase=.Complete; b.step=3; b.notice="预检通过；未安装或配对"; b.pair_pending=false; b.seen_steps=0x07
	case "cancelled":
		b.phase=.Cancelled; b.step=-1; b.notice="引导已取消"; b.pair_pending=false
	case:
		live_bootstrap_fail(c,"引导未完成"); return
	}
	c.dirty=true
}
live_bootstrap_dialog_closed :: proc(c: ^Live_Client) {
	c.bootstrap.pair_after_install=false
	c.bootstrap.pair_pending=false
}

live_pump_bootstrap_pair :: proc(c: ^Live_Client) {
	b := &c.bootstrap
	if !c.connected || !b.pair_pending || b.phase != .Complete || b.dry_run || b.cancel_requested || len(b.host_id)==0 do return
	if time.since(b.pair_deadline) > 0 {
		b.pair_pending=false; return
	}
	host := find_host_summary(c,b.host_id)
	if host == nil do return
	if host.pinned_spki_sha256 != b.host_pin {
		b.pair_pending=false; return
	}
	if !host.enabled { b.pair_pending=false; return }
	state := host.state
	if ch := find_channel_for_host(c,b.host_id); ch != nil do state = ch.state
	if state != .Active || !host.has_sunshine do return
	if host.sunshine.paired { b.pair_pending=false; return }
	if !host.sunshine.running do return
	host_id := clone_str(b.host_id)
	b.pair_pending=false
	frame,ok := encode_stream_pair_frame(gen_request_id(),host_id,30,context.temp_allocator)
	delete(host_id)
	live_send_frame(c,frame,ok)
}

live_project_bootstrap :: proc(c: ^Live_Client, s: ^ui.Ui_State) {
	s.onboarding_available = c.connected
	b := &c.bootstrap
	s.onboarding.ssh.phase=b.phase
	s.onboarding.ssh.step=b.step
	s.onboarding.ssh.title="核对 SSH 主机指纹"
	s.onboarding.ssh.key_type=temp_cstr(b.key.kind) if len(b.key.kind)>0 else nil
	s.onboarding.ssh.fingerprint=temp_cstr(b.key.fingerprint) if len(b.key.fingerprint)>0 else nil
	s.onboarding.ssh.key_command=bootstrap_command_for_kind(b.key.kind) if len(b.key.kind)>0 else nil
	s.onboarding.has_spki=false
	s.onboarding.has_sunshine=false
	stage_names := [8]cstring{
		"解析 SSH 目标",
		"核对 SSH 主机密钥",
		"探测远端平台",
		"准备与投递安装器",
		"调用安装与注册服务",
		"交换信任锚",
		"生成端点建议",
		"自检端点与隐私",
	}
	if !c.connected {
		s.onboarding.ssh.phase=.Idle
		s.onboarding.ssh.step=-1
		s.onboarding.ssh.safe_lines=nil
		return
	}
	stage_count := 0
	for i in 0..<8 {
		if (b.seen_steps & (u8(1) << u8(i))) != 0 do stage_count += 1
	}
	count := stage_count
	if b.notice != nil do count += 1
	if count > 0 {
		lines:=make([]cstring,count,context.temp_allocator)
		out := 0
		for i in 0..<8 {
			if (b.seen_steps & (u8(1) << u8(i))) != 0 {
				lines[out]=stage_names[i]
				out += 1
			}
		}
		if b.notice != nil do lines[out]=b.notice
		s.onboarding.ssh.safe_lines=lines
	} else {
		s.onboarding.ssh.safe_lines=nil
	}
}
