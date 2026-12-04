// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:strings"
import "core:testing"
import ui "../ui"

r6_policy_summary_fixture_with_coalesce :: proc(id, trigger: string, enabled: bool, coalesce: u64) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 8)
	cbor_write_text(&w, "id"); cbor_write_text(&w, id)
	cbor_write_text(&w, "trigger"); cbor_write_text(&w, trigger)
	cbor_write_text(&w, "actions_count"); cbor_write_uint(&w, 1)
	cbor_write_text(&w, "enabled"); cbor_write_bool(&w, enabled)
	cbor_write_text(&w, "coalesce_ms"); cbor_write_uint(&w, coalesce)
	cbor_write_text(&w, "last_triggered_at"); cbor_write_text(&w, "2026-12-04T10:30:00Z")
	cbor_write_text(&w, "actions"); cbor_write_array(&w, 1); cbor_write_text(&w, "ddc_switch")
	cbor_write_text(&w, "action_specs"); cbor_write_array(&w, 1)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "ddc_switch")
	cbor_write_text(&w, "monitor_id"); cbor_write_text(&w, "main-4k")
	cbor_write_text(&w, "target_host"); cbor_write_text(&w, "mac-1")
	return w.buf[:]
}

r6_policy_summary_fixture :: proc(id, trigger: string, enabled: bool) -> []u8 {
	return r6_policy_summary_fixture_with_coalesce(id, trigger, enabled, 250)
}

r6_policy_snapshot_fixture :: proc(seq: u64, policies: [][]u8) -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 3)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "state_snapshot")
	cbor_write_text(&w, "seq"); cbor_write_uint(&w, seq)
	cbor_write_text(&w, "policies")
	cbor_write_map(&w, 1)
	cbor_write_text(&w, "items")
	cbor_write_array(&w, len(policies))
	for raw in policies do append(&w.buf, ..raw)
	return w.buf[:]
}

r6_resync_fixture :: proc() -> []u8 {
	w := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&w, 1)
	cbor_write_text(&w, "type"); cbor_write_text(&w, "resync_required")
	return w.buf[:]
}

r6_policy_test_client :: proc() -> (c: Live_Client) {
	c = bootstrap_test_client()
	append(&c.hosts, Host_Summary{id = clone_str("mac-1"), label = clone_str("Mac mini M4"), os = .Macos, enabled = true, state = .Active})
	append(&c.hosts, Host_Summary{id = clone_str("arch-1"), label = clone_str("Arch Linux 130"), os = .Linux, enabled = true, state = .Active})
	append(&c.displays, Display_State{host_id = clone_str("master-windows"), monitor_id = clone_str("main-4k"), label = clone_str("工位主屏 4K")})
	append(&c.displays, Display_State{host_id = clone_str("master-windows"), monitor_id = clone_str("second-4k"), label = clone_str("扩展屏")})
	return c
}

@(test)
r6_policy_action_specs_lid_and_snapshot_candidates :: proc(t: ^testing.T) {
	r := cbor_reader_init(r6_policy_summary_fixture("lid-switch", "master_lid_closed", true))
	policy, ok := decode_policy_state(&r)
	testing.expect(t, ok && r.pos == len(r.data), "policy summary decodes")
	testing.expect_value(t, policy.trigger, Policy_Trigger.Lid_Closed)
	testing.expect(t, policy.has_action_specs, "full action specs present")
	testing.expect_value(t, len(policy.action_specs), 1)
	testing.expect_value(t, policy.action_specs[0].monitor_id, "main-4k")
	testing.expect_value(t, policy.action_specs[0].target_host, "mac-1")
	testing.expect_value(t, policy.coalesce_ms, u64(250))

	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.has_policies_topic = true
	append(&c.policies, policy)
	policy_editor_load_state(&c, &c.policies[0])
	s := live_client_snapshot(&c)
	testing.expect_value(t, len(s.policies), 1)
	testing.expect_value(t, s.policies[0].trigger, "本机合盖")
	testing.expect_value(t, s.policies[0].last_triggered, "2026-12-04T10:30:00Z")
	testing.expect_value(t, len(s.policy_editor.display_choices), 2)
	testing.expect_value(t, s.policy_editor.display_choices[0].label, "工位主屏 4K")
	testing.expect_value(t, len(s.policy_editor.ddc_host_choices), 3)
	testing.expect_value(t, s.policy_editor.ddc_host_choices[0].id, "master-windows")
	testing.expect_value(t, s.policy_editor.ddc_host_choices[1].label, "Mac mini M4")
	testing.expect_value(t, len(s.policy_editor.remote_host_choices), 2)
	testing.expect_value(t, s.policy_editor.actions[0].host_index, 1)
	testing.expect_value(t, s.policy_editor.actions[0].display_index, 0)
}

