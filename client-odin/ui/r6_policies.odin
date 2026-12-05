// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:fmt"
import "core:strings"
import im "wsui_deps:imgui"

policy_trigger_label :: proc(trigger: Policy_Trigger) -> cstring {
    switch trigger {
    case .Usb_Arrived: return "USB Hub 到达 · master_usb_arrived"
    case .Display_Off: return "本机熄屏 · master_display_off"
    case .Session_Unlocked: return "本机解锁 · master_session_unlocked"
    case .Session_Locked: return "本机锁屏 · master_session_locked"
    case .Lid_Closed: return "本机合盖 · master_lid_closed"
    }
    return ""
}

policy_trigger_icon :: proc(trigger: Policy_Trigger) -> Icon {
    switch trigger {
    case .Usb_Arrived: return .Usb
    case .Display_Off: return .Moon
    case .Session_Unlocked: return .Unlock
    case .Session_Locked: return .Lock
    case .Lid_Closed: return .Laptop
    }
    return .Sliders
}

policy_action_label :: proc(kind: Policy_Action_Kind) -> cstring {
    switch kind {
    case .Ddc_Switch: return "切显示器输入 · ddc_switch"
    case .Display_Wake: return "唤醒显示 · display_wake"
    case .Display_Sleep: return "熄灭显示器 · display_sleep"
    case .Custom_Hook: return "自定义 Hook · custom_hook"
    }
    return ""
}

policy_action_icon :: proc(kind: Policy_Action_Kind) -> Icon {
    switch kind {
    case .Ddc_Switch: return .Monitor
    case .Display_Wake: return .Sun
    case .Display_Sleep: return .Moon
    case .Custom_Hook: return .Terminal
    }
    return .Sliders
}

policy_copy_text :: proc(dst: []u8, src: cstring) {
    for i in 0..<len(dst) do dst[i] = 0
    if src == nil do return
    text := string(src)
    n := min(len(text),len(dst)-1)
    for i in 0..<n do dst[i] = text[i]
}

policy_sync_editor :: proc(l: Board_Layout, o: ^Overlay_View) {
    view := l.state.policy_editor
    policy_copy_text(o.policy_id[:],view.id)
    policy_copy_text(o.policy_debounce[:],view.debounce_ms)
    policy_copy_text(o.policy_vid[:],view.vid)
    policy_copy_text(o.policy_pid[:],view.pid)
    o.policy_trigger = int(view.trigger)
    o.policy_enabled = view.enabled
    o.policy_new = view.is_new
    o.policy_selected = view.selected_index
    o.policy_action_count = min(len(view.actions),len(o.policy_actions))
    o.policy_actions = {}
    for action,i in view.actions {
        if i >= len(o.policy_actions) do break
        o.policy_actions[i].kind = action.kind
        o.policy_actions[i].host_index = action.host_index
        o.policy_actions[i].display_index = action.display_index
        policy_copy_text(o.policy_actions[i].hook_name[:],action.hook_name)
    }
    o.policy_synced = true
}

policy_intent_from_overlay :: proc(o: ^Overlay_View) -> Policy_Draft_Intent {
    p := Policy_Draft_Intent{
        enabled = o.policy_enabled,
        trigger = Policy_Trigger(clamp(o.policy_trigger,0,4)),
        action_count = clamp(o.policy_action_count,0,len(o.policy_actions)),
        actions = o.policy_actions,
    }
    p.id = o.policy_id
    p.debounce_ms = o.policy_debounce
    p.vid = o.policy_vid
    p.pid = o.policy_pid
    return p
}

policy_overlay_draft :: proc(o: ^Overlay_View) -> Policy_Draft {
    p := policy_intent_from_overlay(o)
    d := Policy_Draft{
        enabled = p.enabled,
        trigger = p.trigger,
        action_count = p.action_count,
        actions = p.actions,
        is_new = o.policy_new,
    }
    d.id = p.id
    d.debounce_ms = p.debounce_ms
    d.vid = p.vid
    d.pid = p.pid
    return d
}

policy_combo :: proc(l: Board_Layout, o: ^Overlay_View, id: cstring, r: Rect, labels: []cstring, choice: ^int, has_icon := false, icon: Icon = .Sliders, border_col: u32 = 0) -> bool {
    return styled_dropdown(l, id, r, labels, choice, &o.policy_combo_open, true, has_icon, icon, border_col, Body_Font_Size)
}

