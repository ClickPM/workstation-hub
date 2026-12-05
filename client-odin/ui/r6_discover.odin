// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:fmt"
import "core:strings"
import "core:time"
import im "wsui_deps:imgui"

R6_Pair_Code_Alphabet :: "23456789ABCDEFGHJKMNPQRSTUVWXYZ"
R6_Pair_Code_Len :: 8

discover_start_countdown :: proc(o: ^Overlay_View) {
    if o == nil do return
    o.discover_countdown_started_ms = i64(time.to_unix_nanoseconds(time.now())/1_000_000)
}

discover_countdown_seconds :: proc(o: ^Overlay_View) -> int {
    if o == nil || o.discover_countdown_started_ms == 0 do return 0
    now_ms := i64(time.to_unix_nanoseconds(time.now())/1_000_000)
    elapsed := now_ms-o.discover_countdown_started_ms
    if elapsed < 0 do return R6_Pair_Ttl
    return max(0,R6_Pair_Ttl-int(elapsed/1000))
}

discover_clear_pair_code :: proc(o: ^Overlay_View) {
    if o == nil do return
    o.discover_pair_code = {}
}

discover_close_pair :: proc(o: ^Overlay_View) {
    if o == nil do return
    o.discover_pair_open = false
    o.discover_pair_spki_prefix = {}
    o.discover_pair_code = {}
    o.discover_pair_alias = {}
    o.discover_countdown_started_ms = 0
}

discover_select_pair_device :: proc(o: ^Overlay_View, index: int, spki_prefix: string) {
    if o == nil || len(spki_prefix) != 16 do return
    selected := max(index,0)
    changed := o.discover_selected != selected || !o.discover_pair_open || string(cstring(&o.discover_pair_spki_prefix[0])) != spki_prefix
    if changed {
        o.discover_pair_code = {}
        o.discover_pair_alias = {}
        discover_start_countdown(o)
    }
    copy_buffer(o.discover_pair_spki_prefix[:], spki_prefix)
    o.discover_selected = selected
    o.discover_pair_open = true
}

discover_refresh_pair_target :: proc(o: ^Overlay_View, devices: []Discover_Device_View) -> int {
    if o == nil || !o.discover_pair_open do return -1
    target := string(cstring(&o.discover_pair_spki_prefix[0]))
    if len(target) != 16 {
        discover_close_pair(o)
        return -1
    }
    selected := -1
    for device, i in devices {
        if string(device.spki_prefix) != target do continue
        if selected >= 0 || device.bound {
            discover_close_pair(o)
            return -1
        }
        selected = i
    }
    if selected < 0 {
        discover_close_pair(o)
        return -1
    }
    o.discover_selected = selected
    return selected
}

discover_pair_intent :: proc(o: ^Overlay_View, devices: []Discover_Device_View, text, alias: cstring) -> (Intent, bool) {
    if o == nil do return {}, false
    selected := discover_refresh_pair_target(o, devices)
    if selected < 0 do return {}, false
    return Intent{
        kind = .Discover_Pair_Cpace,
        discover_index = selected,
        discover_spki_prefix = cstring(&o.discover_pair_spki_prefix[0]),
        text = text,
        discover_alias = alias,
    }, true
}

valid_pair_code :: proc(code: string) -> bool {
    count := 0
    for i in 0..<len(code) {
        symbol := code[i]
        if symbol == '-' do continue
        if symbol >= 'a' && symbol <= 'z' do symbol -= 32
        if strings.index_byte(R6_Pair_Code_Alphabet,symbol) < 0 do return false
        count += 1
        if count > R6_Pair_Code_Len do return false
    }
    return count == R6_Pair_Code_Len
}

r6_temp_int :: proc(v: int) -> cstring {
    text := fmt.tprintf("%d",v)
    out,err := strings.clone_to_cstring(text,context.temp_allocator)
    return out if err == nil else "?"
}

r6_dashed_rect :: proc(d: ^im.DrawList, r: Rect, c: u32, scale: f32, thick: f32 = Hairline, rad: f32 = 0) {
    dash := sc(Board_Layout{scale = scale}, R6_Dash)
    gap := sc(Board_Layout{scale = scale}, R6_Dash_Gap)
    th := max(1, sc(Board_Layout{scale = scale}, thick))
    draw_rounded_dashed_rect(d, r, c, rad, dash, gap, th)
}

