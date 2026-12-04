// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:testing"

@(test)
test_mock_clipboard_intents_gate_on_mac :: proc(t: ^testing.T) {
    m := mock_new(false)
    mock_apply(&m, {kind = .Clipboard_Text, enabled = false})
    mock_apply(&m, {kind = .Clipboard_Image, enabled = false})
    mock_apply(&m, {kind = .Clipboard_Master, enabled = false})
    s := mock_snapshot(&m,"",0,0)
    testing.expect(t, s.has_clipboard && s.clipboard_editable, "connected Mac should expose editable clipboard card")
    testing.expect(t, !s.clipboard_text && !s.clipboard_image && !s.clipboard_master, "clipboard mock intents should update booleans")

    mock_apply(&m, {kind = .Select_Host, host = .Local})
    mock_apply(&m, {kind = .Clipboard_Text, enabled = true})
    s = mock_snapshot(&m,"",0,0)
    testing.expect(t, !s.has_clipboard && !m.clip_text, "non-Mac selection must not expose or mutate clipboard state")
}

@(test)
test_mock_policy_intents_respect_inhibition :: proc(t: ^testing.T) {
    m := mock_new(false)
    mock_apply(&m, {kind = .Set_Policy, enabled = false, rule_id = "usb-to-local"})
    testing.expect(t, !m.rules_enabled[0], "enabled policy should turn off")

    mock_apply(&m, {kind = .Set_Policy, enabled = true, rule_id = "display-off-sleep"})
    testing.expect(t, !m.rules_enabled[2], "inhibited display sleep policy must not turn on")

    m.rules_enabled[2] = true
    mock_apply(&m, {kind = .Set_Policy, enabled = false, rule_id = "display-off-sleep"})
    testing.expect(t, !m.rules_enabled[2], "inhibited display sleep policy must still turn off")
}

@(test)
test_filter_matches_ascii_and_chinese :: proc(t: ^testing.T) {
    testing.expect(t, filter_matches("", "剪贴板"), "empty filter matches")
    testing.expect(t, filter_matches("mac", "串流 Mac mini M4"), "ASCII filter is case-insensitive")
    testing.expect(t, filter_matches("剪贴", "剪贴板"), "Chinese substring matches")
    testing.expect(t, !filter_matches("linux", "串流 Mac mini M4"), "missing text does not match")
}

@(test)
test_mock_settings_clipboard_independent_of_selected_host :: proc(t: ^testing.T) {
    m := mock_new(false)
    m.selected = .Arch
    mock_apply(&m, {kind = .Clipboard_Text, enabled = false, clipboard_settings = true})
    testing.expect(t, !m.clip_text, "settings-tagged clipboard intent should update Mac independent of selection")
    s := mock_snapshot(&m,"",0,0)
    testing.expect(t, s.clipboard_settings_editable, "connected mock should expose editable clipboard settings")
}

@(test)
test_mock_endpoint_reorder_add_owned_and_ssh_confirmation :: proc(t: ^testing.T) {
    m := mock_new(false)
    mock_apply(&m, {kind = .Endpoints_Move, from_index = 0, to_index = 1})
    s := mock_snapshot(&m,"",0,0)
    testing.expect(t, string(s.onboarding.endpoints[0].id) == "wifi", "moved endpoint should rotate order")
    testing.expect(t, string(s.onboarding.endpoints[1].id) == "tb", "second endpoint should be former first row")

    buf: [80]u8
    sample := "192.168.100.135"
    for i in 0..<len(sample) do buf[i] = sample[i]
    mock_apply(&m, {kind = .Endpoints_Add, text = cstring(&buf[0])})
    buf = {}
    s = mock_snapshot(&m,"",0,0)
    testing.expect(t, len(s.onboarding.endpoints) == 3, "valid endpoint draft should append")
    testing.expect(t, string(s.onboarding.endpoints[2].address) == sample, "mock endpoint must own added address after caller buffer reset")
    testing.expect(t, string(s.onboarding.endpoints[2].rtt) == "1.1 ms", "shipped sample may use stub RTT")

    for i in 0..<len(sample) do buf[i] = sample[i]
    mock_apply(&m, {kind = .Endpoints_Add, text = cstring(&buf[0]), bind_ip = "10.0.0.1"})
    buf = {}
    s = mock_snapshot(&m,"",0,0)
    testing.expect(t, len(s.onboarding.endpoints) == 4, "edited-binding sample should append as separate mock row")
    testing.expect(t, s.onboarding.endpoints[3].rtt == nil, "edited-binding sample must not reuse verified stub RTT")
    testing.expect(t, !s.onboarding.endpoints[3].has_link, "edited-binding sample link must remain unknown")
    testing.expect(t, string(s.onboarding.endpoints[3].binding) == "10.0.0.1", "binding id should map to canonical mock label")

    mock_apply(&m, {kind = .Bootstrap_Confirm})
    testing.expect(t, m.ssh_phase != .Complete, "confirmation must not complete before a start/request")
    mock_apply(&m, {kind = .Bootstrap_Start, text = "130"})
    testing.expect(t, m.ssh_phase == .Needs_Confirmation, "nonempty start should request confirmation")
    mock_apply(&m, {kind = .Bootstrap_Confirm})
    testing.expect(t, m.ssh_phase == .Complete, "positive confirmation completes mock bootstrap")
}


