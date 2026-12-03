// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

Board_Layout :: struct {
    scale: f32,
    colors: Palette,
    state: Ui_State,
    view: Board_View,
    emit: Emit_Intent,
}

board_nav_ready: bool
board_nav_host: int
board_nav_last: Nav

Rect :: struct {
    min: im.Vec2,
    max: im.Vec2,
}

Button_State :: struct {
    pressed: bool,
    hovered: bool,
    focused: bool,
}

sc :: proc(l: Board_Layout, v: f32) -> f32 {
    return v * l.scale
}

rect :: proc(x, y, w, h: f32) -> Rect {
    return {{x, y}, {x + w, y + h}}
}

center_x :: proc(r: Rect) -> f32 {
    return (r.min.x + r.max.x) * 0.5
}

center_y :: proc(r: Rect) -> f32 {
    return (r.min.y + r.max.y) * 0.5
}

fill :: proc(d: ^im.DrawList, r: Rect, c: u32, rad: f32 = Square_Radius) {
    im.DrawList_AddRectFilled(d, r.min, r.max, c, rad)
}

stroke :: proc(d: ^im.DrawList, r: Rect, c: u32, rad: f32 = Square_Radius, thick: f32 = Hairline) {
    im.DrawList_AddRect(d, r.min, r.max, c, rad, thick)
}

hline :: proc(d: ^im.DrawList, x0, x1, y: f32, c: u32, thick: f32 = Hairline) {
    im.DrawList_AddLineH(d, x0, x1, y, c, thick)
}

alpha :: proc(c: u32, a: u32) -> u32 {
    return (c & 0x00ffffff) | (a << 24)
}

measure :: proc(font: ^im.Font, size: f32, text: cstring) -> im.Vec2 {
    im.PushFontFloat(font, size)
    v := im.CalcTextSize(text)
    im.PopFont()
    return v
}

text_clip :: proc(l: Board_Layout, r: Rect, p: im.Vec2, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    d := im.GetWindowDrawList()
    im.DrawList_PushClipRect(d, r.min, r.max, true)
    im.PushFontFloat(font, size)
    im.DrawList_AddText(d, p, c, text)
    im.PopFont()
    im.DrawList_PopClipRect(d)
}

text_at :: proc(l: Board_Layout, p: im.Vec2, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    im.PushFontFloat(font, size)
    im.DrawList_AddText(im.GetWindowDrawList(), p, c, text)
    im.PopFont()
}

text_right :: proc(l: Board_Layout, r: Rect, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    m := measure(font, size, text)
    text_clip(l, r, {r.max.x - m.x, center_y(r) - m.y * 0.5}, c, text, size, font)
}

press :: proc(l: Board_Layout, id: cstring, r: Rect, tip: cstring = nil, enabled: bool = true) -> Button_State {
    if !enabled {
        if tip == nil do return {}
        im.BeginDisabled()
        im.SetCursorScreenPos(r.min)
        _ = im.InvisibleButton(id, {r.max.x - r.min.x, r.max.y - r.min.y}, {.EnableNav})
        hovered := im.IsItemHovered({.AllowWhenDisabled})
        if hovered do im.SetTooltip("%s", tip)
        im.EndDisabled()
        return {}
    }
    im.SetCursorScreenPos(r.min)
    pressed := im.InvisibleButton(id, {r.max.x - r.min.x, r.max.y - r.min.y}, {.EnableNav})
    out := Button_State{pressed, im.IsItemHovered(), im.IsItemFocused()}
    if (out.hovered || out.focused) && tip != nil do im.SetTooltip("%s", tip)
    return out
}

navname :: proc(n: Nav) -> cstring {
    switch n {
    case .Overview: return "概览"
    case .Display: return "显示器"
    case .Stream: return "串流"
    case .Clipboard: return "剪贴板"
    case .Checklist: return "现场清单"
    }
    return ""
}

navicon :: proc(n: Nav) -> Icon {
    switch n {
    case .Overview: return .Grid
    case .Display: return .Monitor
    case .Stream: return .Play
    case .Clipboard: return .Clipboard
    case .Checklist: return .Checklist
    }
    return .Grid
}

nav_enabled :: proc(h: Host_View, n: Nav) -> bool {
    #partial switch h.id {
    case .Local: return n == .Display
    case .Mac: return n == .Overview || n == .Display || n == .Stream
    case .Arch: return n == .Overview || n == .Display || n == .Stream
    }
    return false
}

selected_host :: proc(s: Ui_State) -> Host_View {
    if len(s.hosts) == 0 do return {}
    idx := clamp(s.selected_index, 0, len(s.hosts) - 1)
    return s.hosts[idx]
}

emit0 :: proc(l: Board_Layout, k: Intent_Kind) {
    l.emit({kind = k})
}

draw_icon :: proc(l: Board_Layout, d: ^im.DrawList, center: im.Vec2, size: f32, c: u32, kind: Icon) {
    paint_icon(d, center, size, l.scale, c, kind)
}

icon_button :: proc(l: Board_Layout, id: cstring, r: Rect, icon: Icon, tip: cstring, enabled: bool = true, active: bool = false) -> bool {
    st := press(l, id, r, tip, enabled)
    d := im.GetWindowDrawList()
    radius := sc(l, Sidebar_Row_Radius)
    if active || st.hovered || st.focused do fill(d, r, l.colors.hover, radius)
    if st.focused do stroke(d, r, l.colors.accent, radius, sc(l, Button_Focus_Stroke))
    col := l.colors.text if enabled else l.colors.faint
    if active do col = l.colors.accent
    draw_icon(l, d, {center_x(r), center_y(r)}, sc(l, Icon_Normal_Size), col, icon)
    return st.pressed
}