@(test)
r6_policy_editor_reload_clears_previous_message_without_double_free :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	first_raw := r6_policy_summary_fixture("first-rule", "master_usb_arrived", true)
	first_reader := cbor_reader_init(first_raw)
	first, first_ok := decode_policy_state(&first_reader)
	second_raw := r6_policy_summary_fixture("second-rule", "master_lid_closed", true)
	second_reader := cbor_reader_init(second_raw)
	second, second_ok := decode_policy_state(&second_reader)
	testing.expect(t, first_ok && second_ok, "policy fixtures decode")
	append(&c.policies, first)
	append(&c.policies, second)
	policy_editor_load_state(&c, &c.policies[0])
	policy_editor_set_message(&c.policy_editor, "校验失败：测试错误")
	testing.expect(t, len(c.policy_editor.message) > 0, "failure message is cloned")
	policy_editor_load_state(&c, &c.policies[1])
	testing.expect_value(t, c.policy_editor.selected_id, "second-rule")
	testing.expect_value(t, c.policy_editor.message, "")
}

@(test)
r6_policy_delete_uses_request_target_when_subscription_removed_it_first :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	first_raw := r6_policy_summary_fixture("selected-rule", "master_usb_arrived", true)
	first_reader := cbor_reader_init(first_raw)
	first, first_ok := decode_policy_state(&first_reader)
	second_raw := r6_policy_summary_fixture("other-rule", "master_lid_closed", true)
	second_reader := cbor_reader_init(second_raw)
	second, second_ok := decode_policy_state(&second_reader)
	testing.expect(t, first_ok && second_ok, "policy fixtures decode")
	append(&c.policies, first)
	append(&c.policies, second)
	policy_editor_load_state(&c, &c.policies[0])
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_delete(&c, 1)
	testing.expect_value(t, c.policy_editor.deleted_id, "other-rule")
	policy_state_destroy(&c.policies[1])
	ordered_remove(&c.policies, 1)
	deleted := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&deleted, 1)
	cbor_write_text(&deleted, "deleted"); cbor_write_bool(&deleted, true)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.delete", ok = true, result_raw = deleted.buf[:]})

	testing.expect_value(t, len(c.policies), 1)
	testing.expect_value(t, c.policies[0].id, "selected-rule")
	testing.expect_value(t, c.policy_editor.selected_id, "selected-rule")
	testing.expect_value(t, c.policy_editor.draft.id, "selected-rule")
	testing.expect_value(t, c.policy_editor.deleted_id, "")
}

@(test)
r6_policy_delete_nonselected_removes_only_request_target :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	first_raw := r6_policy_summary_fixture("selected-rule", "master_usb_arrived", true)
	first_reader := cbor_reader_init(first_raw)
	first, first_ok := decode_policy_state(&first_reader)
	second_raw := r6_policy_summary_fixture("other-rule", "master_lid_closed", true)
	second_reader := cbor_reader_init(second_raw)
	second, second_ok := decode_policy_state(&second_reader)
	testing.expect(t, first_ok && second_ok, "policy fixtures decode")
	append(&c.policies, first)
	append(&c.policies, second)
	policy_editor_load_state(&c, &c.policies[0])
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_delete(&c, 1)
	deleted := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&deleted, 1)
	cbor_write_text(&deleted, "deleted"); cbor_write_bool(&deleted, true)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.delete", ok = true, result_raw = deleted.buf[:]})
	testing.expect_value(t, len(c.policies), 1)
	testing.expect_value(t, c.policies[0].id, "selected-rule")
	testing.expect_value(t, c.policy_editor.selected_id, "selected-rule")
}