policy_editor_chip :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, icon: Icon, label: cstring, selected: bool) {
    fill(d, r, l.colors.card if selected else l.colors.hover, sc(l, R6_Field_Radius))
    draw_icon(l, d, {r.min.x + px(l, R6_Policy_Chip_Pad_X + Icon_Small_Size * 0.5), center_y(r)}, px(l, Icon_Small_Size), l.colors.text, icon)
    text_mid(l, r, r.min.x + px(l, R6_Policy_Chip_Pad_X + Icon_Small_Size + R6_Policy_Chip_Gap), l.colors.text, label, Body_Font_Size)
}

policy_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, row: Policy_Row_View, index: int, total: int) {
    r := rect(x, y, w, px(l, R6_Policy_Row_H))
    selected := index == o.policy_selected
    is_first := index == 0
    is_last := index == total - 1
    row_flags: im.DrawFlags = {}
    if is_first do row_flags += {.RoundCornersTopLeft, .RoundCornersTopRight}
    if is_last do row_flags += {.RoundCornersBottomLeft, .RoundCornersBottomRight}
    im.PushIDInt(i32(11000 + index))
    st := press(l, "##policy-row", r, nil, true)
    im.PopID()
    if selected {
        fill(d, r, l.colors.accent_soft, sc(l, Card_Radius) if row_flags != {} else 0, row_flags)
        bar_flags: im.DrawFlags = {}
        if is_first do bar_flags += {.RoundCornersTopLeft}
        if is_last do bar_flags += {.RoundCornersBottomLeft}
        im.DrawList_PushClipRect(d, r.min, r.max, true)
        fill(d, rect(r.min.x, r.min.y, px(l, R6_Accent_Bar_W), r.max.y - r.min.y), l.colors.accent, sc(l, Card_Radius) if bar_flags != {} else 0, bar_flags)
        im.DrawList_PopClipRect(d)
    } else if st.hovered {
        fill(d, r, l.colors.hover, sc(l, Card_Radius) if row_flags != {} else 0, row_flags)
    }
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, Square_Radius, sc(l, Button_Focus_Stroke))
    if !is_last do hline(d, x, x + w, r.max.y, l.colors.line, sc(l, Hairline))
    if st.pressed {
        o.policy_selected = index
        o.policy_synced = false
        l.emit({kind = .Policy_Select, policy_index = index})
    }

    right_pad := px(l, 12)
    right_w := px(l, Toggle_W + R6_Policy_Delete_W + R6_Policy_Time_W + R6_Small_Gap * 3) + right_pad
    avail := w - px(l, R6_Device_Pad_Left) - right_w
    chip_cap := max((avail - px(l, Policy_Arrow_W)) * 0.5, px(l, R6_Policy_Chip_H))
    trigger_w := min(measure(nil, Body_Font_Size, row.trigger).x + px(l, Policy_Chip_Width_Extra), chip_cap)
    action_w := min(measure(nil, Body_Font_Size, row.action).x + px(l, Policy_Chip_Width_Extra), chip_cap)
    c1 := rect(x + px(l, R6_Device_Pad_Left), center_y(r) - px(l, R6_Policy_Chip_H * 0.5), trigger_w, px(l, R6_Policy_Chip_H))
    policy_editor_chip(l, d, c1, row.trigger_icon, row.trigger, selected)
    draw_icon(l, d, {c1.max.x + px(l, Policy_Arrow_W * 0.5), center_y(r)}, px(l, Icon_Small_Size), l.colors.faint, .Arrow_Right)
    c2 := rect(c1.max.x + px(l, Policy_Arrow_W), c1.min.y, action_w, px(l, R6_Policy_Chip_H))
    policy_editor_chip(l, d, c2, row.action_icon, row.action, selected)
    if row.display_sleep {
        draw_icon(l, d, {c2.max.x + px(l, R6_Policy_Chip_Gap + 7), center_y(r)}, px(l, 15), l.colors.warn, .Unlock)
    }
    if row.custom_hook {
        badge_label := cstring("at_most_once")
        badge_w := measure(l.view.mono_font, Small_Font_Size, badge_label).x + px(l, R6_Policy_At_Most_Once_Pad_X * 2)
        badge := rect(c2.max.x + px(l, 8), center_y(r) - px(l, 11), badge_w, px(l, 22))
        fill(d, badge, l.colors.card, sc(l, Settings_Badge_Radius))
        stroke(d, badge, l.colors.line, sc(l, Settings_Badge_Radius), sc(l, Hairline))
        text_center(l, badge, l.colors.muted, badge_label, Small_Font_Size, l.view.mono_font)
    }
    delete_r := rect(r.max.x - right_pad - px(l, R6_Policy_Delete_W), center_y(r) - px(l, R6_Policy_Delete_W * 0.5), px(l, R6_Policy_Delete_W), px(l, R6_Policy_Delete_W))
    toggle_r := rect(delete_r.min.x - px(l, 10) - px(l, Toggle_W), center_y(r) - px(l, Toggle_H * 0.5), px(l, Toggle_W), px(l, Toggle_H))
    time_r := Rect{{toggle_r.min.x - px(l, 14 + R6_Policy_Time_W), r.min.y}, {toggle_r.min.x - px(l, 14), r.max.y}}
    text_right(l, time_r, l.colors.faint, row.last_triggered if row.last_triggered != nil else "—", Small_Font_Size, l.view.mono_font)
    im.PushIDInt(i32(11100 + index))
    can_toggle := row.can_enable || row.enabled
    if toggle_button(l, "##policy-toggle", toggle_r, can_toggle, row.enabled, "启用规则") {
        l.emit({kind = .Set_Policy, enabled = !row.enabled, rule_id = row.id})
    }
    im.PopID()
    im.PushIDInt(i32(11200 + index))
    if icon_button(l, "##policy-delete", delete_r, .Trash, "删除规则", true, false) {
        l.emit({kind = .Policy_Delete, policy_index = index})
        o.policy_synced = false
    }
    im.PopID()
}