draw_sidebar :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    fill(d, r, l.colors.surface)
    im.DrawList_AddLineV(d, r.max.x - sc(l, Hairline), r.min.y, r.max.y, l.colors.divider, sc(l, Hairline))

    x := r.min.x + sc(l, Sidebar_Pad_X)
    y := r.min.y + sc(l, Sidebar_Top)
    brand_center := im.Vec2{x + sc(l, Sidebar_Brand_Inset), y + sc(l, Sidebar_Brand_Inset)}
    draw_icon(l, d, brand_center, sc(l, Sidebar_Brand_Size), l.colors.logo_accent, .Logo)
    draw_icon(l, d, {x + sc(l, Sidebar_Menu_Offset), y + sc(l, Sidebar_Brand_Inset)}, sc(l, Sidebar_Brand_Size), l.colors.muted, .Menu)

    ix := r.max.x - sc(l, Sidebar_Top_Right_W)
    draw_icon(l, d, {ix, y + sc(l, Sidebar_Brand_Inset)}, sc(l, Sidebar_Brand_Size), l.colors.muted, .Search)
    bw := sc(l, Sidebar_Theme_W)
    cmdc := im.Vec2{ix + sc(l, Sidebar_Command_Offset), y + sc(l, Sidebar_Brand_Inset)}
    plusc := im.Vec2{ix + sc(l, Sidebar_Plus_Offset), y + sc(l, Sidebar_Brand_Inset)}
    if l.view.overlay != nil {
        cr := rect(cmdc.x-bw*0.5, cmdc.y-bw*0.5, bw, bw)
        if icon_button(l, "##open-switcher", cr, .Command, "快速切换 · Ctrl+K") do open_overlay(l.view.overlay, .Switcher)
        pr := rect(plusc.x-bw*0.5, plusc.y-bw*0.5, bw, bw)
        onboarding_tip: cstring = "添加主机 · Ctrl+Shift+N" if l.state.onboarding_available else "暂未开放"
        if icon_button(l, "##open-ssh", pr, .Plus, onboarding_tip, l.state.onboarding_available) { open_overlay(l.view.overlay, .Ssh); l.emit({kind = .Bootstrap_Open}) }
    } else {
        draw_icon(l, d, cmdc, sc(l, Sidebar_Brand_Size), l.colors.muted, .Command)
        draw_icon(l, d, plusc, sc(l, Sidebar_Brand_Size), l.colors.muted, .Plus)
    }

    y += sc(l, Sidebar_Header_H)
    row_radius := sc(l, Sidebar_Row_Radius)
    for h, hi in l.state.hosts {
        row := rect(x, y, r.max.x - r.min.x - sc(l, Sidebar_Pad_X * 2), sc(l, Sidebar_Host_H))
        selected := hi == l.state.selected_index
        im.PushIDInt(10 + i32(hi))
        st := press(l, "##host", row, h.name, true)
        if st.hovered || selected do fill(d, row, l.colors.hover, row_radius)
        if st.focused do stroke(d, row, l.colors.accent, row_radius, sc(l, Button_Focus_Stroke))

        glyph_center := im.Vec2{row.min.x + sc(l, Sidebar_Row_Icon_X), center_y(row)}
        paint_host_glyph(d, glyph_center, sc(l, Sidebar_Host_Glyph_Size), l.scale, l.colors.muted, h.id)
        if h.online {
            dot := im.Vec2{row.min.x + sc(l, Sidebar_Online_X), row.min.y + sc(l, Sidebar_Online_Y)}
            im.DrawList_AddCircleFilled(d, dot, sc(l, Sidebar_Online_Size * 0.5), l.colors.ok, 0)
        }
        text_clip(l, row, {row.min.x + sc(l, Sidebar_Host_Label_X), center_y(row) - sc(l, Sidebar_Host_Label_Y)}, l.colors.text, h.name)
        if h.thunderbolt {
            draw_icon(l, d, {row.max.x - sc(l, Sidebar_Bolt_X), center_y(row)}, sc(l, Icon_Small_Size), l.colors.accent, .Bolt)
        }
        if st.pressed do l.emit({kind = .Select_Host, host = h.id, host_index = hi})
        im.PopID()
        y += sc(l, Sidebar_Host_H + Sidebar_Nav_Gap)

        for n in h.entries {
            nx := x + sc(l, Sidebar_Child_Indent)
            nw := r.max.x - sc(l, Sidebar_Pad_X) - nx
            nr := rect(nx, y, nw, sc(l, Sidebar_Nav_H))
            enabled := nav_enabled(h, n)
            current := hi == l.state.selected_index && n == l.state.nav && enabled
            im.PushIDInt(100 + i32(hi) * 10 + i32(n))
            st2 := press(l, "##nav", nr, navname(n), enabled)
            if current {
                fill(d, nr, l.colors.selected, row_radius)
            } else if st2.hovered {
                fill(d, nr, l.colors.hover, row_radius)
            }
            if st2.focused do stroke(d, nr, l.colors.accent, row_radius, sc(l, Button_Focus_Stroke))
            col := l.colors.text if enabled else l.colors.faint
            draw_icon(l, d, {nr.min.x + sc(l, Sidebar_Row_Icon_X), center_y(nr)}, sc(l, Icon_Small_Size), col, navicon(n))
            label := l.state.display_name if h.id == .Local && n == .Display else navname(n)
            text_clip(l, nr, {nr.min.x + sc(l, Sidebar_Row_Label_X), center_y(nr) - sc(l, Sidebar_Row_Label_Y)}, col, label)

            if n == .Checklist && h.pending != nil {
                pr := rect(nr.max.x - sc(l, Sidebar_Badge_Right), center_y(nr) - sc(l, Sidebar_Badge_H * 0.5), sc(l, Sidebar_Badge_W), sc(l, Sidebar_Badge_H))
                fill(d, pr, l.colors.warn_soft, sc(l, Sidebar_Badge_H * 0.5))
                text_clip(l, pr, {pr.min.x + sc(l, Sidebar_Badge_Text_X), center_y(pr) - sc(l, Sidebar_Badge_Text_Y)}, l.colors.warn, h.pending, Small_Font_Size, l.view.mono_font)
            }
            if st2.pressed do l.emit({kind = .Select_Nav, host = h.id, host_index = hi, nav = n})
            im.PopID()
            y += sc(l, Sidebar_Nav_H + Sidebar_Nav_Gap)
        }
        y += sc(l, Sidebar_Group_Gap)
    }

    by := r.max.y - sc(l, Sidebar_Bottom_H)
    scenter := im.Vec2{r.min.x + sc(l, Sidebar_Bottom_Icon_X), by}
    if l.view.overlay != nil {
        bw2 := sc(l, Sidebar_Theme_W)
        sr := rect(scenter.x-bw2*0.5, scenter.y-bw2*0.5, bw2, bw2)
        if icon_button(l, "##open-settings", sr, .Sliders, "设置") do open_overlay(l.view.overlay, .Settings)
    } else {
        draw_icon(l, d, scenter, sc(l, Icon_Small_Size), l.colors.muted, .Sliders)
    }
    draw_icon(l, d, {r.max.x - sc(l, Sidebar_Network_Right), by}, sc(l, Icon_Small_Size), l.colors.muted, .Network)
    tr := rect(r.max.x - sc(l, Sidebar_Theme_Right), by - sc(l, Sidebar_Theme_Y_Inset), sc(l, Sidebar_Theme_W), sc(l, Sidebar_Theme_H))
    im.PushIDInt(9)
    if icon_button(l, "##appearance", tr, .Theme, "切换明暗主题", true, false) do emit0(l, .Toggle_Theme)
    im.PopID()
}