@(test)
r6_policy_display_choices_use_filtered_order :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	delete(c.displays[0].monitor_id)
	c.displays[0].monitor_id = ""
	delete(c.displays[1].monitor_id)
	c.displays[1].monitor_id = clone_str("main-4k")
	policy_editor_new(&c)
	live_policy_editor_set_display(&c, 0, 0)
	testing.expect_value(t, c.policy_editor.draft.actions[0].monitor_id, "main-4k")
	s := live_client_snapshot(&c)
	testing.expect_value(t, len(s.policy_editor.display_choices), 1)
	testing.expect_value(t, s.policy_editor.display_choices[0].id, "main-4k")
	testing.expect_value(t, s.policy_editor.actions[0].display_index, 0)
}

@(test)
r6_policy_validate_codec_auth_hint_and_save_failure_preserves_draft :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	policy_editor_new(&c)
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_update(&c, ui.Intent{policy_field = .Id, text = "usb-switch"})
	testing.expect(t, c.policy_editor.validating, "form edit triggers validation")
	testing.expect_value(t, len(cap.frames), 1)
	valid := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&valid, 3)
	cbor_write_text(&valid, "valid"); cbor_write_bool(&valid, true)
	cbor_write_text(&valid, "errors"); cbor_write_array(&valid, 0)
	cbor_write_text(&valid, "requires_remote_sleep_auth"); cbor_write_bool(&valid, false)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.validate_request, method = "policy.validate", ok = true, result_raw = valid.buf[:]})
	testing.expect_value(t, c.policy_editor.validation, Policy_Validation_State.Valid)

	delete(c.policy_editor.debounce_text); c.policy_editor.debounce_text = clone_str("300")
	delete(c.policy_editor.vid_text); c.policy_editor.vid_text = clone_str("0DDA")
	delete(c.policy_editor.pid_text); c.policy_editor.pid_text = clone_str("0001")
	live_policy_editor_validate(&c)
	testing.expect_value(t, len(cap.frames), 2)
	method, _, params, decoded := decode_request_envelope(cap.frames[1])
	testing.expect(t, decoded && method == "policy.validate", "validate method")
	rule_raw, rule_ok := request_param_raw(params, "rule")
	testing.expect(t, rule_ok, "rule payload present")
	rule_id, _ := request_param_text(rule_raw, "id")
	trigger, _ := request_param_text(rule_raw, "trigger")
	match, _ := request_param_text(rule_raw, "match_vid_pid")
	coalesce, _ := request_param_uint(rule_raw, "coalesce_ms")
	testing.expect_value(t, rule_id, "usb-switch")
	testing.expect_value(t, trigger, "master_usb_arrived")
	testing.expect_value(t, match, "VID_0DDA&PID_0001")
	testing.expect_value(t, coalesce, u64(300))
	original, has_original := request_param_text(params, "original_id")
	testing.expect(t, !has_original && len(original) == 0, "new rule omits original id")

	auth := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&auth, 4)
	cbor_write_text(&auth, "valid"); cbor_write_bool(&auth, true)
	cbor_write_text(&auth, "errors"); cbor_write_array(&auth, 0)
	cbor_write_text(&auth, "requires_remote_sleep_auth"); cbor_write_bool(&auth, true)
	cbor_write_text(&auth, "remote_sleep_allowed"); cbor_write_bool(&auth, false)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.validate_request, method = "policy.validate", ok = true, result_raw = auth.buf[:]})
	testing.expect(t, c.policy_editor.requires_remote_sleep_auth && !c.policy_editor.remote_sleep_allowed, "remote auth hint projected")

	enabled_before := c.policy_editor.draft.enabled
	live_policy_editor_put(&c)
	testing.expect_value(t, len(cap.frames), 3)
	put_method, _, put_params, put_decoded := decode_request_envelope(cap.frames[2])
	testing.expect(t, put_decoded && put_method == "policy.put", "put method")
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.put", ok = false, err_code = "not_supported"})
	testing.expect_value(t, c.policy_editor.draft.enabled, enabled_before)
	testing.expect(t, c.policy_editor.dirty && !c.policy_editor.saving, "failed save preserves dirty draft")
	testing.expect(t, strings.contains(c.policy_editor.message, "草稿已保留"), "safe save failure message")
}