r6_input :: proc(l: Board_Layout, id: cstring, r: Rect, buf: ^u8, cap: int, hint: cstring, border: u32, right_pad: f32 = R6_Field_Pad_X, focus: ^bool = nil, left_pad: f32 = R6_Input_Text_X, font: ^im.Font = nil, size: f32 = Body_Font_Size) -> bool {
    changed, _ := styled_input(
        l, id, r, buf, cap, hint, border, px(l, left_pad), right_pad,
        focus, {}, font, size, 0, true, R6_Field_Radius,
    )
    return changed
}

discover_attempt_color :: proc(l: Board_Layout, remaining: int) -> u32 {
    if remaining >= 3 do return l.colors.ok
    if remaining == 2 do return l.colors.accent
    if remaining == 1 do return l.colors.warn
    return l.colors.err
}

discover_address_pill :: proc(l: Board_Layout, d: ^im.DrawList, x, y, max_w: f32, address: Discover_Address_View) -> f32 {
    label := address.address
    plus_w := px(l, 12) if address.is_new else f32(0)
    iw := px(l, 13 + R6_Tiny_Gap)
    tw := measure(l.view.mono_font, Small_Font_Size, label).x
    w := min(tw + px(l, R6_Address_Pad_X * 2) + iw + plus_w, max_w)
    r := rect(x, y, w, px(l, R6_Address_H))
    rad := (r.max.y - r.min.y) * 0.5
    if address.is_new {
        fill(d, r, l.colors.accent_soft, rad)
        r6_dashed_rect(d, r, l.colors.accent, l.scale, Hairline, rad)
    } else {
        fill(d, r, l.colors.card, rad)
        stroke(d, r, l.colors.line, rad, sc(l, Hairline))
    }
    col := l.colors.accent if address.is_new else l.colors.mono
    icon_col := l.colors.accent if (address.is_new || address.link == .Thunderbolt) else l.colors.muted
    cx := r.min.x + px(l, R6_Address_Pad_X)
    if address.is_new {
        text_mid(l, r, cx, l.colors.accent, "+", Small_Font_Size, l.view.mono_font)
        cx += plus_w
    }
    draw_icon(l, d, {cx + px(l, 6.5), center_y(r)}, px(l, 13), icon_col, link_icon(address.link))
    tx := cx + iw
    text_mid(l, Rect{{tx, r.min.y}, {r.max.x - px(l, R6_Address_Pad_X), r.max.y}}, tx, col, label, Small_Font_Size, l.view.mono_font)
    return w
}

discover_address_pills :: proc(l: Board_Layout, d: ^im.DrawList, x, y, w: f32, addresses: []Discover_Address_View) -> f32 {
    xx := x
    yy := y
    pitch := px(l, R6_Address_H + R6_Tiny_Gap)
    for address in addresses {
        plus_w := px(l, 12) if address.is_new else f32(0)
        iw := px(l, 13 + R6_Tiny_Gap)
        pw := measure(l.view.mono_font, Small_Font_Size, address.address).x + px(l, R6_Address_Pad_X * 2) + iw + plus_w
        if xx > x && xx + pw > x + w {
            xx = x
            yy += pitch
        }
        used := discover_address_pill(l, d, xx, yy, max(px(l, 4), x + w - xx), address)
        xx += used + px(l, R6_Address_Gap)
    }
    return yy + pitch
}