draw_caption :: proc(l: Board_Layout, r: Rect, work_x: f32) {
    d := im.GetWindowDrawList()
    fill(d, Rect{{work_x, r.min.y}, r.max}, l.colors.bg)
    h := selected_host(l.state)
    x := work_x + sc(l, Content_Pad_X)
    cy := center_y(r)
    paint_host_glyph(d, {x + sc(l, Caption_Icon_X), cy}, sc(l, Icon_Small_Size), l.scale, l.colors.muted, h.id)
    tx := x + sc(l, Caption_Label_Inset)
    text_at(l, {tx, cy - sc(l, Caption_Text_Y)}, l.colors.text, h.name, Small_Font_Size)
    mw := measure(nil, Small_Font_Size, h.name).x
    sep_x := tx + mw + sc(l, Display_Row_Gap)
    sep_y := cy - sc(l, Caption_Text_Y)
    text_at(l, {sep_x, sep_y}, l.colors.text, "· ", Small_Font_Size)
    sep_w := measure(nil, Small_Font_Size, "· ").x
    text_at(l, {sep_x + sep_w, sep_y}, l.colors.text, navname(l.state.nav), Small_Font_Size)

    right := r.max.x
    split_x := right - sc(l, Caption_Reserved_Right)
    draw_icon(l, d, {split_x + sc(l, Caption_Section_First), cy}, sc(l, Icon_Normal_Size), l.colors.muted, .Windowed)
    draw_icon(l, d, {split_x + sc(l, Caption_Section_Second), cy}, sc(l, Icon_Normal_Size), l.colors.muted, .Borderless)

    cx := right - sc(l, Caption_Action_Width * 3)
    icons := [3]Icon{.Minimize, .Maximize, .Close}
    tips := [3]cstring{"最小化", "最大化或还原", "关闭"}
    kinds := [3]Intent_Kind{.Minimize, .Maximize_Toggle, .Close}
    if l.view.maximized do icons[1] = .Restore
    for i in 0..<3 {
        br := rect(cx + f32(i) * sc(l, Caption_Action_Width), r.min.y, sc(l, Caption_Action_Width), r.max.y - r.min.y)
        im.PushIDInt(300 + i32(i))
        st := press(l, "##caption", br, tips[i])
        close_hover := i == 2 && st.hovered
        if st.hovered || st.focused do fill(d, br, l.colors.err if close_hover else l.colors.hover)
        col := l.colors.on_accent if close_hover else l.colors.muted
        draw_icon(l, d, {center_x(br), cy}, sc(l, Icon_Normal_Size), col, icons[i])
        if st.pressed do emit0(l, kinds[i])
        im.PopID()
    }
    hline(d, work_x, r.max.x, r.max.y, l.colors.divider, sc(l, Hairline))
}