@(test)
r6_policy_new_intent_survives_same_frame_open :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.connected = true
	first_raw := r6_policy_summary_fixture("first-rule", "master_usb_arrived", true)
	first_reader := cbor_reader_init(first_raw)
	first, first_ok := decode_policy_state(&first_reader)
	second_raw := r6_policy_summary_fixture("second-rule", "master_lid_closed", true)
	second_reader := cbor_reader_init(second_raw)
	second, second_ok := decode_policy_state(&second_reader)
	testing.expect(t, first_ok && second_ok, "policy fixtures decode")
	append(&c.policies, first)
	append(&c.policies, second)

	live_handle_r6_policy_intent(&c, ui.Intent{kind = .Open_Settings_Policy_New})
	live_policy_editor_open(&c)
	testing.expect(t, c.policy_editor.is_new && c.policy_editor.dirty, "same-frame open preserves the explicit new draft")
	testing.expect_value(t, c.policy_editor.selected_id, "")
	testing.expect(t, c.policy_editor.draft.id != "first-rule" && c.policy_editor.draft.id != "second-rule", "new draft is not replaced by an existing rule")

	ordinary := r6_policy_test_client()
	defer r5_test_cleanup(&ordinary)
	ordinary.connected = true
	ordinary_first_raw := r6_policy_summary_fixture("first-rule", "master_usb_arrived", true)
	ordinary_first_reader := cbor_reader_init(ordinary_first_raw)
	ordinary_first, ordinary_first_ok := decode_policy_state(&ordinary_first_reader)
	testing.expect(t, ordinary_first_ok, "ordinary-entry policy fixture decodes")
	append(&ordinary.policies, ordinary_first)
	live_policy_editor_open(&ordinary)
	testing.expect(t, !ordinary.policy_editor.is_new && !ordinary.policy_editor.dirty, "ordinary entry loads an existing rule")
	testing.expect_value(t, ordinary.policy_editor.selected_id, "first-rule")
}