discover_device_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, device: Discover_Device_View, index: int, total: int) -> f32 {
    narrow := w < px(l, R6_Row_Narrow_Threshold)
    row_h := px(l, R6_Device_Row_Narrow_H if narrow else 72)
    r := rect(x, y, w, row_h)
    selected := !device.bound
    is_first := index == 0
    is_last := index == total - 1
    row_flags: im.DrawFlags = {}
    if is_first do row_flags += {.RoundCornersTopLeft, .RoundCornersTopRight}
    if is_last do row_flags += {.RoundCornersBottomLeft, .RoundCornersBottomRight}
    if selected {
        fill(d, r, l.colors.accent_soft, sc(l, Card_Radius) if row_flags != {} else 0, row_flags)
        bar_flags: im.DrawFlags = {}
        if is_first do bar_flags += {.RoundCornersTopLeft}
        if is_last do bar_flags += {.RoundCornersBottomLeft}
        im.DrawList_PushClipRect(d, r.min, r.max, true)
        fill(d, rect(r.min.x, r.min.y, px(l, R6_Accent_Bar_W), row_h), l.colors.accent, sc(l, Card_Radius) if bar_flags != {} else 0, bar_flags)
        im.DrawList_PopClipRect(d)
    }
    if !is_last do hline(d, x, x + w, r.max.y, l.colors.line, sc(l, Hairline))

    icon_box := rect(r.min.x + px(l, R6_Device_Pad_Left), center_y(r) - px(l, R6_Device_Icon_Box * 0.5), px(l, R6_Device_Icon_Box), px(l, R6_Device_Icon_Box))
    fill(d, icon_box, l.colors.card if selected else l.colors.hover, sc(l, 8))
    if device.bound {
        draw_host_glyph(l, d, {center_x(icon_box), center_y(icon_box)}, px(l, 18), l.colors.text, .Mac)
    } else {
        stroke(d, icon_box, l.colors.line, sc(l, 8), sc(l, Hairline))
        draw_icon(l, d, {center_x(icon_box), center_y(icon_box)}, px(l, 18), l.colors.text, .Monitor_Dashed)
    }

    action_label := cstring("配对") if !device.bound else "合并到端点"
    action_w := measure(nil, Body_Font_Size, action_label).x + px(l, R6_Button_Pad_X * 2 + 18)
    info_x := icon_box.max.x + px(l, R6_Device_Gap)
    info_w := w - px(l, R6_Device_Pad_Left + R6_Device_Icon_Box + R6_Device_Gap + R6_Device_Pad_Right)
    if !narrow do info_w -= action_w + px(l, R6_Device_Gap)
    title_r := rect(info_x, r.min.y + px(l, 12), info_w, px(l, 22))
    tx := info_x
    if device.bound && device.name != nil {
        text_mid(l, Rect{{tx, title_r.min.y}, {info_x + info_w, title_r.max.y}}, tx, l.colors.text, device.name, Body_Font_Size, l.view.strong_font)
        tx += measure(l.view.strong_font, Body_Font_Size, device.name).x + px(l, R6_Small_Gap)
    }
    text_mid(l, Rect{{tx, title_r.min.y}, {info_x + info_w, title_r.max.y}}, tx, l.colors.faint, "spki", Small_Font_Size, l.view.mono_font)
    tx += measure(l.view.mono_font, Small_Font_Size, "spki").x + px(l, 6)
    text_mid(l, Rect{{tx, title_r.min.y}, {info_x + info_w, title_r.max.y}}, tx, l.colors.mono if !device.bound else l.colors.faint, device.spki, Small_Font_Size, l.view.strong_font if !device.bound else l.view.mono_font)
    tx += measure(l.view.strong_font if !device.bound else l.view.mono_font, Small_Font_Size, device.spki).x + px(l, R6_Small_Gap)

    badge_label := cstring("已绑定") if device.bound else "未绑定"
    badge_w := measure(nil, Small_Font_Size, badge_label).x + px(l, R6_Badge_Pad_X * 2) + (px(l, 12 + 4) if device.bound else 0)
    badge := rect(tx, center_y(title_r) - px(l, 10), badge_w, px(l, 20))
    fill(d, badge, l.colors.ok_soft if device.bound else l.colors.hover, sc(l, Settings_Badge_Radius))
    bx := badge.min.x + px(l, R6_Badge_Pad_X)
    if device.bound {
        draw_icon(l, d, {bx + px(l, 6), center_y(badge)}, px(l, 12), l.colors.ok, .Check)
        bx += px(l, 16)
    }
    text_mid(l, badge, bx, l.colors.ok if device.bound else l.colors.muted, badge_label, Small_Font_Size)

    address_y := title_r.max.y + px(l, 6)
    discover_address_pills(l, d, info_x, address_y, info_w, device.addresses)
    action_y := center_y(r) - px(l, R6_Button_H * 0.5) if !narrow else r.max.y - px(l, R6_Button_H + R6_Tiny_Gap)
    action_x := r.max.x - px(l, R6_Device_Pad_Right) - action_w if !narrow else info_x
    action := rect(action_x, action_y, action_w, px(l, R6_Button_H))
    im.PushIDInt(i32(10000 + index))
    if device.bound {
        merge_tip := l.state.discover.merge_message if l.state.discover.merge_message_error else nil
        if onboard_button(l, "##discover-merge", action, action_label, .Merge_Arrow, false, true, merge_tip) {
            l.emit({kind = .Discover_Merge_Endpoints, discover_index = index})
        }
    } else {
        pair_open := o.discover_pair_open && o.discover_selected == index
        if onboard_button(l, "##discover-pair", action, action_label, .Chevron_Up if pair_open else .Chevron_Down, true, true, nil, true, true) {
            if pair_open {
                discover_close_pair(o)
            } else {
                discover_select_pair_device(o, index, string(device.spki_prefix))
            }
        }
    }
    im.PopID()
    return row_h
}