draw_header :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    h := selected_host(l.state)
    x := r.min.x + sc(l, Content_Pad_X)
    cy := center_y(r)
    im.DrawList_AddCircleFilled(d, {x + sc(l, Header_Status_X), cy}, sc(l, Header_Status_Radius), l.colors.ok if h.online else l.colors.faint, 0)

    tx := x + sc(l, Header_Title_X)
    text_at(l, {tx, cy - sc(l, Header_Title_Y)}, l.colors.text, h.name, Title_Font_Size, l.view.strong_font)
    mw := measure(l.view.strong_font, Title_Font_Size, h.name).x
    text_at(l, {tx + mw + sc(l, Header_OS_Gap), cy - sc(l, Header_OS_Y)}, l.colors.muted, h.os, Small_Font_Size)

    br := rect(r.max.x - sc(l, Header_Action_Right + Header_Action_Gap), cy - sc(l, Header_Action_W * 0.5), sc(l, Header_Action_W), sc(l, Header_Action_W))
    im.PushIDInt(310)
    test_enabled := l.state.has_channels
    if icon_button(l, "##test", br, .Sync, "测试全部端点", test_enabled, false) do emit0(l, .Test_Endpoints)
    im.PopID()

    mr := rect(r.max.x - sc(l, Header_Action_Right), cy - sc(l, Header_Action_W * 0.5), sc(l, Header_Action_W), sc(l, Header_Action_W))
    im.PushIDInt(311)
    _ = icon_button(l, "##more", mr, .More, "更多操作 · 暂未开放", false, false)
    im.PopID()
}

card_begin :: proc(l: Board_Layout, r: Rect, title: cstring, icon: Icon) {
    d := im.GetWindowDrawList()
    sh := r
    sh.min.y += sc(l, Shadow_Y)
    sh.max.y += sc(l, Shadow_Y)
    fill(d, sh, l.colors.shadow, sc(l, Card_Radius + Shadow_Blur))
    fill(d, r, l.colors.card, sc(l, Card_Radius))
    stroke(d, r, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))

    x := r.min.x + sc(l, Card_Pad_X)
    cy := r.min.y + sc(l, Card_Title_Y)
    draw_icon(l, d, {x + sc(l, Card_Title_Icon_X), cy}, sc(l, Icon_Small_Size), l.colors.muted, icon)
    title_clip := Rect{{x + sc(l, Card_Title_Text_X), r.min.y}, {r.max.x - sc(l, Card_Title_Right), r.min.y + sc(l, Card_Title_H)}}
    text_clip(l, title_clip, {x + sc(l, Card_Title_Text_X), cy - sc(l, Card_Title_Text_Y)}, l.colors.text, title, Body_Font_Size, l.view.strong_font)
}

card_icon_action :: proc(l: Board_Layout, id: int, r: Rect, icon: Icon, tip: cstring, kind: Intent_Kind, enabled: bool = true) {
    b := rect(r.max.x - sc(l, Card_Pad_X + Card_Action_Size), r.min.y + sc(l, Card_Action_Y), sc(l, Card_Action_Size), sc(l, Card_Action_Size))
    im.PushIDInt(i32(id))
    if icon_button(l, "##card-action", b, icon, tip, enabled, false) do emit0(l, kind)
    im.PopID()
}

channel_pill_content :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, w: f32, fg: u32, text: cstring, icon: Icon) {
    f := l.view.mono_font
    m := measure(f, Small_Font_Size, text)
    ty := center_y(r) - m.y * 0.5
    if w >= sc(l, Channel_Pill_Text_X) {
        draw_icon(l, d, {r.min.x + sc(l, Channel_Pill_Icon_X + Channel_Pill_Icon_Size * 0.5), center_y(r)}, sc(l, Channel_Pill_Icon_Size), fg, icon)
        text_x := r.min.x + sc(l, Channel_Pill_Text_X)
        clip_max_x := max(text_x, r.max.x - sc(l, Channel_Pill_Icon_X))
        text_clip(l, Rect{{text_x, r.min.y}, {clip_max_x, r.max.y}}, {text_x, ty}, fg, text, Small_Font_Size, f)
    } else {
        text_clip(l, r, {center_x(r) - m.x * 0.5, ty}, fg, text, Small_Font_Size, f)
    }
}

dashed :: proc(d: ^im.DrawList, x0, x1, y: f32, c: u32, dash, gap, thick: f32) {
    x := x0
    for x < x1 {
        im.DrawList_AddLineH(d, x, min(x + dash, x1), y, c, thick)
        x += dash + gap
    }
}

link_icon :: proc(link: Link) -> Icon {
    switch link {
    case .None: return .Network
    case .Thunderbolt: return .Bolt
    case .Ethernet: return .Network
    case .Wifi: return .Wifi
    }
    return .Network
}

