// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

Settings_Category :: struct { name: cstring, icon: Icon, enabled: bool }
settings_categories := [?]Settings_Category{
    {"通用", .Adjustments, false}, {"外观", .Theme, false}, {"主机", .Host_Stack, false},
    {"信道", .Bolt, false}, {"显示器", .Monitor, false}, {"剪贴板", .Clipboard, true},
    {"串流", .Play, false}, {"环境策略", .Shield, true}, {"快捷键", .Keyboard, false}, {"诊断", .Terminal, false},
}

settings_nav_height :: proc(l: Board_Layout) -> f32 {
    return sc(l, Overlay_Side_Pad*2+Settings_Search_H+Settings_Search_Gap+Overlay_Tab_H*10+Overlay_Tab_Gap*9)
}

settings_content_height :: proc(l: Board_Layout) -> f32 {
    return sc(l, Settings_Top+Settings_Title_H+Settings_Gap+Settings_Intro_H+Settings_After_Intro+Settings_Row_H*5+Settings_Host_Title_Gap+Settings_Host_Title_H+Settings_Host_Row_Gap+Settings_Row_H*2+Settings_Bottom_Pad)
}

settings_badge_icon :: proc(l: Board_Layout, cx, cy: f32, on: bool, icon: Icon) {
    br := rect(cx-sc(l, Settings_Badge_W*0.5), cy-sc(l, Settings_Badge_W*0.5), sc(l, Settings_Badge_W), sc(l, Settings_Badge_W))
    fill(im.GetWindowDrawList(), br, l.colors.accent_soft if on else l.colors.card, sc(l, Settings_Badge_Radius))
    if !on do stroke(im.GetWindowDrawList(), br, l.colors.line, sc(l, Settings_Badge_Radius), sc(l, Hairline))
    draw_icon(l, im.GetWindowDrawList(), {center_x(br),center_y(br)}, sc(l, Settings_Badge_Icon_Size), l.colors.accent if on else l.colors.faint, icon)
}

settings_row_base :: proc(l: Board_Layout, r: Rect, icon: Icon, label: cstring, enabled := true) {
    draw_icon(l, im.GetWindowDrawList(), {r.min.x + px(l, Settings_Row_Icon_Center_X), center_y(r)}, px(l, Icon_Normal_Size), l.colors.muted if enabled else l.colors.faint, icon)
    text_mid(l, r, r.min.x + px(l, Settings_Row_Label_X), l.colors.text if enabled else l.colors.faint, label, Body_Font_Size)
}