policy_validation_pill :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, validation: Policy_Validation, message: cstring) {
    label := cstring("校验通过") if validation == .Valid else message
    if validation == .Unknown do label = "尚待校验"
    if label == nil do label = "校验失败"
    col := l.colors.ok if validation == .Valid else (l.colors.muted if validation == .Unknown else l.colors.err)
    w := min(measure(nil, Small_Font_Size, label).x + px(l, R6_Status_Pad_X * 2 + Icon_Small_Size + R6_Tiny_Gap), r.max.x - r.min.x)
    pill := rect(r.max.x - w, center_y(r) - px(l, R6_Status_H * 0.5), w, px(l, R6_Status_H))
    fill(d, pill, l.colors.ok_soft if validation == .Valid else (l.colors.hover if validation == .Unknown else l.colors.err_soft), sc(l, R6_Status_H * 0.5))
    draw_icon(l, d, {pill.min.x + px(l, R6_Status_Pad_X + 6), center_y(pill)}, px(l, 13), col, .Check if validation == .Valid else .Warning)
    text_mid(l, pill, pill.min.x + px(l, R6_Status_Pad_X + Icon_Small_Size + 4), col, label, Small_Font_Size)
}

policy_id_field :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> bool {
    changed, _ := styled_input(
        l, "##policy-id", r, &o.policy_id[0], len(o.policy_id),
        "rule-id", l.colors.line, px(l, R6_Policy_ID_Prefix_W), px(l, R6_Field_Pad_X),
        nil, {}, l.view.mono_font, Body_Font_Size, l.colors.mono,
    )
    text_mid(l, r, r.min.x + px(l, R6_Field_Pad_X), l.colors.faint, "id", Small_Font_Size, l.view.mono_font)
    return changed
}