channel_body :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    box := sc(l, Channel_Icon_Box)
    y := r.min.y + sc(l, Channel_Topology_Y)
    endw := sc(l, Channel_End_W)
    x0 := r.min.x + sc(l, Channel_End_Inset)
    x1 := r.max.x - sc(l, Channel_End_Inset) - box
    cy := y + box * 0.5
    end_radius := sc(l, Channel_End_Radius)

    local_box := rect(x0, y, box, box)
    fill(d, local_box, l.colors.hover, end_radius)
    stroke(d, local_box, l.colors.line, end_radius, sc(l, Hairline))
    paint_host_glyph(d, {x0 + box * 0.5, y + box * 0.5}, sc(l, Channel_End_Glyph_Size), l.scale, l.colors.text, .Local)

    remote_box := rect(x1, y, box, box)
    fill(d, remote_box, l.colors.accent_soft, end_radius)
    stroke(d, remote_box, alpha(l.colors.accent, Accent_Outline_Alpha), end_radius, sc(l, Hairline))
    paint_host_glyph(d, {x1 + box * 0.5, y + box * 0.5}, sc(l, Channel_End_Glyph_Size), l.scale, l.colors.accent, selected_host(l.state).id)

    label_y := y + box + sc(l, Channel_End_Label_Gap)
    text_clip(l, rect(r.min.x, label_y, endw, sc(l, Channel_End_Label_H)), {x0 + sc(l, Channel_End_Label_X), label_y}, l.colors.text, "本机", Small_Font_Size)
    hn := selected_host(l.state).name
    hm := measure(nil, Small_Font_Size, hn)
    text_clip(l, rect(r.max.x - endw, label_y, endw, sc(l, Channel_End_Label_H)), {x1 + box * 0.5 - hm.x * 0.5, label_y}, l.colors.text, hn, Small_Font_Size)

    lx0 := x0 + box + sc(l, Channel_Line_Gap)
    lx1 := x1 - sc(l, Channel_Line_Gap)
    im.DrawList_AddLineH(d, lx0, lx1, cy, l.colors.accent, sc(l, Topology_Stroke))

    active_text := l.state.active.address_rtt
    max_active := max(0, lx1 - lx0)
    if active_text != nil && len(active_text) > 0 {
        atw := measure(l.view.mono_font, Small_Font_Size, active_text).x
        aw := min(atw + sc(l, Channel_Pill_Pad_X), max_active)
        ar := rect(center_x(r) - aw * 0.5, cy - sc(l, Channel_Pill_H * 0.5), aw, sc(l, Channel_Pill_H))
        fill(d, ar, l.colors.accent, (ar.max.y - ar.min.y) * 0.5)
        channel_pill_content(l, d, ar, aw, l.colors.on_accent, active_text, link_icon(l.state.active.link))
    }

    sy := cy + sc(l, Channel_Standby_Gap_Y)
    standby_text := l.state.standby.address_rtt
    if standby_text != nil && len(standby_text) > 0 {
        dashed(d, lx0, lx1, sy, l.colors.track, sc(l, Channel_Dash), sc(l, Channel_Dash_Gap), sc(l, Channel_Standby_Stroke))
        stw := measure(l.view.mono_font, Small_Font_Size, standby_text).x
        sw := min(stw + sc(l, Channel_Standby_Pad_X), max_active)
        sr := rect(center_x(r) - sw * 0.5, sy - sc(l, Channel_Standby_H * 0.5), sw, sc(l, Channel_Standby_H))
        fill(d, sr, l.colors.card, sc(l, Channel_Standby_Radius))
        stroke(d, sr, l.colors.line, sc(l, Channel_Standby_Radius), sc(l, Hairline))
        channel_pill_content(l, d, sr, sw, l.colors.muted, standby_text, link_icon(l.state.standby.link))
    }
}

channel_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "信道", .Bolt)
    card_icon_action(l, 320, r, .Pencil, "编辑端点", .Edit_Endpoints)
    channel_body(l, r)
}

display_body :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    narrow := r.max.x - r.min.x < sc(l, Display_Narrow_W)
    mw := sc(l, Monitor_Narrow_W if narrow else Monitor_W)
    mh := mw * Monitor_H / Monitor_W
    x := r.min.x + sc(l, Card_Pad_X)
    y := r.min.y + sc(l, Display_Body_Y)

    mr := rect(x, y, mw, mh)
    screen_radius := sc(l, Monitor_Screen_Radius)
    fill(d, mr, l.colors.accent_soft, screen_radius)
    stroke(d, mr, l.colors.mono, screen_radius, sc(l, Monitor_Stroke))
    draw_icon(l, d, {center_x(mr), center_y(mr) - sc(l, Monitor_Inner_Icon_Y)}, sc(l, Icon_Normal_Size), l.colors.accent, .Monitor)
    source := l.state.display_source if l.state.display_source != nil else ""
    nm := measure(nil, Small_Font_Size, source)
    text_clip(l, mr, {center_x(mr) - nm.x * 0.5, center_y(mr) + sc(l, Monitor_Name_Offset_Y)}, l.colors.accent, source, Small_Font_Size)

    neck_bottom := mr.max.y + sc(l, Monitor_Neck_H)
    im.DrawList_AddLineV(d, center_x(mr), mr.max.y, neck_bottom, l.colors.mono, sc(l, Monitor_Neck_W))
    base := sc(l, Monitor_Base_W)
    fill(d, rect(center_x(mr) - base * 0.5, neck_bottom, base, sc(l, Monitor_Base_H)), l.colors.mono, sc(l, Hairline))

    rx := mr.max.x + sc(l, Monitor_Row_Gap)
    rw := r.max.x - sc(l, Card_Pad_X) - rx
    row_radius := sc(l, Input_Row_Radius)
    for inp, i in l.state.inputs {
        sel := inp.selected
        rr := rect(rx, y + sc(l, Monitor_Screen_Inset) + f32(i) * sc(l, Radio_Row_H + Display_Row_Gap), rw, sc(l, Radio_Row_H))
        enabled := rw > sc(l, Display_Min_Row_W)
        im.PushIDInt(400 + i32(i))
        st := press(l, "##input", rr, inp.label, enabled)
        if sel {
            fill(d, rr, l.colors.accent_soft, row_radius)
        } else if st.hovered {
            fill(d, rr, l.colors.hover, row_radius)
        }
        stroke(d, rr, l.colors.accent if sel else l.colors.line, row_radius, sc(l, Selected_Stroke) if sel else sc(l, Hairline))
        if st.focused do stroke(d, rr, l.colors.accent, row_radius, sc(l, Focus_Stroke))

        cc := im.Vec2{rr.min.x + sc(l, Input_Radio_Center_X), center_y(rr)}
        im.DrawList_AddCircle(d, cc, sc(l, Input_Radio_Ring_Radius), l.colors.accent if sel else l.colors.muted, 0, sc(l, Focus_Stroke))
        if sel do im.DrawList_AddCircleFilled(d, cc, sc(l, Input_Radio_Inner), l.colors.accent, 0)
        draw_icon(l, d, {rr.min.x + sc(l, Input_Row_Icon_X), center_y(rr)}, sc(l, Icon_Small_Size), l.colors.muted, .Monitor)

        pw := measure(nil, Small_Font_Size, inp.port).x
        label_x := rr.min.x + sc(l, Input_Row_Label_X)
        label_w := max(sc(l, Hairline), rw - sc(l, Input_Row_Port_W) - pw)
        text_clip(l, rect(label_x, rr.min.y, label_w, rr.max.y - rr.min.y), {label_x, center_y(rr) - sc(l, Input_Row_Text_Y)}, l.colors.text, inp.label)
        port_rect := Rect{{rr.max.x - sc(l, Input_Right_Gap) - pw, rr.min.y}, {rr.max.x - sc(l, Input_Right_Pad), rr.max.y}}
        text_right(l, port_rect, l.colors.muted, inp.port, Small_Font_Size)
        if st.pressed do l.emit({kind = .Select_Input, input = Video_Input(min(i, 1)), input_index = i})
        im.PopID()
    }
}