discover_attempts :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, remaining: int) {
    label := fmt.tprintf("%d/3", remaining)
    label_c, err := strings.clone_to_cstring(label, context.temp_allocator)
    if err != nil do return
    dots_w := px(l, R6_Attempt_Dot * 3 + R6_Attempt_Gap * 2)
    text_w := measure(l.view.mono_font, Small_Font_Size, label_c).x
    w := dots_w + text_w + px(l, R6_Attempt_Pad_X * 2 + R6_Tiny_Gap)
    pill := rect(r.max.x - w, center_y(r) - px(l, R6_Status_H * 0.5), w, px(l, R6_Status_H))
    stroke(d, pill, l.colors.line, sc(l, R6_Status_H * 0.5), sc(l, Hairline))
    col := discover_attempt_color(l, remaining)
    xx := pill.min.x + px(l, R6_Attempt_Pad_X)
    for i in 0..<3 {
        cc := im.Vec2{xx + px(l, R6_Attempt_Dot * 0.5), center_y(pill)}
        if i < remaining {
            im.DrawList_AddCircleFilled(d, cc, sc(l, R6_Attempt_Dot * 0.5), col, 0)
        } else {
            im.DrawList_AddCircle(d, cc, sc(l, R6_Attempt_Dot * 0.5), l.colors.track, 0, sc(l, Hairline))
        }
        xx += px(l, R6_Attempt_Dot + R6_Attempt_Gap)
    }
    text_mid(l, pill, xx + px(l, 2), l.colors.muted, label_c, Small_Font_Size, l.view.mono_font)
}

discover_countdown :: proc(l: Board_Layout, d: ^im.DrawList, center: im.Vec2, seconds: int) {
    radius := sc(l, R6_Countdown_D * 0.5)
    im.DrawList_AddCircle(d, center, radius, l.colors.track, 0, sc(l, R6_Countdown_Stroke))
    ratio := clamp(f32(seconds) / f32(R6_Pair_Ttl), 0, 1)
    if ratio > 0 {
        im.DrawList_PathArcTo(d, center, radius, -R6_Full_Circle * R6_Quarter, -R6_Full_Circle * R6_Quarter + R6_Full_Circle * ratio, 0)
        im.DrawList_PathStroke(d, l.colors.accent, sc(l, R6_Countdown_Stroke), {})
    }
    label := r6_temp_int(seconds)
    box := rect(center.x - radius, center.y - radius, radius * 2, radius * 2)
    text_center(l, box, l.colors.text, label, 10, l.view.mono_font)
}