policy_condition_field :: proc(l: Board_Layout, o: ^Overlay_View, x, y, w: f32) {
    if o.policy_trigger == int(Policy_Trigger.Usb_Arrived) {
        gap := px(l, R6_Small_Gap)
        half := (w - gap) * 0.5
        vid_r := rect(x, y, half, px(l, R6_Field_H))
        pid_r := rect(x + half + gap, y, half, px(l, R6_Field_H))
        if r6_input(l, "##policy-vid", vid_r, &o.policy_vid[0], len(o.policy_vid), "VID", l.colors.line, px(l, 8), nil, 10, l.view.mono_font, Small_Font_Size) {
            l.emit({kind = .Policy_Draft_Update, policy_field = .Vid, text = cstring(&o.policy_vid[0])})
        }
        if r6_input(l, "##policy-pid", pid_r, &o.policy_pid[0], len(o.policy_pid), "PID", l.colors.line, px(l, 8), nil, 10, l.view.mono_font, Small_Font_Size) {
            l.emit({kind = .Policy_Draft_Update, policy_field = .Pid, text = cstring(&o.policy_pid[0])})
        }
    } else {
        r := rect(x, y, w, px(l, R6_Field_H))
        d := im.GetWindowDrawList()
        rad := sc(l, R6_Field_Radius)
        fill(d, r, l.colors.card, rad)
        label_w := px(l, R6_Policy_Condition_Label_W)
        fill(d, rect(r.min.x, r.min.y, label_w, r.max.y - r.min.y), l.colors.dialog_side, rad, {.RoundCornersTopLeft, .RoundCornersBottomLeft})
        vline(d, r.min.x + label_w, r.min.y, r.max.y, l.colors.line, sc(l, Hairline))
        text_center(l, rect(r.min.x, r.min.y, label_w, r.max.y - r.min.y), l.colors.muted, "防抖", Small_Font_Size)
        changed, active := styled_input(
            l, "##policy-debounce", r, &o.policy_debounce[0], len(o.policy_debounce),
            "0", l.colors.line, label_w + px(l, 10), px(l, R6_Policy_Debounce_Suffix_W + 6),
            nil, {}, l.view.mono_font, Body_Font_Size, l.colors.mono, false,
        )
        if changed {
            l.emit({kind = .Policy_Draft_Update, policy_field = .Debounce, text = cstring(&o.policy_debounce[0])})
        }
        suffix_r := Rect{{r.max.x - px(l, R6_Policy_Debounce_Suffix_W), r.min.y}, {r.max.x - px(l, R6_Field_Pad_X), r.max.y}}
        text_right(l, suffix_r, l.colors.faint, "ms", Small_Font_Size, l.view.mono_font)
        stroke(d, r, l.colors.accent if active else l.colors.line, rad, sc(l, Focus_Stroke if active else Overlay_Input_Stroke))
    }
}