@(test)
r6_policy_resync_preserves_dirty_draft_and_refreshes_baseline :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.connected = true
	c.policy_page_open = true
	initial_raw := r6_policy_summary_fixture_with_coalesce("selected-rule", "master_usb_arrived", true, 250)
	initial_reader := cbor_reader_init(initial_raw)
	initial, initial_ok := decode_policy_state(&initial_reader)
	testing.expect(t, initial_ok, "initial policy fixture decodes")
	append(&c.policies, initial)
	policy_editor_load_state(&c, &c.policies[0])

	c.policy_editor.draft.enabled = false
	delete(c.policy_editor.debounce_text)
	c.policy_editor.debounce_text = clone_str("700")
	c.policy_editor.dirty = true
	c.policy_editor.validating = true
	validate_request := c.policy_editor.validate_request
	validate_request[0] = 9
	c.policy_editor.validate_request = validate_request
	c.policy_editor.saving = true
	request := c.policy_editor.request
	request[0] = 8
	c.policy_editor.request = request

	testing.expect(t, live_client_handle_frame(&c, r6_resync_fixture()), "resync applies")
	testing.expect_value(t, len(c.policies), 0)
	testing.expect(t, c.policy_editor.dirty && !c.policy_editor.draft.enabled, "resync preserves unsaved edits")
	testing.expect_value(t, c.policy_editor.debounce_text, "700")
	testing.expect(t, c.policy_editor.validating && c.policy_editor.saving, "resync preserves in-flight sync markers on the same pipe")
	testing.expect(t, c.policy_editor.validate_request == validate_request && c.policy_editor.request == request, "resync preserves in-flight request ids")

	updated_raw := r6_policy_summary_fixture_with_coalesce("selected-rule", "master_usb_arrived", true, 900)
	updated_snapshot := r6_policy_snapshot_fixture(2, [][]u8{updated_raw})
	testing.expect(t, live_client_handle_frame(&c, updated_snapshot), "updated snapshot applies")
	testing.expect_value(t, c.policy_editor.selected_id, "selected-rule")
	testing.expect(t, c.policy_editor.dirty && !c.policy_editor.draft.enabled, "snapshot keeps the dirty draft")
	testing.expect_value(t, c.policy_editor.debounce_text, "700")
	testing.expect_value(t, c.policies[0].coalesce_ms, u64(900))

	// Simulate the preserved requests settling before resetting the draft.
	c.policy_editor.validating = false
	c.policy_editor.saving = false
	c.policy_editor.validate_request = {}
	c.policy_editor.request = {}
	live_policy_editor_reset(&c)
	testing.expect(t, !c.policy_editor.dirty && c.policy_editor.draft.enabled, "reset uses the refreshed snapshot baseline")
	testing.expect_value(t, c.policy_editor.debounce_text, "900")
}

@(test)
r6_policy_resync_without_draft_reinitializes_open_editor :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.connected = true
	c.policy_page_open = true
	initial_raw := r6_policy_summary_fixture("old-rule", "master_usb_arrived", true)
	initial_reader := cbor_reader_init(initial_raw)
	initial, initial_ok := decode_policy_state(&initial_reader)
	testing.expect(t, initial_ok, "initial policy fixture decodes")
	append(&c.policies, initial)
	policy_editor_load_state(&c, &c.policies[0])

	testing.expect(t, live_client_handle_frame(&c, r6_resync_fixture()), "resync applies")
	new_raw := r6_policy_summary_fixture("new-rule", "master_lid_closed", true)
	new_snapshot := r6_policy_snapshot_fixture(2, [][]u8{new_raw})
	testing.expect(t, live_client_handle_frame(&c, new_snapshot), "replacement snapshot applies")
	testing.expect_value(t, c.policy_editor.selected_id, "new-rule")
	testing.expect_value(t, c.policy_editor.draft.id, "new-rule")
	testing.expect(t, c.policy_editor.editable && !c.policy_editor.dirty && !c.policy_editor.is_new, "open editor is reinitialized to a legal clean rule")
	testing.expect_value(t, c.policy_editor.message, "")
}

@(test)
r6_policy_resync_deleted_target_preserves_draft_as_new :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.connected = true
	c.policy_page_open = true
	deleted_raw := r6_policy_summary_fixture("deleted-rule", "master_usb_arrived", true)
	deleted_reader := cbor_reader_init(deleted_raw)
	deleted, deleted_ok := decode_policy_state(&deleted_reader)
	testing.expect(t, deleted_ok, "deleted-target fixture decodes")
	append(&c.policies, deleted)
	policy_editor_load_state(&c, &c.policies[0])
	c.policy_editor.draft.enabled = false
	delete(c.policy_editor.debounce_text)
	c.policy_editor.debounce_text = clone_str("800")
	c.policy_editor.dirty = true

	testing.expect(t, live_client_handle_frame(&c, r6_resync_fixture()), "resync applies")
	other_raw := r6_policy_summary_fixture("other-rule", "master_lid_closed", true)
	other_snapshot := r6_policy_snapshot_fixture(2, [][]u8{other_raw})
	testing.expect(t, live_client_handle_frame(&c, other_snapshot), "snapshot without the edited target applies")
	testing.expect(t, c.policy_editor.is_new && c.policy_editor.dirty && c.policy_editor.editable, "deleted target degrades to an editable new draft")
	testing.expect_value(t, c.policy_editor.selected_id, "")
	testing.expect_value(t, c.policy_editor.original_id, "")
	testing.expect_value(t, c.policy_editor.draft.id, "deleted-rule")
	testing.expect(t, !c.policy_editor.draft.enabled, "deleted-target fallback preserves user fields")
	testing.expect_value(t, c.policy_editor.debounce_text, "800")
	testing.expect(t, strings.contains(c.policy_editor.message, "远端删除") && strings.contains(c.policy_editor.message, "草稿已保留"), "deleted-target fallback explains the safe state")
}