discover_pair_card :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, device: Discover_Device_View) -> f32 {
    narrow := w < px(l, R6_Pair_Fields_Narrow_Threshold)
    card_h := px(l, 250 if narrow else 184)
    if l.state.discover.pair_message != nil do card_h += px(l, R6_Field_H_Large + R6_Tiny_Gap)
    card := rect(x, y, w, card_h)
    fill(d, card, l.colors.card, sc(l, Card_Radius))
    im.DrawList_PushClipRect(d, card.min, card.max, true)
    fill(d, rect(card.min.x, card.min.y, px(l, R6_Accent_Bar_W), card_h), l.colors.accent, sc(l, Card_Radius), {.RoundCornersTopLeft, .RoundCornersBottomLeft})
    im.DrawList_PopClipRect(d)
    stroke(d, card, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
    px_x := card.min.x + px(l, R6_Pair_Pad_X)
    py := card.min.y + px(l, R6_Pair_Pad_Y)
    head_r := rect(px_x, py, w - px(l, R6_Pair_Pad_X * 2), px(l, 28))
    draw_icon(l, d, {px_x + px(l, 8), center_y(head_r)}, px(l, Icon_Normal_Size), l.colors.accent, .Key)
    title := fmt.tprintf("与 %s 建立 CPace 信任", string(device.spki))
    title_c, err := strings.clone_to_cstring(title, context.temp_allocator)
    if err == nil {
        title_right := card.max.x - px(l, R6_Pair_Pad_X + R6_Attempts_W)
        text_mid(l, Rect{{px_x + px(l, 24), head_r.min.y}, {title_right, head_r.max.y}}, px_x + px(l, 24), l.colors.text, title_c, Body_Font_Size, l.view.strong_font)
    }
    discover_attempts(l, d, head_r, l.state.discover.pair_attempts_remaining)

    step1_y := head_r.max.y + px(l, 12)
    step_cc := im.Vec2{px_x + px(l, R6_Step_D * 0.5), step1_y + px(l, R6_Terminal_H * 0.5)}
    im.DrawList_AddCircleFilled(d, step_cc, sc(l, R6_Step_D * 0.5), l.colors.hover, 0)
    text_center(l, rect(step_cc.x - sc(l, R6_Step_D * 0.5), step_cc.y - sc(l, R6_Step_D * 0.5), sc(l, R6_Step_D), sc(l, R6_Step_D)), l.colors.muted, "1", Small_Font_Size, l.view.strong_font)
    terminal := rect(px_x + px(l, R6_Step_D + R6_Step_Gap), step1_y, w - px(l, R6_Pair_Pad_X * 2 + R6_Step_D + R6_Step_Gap), px(l, R6_Terminal_H))
    fill(d, terminal, l.colors.terminal_bg, sc(l, 8))
    draw_icon(l, d, {terminal.min.x + px(l, 18), center_y(terminal)}, px(l, 15), l.colors.terminal_text, .Monitor)
    command := cstring("$ ws pair open --ttl 120")
    text_mid(l, Rect{{terminal.min.x + px(l, 36), terminal.min.y}, {terminal.max.x - px(l, 42), terminal.max.y}}, terminal.min.x + px(l, 36), l.colors.terminal_text, command, Small_Font_Size, l.view.mono_font)
    copy_r := rect(terminal.max.x - px(l, 36), center_y(terminal) - px(l, 14), px(l, 28), px(l, 28))
    cst := press(l, "##copy-pair-command", copy_r, "复制命令", true)
    if cst.hovered do fill(d, copy_r, l.colors.terminal_btn, sc(l, 6))
    draw_icon(l, d, {center_x(copy_r), center_y(copy_r)}, px(l, 14), l.colors.terminal_text, .Copy)
    if cst.pressed {
        discover_start_countdown(o)
        l.emit({kind = .Discover_Copy_Pair_Command, text = "ws pair open --ttl 120"})
    }

    step2_y := step1_y + px(l, R6_Terminal_H + 14)
    step2_cc := im.Vec2{px_x + px(l, R6_Step_D * 0.5), step2_y + px(l, R6_Field_H_Large * 0.5)}
    im.DrawList_AddCircleFilled(d, step2_cc, sc(l, R6_Step_D * 0.5), l.colors.accent, 0)
    text_center(l, rect(step2_cc.x - sc(l, R6_Step_D * 0.5), step2_cc.y - sc(l, R6_Step_D * 0.5), sc(l, R6_Step_D), sc(l, R6_Step_D)), l.colors.on_accent, "2", Small_Font_Size, l.view.strong_font)
    fields_x := px_x + px(l, R6_Step_D + R6_Step_Gap)
    fields_w := w - px(l, R6_Pair_Pad_X * 2 + R6_Step_D + R6_Step_Gap)
    code_valid := valid_pair_code(string(cstring(&o.discover_pair_code[0])))
    code_border := l.colors.ok if code_valid else l.colors.line
    code_r := rect(fields_x, step2_y, fields_w if narrow else max(px(l, R6_Pair_Code_Min), fields_w - px(l, R6_Alias_W + R6_Confirm_W + 64 + R6_Small_Gap * 3)), px(l, R6_Field_H_Large))
    if r6_input(l, "##pair-code", code_r, &o.discover_pair_code[0], len(o.discover_pair_code), "XXXX-XXXX", code_border, px(l, R6_Input_Right_Pad), nil, 14, l.view.mono_font, 15) {
        o.discover_pair_code[9] = 0
        discover_start_countdown(o)
    }
    if code_valid do draw_icon(l, d, {code_r.max.x - px(l, R6_Code_Check_Right), center_y(code_r)}, px(l, 15), l.colors.ok, .Check)
    seconds := discover_countdown_seconds(o)
    if seconds == 0 && l.state.discover.pair_seconds_remaining > 0 do seconds = l.state.discover.pair_seconds_remaining
    discover_countdown(l, d, {code_r.max.x - px(l, R6_Countdown_Right), center_y(code_r)}, seconds)

    alias_x := code_r.max.x + px(l, R6_Small_Gap) if !narrow else fields_x
    alias_y := code_r.min.y if !narrow else code_r.max.y + px(l, R6_Small_Gap)
    alias_w := px(l, R6_Alias_W) if !narrow else fields_w
    alias_r := rect(alias_x, alias_y, alias_w, px(l, R6_Field_H_Large))
    if r6_input(l, "##pair-alias", alias_r, &o.discover_pair_alias[0], len(o.discover_pair_alias), "备注名", l.colors.line, px(l, 10), nil, 32) {
        discover_start_countdown(o)
    }
    draw_icon(l, d, {alias_r.min.x + px(l, 16), center_y(alias_r)}, px(l, 13), l.colors.faint, .Pencil)

    confirm_x := alias_r.max.x + px(l, R6_Small_Gap) if !narrow else fields_x
    confirm_y := alias_r.min.y if !narrow else alias_r.max.y + px(l, R6_Small_Gap)
    confirm_r := rect(confirm_x, confirm_y, px(l, R6_Confirm_W), px(l, R6_Field_H_Large))
    can_confirm := code_valid && l.state.discover.pair_attempts_remaining > 0 && !l.state.discover.pairing
    if onboard_button(l, "##pair-confirm", confirm_r, "确认配对", .Shield_Check, true, can_confirm, "请输入有效的 8 位 base32 配对码") {
        if intent, ok := discover_pair_intent(o, l.state.discover.devices, cstring(&o.discover_pair_code[0]), cstring(&o.discover_pair_alias[0])); ok {
            l.emit(intent)
            o.discover_pair_code = {}
        }
    }
    cancel_x := confirm_r.max.x + px(l, R6_Small_Gap)
    cancel_r := rect(cancel_x, confirm_y, px(l, 64), px(l, R6_Field_H_Large))
    if onboard_button(l, "##pair-cancel", cancel_r, "取消", .Close, false, true, nil, false) {
        discover_close_pair(o)
    }

    if l.state.discover.pair_message != nil {
        msg := rect(px_x, card.max.y - px(l, R6_Field_H_Large + R6_Pair_Pad_Y), w - px(l, R6_Pair_Pad_X * 2), px(l, R6_Field_H_Large))
        fill(d, msg, l.colors.err_soft if l.state.discover.pair_message_error else l.colors.ok_soft, sc(l, R6_Field_Radius))
        col := l.colors.err if l.state.discover.pair_message_error else l.colors.ok
        draw_icon(l, d, {msg.min.x + px(l, R6_Field_Pad_X + 7), center_y(msg)}, px(l, Icon_Small_Size), col, .Warning if l.state.discover.pair_message_error else .Check)
        text_mid(l, msg, msg.min.x + px(l, R6_Field_Pad_X + Icon_Small_Size + R6_Tiny_Gap), col, l.state.discover.pair_message, Small_Font_Size)
    }
    return card_h
}

discover_footer :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, r: Rect) {
    cy := center_y(r)
    x := r.min.x + px(l, Onboard_Right_Pad)
    icons := [3]Icon{.Bolt, .Network, .Wifi}
    enabled := [3]bool{l.state.discover.thunderbolt, l.state.discover.ethernet, l.state.discover.wifi}
    pill_w := px(l, R6_Interface_Pad_X * 2 + Icon_Small_Size * 3 + R6_Interface_Icon_Gap * 2)
    pill := rect(x, cy - px(l, R6_Interface_H * 0.5), pill_w, px(l, R6_Interface_H))
    fill(d, pill, l.colors.hover, sc(l, R6_Interface_H * 0.5))
    for i in 0..<3 {
        cc := im.Vec2{pill.min.x + px(l, R6_Interface_Pad_X + Icon_Small_Size * 0.5) + f32(i) * px(l, Icon_Small_Size + R6_Interface_Icon_Gap), cy}
        col := l.colors.accent if enabled[i] && i == 0 else (l.colors.text if enabled[i] else l.colors.faint)
        ic := Icon.Wifi_Off if (i == 2 && !enabled[i]) else icons[i]
        draw_icon(l, d, cc, px(l, Icon_Small_Size), col, ic)
    }
    text_mid(l, r, pill.max.x + px(l, 10), l.colors.muted, "仅显示允许接口上的广播", Small_Font_Size)
    close_r := rect(r.max.x - px(l, Onboard_Right_Pad + 64), cy - px(l, R6_Button_H * 0.5), px(l, 64), px(l, R6_Button_H))
    if onboard_button(l, "##discover-close", close_r, "关闭", .Close, false, true, nil, false) {
        onboarding_close(l, o)
    }
}