draw_settings_nav :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> Rect {
    d := im.GetWindowDrawList()
    sw := px(l, Overlay_Side_W)
    side := Rect{r.min, {r.min.x + sw, r.max.y}}
    fill(d, side, l.colors.dialog_side, sc(l, Card_Radius), {.RoundCornersTopLeft, .RoundCornersBottomLeft})
    vline(d, side.max.x, side.min.y, side.max.y, l.colors.line, sc(l, Hairline))

    im.SetCursorScreenPos(side.min)
    if im.BeginChild("##settings-nav", {sw, side.max.y - side.min.y}, {}, {.NoBackground}) {
        nd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        x := origin.x + px(l, Overlay_Side_Pad)
        y := origin.y + px(l, Overlay_Side_Pad)
        sr := rect(x, y, sw - px(l, Overlay_Side_Pad * 2), px(l, Settings_Search_H))
        _, _ = styled_input(
            l, "##settings-filter", sr, &o.settings_filter[0], len(o.settings_filter),
            "搜索…", l.colors.line, px(l, 32), px(l, 10),
            nil, {}, nil, Body_Font_Size,
        )
        draw_icon(l, nd, {sr.min.x + px(l, 16), center_y(sr)}, px(l, Icon_Small_Size), l.colors.faint, .Search)
        query := buf_string(&o.settings_filter)
        yy := sr.max.y + px(l, Settings_Search_Gap)
        for cat, idx in settings_categories {
            if !filter_matches(query, string(cat.name)) do continue
            rr := rect(x, yy, sr.max.x - x, px(l, Overlay_Tab_H))
            active := (cat.name == "剪贴板" && o.page == .Settings) || (cat.name == "环境策略" && o.page == .Policies)
            im.PushIDInt(900 + i32(idx))
            st := press(l, "##settings-tab", rr, nil if cat.enabled else "暂未开放", cat.enabled)
            im.PopID()
            if active || (st.hovered && cat.enabled) do fill(nd, rr, l.colors.hover, sc(l, Overlay_Field_Radius))
            if show_focus_ring(st) do stroke(nd, rr, l.colors.accent, sc(l, Overlay_Field_Radius), sc(l, Button_Focus_Stroke))
            col := l.colors.text if cat.enabled else l.colors.faint
            draw_icon(l, nd, {rr.min.x + px(l, Settings_Tab_Icon_X), center_y(rr)}, px(l, Icon_Normal_Size), col, cat.icon)
            text_mid(l, rr, rr.min.x + px(l, Settings_Tab_Text_X), col, cat.name, Body_Font_Size, l.view.strong_font if active else nil)
            if st.pressed {
                if cat.name == "剪贴板" {
                    open_overlay(o, .Settings)
                } else if cat.name == "环境策略" {
                    open_overlay(o, .Policies)
                    o.policy_synced = false
                }
            }
            yy += px(l, Overlay_Tab_H + Overlay_Tab_Gap)
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({sw, settings_nav_height(l)})
    }
    im.EndChild()
    return Rect{{side.max.x, r.min.y}, r.max}
}

draw_settings_close :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    crx := rect(r.max.x - px(l, Overlay_Close_Right + Overlay_Close_W), r.min.y + px(l, Overlay_Close_Top), px(l, Overlay_Close_W), px(l, Overlay_Close_W))
    im.SetCursorScreenPos(crx.min)
    if im.BeginChild("##settings-close-layer", {crx.max.x - crx.min.x, crx.max.y - crx.min.y}, {}, {.NoBackground, .NoScrollbar, .NoScrollWithMouse}) {
        st := press(l, "##settings-close", crx, "关闭", true)
        if st.hovered do fill(im.GetWindowDrawList(), crx, l.colors.hover, sc(l, 6))
        if st.pressed {
            o.page = .None
            im.CloseCurrentPopup()
        }
        draw_icon(l, im.GetWindowDrawList(), {center_x(crx), center_y(crx)}, px(l, Icon_Small_Size), l.colors.text, .Close)
    }
    im.EndChild()
}

draw_file_transfer_choice :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect, enabled: bool) {
    options := [2]cstring{"按需拉取", "≤ 8 MB 自动落盘"}
    choice := 1 if l.state.clipboard_settings_auto_fetch else 0
    if styled_dropdown(l, "##file-transfer", r, options[:], &choice, &o.settings_file_combo_open, enabled, false, .File, 0, Body_Font_Size) {
        l.emit({kind = .Clipboard_Toggle_Auto_Fetch, enabled = choice == 1, clipboard_settings = true})
    }
}