@(test)
r6_policy_rename_put_survives_resync_snapshot :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.policy_page_open = true
	initial_reader := cbor_reader_init(r6_policy_summary_fixture("old-rule", "master_usb_arrived", true))
	initial, initial_ok := decode_policy_state(&initial_reader)
	testing.expect(t, initial_ok, "initial policy fixture decodes")
	append(&c.policies, initial)
	policy_editor_load_state(&c, &c.policies[0])

	delete(c.policy_editor.draft.id)
	c.policy_editor.draft.id = clone_str("renamed-rule")
	c.policy_editor.draft.enabled = false
	c.policy_editor.dirty = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_put(&c)
	request := c.policy_editor.request
	testing.expect(t, c.policy_editor.saving, "rename save is in flight")
	testing.expect(t, live_client_handle_frame(&c, r6_resync_fixture()), "resync applies")
	testing.expect(t, c.policy_editor.saving && c.policy_editor.request == request, "resync keeps the save response associated")

	renamed_raw := r6_policy_summary_fixture("renamed-rule", "master_usb_arrived", false)
	testing.expect(t, live_client_handle_frame(&c, r6_policy_snapshot_fixture(2, [][]u8{renamed_raw})), "renamed snapshot applies")
	testing.expect_value(t, len(c.policies), 1)
	testing.expect_value(t, c.policies[0].id, "renamed-rule")
	testing.expect_value(t, c.policy_editor.selected_id, "old-rule")
	testing.expect_value(t, c.policy_editor.draft.id, "renamed-rule")
	testing.expect(t, c.policy_editor.saving && c.policy_editor.dirty, "snapshot defers deletion fallback until put settles")
	testing.expect(t, !strings.contains(c.policy_editor.message, "远端删除"), "no premature remote-deletion report")

	live_handle_response(&c, Response_Envelope{request_id = request, method = "policy.put", ok = true, result_raw = renamed_raw})
	testing.expect_value(t, c.policy_editor.selected_id, "renamed-rule")
	testing.expect_value(t, c.policy_editor.original_id, "renamed-rule")
	testing.expect_value(t, c.policy_editor.draft.id, "renamed-rule")
	testing.expect(t, !c.policy_editor.dirty && !c.policy_editor.saving && !c.policy_editor.is_new, "successful rename becomes the clean selected baseline")
	testing.expect_value(t, c.policy_editor.message, "")
	testing.expect_value(t, len(c.policies), 1)
}