@(test)
test_mock_reject_permits_retry :: proc(t: ^testing.T) {
    m := mock_new(false)
    mock_apply(&m,{kind=.Bootstrap_Open})
    mock_apply(&m,{kind=.Bootstrap_Start,text="130"})
    testing.expect(t,m.ssh_phase == .Needs_Confirmation,"initial start should request confirmation")
    mock_apply(&m,{kind=.Bootstrap_Reject})
    testing.expect(t,m.ssh_phase == .Cancelled,"reject should cancel mock SSH session")
    mock_apply(&m,{kind=.Bootstrap_Start,text="130"})
    testing.expect(t,m.ssh_phase == .Needs_Confirmation,"rejected target should be editable and retryable")
}

@(test)
test_mock_endpoint_draft_requires_default_binding :: proc(t: ^testing.T) {
    m := mock_new(false)
    sample := "192.168.100.135"
    exact := mock_snapshot(&m,sample,0,0)
    testing.expect(t,exact.onboarding.draft.reachable && exact.onboarding.draft.rtt != nil,"fixed sample with default choices may show stub probe")
    altered := mock_snapshot(&m,sample,0,1)
    testing.expect(t,!altered.onboarding.draft.reachable && altered.onboarding.draft.rtt == nil,"altered binding must not reuse green sample probe")
}

endpoint_test_emit_count: int
endpoint_test_emit_kind: Intent_Kind
endpoint_test_emit_text: [80]u8
endpoint_test_emit_text_len: int

capture_endpoint_test_intent :: proc(intent: Intent) {
    endpoint_test_emit_count += 1
    endpoint_test_emit_kind = intent.kind
    source := string(intent.text)
    endpoint_test_emit_text_len = min(len(source), len(endpoint_test_emit_text)-1)
    for i in 0..<endpoint_test_emit_text_len do endpoint_test_emit_text[i] = source[i]
    endpoint_test_emit_text[endpoint_test_emit_text_len] = 0
}

