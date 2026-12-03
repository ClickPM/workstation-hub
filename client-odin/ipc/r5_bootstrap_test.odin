// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:testing"

BOOTSTRAP_TEST_PIN :: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
BOOTSTRAP_OTHER_PIN :: "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"

bootstrap_test_client :: proc() -> (c: Live_Client) {
	c.initialized = true
	c.connected = true
	c.bootstrap.step = -1
	return
}

bootstrap_response :: proc(req: [16]u8, method: string, result: []u8) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "response")
	cbor_write_text(&w, "request_id"); id := req; cbor_write_bytes(&w, id[:])
	cbor_write_text(&w, "method"); cbor_write_text(&w, method)
	cbor_write_text(&w, "result"); cbor_write_raw(&w, result)
	return w.buf[:]
}

bootstrap_error_response :: proc(req: [16]u8, code, message: string) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "response")
	cbor_write_text(&w, "request_id"); id := req; cbor_write_bytes(&w, id[:])
	cbor_write_text(&w, "method"); cbor_write_text(&w, "hosts.bootstrap")
	cbor_write_text(&w, "error")
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "code"); cbor_write_text(&w, code)
	cbor_write_text(&w, "message"); cbor_write_text(&w, message)
	return w.buf[:]
}

bootstrap_progress_frame :: proc(req: [16]u8, step: u64) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 4)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "bootstrap_progress")
	cbor_write_text(&w, "request_id"); id := req; cbor_write_bytes(&w, id[:])
	cbor_write_text(&w, "bootstrap_id"); cbor_write_text(&w, "bs-1")
	cbor_write_text(&w, "step"); cbor_write_uint(&w, step)
	return w.buf[:]
}

confirmation_result :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 7)
	cbor_write_text(&w, "status"); cbor_write_text(&w, "host_key_confirmation_required")
	cbor_write_text(&w, "host"); cbor_write_text(&w, "192.0.2.10")
	cbor_write_text(&w, "port"); cbor_write_uint(&w, 22)
	cbor_write_text(&w, "key_type"); cbor_write_text(&w, "ssh-ed25519")
	cbor_write_text(&w, "sha256_fingerprint"); cbor_write_text(&w, "SHA256:abc123+/=")
	cbor_write_text(&w, "known_hosts_line"); cbor_write_text(&w, "192.0.2.10 ssh-ed25519 AAAA")
	cbor_write_text(&w, "steps"); cbor_write_array(&w, 0)
	return w.buf[:]
}

invalid_confirmation_result :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 5)
	cbor_write_text(&w, "status"); cbor_write_text(&w, "host_key_confirmation_required")
	cbor_write_text(&w, "host"); cbor_write_text(&w, "192.0.2.10")
	cbor_write_text(&w, "port"); cbor_write_uint(&w, 22)
	cbor_write_text(&w, "key_type"); cbor_write_text(&w, "ssh-ed25519")
	cbor_write_text(&w, "sha256_fingerprint"); cbor_write_text(&w, "SHA256:")
	return w.buf[:]
}

completed_result :: proc(pin: string) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "status"); cbor_write_text(&w, "completed")
	cbor_write_text(&w, "host_id"); cbor_write_text(&w, "mac-1")
	cbor_write_text(&w, "pinned_spki_sha256"); cbor_write_text(&w, pin)
	return w.buf[:]
}

dry_run_result :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "status"); cbor_write_text(&w, "dry_run_ok")
	cbor_write_text(&w, "steps"); cbor_write_array(&w, 0)
	return w.buf[:]
}

cancelled_result :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "status"); cbor_write_text(&w, "cancelled")
	cbor_write_text(&w, "steps"); cbor_write_array(&w, 0)
	return w.buf[:]
}