@(test)
r6_policy_failed_put_after_resync_reconciles_deleted_target :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.policy_page_open = true
	initial_reader := cbor_reader_init(r6_policy_summary_fixture("old-rule", "master_usb_arrived", true))
	initial, initial_ok := decode_policy_state(&initial_reader)
	testing.expect(t, initial_ok, "initial policy fixture decodes")
	append(&c.policies, initial)
	policy_editor_load_state(&c, &c.policies[0])

	delete(c.policy_editor.draft.id)
	c.policy_editor.draft.id = clone_str("renamed-rule")
	c.policy_editor.draft.enabled = false
	delete(c.policy_editor.debounce_text)
	c.policy_editor.debounce_text = clone_str("800")
	c.policy_editor.dirty = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_put(&c)
	request := c.policy_editor.request
	testing.expect(t, live_client_handle_frame(&c, r6_resync_fixture()), "resync applies")
	other_raw := r6_policy_summary_fixture("other-rule", "master_lid_closed", true)
	testing.expect(t, live_client_handle_frame(&c, r6_policy_snapshot_fixture(2, [][]u8{other_raw})), "snapshot without the original target applies")
	testing.expect(t, c.policy_editor.saving && !c.policy_editor.is_new, "failed save has not settled yet")
	testing.expect_value(t, c.policy_editor.selected_id, "old-rule")
	testing.expect(t, !strings.contains(c.policy_editor.message, "远端删除"), "deletion fallback remains deferred")

	live_handle_response(&c, Response_Envelope{request_id = request, method = "policy.put", ok = false, err_code = "conflict"})
	testing.expect(t, !c.policy_editor.saving && c.policy_editor.request == [16]u8{}, "failed put settles the request")
	testing.expect(t, c.policy_editor.is_new && c.policy_editor.dirty && c.policy_editor.editable, "failed put reconciles the missing original as a preserved new draft")
	testing.expect_value(t, c.policy_editor.selected_id, "")
	testing.expect_value(t, c.policy_editor.original_id, "")
	testing.expect_value(t, c.policy_editor.draft.id, "renamed-rule")
	testing.expect(t, !c.policy_editor.draft.enabled, "failed put preserves edited fields")
	testing.expect_value(t, c.policy_editor.debounce_text, "800")
	testing.expect(t, strings.contains(c.policy_editor.message, "远端删除") && strings.contains(c.policy_editor.message, "草稿已保留"), "failed put reports the confirmed remote deletion")
	testing.expect_value(t, len(c.policies), 1)
	testing.expect_value(t, c.policies[0].id, "other-rule")
}

@(test)
r6_policy_clean_put_failure_preserves_message_online :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	c.connected = true
	c.policy_page_open = true
	initial_raw := r6_policy_summary_fixture("selected-rule", "master_usb_arrived", true)
	testing.expect(t, live_client_handle_frame(&c, r6_policy_snapshot_fixture(1, [][]u8{initial_raw})), "initial online snapshot applies")
	testing.expect_value(t, c.seq, u64(1))
	testing.expect(t, !c.policy_editor.dirty && !c.policy_editor.is_new, "online editor starts with a clean existing rule")
	testing.expect_value(t, c.policy_editor.selected_id, "selected-rule")
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_put(&c)
	testing.expect(t, c.policy_editor.saving, "clean existing rule can be saved")
	request := c.policy_editor.request
	live_handle_response(&c, Response_Envelope{request_id = request, method = "policy.put", ok = false, err_code = "conflict"})

	testing.expect_value(t, c.policy_editor.message, "保存失败，草稿已保留")
	testing.expect_value(t, c.policy_editor.validation, Policy_Validation_State.Invalid)
	testing.expect(t, !c.policy_editor.saving && c.policy_editor.request == [16]u8{}, "failed put settles the request")
	testing.expect(t, !c.policy_editor.dirty && !c.policy_editor.is_new, "failed put keeps the clean existing editor")
	testing.expect_value(t, c.policy_editor.selected_id, "selected-rule")
	testing.expect_value(t, c.policy_editor.original_id, "selected-rule")
	testing.expect_value(t, c.policy_editor.draft.id, "selected-rule")
	testing.expect_value(t, len(c.policies), 1)
	testing.expect_value(t, c.policies[0].id, "selected-rule")
}

