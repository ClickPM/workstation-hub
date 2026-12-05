// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:fmt"
import "core:strings"
import im "wsui_deps:imgui"

centered_row_text :: proc(l: Board_Layout, r: Rect, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    m := measure(font, size, text)
    text_clip(l, r, {r.min.x, center_y(r) - m.y * 0.5}, c, text, size, font)
}

toggle_button :: proc(l: Board_Layout, id: cstring, r: Rect, enabled, value: bool, tip: cstring) -> bool {
    st := press(l, id, r, tip, enabled)
    d := im.GetWindowDrawList()
    rad := (r.max.y - r.min.y) * 0.5
    fill(d, r, l.colors.accent if value else l.colors.track, rad)
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, rad, sc(l, Button_Focus_Stroke))
    knob := px(l, Toggle_Knob_W)
    pad := px(l, Toggle_Pad)
    kx := r.max.x - pad - knob if value else r.min.x + pad
    kc := im.Vec2{kx + knob * 0.5, center_y(r)}
    im.DrawList_AddCircleFilled(d, kc, knob * 0.5, l.colors.white, 0)
    return enabled && st.pressed
}

clipboard_control :: proc(l: Board_Layout, id: cstring, r: Rect, icon: Icon, tip: cstring, enabled, value: bool) -> bool {
    st := press(l, id, r, tip, enabled)
    d := im.GetWindowDrawList()
    rad := sc(l, Sidebar_Row_Radius)
    if value {
        fill(d, r, l.colors.accent_soft, rad)
    } else {
        if st.hovered && enabled do fill(d, r, l.colors.hover, rad)
        stroke(d, r, l.colors.line, rad, sc(l, Hairline))
    }
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, rad, sc(l, Button_Focus_Stroke))
    col := l.colors.accent if value && enabled else l.colors.muted
    if !enabled do col = alpha(l.colors.muted, Muted_Disabled_Alpha)
    draw_icon(l, d, {center_x(r), center_y(r)}, px(l, 15), col, icon)
    return enabled && st.pressed
}

clipboard_file_state_label :: proc(state: Clipboard_File_State) -> cstring {
    switch state {
    case .Pending: return "待拉取"
    case .Pulling: return "拉取中"
    case .Completed: return "已完成"
    case .Failed: return "失败"
    case .Expired: return "已过期"
    }
    return ""
}

clipboard_file_state_color :: proc(l: Board_Layout, state: Clipboard_File_State) -> u32 {
    switch state {
    case .Completed: return l.colors.ok
    case .Failed, .Expired: return l.colors.err
    case .Pulling: return l.colors.accent
    case .Pending: return l.colors.muted
    }
    return l.colors.muted
}

clipboard_file_control_id :: proc(row: int, offer_id: cstring) -> string {
    if offer_id == nil do return ""
    id := string(offer_id)
    if len(id) == 0 do return ""
    return fmt.tprintf("clip-file-pull:%d:%s", row, id)
}

clipboard_file_action_available :: proc(state: Clipboard_File_State, enabled, has_offer: bool) -> bool {
    return enabled && has_offer && (state == .Pending || state == .Failed)
}

clipboard_file_action :: proc(l: Board_Layout, id: cstring, r: Rect, state: Clipboard_File_State, enabled, has_offer: bool) -> bool {
    d := im.GetWindowDrawList()
    clickable := clipboard_file_action_available(state, enabled, has_offer)
    st: Button_State
    if has_offer do st = press(l,id,r,"拉取文件" if clickable else ("正在拉取" if state == .Pulling else "文件已拉取"),clickable)
    fill(d,r,l.colors.hover if (st.hovered && clickable) else l.colors.card,sc(l,Overlay_Field_Radius))
    stroke(d,r,l.colors.line,sc(l,Overlay_Field_Radius),sc(l,Hairline))
    if show_focus_ring(st) do stroke(d,r,l.colors.accent,sc(l,Overlay_Field_Radius),sc(l,Button_Focus_Stroke))
    icon := Icon.Download
    col := l.colors.accent if state == .Pending else clipboard_file_state_color(l, state)
    if state == .Pulling do icon = .Sync
    if state == .Completed do icon = .Check
    if state == .Failed || state == .Expired do icon = .Warning
    draw_icon(l,d,{center_x(r),center_y(r)},px(l,Icon_Small_Size),col,icon)
    return st.pressed
}