draw_clipboard_settings :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    o.settings_file_combo_open = false
    right := draw_settings_nav(l, o, r)

    im.SetCursorScreenPos({right.min.x, r.min.y})
    content_w := right.max.x - right.min.x
    if im.BeginChild("##settings-content", {content_w, r.max.y - r.min.y}, {}, {.NoBackground}) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        rx := origin.x + px(l, Settings_Right_Pad)
        ry := origin.y + px(l, Settings_Top)
        rw := content_w - px(l, Settings_Right_Pad * 2)
        text_at(l, {rx, ry}, l.colors.text, "剪贴板", Title_Font_Size, l.view.strong_font)
        y0 := ry + px(l, Settings_Title_H + Settings_Gap)
        intro := rect(rx, y0, rw, px(l, Settings_Intro_H))
        fill(cd, intro, l.colors.card, sc(l, Card_Radius))
        stroke(cd, intro, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
        iw := px(l, Settings_Intro_Icon_W)
        lx := intro.min.x + px(l, Settings_Intro_Pad)
        lbox := rect(lx, center_y(intro) - iw * 0.5, iw, iw)
        fill(cd, lbox, l.colors.hover, sc(l, Settings_Intro_Well_Radius))
        draw_icon(l, cd, {center_x(lbox), center_y(lbox)}, px(l, Settings_Intro_Icon_Size), l.colors.text, .Laptop)
        ax0 := lbox.max.x + px(l, Settings_Intro_Gap)
        draw_icon(l, cd, {ax0 + px(l, Settings_Intro_Arrow_W * 0.5), center_y(intro)}, px(l, Settings_Intro_Arrow_W), l.colors.accent, .Sync_Arrows)
        mbox := rect(ax0 + px(l, Settings_Intro_Arrow_Gap), lbox.min.y, iw, iw)
        fill(cd, mbox, l.colors.accent_soft, sc(l, Settings_Intro_Well_Radius))
        draw_host_glyph(l, cd, {center_x(mbox), center_y(mbox)}, px(l, Settings_Intro_Icon_Size), l.colors.accent, .Mac)
        label_x := mbox.max.x + px(l, 14)
        text_mid(l, intro, label_x, l.colors.text, "本机", Body_Font_Size)
        arrow_x := label_x + measure(nil, Body_Font_Size, "本机").x + px(l, 6)
        draw_icon(l, cd, {arrow_x + px(l, 7), center_y(intro)}, px(l, 13), l.colors.muted, .Sync_Arrows)
        peer_x := arrow_x + px(l, 20)
        tr_left := intro.max.x - px(l, Settings_Intro_Pad + Toggle_W + Settings_Intro_Toggle_Gap)
        if l.state.clipboard_peer != nil {
            text_mid(l, Rect{{peer_x, intro.min.y}, {tr_left, intro.max.y}}, peer_x, l.colors.text, l.state.clipboard_peer, Body_Font_Size)
        }
        tr := rect(intro.max.x - px(l, Settings_Intro_Pad + Toggle_W), center_y(intro) - px(l, Toggle_H * 0.5), px(l, Toggle_W), px(l, Toggle_H))
        im.PushIDInt(810)
        if toggle_button(l, "##master", tr, l.state.clipboard_settings_editable, l.state.clipboard_settings_master, "启用剪贴板同步") do l.emit({kind = .Clipboard_Master, enabled = !l.state.clipboard_settings_master, clipboard_settings = true})
        im.PopID()

        yy := intro.max.y + px(l, Settings_After_Intro)
        rows := [5]cstring{"文本", "图片", "文件", "敏感条目", "落地文件来源标记"}
        icons := [5]Icon{.Text_Kind, .Picture, .File, .Eye_Off, .Flag}
        for i in 0..<5 {
            rr := rect(rx, yy, rw, px(l, Settings_Row_H))
            settings_row_base(l, rr, icons[i], rows[i], i < 3)
            if i < 4 do hline(cd, rx, rx + rw, rr.max.y, l.colors.line, sc(l, Hairline))
            if i == 0 || i == 1 {
                val := l.state.clipboard_settings_text if i == 0 else l.state.clipboard_settings_image
                kind := Intent_Kind.Clipboard_Text if i == 0 else Intent_Kind.Clipboard_Image
                cr := rect(rr.max.x - px(l, Settings_Control_Right + Toggle_W), center_y(rr) - px(l, Toggle_H * 0.5), px(l, Toggle_W), px(l, Toggle_H))
                im.PushIDInt(820 + i32(i))
                kind_editable := l.state.clipboard_settings_text_editable if i == 0 else l.state.clipboard_settings_image_editable
                if toggle_button(l, "##kind", cr, kind_editable, val, "同步") do l.emit({kind = kind, enabled = !val, clipboard_settings = true})
                im.PopID()
            } else if i == 2 {
                fr := rect(rr.max.x - px(l, Settings_Control_Right + Settings_Choice_W), center_y(rr) - px(l, Settings_File_H * 0.5), px(l, Settings_Choice_W), px(l, Settings_File_H))
                draw_file_transfer_choice(l, o, fr, l.state.clipboard_settings_file_editable)
            } else {
                draw_icon(l, cd, {rr.max.x - px(l, Settings_Lock_Right), center_y(rr)}, px(l, Icon_Small_Size), l.colors.faint, .Lock)
            }
            yy += px(l, Settings_Row_H)
        }

        yy += px(l, Settings_Host_Title_Gap)
        text_at(l, {rx, yy}, l.colors.text, "主机", Body_Font_Size, l.view.strong_font)
        yy += px(l, Settings_Host_Title_H + Settings_Host_Row_Gap)
        group := rect(rx, yy, rw, px(l, Settings_Row_H * 2))
        fill(cd, group, l.colors.card, sc(l, Card_Radius))
        stroke(cd, group, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
        for h, idx in l.state.clipboard_hosts {
            if idx >= 2 do break
            im.PushIDInt(i32(860 + idx))
            hr := rect(rx, yy + f32(idx) * px(l, Settings_Row_H), rw, px(l, Settings_Row_H))
            if idx == 0 do hline(cd, rx, rx + rw, hr.max.y, l.colors.line, sc(l, Hairline))
            hid := Host_Id.Mac if idx == 0 else Host_Id.Arch
            draw_host_glyph(l, cd, {hr.min.x + px(l, Settings_Host_Glyph_X), center_y(hr)}, px(l, Icon_Normal_Size), l.colors.text if h.supported else l.colors.faint, hid)
            name_right := hr.max.x - px(l, Settings_Permission_Right + 18) if h.supported else hr.max.x - px(l, 72)
            text_mid(l, Rect{{hr.min.x + px(l, Settings_Host_Text_X), hr.min.y}, {name_right, hr.max.y}}, hr.min.x + px(l, Settings_Host_Text_X), l.colors.text if h.supported else l.colors.faint, h.name, Body_Font_Size, l.view.strong_font if h.supported else nil)
            if h.supported {
                pic := Icon.Warning if h.permission != .Granted else Icon.Check
                pc := l.colors.warn if h.permission != .Granted else l.colors.ok
                pcx := hr.max.x - px(l, Settings_Permission_Right)
                prr := rect(pcx - px(l, Settings_Badge_W * 0.5), center_y(hr) - px(l, Settings_Badge_W * 0.5), px(l, Settings_Badge_W), px(l, Settings_Badge_W))
                _ = press(l, "##permission", prr, "macOS 粘贴授权未知" if h.permission == .Unknown else ("macOS 粘贴授权被拒绝" if h.permission == .Denied else "macOS 粘贴授权已允许"), false)
                draw_icon(l, cd, {pcx, center_y(hr)}, px(l, 15), pc, pic)
                settings_badge_icon(l, hr.max.x - px(l, Settings_Badge_Text_Right), center_y(hr), h.text, .Text_Kind)
                settings_badge_icon(l, hr.max.x - px(l, Settings_Badge_Image_Right), center_y(hr), h.image, .Picture)
                settings_badge_icon(l, hr.max.x - px(l, Settings_Badge_File_Right), center_y(hr), h.file, .File)
                acx := hr.max.x - px(l, Settings_Host_Adjust_Right) + px(l, Settings_Host_Adjust_W * 0.5)
                ar := rect(acx - px(l, Settings_Host_Adjust_W * 0.5), center_y(hr) - px(l, Settings_Host_Adjust_W * 0.5), px(l, Settings_Host_Adjust_W), px(l, Settings_Host_Adjust_W))
                _ = press(l, "##host-adjust", ar, "暂未开放", false)
                draw_icon(l, cd, {acx, center_y(hr)}, px(l, Icon_Small_Size), l.colors.faint, .Chevron_Right)
            } else {
                text_right(l, Rect{{hr.min.x, hr.min.y}, {hr.max.x - px(l, 16), hr.max.y}}, l.colors.faint, "不支持", Small_Font_Size)
            }
            im.PopID()
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({content_w, settings_content_height(l)})
    }
    im.EndChild()
    draw_settings_close(l, o, r)
}
