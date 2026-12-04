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