@(test)
test_endpoint_draft_submission_preserves_rejected_input :: proc(t: ^testing.T) {
    for sample in ([]string{"0.0.0.0", "0.0.0.0:7443", "::", "[::]:7443", "mac.local"}) {
        overlay: Overlay_View
        overlay.endpoint_open = true
        for i in 0..<len(sample) do overlay.endpoint_address[i] = sample[i]
        before := overlay.endpoint_address
        endpoint_test_emit_count = 0
        endpoint_test_emit_kind = .Select_Host
        endpoint_test_emit_text = {}
        endpoint_test_emit_text_len = 0

        accepted := try_accept_endpoint_draft(&overlay,true,capture_endpoint_test_intent,"wifi","10.0.0.1")
        testing.expect(t, !accepted, "invalid endpoint draft must be rejected by the production submit path")
        testing.expect(t, endpoint_test_emit_count == 0, "rejected draft must not emit Endpoints_Add")
        testing.expect(t, overlay.endpoint_address == before, "rejected draft must remain editable instead of being cleared")
        testing.expect(t, overlay.endpoint_open, "rejected draft must keep the endpoint editor open")
    }

    overlay: Overlay_View
    overlay.endpoint_open = true
    sample := "10.0.0.2:7443"
    for i in 0..<len(sample) do overlay.endpoint_address[i] = sample[i]
    endpoint_test_emit_count = 0
    accepted := try_accept_endpoint_draft(&overlay,true,capture_endpoint_test_intent,"wifi","10.0.0.1")
    testing.expect(t, accepted, "valid endpoint draft must be accepted by the production submit path")
    testing.expect(t, endpoint_test_emit_count == 1 && endpoint_test_emit_kind == .Endpoints_Add, "valid draft must emit exactly one Endpoints_Add")
    testing.expect(t, string(cstring(&endpoint_test_emit_text[0])) == sample, "emitted endpoint must preserve the submitted address")
    testing.expect(t, overlay.endpoint_address == {}, "accepted draft must clear the input buffer")
    testing.expect(t, !overlay.endpoint_open, "accepted draft must close the endpoint editor")
}

@(test)
test_pair_code_format_and_attempt_budget :: proc(t: ^testing.T) {
    testing.expect(t,valid_pair_code("K7M9-Q4P2"),"hyphenated base32 sample must validate")
    testing.expect(t,valid_pair_code("K7M9Q4P2"),"unhyphenated base32 sample must validate")
    testing.expect(t,valid_pair_code("k7m9-q4p2"),"normalization must ignore case")
    testing.expect(t,valid_pair_code("--k7m9-q4p2--"),"normalization must ignore hyphens")
    testing.expect(t,valid_pair_code("K7M9-Q4PU"),"U is part of the CPace alphabet")
    for invalid in ([]string{"K7M9-Q4P0","K7M9-Q4P1","K7M9-Q4PI","K7M9-Q4PL","K7M9-Q4PO"}) {
        testing.expect(t,!valid_pair_code(invalid),"CPace alphabet must reject 0/1/I/L/O")
    }
    testing.expect(t,!valid_pair_code("K7M9_Q4P2"),"normalization must reject non-hyphen separators")
    testing.expect(t,!valid_pair_code("K7M9Q4P"),"base32 must require eight symbols")
    testing.expect(t,!valid_pair_code("K7M9Q4P22"),"base32 must reject more than eight symbols")

    m := mock_new(false)
    code := "K7M9-Q4P2"
    buf: [10]u8
    for i in 0..<len(code) do buf[i] = code[i]
    for expected in ([3]int{2,1,0}) {
        mock_apply(&m,{kind=.Discover_Pair_Cpace,text=cstring(&buf[0])})
        testing.expect_value(t,m.pair_attempts_remaining,expected)
    }
    mock_apply(&m,{kind=.Discover_Pair_Cpace,text=cstring(&buf[0])})
    testing.expect_value(t,m.pair_attempts_remaining,0)
    testing.expect(t,m.pair_message != nil && m.pair_message_error,"locked pairing must expose only a non-sensitive message")
    s := mock_snapshot(&m,"",0,0)
    testing.expect_value(t,s.discover.pair_attempts_remaining,0)
}