display_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, l.state.display_name, .Monitor)
    card_icon_action(l, 321, r, .Sync, "我手动切过输入", .Resync_Input)
    display_body(l, r)
}

mode_button :: proc(l: Board_Layout, r: Rect, mode: Stream_Mode, icon: Icon, tip: cstring, id: int) {
    sel := l.state.stream_mode == mode
    d := im.GetWindowDrawList()
    im.PushIDInt(i32(id))
    st := press(l, "##stream-mode", r, tip, true)
    radius := sc(l, Segmented_Control_Radius)
    if sel {
        fill(d, r, l.colors.card, radius)
    } else if st.hovered {
        fill(d, r, l.colors.surface, radius)
    }
    if st.focused do stroke(d, r, l.colors.accent, radius, sc(l, Hairline))
    draw_icon(l, d, {center_x(r), center_y(r)}, sc(l, Icon_Small_Size), l.colors.accent if sel else l.colors.muted, icon)
    if st.pressed do l.emit({kind = .Stream_Mode, mode = mode})
    im.PopID()
}

stream_body :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    x := r.min.x + sc(l, Card_Pad_X)
    y := r.min.y + sc(l, Stream_Body_Y)
    pw := sc(l, Preview_W)
    ph := sc(l, Preview_H)
    pr := rect(x, y, pw, ph)
    radius := sc(l, Preview_Radius)

    shadow := rect(x + sc(l, Preview_Shadow_X), y + sc(l, Preview_Shadow_Y), pw, ph)
    fill(d, shadow, l.colors.preview_shadow, radius)
    fill(d, pr, l.colors.preview_base, radius)
    fill(d, rect(x, y, pw, sc(l, Preview_Top_Bar_H)), l.colors.preview_bar, radius)

    back := rect(x + sc(l, Preview_Back_X), y + sc(l, Preview_Back_Y), sc(l, Preview_Back_W), sc(l, Preview_Back_H))
    front := rect(x + sc(l, Preview_Front_X), y + sc(l, Preview_Front_Y), sc(l, Preview_Front_W), sc(l, Preview_Front_H))
    fill(d, back, l.colors.preview_window_back, sc(l, Monitor_Screen_Radius))
    fill(d, front, l.colors.preview_window_front, sc(l, Monitor_Screen_Radius))

    cc := im.Vec2{center_x(pr), center_y(pr)}
    im.DrawList_AddCircleFilled(d, cc, sc(l, Play_Diameter * 0.5), l.colors.accent, 0)
    draw_icon(l, d, cc, sc(l, Play_Icon_Size), l.colors.on_accent, .Play)

    im.PushIDInt(510)
    play_tip := l.state.stream_action_tip if l.state.stream_action_tip != nil else "开始串流"
    st := press(l, "##play", pr, play_tip, true)
    if st.hovered || st.focused do im.DrawList_AddCircle(d, cc, sc(l, Play_Diameter * 0.5 + Play_Hover_Ring_Extra), l.colors.on_accent, 0, sc(l, Channel_Standby_Stroke))
    if st.pressed do emit0(l, .Play)
    im.PopID()

    xx := pr.max.x + sc(l, Stream_Info_Gap_X)
    text_x := xx + sc(l, Stream_Info_Label_X)
    maxw := max(sc(l, Hairline), r.max.x - sc(l, Card_Pad_X) - text_x)
    infos := [3]cstring{l.state.stream_resolution, l.state.sunshine, l.state.moonlight}
    icons := [3]Icon{.Monitor, .Checklist, .Host}
    for i in 0..<3 {
        yy := y + sc(l, Stream_Info_Y + f32(i) * Stream_Info_Row_H)
        draw_icon(l, d, {xx + sc(l, Stream_Info_Icon_X), yy + sc(l, Stream_Info_Icon_Y)}, sc(l, Icon_Small_Size), l.colors.muted, icons[i])
        f := l.view.mono_font if i == 0 else nil
        col := l.colors.mono if i == 0 else l.colors.text
        text_clip(l, rect(text_x, yy, maxw, sc(l, Stream_Info_Text_H)), {text_x, yy}, col, infos[i], Small_Font_Size, f)
    }
}