decode_request_envelope :: proc(frame: []u8) -> (method, delivery: string, params: []u8, ok: bool) {
	if len(frame) <= 4 do return
	r := cbor_reader_init(frame[4:])
	n, mok := cbor_read_map_len(&r); if !mok do return
	for _ in 0..<n {
		k, kok := cbor_read_text(&r); if !kok do return
		switch k {
		case "method": v, vok := cbor_read_text(&r); if !vok do return; method = v
		case "delivery": v, vok := cbor_read_text(&r); if !vok do return; delivery = v
		case "params": v, vok := cbor_read_raw_slice(&r); if !vok do return; params = v
		case: if !cbor_skip_item(&r) do return
		}
	}
	ok = len(method) > 0 && len(delivery) > 0
	return
}

request_param_text :: proc(params: []u8, want: string) -> (string, bool) {
	r := cbor_reader_init(params); n, ok := cbor_read_map_len(&r); if !ok do return "", false
	for _ in 0..<n {
		k, kok := cbor_read_text(&r); if !kok do return "", false
		if k == want { v, vok := cbor_read_text(&r); return v, vok }
		if !cbor_skip_item(&r) do return "", false
	}
	return "", false
}

request_param_bool :: proc(params: []u8, want: string) -> (bool, bool) {
	r := cbor_reader_init(params); n, ok := cbor_read_map_len(&r); if !ok do return false, false
	for _ in 0..<n {
		k, kok := cbor_read_text(&r); if !kok do return false, false
		if k == want { v, vok := cbor_read_bool(&r); return v, vok }
		if !cbor_skip_item(&r) do return false, false
	}
	return false, false
}

request_param_uint :: proc(params: []u8, want: string) -> (u64, bool) {
	r := cbor_reader_init(params); n, ok := cbor_read_map_len(&r); if !ok do return 0, false
	for _ in 0..<n {
		k, kok := cbor_read_text(&r); if !kok do return 0, false
		if k == want { v, vok := cbor_read_uint(&r); return v, vok }
		if !cbor_skip_item(&r) do return 0, false
	}
	return 0, false
}

request_param_raw :: proc(params: []u8, want: string) -> ([]u8, bool) {
	r := cbor_reader_init(params); n, ok := cbor_read_map_len(&r); if !ok do return nil, false
	for _ in 0..<n {
		k, kok := cbor_read_text(&r); if !kok do return nil, false
		if k == want { v, vok := cbor_read_raw_slice(&r); return v, vok }
		if !cbor_skip_item(&r) do return nil, false
	}
	return nil, false
}

request_param_map_len :: proc(params: []u8) -> (int, bool) {
	r := cbor_reader_init(params)
	return cbor_read_map_len(&r)
}

