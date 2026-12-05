// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

onboard_buffer_text :: proc(buf: ^u8) -> string { return string(cstring(buf)) }

onboard_button :: proc(l: Board_Layout, id: cstring, r: Rect, label: cstring, icon: Icon, primary, enabled: bool, tip: cstring = nil, show_icon := true, icon_right := false) -> bool {
    d := im.GetWindowDrawList()
    st := press(l, id, r, tip, enabled)
    bg := l.colors.accent if primary && enabled else (l.colors.hover if (st.hovered && enabled) else l.colors.card)
    fg := l.colors.on_accent if primary && enabled else (l.colors.text if enabled else l.colors.faint)
    rad := sc(l, Overlay_Field_Radius)
    fill(d, r, bg, rad)
    if !primary do stroke(d, r, l.colors.line, rad, sc(l, Hairline))
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, rad, sc(l, Focus_Stroke))
    tw := measure(nil, Body_Font_Size, label).x if label != nil else 0
    iw := px(l, Icon_Small_Size)
    if label == nil {
        draw_icon(l, d, {center_x(r), center_y(r)}, iw, fg, icon)
        return st.pressed
    }
    if !show_icon {
        text_center(l, r, fg, label, Body_Font_Size)
        return st.pressed
    }
    gap := px(l, Onboard_Button_Icon_Gap)
    total := tw + iw + gap
    x := center_x(r) - total * 0.5
    if icon_right {
        text_mid(l, r, x, fg, label, Body_Font_Size)
        draw_icon(l, d, {x + tw + gap + iw * 0.5, center_y(r)}, iw, fg, icon)
    } else {
        draw_icon(l, d, {x + iw * 0.5, center_y(r)}, iw, fg, icon)
        text_mid(l, r, x + iw + gap, fg, label, Body_Font_Size)
    }
    return st.pressed
}

onboard_input :: proc(l: Board_Layout, id: cstring, r: Rect, buf: ^u8, cap: int, hint: cstring, focus: ^bool, right_pad: f32 = Onboard_Input_Pad_X, border: u32 = 0, font: ^im.Font = nil, size: f32 = Body_Font_Size) -> bool {
    bcol := border if border != 0 else l.colors.line
    submit, _ := styled_input(
        l, id, r, buf, cap, hint, bcol, px(l, Onboard_Input_Pad_X), px(l, right_pad),
        focus, {.EnterReturnsTrue}, font, size,
    )
    return submit
}

onboard_left :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> Rect {
    d := im.GetWindowDrawList(); sw := px(l, Overlay_Side_W)
    side := Rect{r.min, {r.min.x + sw, r.max.y}}
    fill(d, side, l.colors.dialog_side, sc(l, Card_Radius), {.RoundCornersTopLeft, .RoundCornersBottomLeft})
    vline(d, side.max.x, side.min.y, side.max.y, l.colors.line, sc(l, Hairline))
    names := [3]cstring{"SSH 引导", "端点", "局域网发现"}
    icons := [3]Icon{.Terminal, .Network, .Wifi}
    ssh_busy := l.state.onboarding.ssh.phase == .Running || l.state.onboarding.ssh.phase == .Needs_Confirmation
    x := side.min.x + px(l, Overlay_Side_Pad); w := sw - px(l, Overlay_Side_Pad * 2); y := side.min.y + px(l, Onboard_Tab_Top)
    for i in 0..<3 {
        rr := rect(x, y + f32(i) * px(l, Onboard_Tab_H + Overlay_Tab_Gap), w, px(l, Onboard_Tab_H))
        selected := (i == 0 && o.page == .Ssh) || (i == 1 && o.page == .Endpoints) || (i == 2 && o.page == .Discover)
        enabled := i == 0 || (i == 1 && l.state.onboarding.has_spki && !ssh_busy) || i == 2
        im.PushIDInt(i32(930 + i))
        st := press(l, "##onboard-tab", rr, nil, enabled)
        im.PopID()
        if selected || (st.hovered && enabled) do fill(d, rr, l.colors.hover, sc(l, Overlay_Field_Radius))
        if show_focus_ring(st) do stroke(d, rr, l.colors.accent, sc(l, Overlay_Field_Radius), sc(l, Button_Focus_Stroke))
        col := l.colors.text if selected else (l.colors.text if enabled else l.colors.faint)
        draw_icon(l, d, {rr.min.x + px(l, Settings_Tab_Icon_X), center_y(rr)}, px(l, Icon_Normal_Size), col, icons[i])
        text_mid(l, rr, rr.min.x + px(l, Settings_Tab_Text_X), col, names[i], Body_Font_Size, l.view.strong_font if selected else nil)
        if st.pressed && !selected {
            if i == 0 {
                open_overlay(o, .Ssh)
                l.emit({kind = .Bootstrap_Open})
            } else if i == 1 {
                open_overlay(o, .Endpoints)
            } else if i == 2 {
                open_overlay(o, .Discover)
            }
        }
        if i == 0 && l.state.onboarding.ssh.phase == .Complete do draw_icon(l, d, {rr.max.x - px(l, Settings_Tab_Icon_X), center_y(rr)}, px(l, Icon_Small_Size), l.colors.ok, .Check)
        if i == 2 {
            label := l.state.discover.unbound_label if l.state.discover.unbound_label != nil else "0"
            bw := max(px(l, 20), measure(l.view.strong_font, Small_Font_Size, label).x + px(l, 10))
            br := rect(rr.max.x - px(l, 10) - bw, center_y(rr) - px(l, 9), bw, px(l, 18))
            fill(d, br, l.colors.accent, sc(l, 9))
            text_center(l, br, l.colors.on_accent, label, Small_Font_Size, l.view.strong_font)
        }
    }
    return Rect{{side.max.x, r.min.y}, r.max}
}