stream_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "串流", .Play)
    seg := rect(r.max.x - sc(l, Card_Pad_X + Stream_Segmented_W), r.min.y + sc(l, Card_Action_Y), sc(l, Stream_Segmented_W), sc(l, Stream_Segmented_H))
    fill(im.GetWindowDrawList(), seg, l.colors.hover, sc(l, Segmented_Control_Radius))
    mode_button(l, rect(seg.min.x + sc(l, Stream_Segment_Inset), seg.min.y + sc(l, Stream_Segment_Inset), sc(l, Stream_Segment_W), sc(l, Stream_Segment_H)), .Windowed, .Windowed, "窗口", 511)
    mode_button(l, rect(seg.min.x + sc(l, Stream_Segment_Second_X), seg.min.y + sc(l, Stream_Segment_Inset), sc(l, Stream_Segment_W), sc(l, Stream_Segment_H)), .Borderless, .Borderless, "无边框全屏", 512)
    stream_body(l, r)
}

draw_status :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    fill(d, r, l.colors.bg)
    hline(d, r.min.x, r.max.x, r.min.y, l.colors.divider, sc(l, Hairline))

    x := r.min.x + sc(l, Content_Pad_X)
    cy := center_y(r)
    dot := im.Vec2{x + sc(l, Status_Dot_X - Content_Pad_X), cy}
    im.DrawList_AddCircleFilled(d, dot, sc(l, Status_Dot_Size * 0.5), l.colors.ok if l.state.agent_connected else l.colors.warn, 0)
    text_at(l, {r.min.x + sc(l, Status_Text_X), cy - sc(l, Status_Text_Y)}, l.colors.muted, "ws-agent", Small_Font_Size, l.view.mono_font)

    if !l.state.agent_connected {
        tx := x + sc(l, Status_Agent_X)
        text_at(l, {tx, cy - sc(l, Status_Text_Y)}, l.colors.warn, "未运行", Small_Font_Size)
        br := rect(tx + sc(l, Status_Start_X), cy - sc(l, Status_Start_H * 0.5), sc(l, Status_Start_W), sc(l, Status_Start_H))
        im.PushIDInt(600)
        st := press(l, "##start-agent", br, "启动 ws-agent", true)
        fill(d, br, l.colors.hover, sc(l, Status_Pill_Radius))
        if st.focused do stroke(d, br, l.colors.accent, sc(l, Status_Pill_Radius), sc(l, Button_Focus_Stroke))
        text_clip(l, br, {br.min.x + sc(l, Status_Start_Text_X), center_y(br) - sc(l, Status_Text_Y)}, l.colors.text if st.hovered else l.colors.faint, "启动 ws-agent", Small_Font_Size)
        if st.pressed do emit0(l, .Start_Agent)
        im.PopID()
    }

    ex := r.max.x - sc(l, Status_Outlets_Width)
    icons := [3]Icon{.Bolt, .Network, .Wifi}
    for i in 0..<3 {
        col := l.colors.accent if i == 0 && l.state.outlets[i] else l.colors.muted
        if !l.state.outlets[i] do col = alpha(l.colors.muted, Muted_Disabled_Alpha)
        draw_icon(l, d, {ex + f32(i) * sc(l, Status_Outlet_Gap), cy}, sc(l, Icon_Small_Size), col, icons[i])
    }
}


scroll_target :: proc(l: Board_Layout, cols: int) -> f32 {
    gap := sc(l, Card_Gap)
    target := f32(0)
    if cols == 2 {
        if l.state.nav == .Stream && (l.state.has_channels || l.state.has_display) {
            channel_h := sc(l, Channel_Card_H) if l.state.has_channels else 0
            display_h := sc(l, Display_Card_H) if l.state.has_display else 0
            target = max(channel_h, display_h) + gap
        }
        return target
    }
    if l.state.nav == .Display {
        if l.state.has_channels do target += sc(l, Channel_Card_H) + gap
    } else if l.state.nav == .Stream {
        if l.state.has_channels do target += sc(l, Channel_Card_H) + gap
        if l.state.has_display do target += sc(l, Display_Card_H) + gap
    }
    return target
}