@(test)
bootstrap_start_confirm_progress_and_cancel_fixtures :: proc(t: ^testing.T) {
	c := bootstrap_test_client(); defer r5_test_cleanup(&c)
	cap: Captured_Frames; defer delete(cap.frames)
	c.test_send_fn = capture_test_send; c.test_send_ctx = &cap

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="ssh://mac-alias", install_daemon=true, pair_sunshine=true})
	testing.expect_value(t, len(cap.frames), 1)
	method, delivery, params, ok := decode_request_envelope(cap.frames[0])
	testing.expect(t, ok)
	testing.expect_value(t, method, "hosts.bootstrap")
	testing.expect_value(t, delivery, "at_most_once")
	target, tok := request_param_text(params, "ssh_target")
	testing.expect(t, tok && target == "ssh://mac-alias", "user target preserved exactly")
	dry, dok := request_param_bool(params, "dry_run"); testing.expect(t, dok && !dry)
	no_pair, pok := request_param_bool(params, "no_sunshine_pair"); testing.expect(t, pok && !no_pair)
	progress, progok := request_param_bool(params, "progress"); testing.expect(t, progok && progress)
	_, has_artifact := request_param_text(params, "artifact_path"); testing.expect(t, !has_artifact)
	testing.expect(t, c.bootstrap.awaiting)

	live_client_handle_intent(&c, {kind=.Test_Endpoints})
	testing.expect_value(t, len(cap.frames), 1)
	req := c.bootstrap.request
	first_req := req
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(req, 0)))
	testing.expect_value(t, c.bootstrap.step, 0)
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(req, 0)))
	testing.expect_value(t, c.bootstrap.step, 0)
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(req, 2)))
	testing.expect_value(t, c.bootstrap.step, 2)
	skipped_projection := live_client_snapshot(&c)
	testing.expect_value(t, len(skipped_projection.onboarding.ssh.safe_lines), 2)
	testing.expect_value(t, skipped_projection.onboarding.ssh.safe_lines[0], "解析 SSH 目标")
	testing.expect_value(t, skipped_projection.onboarding.ssh.safe_lines[1], "探测远端平台")
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(req, 1)))
	testing.expect_value(t, c.bootstrap.step, 2)
	other_req := req
	if other_req[0] == 0 {
		other_req[0] = 1
	} else {
		other_req[0] = 0
	}
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(other_req, 3)))
	testing.expect_value(t, c.bootstrap.step, 2)
	bad := bootstrap_progress_frame(req, 8)
	testing.expect(t, !live_client_handle_frame(&c, bad), "out-of-range progress is malformed")
	testing.expect_value(t, c.bootstrap.step, 2)

	testing.expect(t, live_client_handle_frame(&c, bootstrap_response({}, "hosts.bootstrap", confirmation_result())))
	testing.expect(t, c.bootstrap.awaiting, "foreign request id cannot settle")
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.list", confirmation_result())))
	testing.expect(t, c.bootstrap.awaiting, "wrong method cannot settle")
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", confirmation_result())))
	testing.expect_value(t, c.bootstrap.phase, .Needs_Confirmation)
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", confirmation_result())))
	testing.expect_value(t, c.bootstrap.phase, .Needs_Confirmation)
	testing.expect_value(t, string(c.bootstrap.ssh_target), "ssh://mac-alias")
	testing.expect(t, bootstrap_copy_command(bootstrap_command_for_kind(c.bootstrap.key.kind)))
	testing.expect(t, !bootstrap_copy_command("cat /etc/ssh/ssh_host_ed25519_key.pub"))

	live_client_handle_intent(&c, {kind=.Bootstrap_Confirm})
	testing.expect_value(t, len(cap.frames), 2)
	method, delivery, params, ok = decode_request_envelope(cap.frames[1])
	testing.expect(t, ok && method == "hosts.bootstrap" && delivery == "at_most_once")
	target, tok = request_param_text(params, "ssh_target")
	testing.expect(t, tok && target == "ssh://mac-alias", "confirm uses stored original target")
	dry, dok = request_param_bool(params, "dry_run"); testing.expect(t, dok && !dry)
	no_pair, pok = request_param_bool(params, "no_sunshine_pair"); testing.expect(t, pok && !no_pair)
	progress, progok = request_param_bool(params, "progress"); testing.expect(t, progok && progress)
	key_raw, has_key := request_param_raw(params, "confirm_host_key")
	testing.expect(t, has_key)
	key_host, khok := request_param_text(key_raw, "host"); testing.expect(t, khok && key_host == "192.0.2.10")
	key_kind, kkok := request_param_text(key_raw, "key_type"); testing.expect(t, kkok && key_kind == "ssh-ed25519")
	key_fp, kfok := request_param_text(key_raw, "sha256_fingerprint"); testing.expect(t, kfok && key_fp == "SHA256:abc123+/=")
	key_line, klok := request_param_text(key_raw, "known_hosts_line"); testing.expect(t, klok && key_line == "192.0.2.10 ssh-ed25519 AAAA")
	key_port, kpok := request_param_uint(key_raw, "port"); testing.expect(t, kpok && key_port == 22)
	testing.expect_value(t, len(c.bootstrap.key.fingerprint), 0)
	testing.expect(t, live_client_handle_frame(&c, bootstrap_progress_frame(first_req, 3)))
	testing.expect_value(t, c.bootstrap.step, -1)

	live_client_handle_intent(&c, {kind=.Bootstrap_Cancel})
	testing.expect_value(t, len(cap.frames), 3)
	method, delivery, params, ok = decode_request_envelope(cap.frames[2])
	testing.expect(t, ok && method == "hosts.cancel_bootstrap" && delivery == "at_most_once")
	empty_params, empty_ok := request_param_map_len(params)
	testing.expect(t, empty_ok && empty_params == 0)
	live_client_handle_intent(&c, {kind=.Bootstrap_Cancel})
	testing.expect_value(t, len(cap.frames), 3)

	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(c.bootstrap.request, "hosts.bootstrap", completed_result(BOOTSTRAP_TEST_PIN))))
	testing.expect_value(t, c.bootstrap.phase, .Complete)
	testing.expect(t, !c.bootstrap.pair_pending, "committed completion after cancel is reflected but cannot pair")
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), 3)

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	testing.expect_value(t, len(cap.frames), 4)
	live_client_handle_intent(&c, {kind=.Bootstrap_Cancel})
	testing.expect_value(t, len(cap.frames), 5)
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(c.bootstrap.request, "hosts.bootstrap", cancelled_result())))
	testing.expect_value(t, c.bootstrap.phase, .Cancelled)
	testing.expect_value(t, c.bootstrap.step, -1)
	testing.expect_value(t, c.bootstrap.notice, "引导已取消")
}