@(test)
r6_policy_disconnect_clears_in_flight_save :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	initial_reader := cbor_reader_init(r6_policy_summary_fixture("selected-rule", "master_usb_arrived", true))
	initial, initial_ok := decode_policy_state(&initial_reader)
	testing.expect(t, initial_ok, "initial policy fixture decodes")
	append(&c.policies, initial)
	policy_editor_load_state(&c, &c.policies[0])
	c.policy_editor.draft.enabled = false
	c.policy_editor.dirty = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_put(&c)
	testing.expect(t, c.policy_editor.saving, "save is in flight before disconnect")
	live_client_handle_disconnect(&c)
	testing.expect(t, !c.connected, "disconnect marks the client offline")
	testing.expect(t, !c.policy_editor.saving && !c.policy_editor.deleting && !c.policy_editor.reloading, "disconnect clears all busy request state")
	testing.expect(t, c.policy_editor.request == [16]u8{} && c.policy_editor.validate_request == [16]u8{}, "disconnect clears stale request ids")
	testing.expect_value(t, c.policy_editor.draft.id, "")
}

@(test)
r6_policy_put_success_delete_and_reload_regression :: proc(t: ^testing.T) {
	c := r6_policy_test_client()
	defer r5_test_cleanup(&c)
	r := cbor_reader_init(r6_policy_summary_fixture("usb-switch", "master_usb_arrived", true))
	policy, ok := decode_policy_state(&r)
	testing.expect(t, ok, "policy fixture")
	append(&c.policies, policy)
	policy_editor_load_state(&c, &c.policies[0])
	c.policy_editor.draft.enabled = false
	c.policy_editor.dirty = true
	cap: Captured_Frames
	defer delete(cap.frames)
	c.test_send_fn = capture_test_send
	c.test_send_ctx = &cap

	live_policy_editor_put(&c)
	testing.expect_value(t, len(cap.frames), 1)
	method, _, params, decoded := decode_request_envelope(cap.frames[0])
	testing.expect(t, decoded && method == "policy.put", "put method")
	original, has_original := request_param_text(params, "original_id")
	testing.expect(t, has_original && original == "usb-switch", "update carries original id")
	summary := r6_policy_summary_fixture("usb-switch", "master_usb_arrived", false)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.put", ok = true, result_raw = summary})
	testing.expect(t, !c.policy_editor.dirty && !c.policy_editor.is_new && !c.policy_editor.draft.enabled, "saved snapshot becomes editor baseline")
	testing.expect(t, c.policy_editor.sync_requested, "editor sync requested")

	c.policy_editor.draft.enabled = true
	live_policy_editor_reset(&c)
	testing.expect(t, !c.policy_editor.draft.enabled, "reset restores saved snapshot")

	live_policy_editor_delete(&c, 0)
	testing.expect_value(t, len(cap.frames), 2)
	delete_method, _, delete_params, delete_decoded := decode_request_envelope(cap.frames[1])
	testing.expect(t, delete_decoded && delete_method == "policy.delete", "delete method")
	delete_id, _ := request_param_text(delete_params, "id")
	testing.expect_value(t, delete_id, "usb-switch")
	deleted := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&deleted, 1)
	cbor_write_text(&deleted, "deleted"); cbor_write_bool(&deleted, true)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.delete", ok = true, result_raw = deleted.buf[:]})
	testing.expect_value(t, len(c.policies), 0)
	testing.expect(t, c.policy_editor.is_new, "empty policy list opens new draft")

	live_policy_editor_reload(&c)
	testing.expect_value(t, len(cap.frames), 3)
	reload_method, _, reload_params, reload_decoded := decode_request_envelope(cap.frames[2])
	testing.expect(t, reload_decoded && reload_method == "policy.reload", "reload method")
	reload_len, reload_map_ok := request_param_map_len(reload_params)
	testing.expect(t, reload_map_ok && reload_len == 0, "reload params empty")
	reloaded := cbor_writer_init(context.temp_allocator)
	cbor_write_map(&reloaded, 1)
	cbor_write_text(&reloaded, "rules_loaded"); cbor_write_uint(&reloaded, 0)
	live_handle_response(&c, Response_Envelope{request_id = c.policy_editor.request, method = "policy.reload", ok = true, result_raw = reloaded.buf[:]})
	testing.expect(t, !c.policy_editor.reloading, "reload completed")
}
