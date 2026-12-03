// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:testing"

@(test)
test_mock_clipboard_intents_gate_on_mac :: proc(t: ^testing.T) {
    m := mock_new(false)
    mock_apply(&m, {kind = .Clipboard_Text, enabled = false})
    mock_apply(&m, {kind = .Clipboard_Image, enabled = false})
    mock_apply(&m, {kind = .Clipboard_Master, enabled = false})
    s := mock_snapshot(m)
    testing.expect(t, s.has_clipboard && s.clipboard_editable, "connected Mac should expose editable clipboard card")
    testing.expect(t, !s.clipboard_text && !s.clipboard_image && !s.clipboard_master, "clipboard mock intents should update booleans")

    mock_apply(&m, {kind = .Select_Host, host = .Local})
    mock_apply(&m, {kind = .Clipboard_Text, enabled = true})
    s = mock_snapshot(m)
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