policy_action_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, index: int) -> f32 {
    action := &o.policy_actions[index]
    narrow := w < px(l, R6_Policy_Editor_Narrow_Threshold)
    row_h := px(l, R6_Policy_Editor_Action_Narrow_H if narrow else R6_Policy_Editor_Action_H)
    delete_r := rect(x + w - px(l, R6_Policy_Action_Delete_W), y, px(l, R6_Policy_Action_Delete_W), px(l, R6_Policy_Action_H))
    if icon_button(l, "##remove-policy-action", delete_r, .Close, "删除动作", true, false) {
        for j := index; j < o.policy_action_count - 1; j += 1 do o.policy_actions[j] = o.policy_actions[j + 1]
        o.policy_action_count -= 1
        o.policy_actions[o.policy_action_count] = {}
        l.emit({kind = .Policy_Draft_Remove_Action, action_index = index})
        return row_h
    }
    avail := w - px(l, R6_Policy_Action_Delete_W + R6_Policy_Action_Gap)
    type_w := avail if narrow else max(px(l, R6_Policy_Combo_Min), avail * 0.50)
    type_r := rect(x, y, type_w, px(l, R6_Policy_Action_H))
    action_labels := [?]cstring{"切显示器输入 · ddc_switch", "唤醒显示 · display_wake", "熄灭显示器 · display_sleep", "自定义 Hook · custom_hook"}
    im.PushIDInt(i32(12000 + index))
    action_choice := int(action.kind)
    type_border := l.colors.warn if action.kind == .Display_Sleep else l.colors.line
    if policy_combo(l, o, "##policy-action-type", type_r, action_labels[:], &action_choice, true, policy_action_icon(action.kind), type_border) {
        action.kind = Policy_Action_Kind(action_choice)
        l.emit({kind = .Policy_Draft_Set_Action, action_index = index, policy_action = action.kind})
    }
    im.PopID()
    params_x := x if narrow else type_r.max.x + px(l, R6_Policy_Action_Gap)
    params_y := y + px(l, R6_Policy_Action_H + R6_Policy_Action_Gap) if narrow else y
    params_w := w if narrow else avail - type_w - px(l, R6_Policy_Action_Gap)
    remote_choices := l.state.policy_editor.remote_host_choices
    display_choices := l.state.policy_editor.display_choices
    ddc_choices := l.state.policy_editor.ddc_host_choices
    host_labels := make([]cstring, len(remote_choices), context.temp_allocator)
    display_labels := make([]cstring, len(display_choices), context.temp_allocator)
    ddc_host_labels := make([]cstring, len(ddc_choices), context.temp_allocator)
    for choice, i in remote_choices do host_labels[i] = choice.label
    for choice, i in display_choices do display_labels[i] = choice.label
    for choice, i in ddc_choices do ddc_host_labels[i] = choice.label
    if action.kind == .Ddc_Switch {
        half := (params_w - px(l, R6_Policy_Action_Gap)) * 0.5
        display_r := rect(params_x, params_y, half, px(l, R6_Policy_Action_H))
        host_r := rect(params_x + half + px(l, R6_Policy_Action_Gap), params_y, half, px(l, R6_Policy_Action_H))
        im.PushIDInt(i32(12100 + index))
        if policy_combo(l, o, "##policy-display", display_r, display_labels, &action.display_index, true, .Monitor) {
            l.emit({kind = .Policy_Draft_Set_Display, action_index = index, host_index = action.display_index})
        }
        ddc_icon := Icon.Laptop if action.host_index == 0 else (Icon.Host_Mac if action.host_index == 1 else Icon.Host_Stack)
        if policy_combo(l, o, "##policy-host", host_r, ddc_host_labels, &action.host_index, true, ddc_icon) {
            l.emit({kind = .Policy_Draft_Set_Host, action_index = index, host_index = action.host_index})
        }
        im.PopID()
    } else if action.kind == .Custom_Hook {
        badge_w := px(l, R6_Policy_Hook_Badge_W)
        host_w := min(px(l, R6_Policy_Host_Min), max(px(l, R6_Field_H), params_w * 0.5))
        host_r := rect(params_x, params_y, host_w, px(l, R6_Policy_Action_H))
        hook_r := rect(params_x + host_w + px(l, R6_Policy_Action_Gap), params_y, params_w - host_w - px(l, R6_Policy_Action_Gap), px(l, R6_Policy_Action_H))
        im.PushIDInt(i32(12200 + index))
        hicon := Icon.Host_Mac if action.host_index == 0 else Icon.Host_Stack
        if policy_combo(l, o, "##policy-hook-host", host_r, host_labels, &action.host_index, true, hicon) {
            l.emit({kind = .Policy_Draft_Set_Host, action_index = index, host_index = action.host_index})
        }
        if r6_input(l, "##policy-hook", hook_r, &action.hook_name[0], len(action.hook_name), "hook 名称", l.colors.line, px(l, R6_Policy_Hook_Badge_W + R6_Field_Pad_X), nil, 10, l.view.mono_font, Small_Font_Size) {
            l.emit({kind = .Policy_Draft_Update, policy_field = .Hook_Name, action_index = index, text = cstring(&action.hook_name[0])})
        }
        badge := rect(hook_r.max.x - badge_w, hook_r.min.y, badge_w, hook_r.max.y - hook_r.min.y)
        fill(d, badge, l.colors.hover, sc(l, R6_Field_Radius), {.RoundCornersTopRight, .RoundCornersBottomRight})
        text_center(l, badge, l.colors.muted, "at_most_once", Small_Font_Size, l.view.mono_font)
        im.PopID()
    } else {
        host_r := rect(params_x, params_y, params_w, px(l, R6_Policy_Action_H))
        im.PushIDInt(i32(12300 + index))
        hicon := Icon.Host_Mac if action.host_index == 0 else Icon.Host_Stack
        if policy_combo(l, o, "##policy-target-host", host_r, host_labels, &action.host_index, true, hicon) {
            l.emit({kind = .Policy_Draft_Set_Host, action_index = index, host_index = action.host_index})
        }
        im.PopID()
    }
    return row_h
}

policy_editor_height :: proc(l: Board_Layout, o: ^Overlay_View, w: f32) -> f32 {
    narrow := w < px(l, R6_Policy_Editor_Narrow_Threshold)
    draft := policy_overlay_draft(o)
    h := px(l, R6_Policy_Editor_Base_H)
    h += f32(max(0, o.policy_action_count - 1)) * px(l, R6_Policy_Editor_Action_Narrow_H if narrow else R6_Policy_Editor_Action_H)
    if policy_draft_has_display_sleep(&draft) do h += px(l, R6_Policy_Warning_Min_H + R6_Policy_Grid_Gap_Y)
    return h
}