onboarding_close :: proc(l: Board_Layout, o: ^Overlay_View) {
    if o.page == .Discover do discover_close_pair(o)
    if o.page == .Ssh && (l.state.onboarding.ssh.phase == .Running || l.state.onboarding.ssh.phase == .Needs_Confirmation) {
        l.emit({kind = .Bootstrap_Cancel})
    }
    o.page = .None
    im.CloseCurrentPopup()
}

onboard_close :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    cr := rect(r.max.x - px(l, Overlay_Close_Right + Overlay_Close_W), r.min.y + px(l, Overlay_Close_Top), px(l, Overlay_Close_W), px(l, Overlay_Close_W))
    im.SetCursorScreenPos(cr.min)
    if im.BeginChild("##onboard-close-layer", {cr.max.x - cr.min.x, cr.max.y - cr.min.y}, {}, {.NoBackground, .NoScrollbar, .NoScrollWithMouse}) {
        st := press(l, "##onboard-close", cr, "关闭", true)
        if st.hovered do fill(im.GetWindowDrawList(), cr, l.colors.hover, sc(l, 6))
        if st.pressed do onboarding_close(l, o)
        draw_icon(l, im.GetWindowDrawList(), {center_x(cr), center_y(cr)}, px(l, Icon_Small_Size), l.colors.text, .Close)
    }
    im.EndChild()
}

onboard_footer :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    if o.page == .Ssh {
        br := rect(r.max.x - px(l, Onboard_Right_Pad + Onboard_Cancel_W), center_y(r) - px(l, Onboard_Button_H * 0.5), px(l, Onboard_Cancel_W), px(l, Onboard_Button_H))
        if onboard_button(l, "##ssh-cancel", br, "取消", .Close, false, true, nil, false) do onboarding_close(l, o)
    } else {
        sr := rect(r.max.x - px(l, Onboard_Right_Pad + Onboard_Save_W), center_y(r) - px(l, Onboard_Button_H * 0.5), px(l, Onboard_Save_W), px(l, Onboard_Button_H))
        tr := rect(r.min.x + px(l, Onboard_Right_Pad), sr.min.y, px(l, Onboard_Test_W), px(l, Onboard_Button_H))
        editable := l.state.onboarding.endpoint_editable
        save_tip: cstring
        if editable {
            save_tip = l.state.onboarding.endpoint_save_tip
        } else {
            save_tip = "暂不可保存"
        }
        if onboard_button(l, "##endpoint-save", sr, "保存", .Check, true, editable, save_tip, false) do l.emit({kind = .Endpoints_Save})
        test_enabled := l.state.onboarding.endpoint_available && !l.state.onboarding.endpoint_checking && (!o.endpoint_open || valid_endpoint_addr(endpoint_address_text(o)))
        if onboard_button(l, "##endpoint-test", tr, "测试端点", .Sync, false, test_enabled) {
            if o.endpoint_open {
                l.emit({kind = .Endpoints_Test, text = cstring(&o.endpoint_address[0]), via_id = endpoint_choice_id(l.state.onboarding.via_choices, o.via_choice), bind_ip = endpoint_choice_id(l.state.onboarding.bind_choices, o.bind_choice)})
            } else {
                l.emit({kind = .Endpoints_Test})
            }
        }
    }
}