clipboard_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "剪贴板", .Clipboard)
    x := r.max.x - px(l, Card_Pad_X)
    y := r.min.y + px(l, 9)
    aw := px(l, Clipboard_Action_W)
    pitch := px(l, Clipboard_Icon_Pitch)
    text_editable := l.state.clipboard_master && l.state.clipboard_text_editable
    image_editable := l.state.clipboard_master && l.state.clipboard_image_editable
    file_editable := l.state.clipboard_master && l.state.clipboard_file_editable
    file_r := rect(x - aw, y, aw, px(l, Card_Action_Size))
    if clipboard_control(l, "##clip-file", file_r, .File, "小文件自动落盘 ≤ 8 MB", file_editable, l.state.clipboard_auto_fetch) {
        l.emit({kind = .Clipboard_Toggle_Auto_Fetch, enabled = !l.state.clipboard_auto_fetch})
    }
    x -= pitch
    image_r := rect(x - aw, y, aw, px(l, Card_Action_Size))
    if clipboard_control(l, "##clip-image", image_r, .Picture, "图片同步", image_editable, l.state.clipboard_image) {
        l.emit({kind = .Clipboard_Image, enabled = !l.state.clipboard_image})
    }
    x -= pitch
    text_r := rect(x - aw, y, aw, px(l, Card_Action_Size))
    if clipboard_control(l, "##clip-text", text_r, .Text_Kind, "文本同步", text_editable, l.state.clipboard_text) {
        l.emit({kind = .Clipboard_Text, enabled = !l.state.clipboard_text})
    }

    d := im.GetWindowDrawList()
    body_y := r.min.y + px(l, 48)
    row_h := px(l, Clipboard_Row_H)
    count := min(len(l.state.clipboard_entries), Clipboard_Max_Rows)
    for i in 0..<count {
        entry := l.state.clipboard_entries[i]
        rr := rect(r.min.x + px(l, Card_Pad_X), body_y + f32(i) * row_h, r.max.x - r.min.x - px(l, Card_Pad_X * 2), row_h)
        if i < count - 1 {
            hline(d, rr.min.x, rr.max.x, rr.max.y, l.colors.line, sc(l, Hairline))
        }
        cx := rr.min.x + px(l, Clipboard_Row_Icon_X)
        kind_icon := Icon.Text_Kind if entry.kind == .Text else (Icon.Picture if entry.kind == .Image else Icon.File)
        draw_icon(l, d, {cx, center_y(rr)}, px(l, 15), l.colors.muted, kind_icon)
        tx := rr.min.x + px(l, 26)
        if entry.kind == .File {
            action_w := px(l, Clipboard_File_Button_W)
            time_w := px(l, 52)
            action_r := rect(rr.max.x - time_w - action_w - px(l, 8), center_y(rr) - px(l, Clipboard_File_Button_H * 0.5), action_w, px(l, Clipboard_File_Button_H))
            right := action_r.min.x - px(l, 8)
            name_r := Rect{{tx, rr.min.y}, {right, rr.max.y}}
            name := entry.name if entry.name != nil else "文件"
            name_w := measure(nil, Body_Font_Size, name).x
            centered_row_text(l, name_r, l.colors.text, name, Body_Font_Size)
            size_x := tx + name_w + px(l, 8)
            if size_x < right {
                centered_row_text(l, Rect{{size_x, rr.min.y}, {right, rr.max.y}}, l.colors.faint, entry.size, Small_Font_Size)
            }
            if entry.file_state != .Pending {
                st_lbl := clipboard_file_state_label(entry.file_state)
                st_w := measure(nil, Small_Font_Size, st_lbl).x
                st_x := size_x + measure(nil, Small_Font_Size, entry.size).x + px(l, 8)
                if st_x + st_w < right {
                    centered_row_text(l, Rect{{st_x, rr.min.y}, {right, rr.max.y}}, clipboard_file_state_color(l, entry.file_state), st_lbl, Small_Font_Size)
                }
            }
            control_id := clipboard_file_control_id(i, entry.id)
            has_offer := len(control_id) > 0
            if has_offer {
                control_id_c, _ := strings.clone_to_cstring(control_id, context.temp_allocator)
                im.PushID(control_id_c)
            }
            if clipboard_file_action(l, "##clip-file-pull", action_r, entry.file_state, file_editable, has_offer) {
                l.emit({kind = .Clipboard_Pull_File, file_id = entry.id, file_index = i})
            }
            if has_offer do im.PopID()
            time_r := Rect{{rr.max.x - time_w, rr.min.y}, rr.max}
            text_right(l, time_r, l.colors.faint, entry.age, Small_Font_Size)
            continue
        }
        meta_r := Rect{{tx, rr.min.y}, {rr.max.x - px(l, Clipboard_Time_W + Clipboard_Meta_Right_Inset), rr.max.y}}
        kind_text: cstring
        if entry.kind == .Text {
            kind_text = "文本"
        } else {
            kind_text = "图片"
        }
        centered_row_text(l, meta_r, l.colors.text, kind_text, Body_Font_Size)
        sx := tx + measure(nil, Body_Font_Size, kind_text).x + px(l, Clipboard_Meta_Gap)
        size_r := Rect{{sx, rr.min.y}, meta_r.max}
        centered_row_text(l, size_r, l.colors.muted, entry.size, Small_Font_Size)
        hx := sx + measure(nil, Small_Font_Size, entry.size).x + px(l, Clipboard_Meta_Gap)
        if entry.hash_prefix != nil {
            hash_r := Rect{{hx, rr.min.y}, meta_r.max}
            centered_row_text(l, hash_r, l.colors.faint, "#", Small_Font_Size, l.view.mono_font)
            px_pos := hx + measure(l.view.mono_font, Small_Font_Size, "#").x
            prefix_r := Rect{{px_pos, rr.min.y}, meta_r.max}
            centered_row_text(l, prefix_r, l.colors.faint, entry.hash_prefix, Small_Font_Size, l.view.mono_font)
        }
        arrow := Icon.Arrow_Left if entry.direction == .Received else Icon.Arrow_Right
        draw_icon(l, d, {rr.max.x - px(l, Clipboard_Time_W + Clipboard_Direction_Inset), center_y(rr)}, px(l, 15), l.colors.muted, arrow)
        time_r := Rect{{rr.max.x - px(l, Clipboard_Time_W), rr.min.y}, rr.max}
        text_right(l, time_r, l.colors.faint, entry.age, Small_Font_Size)
    }
}