policy_overlay_sleep_host :: proc(l: Board_Layout, o: ^Overlay_View) -> cstring {
    draft := policy_overlay_draft(o)
    for i in 0..<draft.action_count {
        if draft.actions[i].kind != .Display_Sleep do continue
        choices := l.state.policy_editor.remote_host_choices
        if len(choices) == 0 do return "远端主机"
        idx := clamp(draft.actions[i].host_index, 0, len(choices) - 1)
        return choices[idx].label
    }
    return "远端主机"
}

policy_warning :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, host: cstring, requires_auth, remote_allowed: bool) {
    fill(d, r, l.colors.warn_soft, sc(l, R6_Field_Radius))
    stroke(d, r, alpha(l.colors.warn, Accent_Outline_Alpha), sc(l, R6_Field_Radius), sc(l, Hairline))
    draw_icon(l, d, {r.min.x + px(l, R6_Policy_Warning_Pad_X + 7), center_y(r)}, px(l, 15), l.colors.warn, .Unlock)
    text := fmt.tprintf("熄屏不会锁定远端系统；需在 %s 的 daemon.toml 启用 allow_remote_display_sleep = true。", string(host))
    if requires_auth {
        if remote_allowed {
            text = "熄屏不会锁定远端系统；远端熄屏授权已确认。"
        } else {
            text = fmt.tprintf("熄屏不会锁定远端系统；远端熄屏尚未授权，请先在 %s 的 daemon.toml 启用 allow_remote_display_sleep = true。", string(host))
        }
    }
    text_c, err := strings.clone_to_cstring(text, context.temp_allocator)
    if err == nil {
        text_mid(l, Rect{{r.min.x + px(l, R6_Policy_Warning_Pad_X + 20), r.min.y}, {r.max.x - px(l, 8), r.max.y}}, r.min.x + px(l, R6_Policy_Warning_Pad_X + 20), l.colors.text, text_c, Small_Font_Size)
    }
}

