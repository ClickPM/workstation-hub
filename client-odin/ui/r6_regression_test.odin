// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:testing"

@(test)
test_overlay_page_entry_transitions :: proc(t: ^testing.T) {
    testing.expect(t, overlay_page_entered(.Settings, .Discover, .Discover), "entering discover from another page is detected")
    testing.expect(t, !overlay_page_entered(.Discover, .Discover, .Discover), "remaining on discover is not a new entry")
    testing.expect(t, overlay_page_entered(.Settings, .Policies, .Policies), "entering policies from settings is detected")
    testing.expect(t, !overlay_page_entered(.Policies, .Policies, .Policies), "remaining on policies is not a new entry")
}

@(test)
test_clipboard_file_controls_use_unique_ids_and_require_offer :: proc(t: ^testing.T) {
    first := clipboard_file_control_id(0, "offer-a")
    second := clipboard_file_control_id(1, "offer-b")
    same_row_other_offer := clipboard_file_control_id(0, "offer-b")
    same_offer_other_row := clipboard_file_control_id(1, "offer-a")
    testing.expect(t, len(first) > 0 && len(second) > 0, "file offers receive control ids")
    testing.expect(t, first != second, "different rows and offers use different control ids")
    testing.expect(t, first != same_row_other_offer, "offer id participates in the control id")
    testing.expect(t, first != same_offer_other_row, "row index participates in the control id")

    empty := clipboard_file_control_id(0, "")
    missing := clipboard_file_control_id(0, nil)
    testing.expect_value(t, empty, "")
    testing.expect_value(t, missing, "")
    testing.expect(t, !clipboard_file_action_available(.Pending, true, len(empty) > 0), "history rows without an offer id cannot pull")
    testing.expect(t, clipboard_file_action_available(.Pending, true, len(first) > 0), "pending offers remain pullable")
}

@(test)
test_discover_pair_target_follows_spki_after_reorder :: proc(t: ^testing.T) {
    devices := []Discover_Device_View{
        {spki = "aaaaaaaa…", spki_prefix = "aaaaaaaaaaaaaaaa"},
        {spki = "bbbbbbbb…", spki_prefix = "bbbbbbbbbbbbbbbb"},
        {spki = "cccccccc…", spki_prefix = "cccccccccccccccc"},
    }
    overlay: Overlay_View
    discover_select_pair_device(&overlay, 1, "bbbbbbbbbbbbbbbb")
    copy_buffer(overlay.discover_pair_code[:], "K7M9-Q4P2")
    copy_buffer(overlay.discover_pair_alias[:], "工作站-B")
    reordered := []Discover_Device_View{devices[2], devices[0], devices[1]}

    selected := discover_refresh_pair_target(&overlay, reordered[:])
    testing.expect_value(t, selected, 2)
    testing.expect_value(t, overlay.discover_selected, 2)
    testing.expect_value(t, string(cstring(&overlay.discover_pair_code[0])), "K7M9-Q4P2")
    testing.expect_value(t, string(cstring(&overlay.discover_pair_alias[0])), "工作站-B")
    intent, ok := discover_pair_intent(&overlay, reordered[:], cstring(&overlay.discover_pair_code[0]), cstring(&overlay.discover_pair_alias[0]))
    testing.expect(t, ok, "verified pair target submits")
    testing.expect_value(t, intent.discover_index, 2)
    testing.expect_value(t, string(intent.discover_spki_prefix), "bbbbbbbbbbbbbbbb")
}

@(test)
test_discover_pair_target_closes_when_not_unique_or_available :: proc(t: ^testing.T) {
    target := Discover_Device_View{spki = "bbbbbbbb…", spki_prefix = "bbbbbbbbbbbbbbbb"}
    other := Discover_Device_View{spki = "aaaaaaaa…", spki_prefix = "aaaaaaaaaaaaaaaa"}
    missing := []Discover_Device_View{other}
    bound := []Discover_Device_View{{spki = "bbbbbbbb…", spki_prefix = "bbbbbbbbbbbbbbbb", bound = true}}
    duplicate := []Discover_Device_View{target, target}
    cases := [][]Discover_Device_View{missing, bound, duplicate}
    for devices in cases {
        overlay: Overlay_View
        discover_select_pair_device(&overlay, 0, "bbbbbbbbbbbbbbbb")
        copy_buffer(overlay.discover_pair_code[:], "K7M9-Q4P2")
        copy_buffer(overlay.discover_pair_alias[:], "工作站-B")
        selected := discover_refresh_pair_target(&overlay, devices[:])
        testing.expect_value(t, selected, -1)
        testing.expect(t, !overlay.discover_pair_open, "unavailable or ambiguous target closes pair card")
        testing.expect_value(t, overlay.discover_pair_code, {})
        testing.expect_value(t, overlay.discover_pair_alias, {})
        testing.expect_value(t, overlay.discover_pair_spki_prefix, {})
    }
}