@(test)
test_policy_editor_actions_conditions_validation_and_sleep_warning :: proc(t: ^testing.T) {
    m := mock_new(false)
    testing.expect_value(t,m.policy_editor.action_count,1)
    testing.expect(t,policy_draft_has_display_sleep(&m.policy_editor),"sample editor should contain display_sleep")
    testing.expect(t,string(policy_draft_display_sleep_host(&m.policy_editor)) == "Mac mini M4","warning should name the selected target host")

    mock_apply(&m,{kind=.Policy_Draft_Add_Action})
    testing.expect_value(t,m.policy_editor.action_count,2)
    mock_apply(&m,{kind=.Policy_Draft_Remove_Action,action_index=1})
    testing.expect_value(t,m.policy_editor.action_count,1)

    mock_apply(&m,{kind=.Policy_Draft_Set_Trigger,policy_trigger=.Usb_Arrived})
    mock_apply(&m,{kind=.Policy_Draft_Update,policy_field=.Vid,text="ZZZZ"})
    validation,message := policy_validate_draft(&m.policy_editor)
    testing.expect_value(t,validation,.Invalid)
    mock_apply(&m,{kind=.Policy_Draft_Update,policy_field=.Vid,text="0DDA"})
    mock_apply(&m,{kind=.Policy_Draft_Update,policy_field=.Pid,text="0001"})
    testing.expect(t,string(cstring(&m.policy_editor.vid[0])) == "0DDA",string(cstring(&m.policy_editor.vid[0])))
    testing.expect(t,string(cstring(&m.policy_editor.pid[0])) == "0001",string(cstring(&m.policy_editor.pid[0])))
    validation,message = policy_validate_draft(&m.policy_editor)
    testing.expect(t,validation == .Valid,string(message))

    mock_apply(&m,{kind=.Policy_Draft_Set_Action,action_index=0,policy_action=.Custom_Hook})
    validation,message = policy_validate_draft(&m.policy_editor)
    testing.expect_value(t,validation,.Invalid)
    mock_apply(&m,{kind=.Policy_Draft_Update,policy_field=.Hook_Name,action_index=0,text="pause-jobs"})
    validation,message = policy_validate_draft(&m.policy_editor)
    testing.expect(t,validation == .Valid,string(message))

    mock_apply(&m,{kind=.Policy_Draft_Set_Action,action_index=0,policy_action=.Display_Sleep})
    mock_apply(&m,{kind=.Policy_Draft_Set_Host,action_index=0,host_index=1})
    testing.expect(t,string(policy_draft_display_sleep_host(&m.policy_editor)) == "Arch Linux 130","sleep warning should follow target-host changes")
}

@(test)
test_clipboard_auto_fetch_and_file_pull_states :: proc(t: ^testing.T) {
    m := mock_new(false)
    s := mock_snapshot(&m,"",0,0)
    testing.expect(t,!s.clipboard_auto_fetch,"file auto-fetch must default off")
    mock_apply(&m,{kind=.Clipboard_Toggle_Auto_Fetch,enabled=true})
    s = mock_snapshot(&m,"",0,0)
    testing.expect(t,s.clipboard_auto_fetch,"auto-fetch intent should update settings state")

    mock_apply(&m,{kind=.Clipboard_Pull_File,file_id="design-review",file_index=2})
    testing.expect_value(t,m.file_state,.Pulling)
    mock_apply(&m,{kind=.Clipboard_Pull_File,file_id="design-review",file_index=2})
    testing.expect_value(t,m.file_state,.Completed)
    m.file_state = .Failed
    s = mock_snapshot(&m,"",0,0)
    testing.expect_value(t,s.clipboard_entries[2].file_state,.Failed)
    mock_apply(&m,{kind=.Clipboard_Pull_File,file_id="design-review",file_index=2})
    testing.expect_value(t,m.file_state,.Pulling)
}

policy_intent_from_test_draft :: proc(d: ^Policy_Draft) -> Policy_Draft_Intent {
    return Policy_Draft_Intent{
        id = d.id,
        enabled = d.enabled,
        trigger = d.trigger,
        debounce_ms = d.debounce_ms,
        vid = d.vid,
        pid = d.pid,
        actions = d.actions,
        action_count = d.action_count,
    }
}

@(test)
test_policy_new_put_delete_round_trip :: proc(t: ^testing.T) {
    m := mock_new(false)
    before := m.policy_row_count
    mock_apply(&m,{kind=.Open_Settings_Policy_New})
    testing.expect(t,m.policy_editor.is_new,"new-rule intent should open an unsaved editor")
    validation,message := policy_validate_draft(&m.policy_editor)
    testing.expect(t,validation == .Valid,string(message))
    testing.expect_value(t,m.policy_row_count,before)
    mock_apply(&m,{kind=.Policy_Put,policy_draft=policy_intent_from_test_draft(&m.policy_editor)})
    testing.expect_value(t,m.policy_row_count,before+1)
    testing.expect(t,!m.policy_editor.is_new,"successful put should leave new-rule mode")
    mock_apply(&m,{kind=.Policy_Delete,policy_index=before})
    testing.expect_value(t,m.policy_row_count,before)
}