@(test)
bootstrap_reject_invalid_confirmation_and_error_are_safe :: proc(t: ^testing.T) {
	c := bootstrap_test_client(); defer r5_test_cleanup(&c)
	cap: Captured_Frames; defer delete(cap.frames)
	c.test_send_fn = capture_test_send; c.test_send_ctx = &cap
	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	req := c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", confirmation_result())))
	testing.expect_value(t, c.bootstrap.phase, .Needs_Confirmation)
	before := len(cap.frames)
	live_client_handle_intent(&c, {kind=.Bootstrap_Reject})
	testing.expect_value(t, len(cap.frames), before)
	testing.expect_value(t, c.bootstrap.phase, .Cancelled)
	testing.expect_value(t, len(c.bootstrap.key.fingerprint), 0)
	testing.expect_value(t, len(c.bootstrap.ssh_target), 0)

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", confirmation_result())))
	before = len(cap.frames)
	live_client_handle_intent(&c, {kind=.Bootstrap_Cancel})
	testing.expect_value(t, len(cap.frames), before)
	testing.expect_value(t, c.bootstrap.phase, .Cancelled)

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", invalid_confirmation_result())))
	testing.expect_value(t, c.bootstrap.phase, .Failed)
	testing.expect_value(t, c.bootstrap.notice, "引导未完成")

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_error_response(req, "internal", "raw stderr must never appear")))
	testing.expect_value(t, c.bootstrap.phase, .Failed)
	testing.expect_value(t, c.bootstrap.notice, "引导未完成")
	projected := live_client_snapshot(&c)
	testing.expect_value(t, len(projected.onboarding.ssh.safe_lines), 1)
	testing.expect_value(t, projected.onboarding.ssh.safe_lines[0], "引导未完成")

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true})
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_error_response(req, "not_supported", "artifact path detail must never appear")))
	testing.expect_value(t, c.bootstrap.notice, "部署安装包不可用")
}