policy_editor_card :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32) -> f32 {
    h := policy_editor_height(l, o, w)
    card := rect(x, y, w, h)
    fill(d, card, l.colors.card, sc(l, Card_Radius))
    stroke(d, card, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
    px_x := card.min.x + px(l, R6_Card_Pad_X)
    py := card.min.y + px(l, R6_Card_Pad_Y)
    inner_w := w - px(l, R6_Card_Pad_X * 2)
    narrow := inner_w < px(l, R6_Policy_Editor_Narrow_Threshold)

    draft := policy_overlay_draft(o)
    validation := l.state.policy_editor.validation
    message := l.state.policy_editor.validation_message
    val_label := cstring("校验通过") if validation == .Valid else (message if message != nil else "校验失败")
    if validation == .Unknown do val_label = "尚待校验"
    val_w := min(measure(nil, Small_Font_Size, val_label).x + px(l, R6_Status_Pad_X * 2 + Icon_Small_Size + R6_Tiny_Gap), px(l, R6_Policy_Validation_Max_W))
    toggle_w := px(l, Toggle_W)
    id_w := inner_w - toggle_w - val_w - px(l, 12 * 2) if !narrow else inner_w
    id_r := rect(px_x, py, id_w, px(l, R6_Field_H))
    im.PushIDInt(13000)
    if policy_id_field(l, o, id_r) {
        l.emit({kind = .Policy_Draft_Update, policy_field = .Id, text = cstring(&o.policy_id[0])})
    }
    tr := rect(id_r.max.x + px(l, 12), center_y(id_r) - px(l, Toggle_H * 0.5), toggle_w, px(l, Toggle_H))
    if toggle_button(l, "##policy-enabled", tr, true, o.policy_enabled, "启用此规则") {
        o.policy_enabled = !o.policy_enabled
        l.emit({kind = .Policy_Draft_Update, policy_field = .Enabled, enabled = o.policy_enabled})
    }
    validation_r := Rect{{tr.max.x + px(l, 12), py}, {card.max.x - px(l, R6_Card_Pad_X), py + px(l, R6_Field_H)}}
    if narrow {
        validation_r = Rect{{px_x, py + px(l, R6_Field_H + R6_Tiny_Gap)}, {card.max.x - px(l, R6_Card_Pad_X), py + px(l, R6_Field_H * 2 + R6_Tiny_Gap)}}
    }
    policy_validation_pill(l, d, validation_r, validation, message)
    im.PopID()

    yy := py + px(l, R6_Field_H + R6_Policy_Editor_Top_Gap)
    if narrow do yy += px(l, R6_Field_H + R6_Tiny_Gap)
    label_w := px(l, R6_Policy_Label_W)
    text_mid(l, rect(px_x, yy, label_w, px(l, R6_Field_H)), px_x, l.colors.muted, "触发", Body_Font_Size)
    trigger_labels := [?]cstring{
        "USB Hub 到达 · master_usb_arrived",
        "本机熄屏 · master_display_off",
        "本机解锁 · master_session_unlocked",
        "本机锁屏 · master_session_locked",
        "本机合盖 · master_lid_closed",
    }
    condition_w := px(l, 148)
    trigger_x := px_x + label_w + px(l, R6_Policy_Grid_Gap_X)
    trigger_w := inner_w - label_w - px(l, R6_Policy_Grid_Gap_X) - condition_w - px(l, R6_Policy_Action_Gap) if !narrow else inner_w - label_w - px(l, R6_Policy_Grid_Gap_X)
    trigger_r := rect(trigger_x, yy, trigger_w, px(l, R6_Field_H))
    im.PushIDInt(13100)
    if policy_combo(l, o, "##policy-trigger", trigger_r, trigger_labels[:], &o.policy_trigger, true, policy_trigger_icon(Policy_Trigger(clamp(o.policy_trigger, 0, 4)))) {
        l.emit({kind = .Policy_Draft_Set_Trigger, policy_trigger = Policy_Trigger(o.policy_trigger)})
    }
    im.PopID()
    condition_x := trigger_r.max.x + px(l, R6_Policy_Action_Gap) if !narrow else trigger_x
    condition_y := yy if !narrow else yy + px(l, R6_Field_H + R6_Policy_Grid_Gap_Y)
    condition_actual_w := condition_w if !narrow else inner_w - label_w - px(l, R6_Policy_Grid_Gap_X)
    policy_condition_field(l, o, condition_x, condition_y, condition_actual_w)
    yy = condition_y + px(l, R6_Field_H + R6_Policy_Grid_Gap_Y)

    text_mid(l, rect(px_x, yy, label_w, px(l, R6_Policy_Action_H)), px_x, l.colors.muted, "动作", Body_Font_Size)
    actions_x := px_x + label_w + px(l, R6_Policy_Grid_Gap_X)
    actions_w := inner_w - label_w - px(l, R6_Policy_Grid_Gap_X)
    action_y := yy
    for index in 0..<o.policy_action_count {
        used := policy_action_row(l, o, d, actions_x, action_y, actions_w, index)
        action_y += used + px(l, R6_Policy_Action_Gap)
    }
    if policy_draft_has_display_sleep(&draft) {
        warning := rect(actions_x, action_y, actions_w - px(l, R6_Policy_Action_Delete_W + R6_Policy_Action_Gap), px(l, R6_Policy_Warning_Min_H))
        policy_warning(l, d, warning, policy_overlay_sleep_host(l, o), l.state.policy_editor.requires_remote_sleep_auth, l.state.policy_editor.remote_sleep_allowed)
        action_y += px(l, R6_Policy_Warning_Min_H + R6_Policy_Grid_Gap_Y)
    }
    add_label := cstring("添加动作")
    add_text_inset := px(l, R6_Field_Pad_X + Icon_Small_Size + R6_Tiny_Gap)
    add_w := measure(nil, Body_Font_Size, add_label).x + add_text_inset + px(l, R6_Button_Pad_X)
    add_r := rect(actions_x, action_y, add_w, px(l, R6_Policy_Add_Action_H))
    r6_dashed_rect(d, add_r, alpha(l.colors.accent, Accent_Outline_Alpha), l.scale, Hairline, sc(l, R6_Field_Radius))
    draw_icon(l, d, {add_r.min.x + px(l, R6_Field_Pad_X + 7), center_y(add_r)}, px(l, Icon_Small_Size), l.colors.accent, .Plus)
    text_mid(l, add_r, add_r.min.x + add_text_inset, l.colors.accent, add_label, Body_Font_Size)
    if press(l, "##add-policy-action", add_r, "添加动作", o.policy_action_count < len(o.policy_actions)).pressed {
        idx := o.policy_action_count
        o.policy_actions[idx] = {kind = .Ddc_Switch, host_index = 0, display_index = 0}
        o.policy_action_count += 1
        l.emit({kind = .Policy_Draft_Add_Action})
    }

    footer_y := card.max.y - px(l, R6_Card_Pad_Y + R6_Button_H)
    hline(d, px_x, card.max.x - px(l, R6_Card_Pad_X), footer_y - px(l, R6_Policy_Footer_Pad_Top), l.colors.line, sc(l, Hairline))
    save_w := measure(nil, Body_Font_Size, "保存并热生效").x + px(l, R6_Button_Pad_X * 2)
    reset_w := measure(nil, Body_Font_Size, "还原").x + px(l, R6_Button_Pad_X * 2)
    save_r := rect(card.max.x - px(l, R6_Card_Pad_X) - save_w, footer_y, save_w, px(l, R6_Button_H))
    reset_r := rect(save_r.min.x - px(l, R6_Small_Gap) - reset_w, footer_y, reset_w, px(l, R6_Button_H))
    if onboard_button(l, "##policy-reset", reset_r, "还原", .Sync_Arrows, false, true, nil, false) {
        l.emit({kind = .Policy_Draft_Reset})
        o.policy_synced = false
    }
    if onboard_button(l, "##policy-save", save_r, "保存并热生效", .Check, true, l.state.policy_editor.editable && !l.state.policy_editor.busy, "当前 Agent 不提供完整规则或操作正在进行", false) {
        l.emit({kind = .Policy_Put, policy_draft = policy_intent_from_overlay(o)})
        o.policy_synced = false
    }
    return h
}

draw_policies :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    o.policy_combo_open = false
    if !o.policy_synced do policy_sync_editor(l, o)
    right := draw_settings_nav(l, o, r)
    im.SetCursorScreenPos({right.min.x, r.min.y})
    content_w := right.max.x - right.min.x
    if im.BeginChild("##policies-content", {content_w, r.max.y - r.min.y}, {}, {.NoBackground}) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        x := origin.x + px(l, Settings_Right_Pad)
        y := origin.y + px(l, Settings_Top)
        w := content_w - px(l, Settings_Right_Pad * 2)
        head_r := rect(x, y, w, px(l, 32))
        text_mid(l, head_r, x, l.colors.text, "环境策略", Title_Font_Size, l.view.strong_font)
        new_label := cstring("新建规则")
        new_w := measure(nil, Body_Font_Size, new_label).x + px(l, R6_Button_Pad_X * 2 + Icon_Small_Size + Onboard_Button_Icon_Gap)
        reload_label := cstring("重载配置")
        reload_w := measure(nil, Body_Font_Size, reload_label).x + px(l, R6_Button_Pad_X * 2 + Icon_Small_Size + Onboard_Button_Icon_Gap)
        new_r := rect(x + w - new_w, center_y(head_r) - px(l, R6_Button_H * 0.5), new_w, px(l, R6_Button_H))
        reload_r := rect(new_r.min.x - px(l, R6_Small_Gap) - reload_w, new_r.min.y, reload_w, px(l, R6_Button_H))
        if onboard_button(l, "##policy-reload", reload_r, reload_label, .Sync, false, true) {
            l.emit({kind = .Policy_Reload})
            o.policy_synced = false
        }
        if onboard_button(l, "##policy-new", new_r, new_label, .Plus, true, true) {
            l.emit({kind = .Open_Settings_Policy_New})
            o.policy_synced = false
        }
        y = head_r.max.y + px(l, Settings_Gap)
        list_h := px(l, R6_Policy_Row_H) * f32(len(l.state.policies))
        list := rect(x, y, w, list_h)
        fill(cd, list, l.colors.card, sc(l, Card_Radius))
        for row, index in l.state.policies {
            policy_row(l, o, cd, x, y + f32(index) * px(l, R6_Policy_Row_H), w, row, index, len(l.state.policies))
        }
        stroke(cd, list, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
        y += list_h + px(l, R6_Card_Gap)
        y += policy_editor_card(l, o, cd, x, y, w) + px(l, Settings_Bottom_Pad)
        im.SetCursorScreenPos(origin)
        im.Dummy({content_w, y - origin.y})
    }
    im.EndChild()
    draw_settings_close(l, o, r)
}