draw_discover :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    d := im.GetWindowDrawList()
    right := onboard_left(l, o, r)
    footer := Rect{{right.min.x, right.max.y - px(l, Onboard_Bottom + R6_Footer_H)}, {right.max.x, right.max.y - px(l, Onboard_Bottom)}}
    content := Rect{right.min, {right.max.x, footer.min.y}}
    im.SetCursorScreenPos(content.min)
    if im.BeginChild("##discover-content", {content.max.x - content.min.x, content.max.y - content.min.y}, {}, {.NoBackground}) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        x := origin.x + px(l, Onboard_Right_Pad)
        y := origin.y + px(l, Onboard_Top)
        w := content.max.x - content.min.x - px(l, Onboard_Right_Pad * 2)
        narrow := w < px(l, R6_Narrow_Threshold)
        _ = discover_refresh_pair_target(o, l.state.discover.devices)
        head_r := rect(x, y, w, px(l, 32))
        text_mid(l, head_r, x, l.colors.text, "局域网发现", Title_Font_Size, l.view.strong_font)
        scan_r := rect(x + w - px(l, R6_Icon_Button_Size), center_y(head_r) - px(l, R6_Icon_Button_Size * 0.5), px(l, R6_Icon_Button_Size), px(l, R6_Icon_Button_Size))
        if icon_button(l, "##discover-scan", scan_r, .Sync, "重新扫描", !l.state.discover.scanning, false, true) do l.emit({kind = .Discover_Scan})
        status_x := x if narrow else x + measure(l.view.strong_font, Title_Font_Size, "局域网发现").x + px(l, 14)
        status_y := head_r.max.y + px(l, 6) if narrow else center_y(head_r) - px(l, R6_Status_H * 0.5)
        status_w := measure(l.view.mono_font, Small_Font_Size, l.state.discover.service).x + px(l, R6_Status_Pad_X * 2 + 16)
        status := rect(status_x, status_y, status_w, px(l, R6_Status_H))
        fill(cd, status, l.colors.ok_soft, sc(l, R6_Status_H * 0.5))
        im.DrawList_AddCircleFilled(cd, {status.min.x + px(l, R6_Status_Pad_X + 4), center_y(status)}, sc(l, 4), l.colors.ok, 0)
        text_mid(l, status, status.min.x + px(l, R6_Status_Pad_X + 14), l.colors.ok, l.state.discover.service, Small_Font_Size, l.view.mono_font)
        y = max(head_r.max.y, status.max.y) + px(l, R6_Gap)

        // Single unified card containing all discovered devices (matching AddHostDiscover.png)
        if len(l.state.discover.devices) > 0 {
            list_y := y
            row_h_est := px(l, R6_Device_Row_Narrow_H if w < px(l, R6_Row_Narrow_Threshold) else 72)
            list_r := rect(x, list_y, w, row_h_est * f32(len(l.state.discover.devices)))
            fill(cd, list_r, l.colors.card, sc(l, Card_Radius))
            yy := list_y
            for device, index in l.state.discover.devices {
                yy += discover_device_row(l, o, cd, x, yy, w, device, index, len(l.state.discover.devices))
            }
            stroke(cd, Rect{list_r.min, {list_r.max.x, yy}}, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
            y = yy + px(l, R6_Card_Gap)
        }
        if o.discover_pair_open {
            if selected := discover_refresh_pair_target(o, l.state.discover.devices); selected >= 0 {
                y += discover_pair_card(l, o, cd, x, y, w, l.state.discover.devices[selected]) + px(l, R6_Card_Gap)
            }
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({content.max.x - content.min.x, max(px(l, Onboard_Content_Min_H), y - origin.y)})
    }
    im.EndChild()
    discover_footer(l, o, d, footer)
    onboard_close(l, o, r)
}