@(test)
bootstrap_pairing_requires_matching_identity_and_sunshine :: proc(t: ^testing.T) {
	c := bootstrap_test_client(); defer r5_test_cleanup(&c)
	cap: Captured_Frames; defer delete(cap.frames)
	c.test_send_fn = capture_test_send; c.test_send_ctx = &cap
	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true, pair_sunshine=true})
	req := c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", completed_result(BOOTSTRAP_TEST_PIN))))
	testing.expect_value(t, c.bootstrap.phase, .Complete)
	testing.expect(t, c.bootstrap.pair_pending)

	append(&c.hosts, Host_Summary{
		id=clone_str("mac-1"), label=clone_str("Mac mini"), pinned_spki_sha256=clone_str(BOOTSTRAP_TEST_PIN),
		os=.Macos, enabled=true, state=.Active, has_sunshine=true,
		sunshine=Sunshine_Summary{running=true, paired=false},
	})
	before := len(cap.frames)
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before+1)
	method, _, params, ok := decode_request_envelope(cap.frames[before])
	testing.expect(t, ok)
	testing.expect_value(t, method, "stream.pair")
	testing.expect(t, method != "stream.start")
	host_id, hok := request_param_text(params, "host_id"); testing.expect(t, hok && host_id == "mac-1")
	timeout, uok := request_param_uint(params, "timeout_s"); testing.expect(t, uok && timeout == 30)
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before+1)

	projected := live_client_snapshot(&c)
	testing.expect_value(t, projected.onboarding.ssh.phase, .Complete)
	testing.expect_value(t, projected.onboarding.ssh.step, 8)
	testing.expect_value(t, len(projected.onboarding.ssh.safe_lines), 9)
	testing.expect_value(t, projected.onboarding.ssh.safe_lines[0], "解析 SSH 目标")
	testing.expect_value(t, projected.onboarding.ssh.safe_lines[8], "安装完成")
	testing.expect(t, !projected.onboarding.has_spki, "endpoint tab remains closed in this slice")

	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true, pair_sunshine=true})
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", completed_result(BOOTSTRAP_TEST_PIN))))
	testing.expect(t, c.bootstrap.pair_pending)
	live_bootstrap_dialog_closed(&c)
	before = len(cap.frames)
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before)
}

@(test)
bootstrap_wrong_pin_and_dry_run_never_pair :: proc(t: ^testing.T) {
	c := bootstrap_test_client(); defer r5_test_cleanup(&c)
	cap: Captured_Frames; defer delete(cap.frames)
	c.test_send_fn = capture_test_send; c.test_send_ctx = &cap
	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=true, pair_sunshine=true})
	req := c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", completed_result(BOOTSTRAP_TEST_PIN))))
	before := len(cap.frames)
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before)
	testing.expect(t, c.bootstrap.pair_pending, "missing host identity waits inside the bounded window")
	append(&c.hosts, Host_Summary{
		id=clone_str("mac-1"), label=clone_str("Mac mini"), pinned_spki_sha256=clone_str(BOOTSTRAP_OTHER_PIN),
		os=.Macos, enabled=true, state=.Active, has_sunshine=true,
		sunshine=Sunshine_Summary{running=true, paired=false},
	})
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before)
	testing.expect(t, !c.bootstrap.pair_pending, "different pin drops pending pair")

	for &h in c.hosts do host_summary_destroy(&h)
	clear(&c.hosts)
	clear_bootstrap(&c.bootstrap)
	live_client_handle_intent(&c, {kind=.Bootstrap_Start, text="mac", install_daemon=false, pair_sunshine=true})
	testing.expect_value(t, len(cap.frames), before+1)
	_, _, params, ok := decode_request_envelope(cap.frames[before])
	testing.expect(t, ok)
	dry, dok := request_param_bool(params, "dry_run"); testing.expect(t, dok && dry)
	no_pair, pok := request_param_bool(params, "no_sunshine_pair"); testing.expect(t, pok && no_pair)
	req = c.bootstrap.request
	testing.expect(t, live_client_handle_frame(&c, bootstrap_response(req, "hosts.bootstrap", dry_run_result())))
	testing.expect_value(t, c.bootstrap.phase, .Complete)
	testing.expect_value(t, c.bootstrap.step, 3)
	testing.expect_value(t, len(c.bootstrap.host_id), 0)
	live_pump_bootstrap_pair(&c)
	testing.expect_value(t, len(cap.frames), before+1)
	projected := live_client_snapshot(&c)
	testing.expect_value(t, len(projected.onboarding.ssh.safe_lines), 4)
	testing.expect_value(t, projected.onboarding.ssh.safe_lines[3], "预检通过；未安装或配对")
}
