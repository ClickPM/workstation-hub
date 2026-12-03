// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:testing"
import ui "../ui"

r5_preflight_payload :: proc(id: string, allowed: bool) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 2)
	cbor_write_text(&w, "id")
	cbor_write_text(&w, id)
	cbor_write_text(&w, "allowed")
	cbor_write_bool(&w, allowed)
	return w.buf[:]
}

@(test)
r5_sleep_requires_current_matching_preflight :: proc(t: ^testing.T) {
	c := Live_Client{initialized = true, connected = true, has_policies_topic = true}
	defer r5_test_cleanup(&c)
	captured: Captured_Frames
	defer delete(captured.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &captured
	append(&c.policies, Policy_State{
		id = clone_str("remote-sleep"),
		actions = Policy_Actions{.Sleep},
		known_actions = true,
		has_enabled = true,
	})
	enable := ui.Intent{kind = .Set_Policy, rule_id = "remote-sleep", enabled = true}

	live_client_handle_intent(&c, enable)
	testing.expect_value(t, len(captured.frames), 0)
	live_update_policy_preflight(&c, true)
	live_update_policy_preflight(&c, true)
	testing.expect_value(t, len(captured.frames), 1)
	if len(captured.frames) != 1 do return
	request := decode_r5_request(captured.frames[0])
	testing.expect_value(t, request.method, "policy.check_enable")
	testing.expect_value(t, request.id, "remote-sleep")

	reply := Response_Envelope{
		method = "policy.check_enable",
		request_id = c.policies[0].enable_preflight_id,
		ok = true,
		result_raw = r5_preflight_payload("other-rule", true),
	}
	live_handle_response(&c, reply)
	live_client_handle_intent(&c, enable)
	testing.expect_value(t, len(captured.frames), 1)

	live_update_policy_preflight(&c, false)
	live_update_policy_preflight(&c, true)
	testing.expect_value(t, len(captured.frames), 2)
	reply.result_raw = r5_preflight_payload("remote-sleep", true)
	live_handle_response(&c, reply)
	live_client_handle_intent(&c, enable)
	testing.expect_value(t, len(captured.frames), 2)

	reply.request_id = c.policies[0].enable_preflight_id
	live_handle_response(&c, reply)
	view := live_client_snapshot(&c)
	testing.expect(t, len(view.policies) == 1 && view.policies[0].can_enable)
	live_client_handle_intent(&c, enable)
	live_client_handle_intent(&c, enable)
	testing.expect_value(t, len(captured.frames), 3)
	if len(captured.frames) != 3 do return
	request = decode_r5_request(captured.frames[2])
	testing.expect_value(t, request.method, "policy.set_enabled")
	testing.expect(t, request.has_enabled && request.enabled)
	testing.expect(t, !c.policies[0].enabled, "sending a request must not change authoritative policy state")
}