policy_chip :: proc(l: Board_Layout, r: Rect, icon: Icon, text: cstring) {
    d := im.GetWindowDrawList()
    fill(d, r, l.colors.hover, sc(l, Policy_Chip_Radius))
    draw_icon(l, d, {r.min.x + px(l, Policy_Chip_Pad + Icon_Small_Size * 0.5), center_y(r)}, px(l, Icon_Small_Size), l.colors.text, icon)
    tr := Rect{{r.min.x + px(l, Policy_Chip_Text_X), r.min.y}, {r.max.x - px(l, 4), r.max.y}}
    centered_row_text(l, tr, l.colors.text, text, Body_Font_Size)
}

policy_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "环境策略", .Sliders)
    nr := rect(r.max.x - px(l, Card_Pad_X + Card_Action_Size), r.min.y + px(l, 9), px(l, Card_Action_Size), px(l, Card_Action_Size))
    if icon_button(l, "##new-rule", nr, .Plus, "新建规则", true, false) {
        if l.view.overlay != nil {
            open_overlay(l.view.overlay, .Policies)
            l.view.overlay.policy_synced = false
        }
        l.emit({kind = .Open_Settings_Policy_New})
    }
    d := im.GetWindowDrawList()
    y := r.min.y + px(l, 48)
    row_h := px(l, Policy_Row_H)
    for row, idx in l.state.policies {
        if idx >= Policy_Max_Rows do break
        rr := rect(r.min.x + px(l, Card_Pad_X), y + f32(idx) * (row_h + px(l, 4)), r.max.x - r.min.x - px(l, Card_Pad_X * 2), row_h)
        right_w := px(l, Toggle_W + Policy_Right_Inset)
        avail := rr.max.x - rr.min.x - right_w
        chip_cap := max((avail - px(l, Policy_Arrow_W)) * 0.5, px(l, Policy_Chip_H))
        trigger_w := measure(nil, Body_Font_Size, row.trigger).x + px(l, Policy_Chip_Width_Extra)
        action_w := measure(nil, Body_Font_Size, row.action).x + px(l, Policy_Chip_Width_Extra)
        c1_w := min(trigger_w, chip_cap)
        c2_w := min(action_w, chip_cap)
        c1 := rect(rr.min.x, center_y(rr) - px(l, Policy_Chip_H * 0.5), c1_w, px(l, Policy_Chip_H))
        policy_chip(l, c1, row.trigger_icon, row.trigger)
        draw_icon(l, d, {c1.max.x + px(l, Policy_Arrow_W * 0.5), center_y(rr)}, px(l, Icon_Small_Size), l.colors.faint, .Arrow_Right)
        c2 := rect(c1.max.x + px(l, Policy_Arrow_W), c1.min.y, c2_w, px(l, Policy_Chip_H))
        policy_chip(l, c2, row.action_icon, row.action)
        if row.display_sleep {
            draw_icon(l, d, {c2.max.x + px(l, 15), center_y(rr)}, px(l, 15), l.colors.warn, .Unlock)
        }
        can_toggle := row.can_enable || row.enabled
        tip: cstring
        if row.display_sleep && !row.can_enable {
            tip = "熄屏不锁屏；请先在 Mac 本机确认并开启 allow_remote_display_sleep"
        } else if !row.can_enable {
            tip = "当前规则信息不足"
        } else {
            tip = "启用规则"
        }
        tr := rect(rr.max.x - px(l, Toggle_W), center_y(rr) - px(l, Toggle_H * 0.5), px(l, Toggle_W), px(l, Toggle_H))
        im.PushIDInt(700 + i32(idx))
        if toggle_button(l, "##policy-toggle", tr, can_toggle, row.enabled, tip) {
            l.emit({kind = .Set_Policy, enabled = !row.enabled, rule_id = row.id})
        }
        im.PopID()
    }
}