draw_cards :: proc(l: Board_Layout, work: Rect) {
    padx := sc(l, Content_Pad_X)
    x := work.min.x + padx
    top := work.min.y + sc(l, Caption_Top_Inset + Caption_Height + Content_Pad_Y + Header_H + Header_Gap)
    width := work.max.x - work.min.x - padx * 2
    bottom := work.max.y - sc(l, Status_H + Cards_Bottom_Inset)

    im.SetCursorScreenPos({x, top})
    if im.BeginChild("##board-cards", {width, bottom - top}, {}, {.NoBackground}) {
        origin := im.GetCursorScreenPos()
        avail := im.GetContentRegionAvail().x
        cols := 2 if avail >= sc(l, Card_Min_Width * 2 + Card_Gap) else 1
        gap := sc(l, Card_Gap)
        cw := (avail - gap * f32(cols - 1)) / f32(cols)

        if !board_nav_ready {
            board_nav_ready = true
            board_nav_host = l.state.selected_index
            board_nav_last = l.state.nav
        } else if board_nav_host != l.state.selected_index || board_nav_last != l.state.nav {
            board_nav_host = l.state.selected_index
            board_nav_last = l.state.nav
            im.SetScrollY(scroll_target(l, cols))
        }

        ox := origin.x
        oy := origin.y
        content := f32(0)
        if cols == 2 {
            row_h := f32(0)
            if l.state.has_channels {
                channel_card(l, rect(ox, oy, cw, sc(l, Channel_Card_H)))
                row_h = max(row_h, sc(l, Channel_Card_H))
            }
            if l.state.has_display {
                display_card(l, rect(ox + cw + gap, oy, cw, sc(l, Display_Card_H)))
                row_h = max(row_h, sc(l, Display_Card_H))
            }
            y2 := oy
            if row_h > 0 do y2 += row_h + gap
            if l.state.has_stream {
                stream_card(l, rect(ox, y2, cw, sc(l, Stream_Card_H)))
            }
            if l.state.has_clipboard {
                clipboard_card(l, rect(ox + cw + gap, y2, cw, sc(l, Clipboard_Card_H)))
            }
            stream_h := sc(l, Stream_Card_H) if l.state.has_stream else f32(0)
            clipboard_h := sc(l, Clipboard_Card_H) if l.state.has_clipboard else f32(0)
            row2_h := max(stream_h, clipboard_h)
            y3 := y2
            if row2_h > 0 do y3 += row2_h + gap
            if l.state.has_policies {
                policy_card(l, rect(ox, y3, cw, sc(l, Policy_Card_H)))
            }
            if l.state.has_events {
                events_card(l, rect(ox + cw + gap, y3, cw, sc(l, Events_Card_H)))
            }
            policy_h := sc(l, Policy_Card_H) if l.state.has_policies else f32(0)
            events_h := sc(l, Events_Card_H) if l.state.has_events else f32(0)
            row3_h := max(policy_h, events_h)
            if row3_h > 0 {
                content = y3 - oy + row3_h + sc(l, Cards_Two_Column_Bottom)
            } else if row2_h > 0 {
                content = y2 - oy + row2_h + sc(l, Cards_Two_Column_Bottom)
            } else {
                content = y2 - oy + sc(l, Cards_Content_Bottom)
            }
        } else {
            yy := oy
            if l.state.has_channels {
                channel_card(l, rect(ox, yy, cw, sc(l, Channel_Card_H)))
                yy += sc(l, Channel_Card_H + Card_Gap)
            }
            if l.state.has_display {
                display_card(l, rect(ox, yy, cw, sc(l, Display_Card_H)))
                yy += sc(l, Display_Card_H + Card_Gap)
            }
            if l.state.has_stream {
                stream_card(l, rect(ox, yy, cw, sc(l, Stream_Card_H)))
                yy += sc(l, Stream_Card_H + Card_Gap)
            }
            if l.state.has_clipboard {
                clipboard_card(l, rect(ox, yy, cw, sc(l, Clipboard_Card_H)))
                yy += sc(l, Clipboard_Card_H + Card_Gap)
            }
            if l.state.has_policies {
                policy_card(l, rect(ox, yy, cw, sc(l, Policy_Card_H)))
                yy += sc(l, Policy_Card_H + Card_Gap)
            }
            if l.state.has_events {
                events_card(l, rect(ox, yy, cw, sc(l, Events_Card_H)))
                yy += sc(l, Events_Card_H + Card_Gap)
            }
            content = yy - oy + sc(l, Cards_Content_Bottom)
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({avail, content})
    }
    im.EndChild()
}

draw :: proc(state: Ui_State, view: Board_View, emit: Emit_Intent) {
    viewport := im.GetMainViewport()
    im.SetNextWindowPos(viewport.Pos, .Always)
    im.SetNextWindowSize(viewport.Size, .Always)
    im.PushStyleVarVec2(im.StyleVar.WindowPadding, {})
    im.PushStyleVar(im.StyleVar.WindowBorderSize, Square_Radius)
    shown := im.Begin("##workstation-hub", nil, {.NoTitleBar, .NoResize, .NoCollapse, .NoMove, .NoSavedSettings, .NoScrollbar, .NoScrollWithMouse, .NoBackground})
    if shown {
        l := Board_Layout{view.scale, palette(view.appearance), state, view, emit}
        pos := viewport.Pos
        size := viewport.Size
        sw := sc(l, Sidebar_Width)
        work := Rect{{pos.x + sw, pos.y}, {pos.x + size.x, pos.y + size.y}}
        fill(im.GetWindowDrawList(), Rect{pos, {pos.x + size.x, pos.y + size.y}}, l.colors.bg)
        draw_sidebar(l, Rect{pos, {pos.x + sw, pos.y + size.y}})

        cap := Rect{{pos.x, pos.y + sc(l, Caption_Top_Inset)}, {pos.x + size.x, pos.y + sc(l, Caption_Top_Inset + Caption_Height)}}
        draw_caption(l, cap, work.min.x)
        header := Rect{{work.min.x, pos.y + sc(l, Caption_Top_Inset + Caption_Height + Content_Pad_Y)}, {work.max.x, pos.y + sc(l, Caption_Top_Inset + Caption_Height + Content_Pad_Y + Header_H)}}
        draw_header(l, header)
        draw_cards(l, Rect{{work.min.x, pos.y}, work.max})
        draw_status(l, Rect{{work.min.x, pos.y + size.y - sc(l, Status_H)}, work.max})
        if l.view.overlay != nil do draw_overlay(l, Rect{pos, {pos.x + size.x, pos.y + size.y}})
    }
    im.End()
    im.PopStyleVar(2)
}