draw_ssh_content :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> f32 {
    d := im.GetWindowDrawList(); x := r.min.x + px(l, Onboard_Right_Pad); w := r.max.x - r.min.x - px(l, Onboard_Right_Pad * 2); y := r.min.y + px(l, Onboard_Top)
    busy := l.state.onboarding.ssh.phase == .Needs_Confirmation || l.state.onboarding.ssh.phase == .Running
    text_at(l, {x, y}, l.colors.text, "添加主机", Title_Font_Size, l.view.strong_font)
    y += px(l, Onboard_Title_H + Onboard_Gap)

    install_w := measure(nil, Body_Font_Size, "安装 ws-daemon").x
    pair_w := measure(nil, Body_Font_Size, "配对 Sunshine").x
    check_w := install_w + pair_w + px(l, 16 * 2 + 8 * 2 + 22)
    wide := w >= px(l, Onboard_Field_Min + Onboard_Field_Gap_X) + check_w
    fw := w - check_w - px(l, Onboard_Field_Gap_X) if wide else w
    fr := rect(x, y, fw, px(l, Onboard_Field_H))
    prefix_w := measure(l.view.mono_font, Body_Font_Size, "ssh://").x
    flags := im.InputTextFlags{.EnterReturnsTrue, .ReadOnly} if busy else im.InputTextFlags{.EnterReturnsTrue}
    submit, _ := styled_input(
        l, "##ssh-target", fr, &o.ssh_target[0], len(o.ssh_target),
        "user@host:port 或别名", l.colors.line, px(l, 12) + prefix_w, px(l, 12),
        &o.focus_target, flags, l.view.mono_font, Body_Font_Size,
    )
    text_mid(l, fr, fr.min.x + px(l, 12), l.colors.faint, "ssh://", Body_Font_Size, l.view.mono_font)

    cy := y
    if !wide {
        y += px(l, Onboard_Field_H + Onboard_Field_Gap_Y)
        cy = y
    }
    cx := fr.max.x + px(l, Onboard_Field_Gap_X) if wide else x
    cb_y := cy + px(l, (Onboard_Field_H - 20) * 0.5)
    _, w1 := styled_checkbox(l, "##cb-install", {cx, cb_y}, "安装 ws-daemon", &o.install_daemon, !busy)
    cx += w1 + px(l, 20)
    if cx + pair_w + px(l, 24) > x + w { cx = x; cy += px(l, Onboard_Field_H); cb_y = cy + px(l, (Onboard_Field_H - 20) * 0.5) }
    _, _ = styled_checkbox(l, "##cb-sunshine", {cx, cb_y}, "配对 Sunshine", &o.pair_sunshine, !busy)
    if submit && len(onboard_buffer_text(&o.ssh_target[0])) > 0 && !busy {
        l.emit({kind = .Bootstrap_Start, text = cstring(&o.ssh_target[0]), install_daemon = o.install_daemon, pair_sunshine = o.pair_sunshine})
    }
    y = max(y + px(l, Onboard_Field_H), cy + px(l, Onboard_Field_H)) + px(l, Onboard_Gap)

    labels := [8]cstring{"解析", "主机密钥", "探测", "安装", "注册服务", "信任交换", "端点", "自检"}
    step := l.state.onboarding.ssh.step; pitch := w / f32(len(labels)); cy0 := y + px(l, Onboard_Step_D * 0.5)
    first := x + pitch * 0.5; last := x + (f32(len(labels)) - 0.5) * pitch
    hline(d, first, last, cy0, l.colors.line, sc(l, Onboard_Step_Track_Stroke))
    if step > 0 {
        done_end := x + (f32(min(step, len(labels) - 1)) + 0.5) * pitch
        hline(d, first, done_end, cy0, l.colors.ok, sc(l, Onboard_Step_Track_Stroke))
    }
    for i in 0..<len(labels) {
        cx0 := snap(x + (f32(i) + 0.5) * pitch)
        complete := i < step; active := i == step && l.state.onboarding.ssh.phase != .Complete
        if complete {
            im.DrawList_AddCircleFilled(d, {cx0, cy0}, sc(l, Onboard_Step_D * 0.5), l.colors.ok, 0)
            draw_icon(l, d, {cx0, cy0}, px(l, 12), l.colors.white, .Check)
        } else {
            im.DrawList_AddCircleFilled(d, {cx0, cy0}, sc(l, Onboard_Step_D * 0.5), l.colors.dialog, 0)
            im.DrawList_AddCircle(d, {cx0, cy0}, sc(l, Onboard_Step_D * 0.5), l.colors.accent if active else l.colors.track, 0, sc(l, Onboard_Step_Stroke))
            if active do im.DrawList_AddCircleFilled(d, {cx0, cy0}, sc(l, Onboard_Step_D * 0.22), l.colors.accent, 0)
        }
        cell := rect(x + f32(i) * pitch, y + px(l, Onboard_Step_D + Onboard_Step_Gap), pitch, px(l, Onboard_Label_H))
        col := l.colors.text if complete else (l.colors.accent if active else l.colors.faint)
        text_center(l, cell, col, labels[i], Small_Font_Size, l.view.strong_font if active else nil)
    }
    y += px(l, Onboard_Step_Block_H)
    if l.state.onboarding.ssh.phase == .Needs_Confirmation {
        inner_w := w - px(l, Onboard_Confirm_Pad_X * 2)
        side_by_side := inner_w >= px(l, Onboard_Confirm_Field_Min * 2 + Onboard_Confirm_Cols_Gap)
        confirm_h := px(l, Onboard_Confirm_H) + (px(l, Onboard_Confirm_Field_H + Onboard_Confirm_Gap) if !side_by_side else 0)
        cr := rect(x, y, w, confirm_h); fill(d, cr, l.colors.card, sc(l, Card_Radius)); stroke(d, cr, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
        tx := cr.min.x + px(l, Onboard_Confirm_Pad_X); ty := cr.min.y + px(l, Onboard_Confirm_Pad_Y)
        head_r := rect(tx, ty, cr.max.x - px(l, Onboard_Confirm_Pad_X) - tx, px(l, Onboard_Confirm_Title_Row_H))
        draw_icon(l, d, {tx + px(l, 8), center_y(head_r)}, px(l, Icon_Normal_Size), l.colors.warn, .Shield_Alert)
        title_x := tx + px(l, Icon_Normal_Size + 8)
        text_mid(l, head_r, title_x, l.colors.text, l.state.onboarding.ssh.title, Body_Font_Size, l.view.strong_font)
        text_right(l, head_r, l.colors.muted, l.state.onboarding.ssh.key_type, Small_Font_Size, l.view.mono_font)
        fy := ty + px(l, 40)
        left_w := (inner_w - px(l, Onboard_Confirm_Cols_Gap)) * 0.46 if side_by_side else inner_w
        right_w := inner_w - px(l, Onboard_Confirm_Cols_Gap) - left_w if side_by_side else inner_w
        for i in 0..<2 {
            rowy := fy if side_by_side else fy + f32(i) * px(l, Onboard_Confirm_Field_H + Onboard_Confirm_Gap)
            rowx := tx if !side_by_side || i == 0 else tx + left_w + px(l, Onboard_Confirm_Cols_Gap)
            colw := left_w if i == 0 else right_w
            fr2 := rect(rowx, rowy, colw, px(l, Onboard_Confirm_Field_H))
            if i == 0 {
                fill(d, fr2, l.colors.card, sc(l, 8))
                stroke(d, fr2, l.colors.line, sc(l, 8), sc(l, Hairline))
                draw_icon(l, d, {fr2.min.x + px(l, 16), center_y(fr2)}, px(l, 15), l.colors.muted, .Laptop)
                txt := l.state.onboarding.ssh.fingerprint
                if txt != nil {
                    text_mid(l, Rect{{fr2.min.x + px(l, 32), fr2.min.y}, {fr2.max.x - px(l, 10), fr2.max.y}}, fr2.min.x + px(l, 32), l.colors.mono, txt, Small_Font_Size, l.view.mono_font)
                }
            } else {
                // Dark terminal capsule matching AddHost.png (#1f2328)
                fill(d, fr2, l.colors.terminal_bg, sc(l, 8))
                draw_icon(l, d, {fr2.min.x + px(l, 16), center_y(fr2)}, px(l, 15), l.colors.terminal_text, .Host_Stack)
                command := l.state.onboarding.ssh.key_command
                has_copy := command != nil
                right_pad := px(l, 36) if has_copy else px(l, 10)
                if command != nil {
                    text_mid(l, Rect{{fr2.min.x + px(l, 32), fr2.min.y}, {fr2.max.x - right_pad, fr2.max.y}}, fr2.min.x + px(l, 32), l.colors.terminal_text, command, 11.5, l.view.mono_font)
                }
                if has_copy {
                    cr2 := rect(fr2.max.x - px(l, 34), center_y(fr2) - px(l, 14), px(l, 28), px(l, 28))
                    cst := press(l, "##copy-key-command", cr2, "复制检查指令", true)
                    if cst.hovered do fill(d, cr2, l.colors.terminal_btn, sc(l, 6))
                    draw_icon(l, d, {center_x(cr2), center_y(cr2)}, px(l, 14), l.colors.terminal_text, .Copy)
                    if cst.pressed do l.emit({kind = .Copy_Instructions, text = command})
                }
            }
        }
        ay := fy + px(l, Onboard_Confirm_Field_H + 14) if side_by_side else fy + px(l, Onboard_Confirm_Field_H * 2 + Onboard_Confirm_Gap + 14)
        ar := rect(tx, ay, px(l, 112), px(l, Onboard_Confirm_Action_H))
        if onboard_button(l, "##ssh-confirm", ar, "一致，继续", .Check, true, true) do l.emit({kind = .Bootstrap_Confirm})
        rr := rect(ar.max.x + px(l, Onboard_Button_Gap), ay, px(l, 88), px(l, Onboard_Confirm_Action_H))
        rst := press(l, "##ssh-reject", rr, nil, true)
        fill(d, rr, l.colors.hover if rst.hovered else l.colors.card, sc(l, Overlay_Field_Radius))
        stroke(d, rr, l.colors.line, sc(l, Overlay_Field_Radius), sc(l, Hairline))
        if show_focus_ring(rst) do stroke(d, rr, l.colors.err, sc(l, Overlay_Field_Radius), sc(l, Focus_Stroke))
        rej_tw := measure(nil, Body_Font_Size, "不一致").x
        rej_tot := px(l, 13 + 6) + rej_tw
        rej_x := center_x(rr) - rej_tot * 0.5
        draw_icon(l, d, {rej_x + px(l, 6.5), center_y(rr)}, px(l, 13), l.colors.err, .Close)
        text_mid(l, rr, rej_x + px(l, 19), l.colors.err, "不一致", Body_Font_Size)
        if rst.pressed do l.emit({kind = .Bootstrap_Reject})
        y += confirm_h + px(l, Onboard_Gap)
    }
    bottom := r.max.y - px(l, Onboard_Logs_Bottom_Inset)
    lh := max(px(l, Onboard_Logs_Min), bottom - y); lr := rect(x, y, w, lh)
    terminal_bg := l.colors.card if l.view.appearance == .Light else l.colors.preview_base
    terminal_fg := l.colors.muted if l.view.appearance == .Light else l.colors.terminal_text
    fill(d, lr, terminal_bg, sc(l, 8)); stroke(d, lr, l.colors.line, sc(l, 8), sc(l, Hairline))
    yy := lr.min.y + px(l, 12)
    for line in l.state.onboarding.ssh.safe_lines {
        if yy + px(l, Onboard_Logs_Line_H) > lr.max.y do break
        text_clip(l, lr, {lr.min.x + px(l, Onboard_Logs_Pad_X), yy}, terminal_fg, line, Small_Font_Size, l.view.mono_font)
        yy += px(l, Onboard_Logs_Line_H)
    }
    return lr.max.y
}

draw_onboarding :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    right := onboard_left(l,o,r)
    content_bottom := right.max.y-sc(l,Onboard_Bottom+Onboard_Footer_H)
    content := Rect{right.min,{right.max.x,content_bottom}}
    im.SetCursorScreenPos(content.min)
    if im.BeginChild("##onboard-content",{content.max.x-content.min.x,content.max.y-content.min.y},{},{.NoBackground}) {
        origin := im.GetCursorScreenPos()
        cw := content.max.x-content.min.x; ch := content.max.y-content.min.y
        scroll_rect := Rect{origin,{origin.x+cw,origin.y+ch}}
        bottom := origin.y+sc(l,Onboard_Content_Min_H)
        if o.page == .Ssh {
            bottom = draw_ssh_content(l,o,scroll_rect)
        } else {
            bottom = draw_endpoint_content(l,o,scroll_rect)
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({cw,max(sc(l,Onboard_Content_Min_H),bottom-origin.y)})
    }
    im.EndChild()
    onboard_footer(l,o,Rect{{right.min.x,content_bottom},{right.max.x,right.max.y-sc(l,Onboard_Bottom)}})
    onboard_close(l,o,r)
}