event_category_label :: proc(c: Event_Category) -> cstring {
    #partial switch c {
    case .Channel: return "信道"
    case .Display: return "显示器"
    case .Clipboard: return "剪贴板"
    case .Policy: return "策略"
    case .Host: return "主机"
    case .Warning: return "告警"
    }
    return "告警"
}

event_category_color :: proc(l: Board_Layout, c: Event_Category) -> u32 {
    #partial switch c {
    case .Channel: return l.colors.accent
    case .Warning, .Host: return l.colors.warn
    case: return l.colors.ok
    }
}

events_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "事件", .Terminal)
    nr := rect(r.max.x - px(l, Card_Pad_X + Card_Action_Size), r.min.y + px(l, 9), px(l, Card_Action_Size), px(l, Card_Action_Size))
    _ = icon_button(l, "##open-diagnostics", nr, .External, "暂未开放", false, false)
    y := r.min.y + px(l, 48)
    for ev, idx in l.state.events {
        if idx >= Events_Max_Rows do break
        rr := rect(r.min.x + px(l, Card_Pad_X), y + f32(idx) * px(l, Event_Row_H), r.max.x - r.min.x - px(l, Card_Pad_X * 2), px(l, Event_Row_H))
        time_r := Rect{{rr.min.x, rr.min.y}, {rr.min.x + px(l, Event_Time_W), rr.max.y}}
        centered_row_text(l, time_r, l.colors.faint, ev.time, Small_Font_Size, l.view.mono_font)
        cat_r := Rect{{time_r.max.x, rr.min.y}, {time_r.max.x + px(l, Event_Category_W), rr.max.y}}
        centered_row_text(l, cat_r, event_category_color(l, ev.category), event_category_label(ev.category), Small_Font_Size, l.view.mono_font)
        sum_r := Rect{{cat_r.max.x + px(l, Event_Summary_Gap), rr.min.y}, rr.max}
        centered_row_text(l, sum_r, l.colors.mono, ev.summary, Small_Font_Size, l.view.mono_font)
    }
}
