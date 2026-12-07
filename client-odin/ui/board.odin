// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:math"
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

px :: proc(l: Board_Layout, v: f32) -> f32 {
    return math.round(v * l.scale)
}

snap :: proc(v: f32) -> f32 {
    return math.round(v)
}

snap_rect :: proc(r: Rect) -> Rect {
    return {{math.round(r.min.x), math.round(r.min.y)}, {math.round(r.max.x), math.round(r.max.y)}}
}

rect :: proc(x, y, w, h: f32) -> Rect {
    return {{math.round(x), math.round(y)}, {math.round(x + w), math.round(y + h)}}
}

center_x :: proc(r: Rect) -> f32 {
    return (r.min.x + r.max.x) * 0.5
}

center_y :: proc(r: Rect) -> f32 {
    return (r.min.y + r.max.y) * 0.5
}

fill :: proc(d: ^im.DrawList, r: Rect, c: u32, rad: f32 = Square_Radius, flags: im.DrawFlags = {}) {
    im.DrawList_AddRectFilled(d, r.min, r.max, c, rad, flags)
}

stroke :: proc(d: ^im.DrawList, r: Rect, c: u32, rad: f32 = Square_Radius, thick: f32 = Hairline, flags: im.DrawFlags = {}) {
    im.DrawList_AddRect(d, r.min, r.max, c, rad, thick, flags)
}

hline :: proc(d: ^im.DrawList, x0, x1, y: f32, c: u32, thick: f32 = Hairline) {
    yy := math.round(y)
    im.DrawList_AddLineH(d, math.round(x0), math.round(x1), yy, c, max(1, math.round(thick)))
}

vline :: proc(d: ^im.DrawList, x, y0, y1: f32, c: u32, thick: f32 = Hairline) {
    xx := math.round(x)
    im.DrawList_AddLineV(d, xx, math.round(y0), math.round(y1), c, max(1, math.round(thick)))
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
    if text == nil do return
    d := im.GetWindowDrawList()
    im.DrawList_PushClipRect(d, r.min, r.max, true)
    im.PushFontFloat(font, size)
    im.DrawList_AddText(d, {math.round(p.x), math.round(p.y)}, c, text)
    im.PopFont()
    im.DrawList_PopClipRect(d)
}

text_mid :: proc(l: Board_Layout, r: Rect, x: f32, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    if text == nil do return
    m := measure(font, size, text)
    text_clip(l, r, {x, center_y(r) - m.y * 0.5}, c, text, size, font)
}

text_center :: proc(l: Board_Layout, r: Rect, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    if text == nil do return
    m := measure(font, size, text)
    text_clip(l, r, {center_x(r) - m.x * 0.5, center_y(r) - m.y * 0.5}, c, text, size, font)
}

text_at :: proc(l: Board_Layout, p: im.Vec2, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    if text == nil do return
    im.PushFontFloat(font, size)
    im.DrawList_AddText(im.GetWindowDrawList(), {math.round(p.x), math.round(p.y)}, c, text)
    im.PopFont()
}

text_right :: proc(l: Board_Layout, r: Rect, c: u32, text: cstring, size: f32 = Body_Font_Size, font: ^im.Font = nil) {
    if text == nil do return
    m := measure(font, size, text)
    text_clip(l, r, {r.max.x - m.x, center_y(r) - m.y * 0.5}, c, text, size, font)
}

show_focus_ring :: proc(st: Button_State) -> bool {
    return st.focused && im.GetIO().NavVisible
}

draw_rounded_dashed_rect :: proc(d: ^im.DrawList, r: Rect, c: u32, rad, dash, gap, thick: f32) {
    rr := min(rad, min((r.max.x - r.min.x) * 0.5, (r.max.y - r.min.y) * 0.5))
    if rr <= 1 {
        dashed(d, r.min.x, r.max.x, r.min.y, c, dash, gap, thick)
        dashed(d, r.min.x, r.max.x, r.max.y, c, dash, gap, thick)
        y := r.min.y
        for y < r.max.y {
            im.DrawList_AddLineV(d, r.min.x, y, min(y + dash, r.max.y), c, thick)
            im.DrawList_AddLineV(d, r.max.x, y, min(y + dash, r.max.y), c, thick)
            y += dash + gap
        }
        return
    }
    // Sample rounded-rect perimeter cleanly and emit dashes along arc length
    pts: [96]im.Vec2
    n := 0
    arc_steps :: 6
    corners := [4]struct{cx, cy, a0: f32}{
        {r.max.x - rr, r.min.y + rr, -math.PI * 0.5},
        {r.max.x - rr, r.max.y - rr, 0},
        {r.min.x + rr, r.max.y - rr, math.PI * 0.5},
        {r.min.x + rr, r.min.y + rr, math.PI},
    }
    for ci in 0..<4 {
        cn := corners[ci]
        for s in 0..=arc_steps {
            a := cn.a0 + (math.PI * 0.5) * f32(s) / f32(arc_steps)
            pts[n] = {cn.cx + math.cos(a) * rr, cn.cy + math.sin(a) * rr}
            n += 1
        }
    }
    period := max(dash + gap, 2)
    dist := f32(0)
    for i in 0..<n {
        p0 := pts[i]
        p1 := pts[(i + 1) % n]
        dx := p1.x - p0.x
        dy := p1.y - p0.y
        seg := math.sqrt(dx * dx + dy * dy)
        if seg < 0.01 do continue
        pos := f32(0)
        for pos < seg {
            phase := math.mod(dist + pos, period)
            if phase < dash {
                rem := min(dash - phase, seg - pos)
                t0 := pos / seg
                t1 := (pos + rem) / seg
                im.DrawList_AddLine(d, {p0.x + dx * t0, p0.y + dy * t0}, {p0.x + dx * t1, p0.y + dy * t1}, c, thick)
                pos += rem
            } else {
                rem := min(period - phase, seg - pos)
                pos += rem
            }
        }
        dist += seg
    }
}

styled_input :: proc(
    l: Board_Layout,
    id: cstring,
    r: Rect,
    buf: ^u8,
    cap: int,
    hint: cstring,
    border: u32,
    left_pad: f32,
    right_pad: f32,
    focus: ^bool = nil,
    flags: im.InputTextFlags = {},
    font: ^im.Font = nil,
    size: f32 = Body_Font_Size,
    text_col: u32 = 0,
    draw_box := true,
    rounding: f32 = Overlay_Field_Radius,
) -> (changed: bool, active: bool) {
    d := im.GetWindowDrawList()
    if draw_box {
        fill(d, r, l.colors.card, sc(l, rounding))
    }
    th := measure(font, size, "Ag").y
    iy := math.round(center_y(r) - th * 0.5)
    im.SetCursorScreenPos({math.round(r.min.x + left_pad), iy})
    im.SetNextItemWidth(max(sc(l, 16), r.max.x - r.min.x - left_pad - right_pad))
    if focus != nil && focus^ {
        im.SetKeyboardFocusHere()
        focus^ = false
    }
    im.PushFontFloat(font, size)
    im.PushStyleColor(.FrameBg, l.colors.clear)
    im.PushStyleColor(.FrameBgHovered, l.colors.clear)
    im.PushStyleColor(.FrameBgActive, l.colors.clear)
    im.PushStyleColor(.Border, l.colors.clear)
    im.PushStyleColor(.Text, text_col if text_col != 0 else l.colors.text)
    im.PushStyleColor(.TextDisabled, l.colors.faint)
    im.PushStyleVarVec2(.FramePadding, {0, 0})
    im.PushStyleVar(.FrameBorderSize, 0)
    changed = im.InputTextWithHint(id, hint, cstring(buf), uint(cap), flags)
    active = im.IsItemActive()
    im.PopStyleVar(2)
    im.PopStyleColor(6)
    im.PopFont()
    if draw_box {
        bcol := l.colors.accent if active && border == l.colors.line else border
        bthick := sc(l, Focus_Stroke) if active else sc(l, Overlay_Input_Stroke)
        stroke(d, r, bcol, sc(l, rounding), bthick)
    }
    return
}

styled_checkbox :: proc(l: Board_Layout, id: cstring, pos: im.Vec2, label: cstring, value: ^bool, enabled := true) -> (changed: bool, total_w: f32) {
    box_s := px(l, 16)
    gap := px(l, 8)
    tw := measure(nil, Body_Font_Size, label).x
    h := max(box_s, measure(nil, Body_Font_Size, label).y) + px(l, 4)
    total_w = box_s + gap + tw
    r := rect(pos.x, pos.y, total_w, h)
    st := press(l, id, r, nil, enabled)
    if st.pressed && enabled {
        value^ = !value^
        changed = true
    }
    d := im.GetWindowDrawList()
    br := rect(r.min.x, center_y(r) - box_s * 0.5, box_s, box_s)
    brad := sc(l, 4)
    if value^ {
        fill(d, br, l.colors.accent, brad)
        draw_icon(l, d, {center_x(br), center_y(br)}, sc(l, 12), l.colors.on_accent, .Check)
    } else {
        fill(d, br, l.colors.card, brad)
        stroke(d, br, l.colors.accent if st.hovered && enabled else l.colors.track, brad, sc(l, 1.3))
    }
    if show_focus_ring(st) do stroke(d, br, l.colors.accent, brad, sc(l, Focus_Stroke))
    text_mid(l, r, br.max.x + gap, l.colors.text if enabled else l.colors.muted, label, Body_Font_Size)
    return
}

styled_dropdown :: proc(
    l: Board_Layout,
    id: cstring,
    r: Rect,
    labels: []cstring,
    choice: ^int,
    open_flag: ^bool,
    enabled := true,
    has_leading_icon := false,
    leading_icon: Icon = .Monitor,
    border_col: u32 = 0,
    font_size: f32 = Body_Font_Size,
) -> bool {
    d := im.GetWindowDrawList()
    rad := sc(l, Overlay_Field_Radius)
    bcol := border_col if border_col != 0 else l.colors.line
    if len(labels) == 0 {
        choice^ = 0
        fill(d, r, l.colors.card, rad)
        stroke(d, r, bcol, rad, sc(l, Hairline))
        text_mid(l, r, r.min.x + sc(l, 10), l.colors.faint, "—", font_size)
        return false
    }
    choice^ = clamp(choice^, 0, len(labels) - 1)
    st := press(l, id, r, nil, enabled)
    popup_open := im.IsPopupOpen(id, {})
    if st.pressed && enabled {
        im.OpenPopup(id, {})
        popup_open = true
    }
    fill(d, r, l.colors.hover if st.hovered && enabled && !popup_open else l.colors.card, rad)
    stroke(d, r, l.colors.accent if popup_open else bcol, rad, sc(l, Hairline))
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, rad, sc(l, Focus_Stroke))

    tx := r.min.x + sc(l, 10)
    if has_leading_icon {
        draw_icon(l, d, {tx + sc(l, Icon_Small_Size * 0.5), center_y(r)}, sc(l, Icon_Small_Size), l.colors.muted if enabled else l.colors.faint, leading_icon)
        tx += sc(l, Icon_Small_Size + 7)
    }
    chev_x := r.max.x - sc(l, 14)
    text_clip_r := Rect{{tx, r.min.y}, {max(tx, chev_x - sc(l, 10)), r.max.y}}
    text_mid(l, text_clip_r, tx, l.colors.text if enabled else l.colors.faint, labels[choice^], font_size)
    draw_icon(l, d, {chev_x, center_y(r)}, sc(l, 12), l.colors.muted if enabled else l.colors.faint, .Chevron_Up if popup_open else .Chevron_Down)

    changed := false
    im.SetNextWindowPos({r.min.x, r.max.y + sc(l, 4)}, .Always)
    im.SetNextWindowSizeConstraints({r.max.x - r.min.x, 0}, {max(r.max.x - r.min.x, sc(l, 320)), sc(l, 260)})
    im.PushStyleColor(.PopupBg, l.colors.card)
    im.PushStyleColor(.Border, l.colors.line)
    im.PushStyleVarVec2(.WindowPadding, {sc(l, 4), sc(l, 4)})
    im.PushStyleVar(.PopupRounding, sc(l, 8))
    im.PushStyleVar(.PopupBorderSize, sc(l, Hairline))
    if im.BeginPopup(id, {}) {
        if open_flag != nil do open_flag^ = true
        pd := im.GetWindowDrawList()
        item_w := max(r.max.x - r.min.x - sc(l, 8), sc(l, 120))
        for lbl in labels {
            item_w = max(item_w, measure(nil, font_size, lbl).x + sc(l, 40))
        }
        item_h := px(l, 30)
        for lbl, idx in labels {
            pos := im.GetCursorScreenPos()
            ir := rect(pos.x, pos.y, item_w, item_h)
            im.PushIDInt(i32(idx))
            ist := press(l, "##dd-opt", ir, nil, true)
            sel := idx == choice^
            if ist.hovered {
                fill(pd, ir, l.colors.hover, sc(l, 5))
            } else if sel {
                fill(pd, ir, l.colors.accent_soft, sc(l, 5))
            }
            text_mid(l, Rect{{ir.min.x + sc(l, 8), ir.min.y}, {ir.max.x - sc(l, 24), ir.max.y}}, ir.min.x + sc(l, 8), l.colors.accent if sel else l.colors.text, lbl, font_size)
            if sel do draw_icon(l, pd, {ir.max.x - sc(l, 12), center_y(ir)}, sc(l, 13), l.colors.accent, .Check)
            if ist.pressed {
                choice^ = idx
                changed = true
                im.CloseCurrentPopup()
            }
            im.PopID()
        }
        im.EndPopup()
    }
    im.PopStyleVar(3)
    im.PopStyleColor(2)
    return changed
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
    if (out.hovered || show_focus_ring(out)) && tip != nil do im.SetTooltip("%s", tip)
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
    paint_icon_tex(d, l.view.assets, {math.round(center.x), math.round(center.y)}, math.round(size), l.scale, c, kind)
}

draw_host_glyph :: proc(l: Board_Layout, d: ^im.DrawList, center: im.Vec2, size: f32, c: u32, host: Host_Id) {
    paint_host_glyph_tex(d, l.view.assets, {math.round(center.x), math.round(center.y)}, math.round(size), l.scale, c, host)
}

icon_button :: proc(l: Board_Layout, id: cstring, r: Rect, icon: Icon, tip: cstring, enabled: bool = true, active: bool = false, card_box: bool = false) -> bool {
    st := press(l, id, r, tip, enabled)
    d := im.GetWindowDrawList()
    radius := sc(l, Sidebar_Row_Radius)
    if card_box {
        fill(d, r, l.colors.hover if (st.hovered && enabled) else l.colors.card, radius)
        stroke(d, r, l.colors.line, radius, sc(l, Hairline))
    } else if active || (st.hovered && enabled) {
        fill(d, r, l.colors.hover, radius)
    }
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, radius, sc(l, Button_Focus_Stroke))
    col := l.colors.text if enabled else (l.colors.muted if card_box else l.colors.faint)
    if active do col = l.colors.accent
    if !card_box && enabled && !active && !st.hovered do col = l.colors.muted
    draw_icon(l, d, {center_x(r), center_y(r)}, sc(l, 15 if card_box else Icon_Normal_Size), col, icon)
    return st.pressed
}

draw_sidebar :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    fill(d, r, l.colors.surface)

    x := r.min.x + px(l, Sidebar_Pad_X)
    y := r.min.y + px(l, Sidebar_Top)
    top_cy := y + px(l, 18)
    draw_icon(l, d, {x + px(l, 14), top_cy}, px(l, 20), l.colors.accent, .Logo)
    draw_icon(l, d, {x + px(l, 46), top_cy}, px(l, 16), l.colors.text, .Menu)

    bw := px(l, 28)
    plus_x := r.max.x - px(l, Sidebar_Pad_X) - bw
    cmd_x := plus_x - bw - px(l, 4)
    search_x := cmd_x - bw - px(l, 4)
    sr_btn := rect(search_x, top_cy - bw * 0.5, bw, bw)
    cr_btn := rect(cmd_x, top_cy - bw * 0.5, bw, bw)
    pr_btn := rect(plus_x, top_cy - bw * 0.5, bw, bw)
    if l.view.overlay != nil {
        if icon_button(l, "##open-search", sr_btn, .Search, "快速切换 · Ctrl+K") do open_overlay(l.view.overlay, .Switcher)
        if icon_button(l, "##open-switcher", cr_btn, .Command, "命令面板 · Ctrl+K") do open_overlay(l.view.overlay, .Switcher)
        onboarding_tip: cstring = "添加主机 · Ctrl+Shift+N" if l.state.onboarding_available else "暂未开放"
        if icon_button(l, "##open-ssh", pr_btn, .Plus, onboarding_tip, l.state.onboarding_available) { open_overlay(l.view.overlay, .Ssh); l.emit({kind = .Bootstrap_Open}) }
    } else {
        draw_icon(l, d, {center_x(sr_btn), top_cy}, px(l, 16), l.colors.muted, .Search)
        draw_icon(l, d, {center_x(cr_btn), top_cy}, px(l, 16), l.colors.muted, .Command)
        draw_icon(l, d, {center_x(pr_btn), top_cy}, px(l, 16), l.colors.muted, .Plus)
    }

    y += px(l, Sidebar_Header_H)
    row_radius := sc(l, Sidebar_Row_Radius)
    row_w := r.max.x - r.min.x - px(l, Sidebar_Pad_X * 2)
    for h, hi in l.state.hosts {
        row := rect(x, y, row_w, px(l, Sidebar_Host_H))
        im.PushIDInt(10 + i32(hi))
        st := press(l, "##host", row, h.name, true)
        if st.hovered do fill(d, row, l.colors.hover, row_radius)
        if show_focus_ring(st) do stroke(d, row, l.colors.accent, row_radius, sc(l, Button_Focus_Stroke))

        glyph_center := im.Vec2{row.min.x + px(l, 16), center_y(row)}
        draw_host_glyph(l, d, glyph_center, px(l, 16), l.colors.text, h.id)
        if h.online {
            dot := im.Vec2{glyph_center.x + px(l, 6), glyph_center.y + px(l, 5)}
            im.DrawList_AddCircleFilled(d, dot, sc(l, 4.8), l.colors.surface, 0)
            im.DrawList_AddCircleFilled(d, dot, sc(l, 3.3), l.colors.ok, 0)
        }
        bolt_pad := px(l, 26) if h.thunderbolt else px(l, 8)
        text_mid(l, Rect{{row.min.x + px(l, 32), row.min.y}, {row.max.x - bolt_pad, row.max.y}}, row.min.x + px(l, 32), l.colors.text, h.name, Body_Font_Size, l.view.strong_font)
        if h.thunderbolt {
            draw_icon(l, d, {row.max.x - px(l, 15), center_y(row)}, px(l, 14), l.colors.accent, .Bolt)
        }
        if st.pressed do l.emit({kind = .Select_Host, host = h.id, host_index = hi})
        im.PopID()
        y += px(l, Sidebar_Host_H + Sidebar_Nav_Gap)

        for n in h.entries {
            nr := rect(x, y, row_w, px(l, Sidebar_Nav_H))
            enabled := nav_enabled(h, n)
            current := hi == l.state.selected_index && n == l.state.nav && enabled
            im.PushIDInt(100 + i32(hi) * 10 + i32(n))
            st2 := press(l, "##nav", nr, navname(n), enabled)
            if current {
                if l.view.appearance == .Light {
                    draw_soft_shadow(d, nr.min, nr.max, row_radius, sc(l, 1), sc(l, 2), 0.08, 3)
                }
                fill(d, nr, l.colors.selected, row_radius)
            } else if st2.hovered {
                fill(d, nr, l.colors.hover, row_radius)
            }
            if show_focus_ring(st2) do stroke(d, nr, l.colors.accent, row_radius, sc(l, Button_Focus_Stroke))
            col := l.colors.text if enabled else l.colors.faint
            draw_icon(l, d, {nr.min.x + px(l, 20), center_y(nr)}, px(l, 16), col, navicon(n))
            label := l.state.display_name if h.id == .Local && n == .Display else navname(n)
            badge_pad := px(l, 30) if (n == .Checklist && h.pending != nil) else px(l, 8)
            text_mid(l, Rect{{nr.min.x + px(l, 36), nr.min.y}, {nr.max.x - badge_pad, nr.max.y}}, nr.min.x + px(l, 36), col, label, Body_Font_Size)

            if n == .Checklist && h.pending != nil {
                pw := max(px(l, 18), measure(l.view.strong_font, Small_Font_Size, h.pending).x + px(l, 10))
                pr := rect(nr.max.x - px(l, 8) - pw, center_y(nr) - px(l, 9), pw, px(l, 18))
                fill(d, pr, l.colors.warn_soft, sc(l, 9))
                text_center(l, pr, l.colors.warn, h.pending, Small_Font_Size, l.view.strong_font)
            }
            if st2.pressed do l.emit({kind = .Select_Nav, host = h.id, host_index = hi, nav = n})
            im.PopID()
            y += px(l, Sidebar_Nav_H + Sidebar_Nav_Gap)
        }
        y += px(l, Sidebar_Group_Gap)
    }

    by := r.max.y - px(l, 24)
    fb := rect(x + px(l, 2), by - bw * 0.5, bw, bw)
    _ = icon_button(l, "##sidebar-filter", fb, .Filter, "筛选 · 暂未开放", false, false)

    theme_r := rect(r.max.x - px(l, Sidebar_Pad_X + 2) - bw, by - bw * 0.5, bw, bw)
    settings_r := rect(theme_r.min.x - px(l, 4) - bw, by - bw * 0.5, bw, bw)
    if l.view.overlay != nil {
        if icon_button(l, "##open-settings", settings_r, .Sliders, "设置 · Ctrl+,") do open_overlay(l.view.overlay, .Settings)
    } else {
        draw_icon(l, d, {center_x(settings_r), by}, px(l, 16), l.colors.muted, .Sliders)
    }
    im.PushIDInt(9)
    if icon_button(l, "##appearance", theme_r, .Theme, "切换浅色/深色", true, false) do emit0(l, .Toggle_Theme)
    im.PopID()
}

draw_caption :: proc(l: Board_Layout, r: Rect, work_x: f32) {
    d := im.GetWindowDrawList()
    h := selected_host(l.state)
    x := work_x + px(l, 14)
    cy := center_y(r)
    draw_host_glyph(l, d, {x + px(l, 8), cy}, px(l, 16), l.colors.text, h.id)
    tx := x + px(l, 24)
    text_mid(l, r, tx, l.colors.text, h.name, Body_Font_Size)
    mw := measure(nil, Body_Font_Size, h.name).x
    sep_x := tx + mw + px(l, 4)
    text_mid(l, r, sep_x, l.colors.text, "· ", Body_Font_Size)
    sep_w := measure(nil, Body_Font_Size, "· ").x
    text_mid(l, r, sep_x + sep_w, l.colors.text, navname(l.state.nav), Body_Font_Size)

    right := r.max.x
    cx := right - px(l, Caption_Action_Width * 3)
    split_v_x := cx - px(l, 24 + 32)
    split_h_x := split_v_x - px(l, 32)
    draw_icon(l, d, {split_h_x + px(l, 16), cy}, px(l, 15), l.colors.muted, .Split_H)
    draw_icon(l, d, {split_v_x + px(l, 16), cy}, px(l, 15), l.colors.muted, .Split_V)

    icons := [3]Icon{.Minimize, .Maximize, .Close}
    tips := [3]cstring{"最小化", "最大化或还原", "关闭到托盘"}
    kinds := [3]Intent_Kind{.Minimize, .Maximize_Toggle, .Close}
    if l.view.maximized do icons[1] = .Restore
    for i in 0..<3 {
        br := rect(cx + f32(i) * px(l, Caption_Action_Width), r.min.y, px(l, Caption_Action_Width), r.max.y - r.min.y)
        im.PushIDInt(300 + i32(i))
        st := press(l, "##caption", br, tips[i])
        close_hover := i == 2 && st.hovered
        if st.hovered || show_focus_ring(st) do fill(d, br, l.colors.err if close_hover else l.colors.hover)
        col := l.colors.on_accent if close_hover else l.colors.text
        draw_icon(l, d, {center_x(br), cy}, px(l, 14), col, icons[i])
        if st.pressed do emit0(l, kinds[i])
        im.PopID()
    }
}

draw_header :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    h := selected_host(l.state)
    x := r.min.x + px(l, Content_Pad_X)
    cy := center_y(r)
    im.DrawList_AddCircleFilled(d, {x + px(l, 4), cy}, sc(l, 4), l.colors.ok if h.online else l.colors.faint, 0)

    tx := x + px(l, 20)
    text_mid(l, r, tx, l.colors.text, h.name, Title_Font_Size, l.view.strong_font)
    mw := measure(l.view.strong_font, Title_Font_Size, h.name).x
    text_mid(l, r, tx + mw + px(l, Header_OS_Gap), l.colors.muted, h.os, Body_Font_Size)

    bw := px(l, Header_Action_W)
    mr := rect(r.max.x - px(l, Content_Pad_X) - bw, cy - bw * 0.5, bw, bw)
    br := rect(mr.min.x - px(l, 8) - bw, cy - bw * 0.5, bw, bw)
    im.PushIDInt(310)
    test_enabled := l.state.has_channels
    if icon_button(l, "##test", br, .Sync, "测试全部端点", test_enabled, false, true) do emit0(l, .Test_Endpoints)
    im.PopID()

    im.PushIDInt(311)
    _ = icon_button(l, "##more", mr, .More, "更多操作 · 暂未开放", false, false, true)
    im.PopID()
}

card_begin :: proc(l: Board_Layout, r: Rect, title: cstring, icon: Icon) {
    d := im.GetWindowDrawList()
    rad := sc(l, Card_Radius)
    if l.view.appearance == .Light {
        draw_soft_shadow(d, r.min, r.max, rad, sc(l, 1), sc(l, 2), 0.05, 3)
    }
    fill(d, r, l.colors.card, rad)
    stroke(d, r, l.colors.line, rad, sc(l, Hairline))

    x := r.min.x + px(l, Card_Pad_X)
    title_r := rect(x, r.min.y + px(l, 10), r.max.x - x - px(l, Card_Title_Right), px(l, 26))
    draw_icon(l, d, {x + px(l, 8), center_y(title_r)}, px(l, 16), l.colors.text, icon)
    text_mid(l, title_r, x + px(l, 24), l.colors.text, title, Body_Font_Size, l.view.strong_font)
}

card_icon_action :: proc(l: Board_Layout, id: int, r: Rect, icon: Icon, tip: cstring, kind: Intent_Kind, enabled: bool = true) {
    b := rect(r.max.x - px(l, Card_Pad_X + Card_Action_Size), r.min.y + px(l, 9), px(l, Card_Action_Size), px(l, Card_Action_Size))
    im.PushIDInt(i32(id))
    if icon_button(l, "##card-action", b, icon, tip, enabled, false) do emit0(l, kind)
    im.PopID()
}

channel_pill_content :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, w: f32, fg: u32, text: cstring, icon: Icon) {
    f := l.view.mono_font
    m := measure(f, Small_Font_Size, text)
    ty := center_y(r) - m.y * 0.5
    if w >= sc(l, Channel_Pill_Text_X) {
        draw_icon(l, d, {r.min.x + sc(l, Channel_Pill_Icon_X + Channel_Pill_Icon_Size * 0.5), center_y(r)}, sc(l, 13), fg, icon)
        text_x := r.min.x + sc(l, Channel_Pill_Text_X)
        clip_max_x := max(text_x, r.max.x - sc(l, Channel_Pill_Icon_X))
        text_clip(l, Rect{{text_x, r.min.y}, {clip_max_x, r.max.y}}, {text_x, ty}, fg, text, Small_Font_Size, f)
    } else {
        text_clip(l, r, {center_x(r) - m.x * 0.5, ty}, fg, text, Small_Font_Size, f)
    }
}

dashed :: proc(d: ^im.DrawList, x0, x1, y: f32, c: u32, dash, gap, thick: f32) {
    yy := math.round(y)
    x := math.round(x0)
    end := math.round(x1)
    for x < end {
        im.DrawList_AddLineH(d, x, min(x + dash, end), yy, c, thick)
        x += dash + gap
    }
}

link_icon :: proc(link: Link, filled := false) -> Icon {
    switch link {
    case .None: return .Network
    case .Thunderbolt: return .Bolt_Filled if filled else .Bolt
    case .Ethernet: return .Network
    case .Wifi: return .Wifi
    }
    return .Network
}

channel_body :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    box := px(l, Channel_Icon_Box)
    y := r.min.y + px(l, Channel_Topology_Y)
    endw := px(l, Channel_End_W)
    x0 := r.min.x + px(l, 32)
    x1 := r.max.x - px(l, 32) - box
    cy := y + px(l, 13)
    end_radius := sc(l, Channel_End_Radius)

    local_box := rect(x0, y, box, box)
    fill(d, local_box, l.colors.hover, end_radius)
    draw_host_glyph(l, d, {center_x(local_box), center_y(local_box)}, px(l, 22), l.colors.text, .Local)

    remote_box := rect(x1, y, box, box)
    fill(d, remote_box, l.colors.accent_soft, end_radius)
    draw_host_glyph(l, d, {center_x(remote_box), center_y(remote_box)}, px(l, 22), l.colors.accent, selected_host(l.state).id)

    label_y := y + box + px(l, 6)
    local_lr := rect(center_x(local_box) - endw * 0.5, label_y, endw, px(l, 18))
    text_center(l, local_lr, l.colors.text, "本机", Small_Font_Size)
    hn := selected_host(l.state).name
    remote_lr := rect(center_x(remote_box) - endw * 0.5, label_y, endw, px(l, 18))
    text_center(l, remote_lr, l.colors.text, hn, Small_Font_Size)

    lx0 := x0 + box + px(l, 28)
    lx1 := x1 - px(l, 28)
    hline(d, lx0, lx1, cy, l.colors.accent, sc(l, Topology_Stroke))

    active_text := l.state.active.address_rtt
    max_active := max(0, lx1 - lx0)
    if active_text != nil && len(active_text) > 0 {
        atw := measure(l.view.mono_font, Small_Font_Size, active_text).x
        aw := min(atw + px(l, Channel_Pill_Pad_X), max_active)
        ar := rect(center_x(r) - aw * 0.5, cy - px(l, Channel_Pill_H * 0.5), aw, px(l, Channel_Pill_H))
        fill(d, ar, l.colors.accent, (ar.max.y - ar.min.y) * 0.5)
        channel_pill_content(l, d, ar, aw, l.colors.on_accent, active_text, link_icon(l.state.active.link, true))
    }

    sy := cy + px(l, 40)
    standby_text := l.state.standby.address_rtt
    if standby_text != nil && len(standby_text) > 0 {
        dashed(d, lx0, lx1, sy, l.colors.track, sc(l, Channel_Dash), sc(l, Channel_Dash_Gap), sc(l, Channel_Standby_Stroke))
        stw := measure(l.view.mono_font, Small_Font_Size, standby_text).x
        sw := min(stw + px(l, Channel_Standby_Pad_X), max_active)
        sr := rect(center_x(r) - sw * 0.5, sy - px(l, Channel_Pill_H * 0.5), sw, px(l, Channel_Pill_H))
        fill(d, sr, l.colors.card, (sr.max.y - sr.min.y) * 0.5)
        stroke(d, sr, l.colors.line, (sr.max.y - sr.min.y) * 0.5, sc(l, Hairline))
        channel_pill_content(l, d, sr, sw, l.colors.muted, standby_text, link_icon(l.state.standby.link, false))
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
    mw := px(l, Monitor_Narrow_W if narrow else Monitor_W)
    mh := math.round(mw * Monitor_H / Monitor_W)
    x := r.min.x + px(l, Card_Pad_X)
    y := r.min.y + px(l, 48)

    mr := rect(x, y, mw, mh)
    screen_radius := sc(l, Monitor_Screen_Radius)
    fill(d, mr, l.colors.accent_soft, screen_radius)
    stroke(d, mr, l.colors.mono, screen_radius, sc(l, Monitor_Stroke))
    active_host := Host_Id.Local
    for inp, i in l.state.inputs {
        if inp.selected && i > 0 {
            active_host = .Mac
        }
    }
    draw_host_glyph(l, d, {center_x(mr), center_y(mr) - px(l, 8)}, px(l, 24), l.colors.accent, active_host)
    source := l.state.display_source if l.state.display_source != nil else ""
    nm_r := rect(mr.min.x + px(l, 6), center_y(mr) + px(l, 6), mw - px(l, 12), px(l, 18))
    text_center(l, nm_r, l.colors.accent, source, Small_Font_Size, l.view.strong_font)

    neck_w := px(l, Monitor_Neck_W)
    neck_h := px(l, Monitor_Neck_H)
    fill(d, rect(center_x(mr) - neck_w * 0.5, mr.max.y, neck_w, neck_h), l.colors.mono)
    base := px(l, Monitor_Base_W)
    fill(d, rect(center_x(mr) - base * 0.5, mr.max.y + neck_h, base, px(l, Monitor_Base_H)), l.colors.mono, sc(l, 2))

    rx := mr.max.x + px(l, Monitor_Row_Gap)
    rw := r.max.x - px(l, Card_Pad_X) - rx
    row_radius := sc(l, Input_Row_Radius)
    for inp, i in l.state.inputs {
        sel := inp.selected
        rr := rect(rx, y + px(l, Monitor_Screen_Inset) + f32(i) * px(l, Radio_Row_H + Display_Row_Gap), rw, px(l, Radio_Row_H))
        enabled := rw > sc(l, Display_Min_Row_W)
        im.PushIDInt(400 + i32(i))
        st := press(l, "##input", rr, inp.label, enabled)
        if sel {
            fill(d, rr, l.colors.accent_soft, row_radius)
        } else if st.hovered {
            fill(d, rr, l.colors.hover, row_radius)
        }
        stroke(d, rr, l.colors.accent if sel else l.colors.line, row_radius, sc(l, Hairline))
        if show_focus_ring(st) do stroke(d, rr, l.colors.accent, row_radius, sc(l, Focus_Stroke))

        cc := im.Vec2{rr.min.x + px(l, Input_Radio_Center_X), center_y(rr)}
        if sel {
            im.DrawList_AddCircleFilled(d, cc, sc(l, 7), l.colors.accent, 0)
            im.DrawList_AddCircleFilled(d, cc, sc(l, 3), l.colors.card, 0)
        } else {
            im.DrawList_AddCircle(d, cc, sc(l, 6.5), l.colors.track, 0, sc(l, 1.5))
        }
        row_host := Host_Id.Local if i == 0 else .Mac
        draw_host_glyph(l, d, {rr.min.x + px(l, Input_Row_Icon_X), center_y(rr)}, px(l, 16), l.colors.text, row_host)

        pw := measure(l.view.mono_font, Small_Font_Size, inp.port).x
        label_x := rr.min.x + px(l, Input_Row_Label_X)
        label_w := max(px(l, 4), rw - px(l, Input_Row_Port_W) - pw)
        lbl_font := l.view.strong_font if sel else nil
        text_mid(l, rect(label_x, rr.min.y, label_w, rr.max.y - rr.min.y), label_x, l.colors.text, inp.label, Body_Font_Size, lbl_font)
        port_rect := Rect{{rr.max.x - px(l, Input_Right_Gap) - pw - px(l, 4), rr.min.y}, {rr.max.x - px(l, Input_Right_Pad), rr.max.y}}
        text_right(l, port_rect, l.colors.muted, inp.port, Small_Font_Size, l.view.mono_font)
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
    radius := sc(l, 5)
    if sel {
        if l.view.appearance == .Light {
            draw_soft_shadow(d, r.min, r.max, radius, sc(l, 1), sc(l, 1.5), 0.08, 2)
        }
        fill(d, r, l.colors.card, radius)
    } else if st.hovered {
        fill(d, r, l.colors.surface, radius)
    }
    if show_focus_ring(st) do stroke(d, r, l.colors.accent, radius, sc(l, Hairline))
    draw_icon(l, d, {center_x(r), center_y(r)}, px(l, Icon_Small_Size), l.colors.text if sel else l.colors.muted, icon)
    if st.pressed do l.emit({kind = .Stream_Mode, mode = mode})
    im.PopID()
}

stream_body :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    x := r.min.x + px(l, Card_Pad_X)
    y := r.min.y + px(l, 50)
    pw := px(l, Preview_W)
    ph := px(l, Preview_H)
    pr := rect(x, y, pw, ph)
    radius := sc(l, Preview_Radius)

    if l.view.assets.stream_preview_tex._TexID != 0 {
        im.ImDrawList_AddImageRounded(d, l.view.assets.stream_preview_tex, pr.min, pr.max, {0, 0}, {1, 1}, l.colors.white, radius)
    } else {
        fill(d, pr, l.colors.preview_base, radius)
        fill(d, rect(x, y, pw, px(l, Preview_Top_Bar_H)), l.colors.preview_bar, radius, {.RoundCornersTopLeft, .RoundCornersTopRight})
        fill(d, rect(x + px(l, Preview_Back_X), y + px(l, Preview_Back_Y), px(l, Preview_Back_W), px(l, Preview_Back_H)), l.colors.preview_window_back, sc(l, 4))
        fill(d, rect(x + px(l, Preview_Front_X), y + px(l, Preview_Front_Y), px(l, Preview_Front_W), px(l, Preview_Front_H)), l.colors.preview_window_front, sc(l, 4))
    }

    cc := im.Vec2{center_x(pr), center_y(pr)}
    play_r := sc(l, Play_Diameter * 0.5)
    draw_circle_shadow(d, cc, play_r, sc(l, 2), sc(l, 8), 0.35, 6)
    im.DrawList_AddCircleFilled(d, cc, play_r, l.colors.accent, 0)
    draw_icon(l, d, {cc.x + sc(l, 1), cc.y}, px(l, Play_Icon_Size), l.colors.on_accent, .Play_Filled)

    im.PushIDInt(510)
    play_tip := l.state.stream_action_tip if l.state.stream_action_tip != nil else "开始串流"
    st := press(l, "##play", pr, play_tip, true)
    if st.hovered || show_focus_ring(st) do im.DrawList_AddCircle(d, cc, play_r + sc(l, Play_Hover_Ring_Extra), l.colors.on_accent, 0, sc(l, Channel_Standby_Stroke))
    if st.pressed do emit0(l, .Play)
    im.PopID()

    xx := pr.max.x + px(l, 16)
    text_x := xx + px(l, 23)
    maxw := max(px(l, 4), r.max.x - px(l, Card_Pad_X) - text_x)
    infos := [3]cstring{l.state.stream_resolution, l.state.sunshine, l.state.moonlight}
    icons := [3]Icon{.Monitor_Dashed, .Shield_Check, .Lock}
    icon_cols := [3]u32{l.colors.muted, l.colors.ok, l.colors.muted}
    for i in 0..<3 {
        row_r := rect(xx, y + px(l, 14 + f32(i) * 26), r.max.x - px(l, Card_Pad_X) - xx, px(l, 20))
        draw_icon(l, d, {xx + px(l, 8), center_y(row_r)}, px(l, 15), icon_cols[i], icons[i])
        f := l.view.mono_font if i == 0 else nil
        sz := f32(Small_Font_Size) if i == 0 else f32(Body_Font_Size)
        col := l.colors.mono if i == 0 else l.colors.text
        text_mid(l, Rect{{text_x, row_r.min.y}, {text_x + maxw, row_r.max.y}}, text_x, col, infos[i], sz, f)
    }
}

stream_card :: proc(l: Board_Layout, r: Rect) {
    card_begin(l, r, "串流", .Play)
    seg := rect(r.max.x - px(l, Card_Pad_X + Stream_Segmented_W), r.min.y + px(l, 9), px(l, Stream_Segmented_W), px(l, Stream_Segmented_H))
    fill(im.GetWindowDrawList(), seg, l.colors.hover, sc(l, Segmented_Control_Radius))
    mode_button(l, rect(seg.min.x + px(l, Stream_Segment_Inset), seg.min.y + px(l, Stream_Segment_Inset), px(l, Stream_Segment_W), px(l, Stream_Segment_H)), .Windowed, .Windowed, "窗口", 511)
    mode_button(l, rect(seg.min.x + px(l, Stream_Segment_Second_X), seg.min.y + px(l, Stream_Segment_Inset), px(l, Stream_Segment_W), px(l, Stream_Segment_H)), .Borderless, .Borderless, "无边框全屏", 512)
    stream_body(l, r)
}

draw_status :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    fill(d, r, l.colors.bg)
    hline(d, r.min.x, r.max.x, r.min.y, l.colors.line, sc(l, Hairline))

    x := r.min.x + px(l, Content_Pad_X)
    cy := center_y(r)
    dot := im.Vec2{x + px(l, 3.5), cy}
    im.DrawList_AddCircleFilled(d, dot, sc(l, 3.5), l.colors.ok if l.state.agent_connected else l.colors.warn, 0)
    text_mid(l, r, x + px(l, 16), l.colors.muted, "ws-agent", Small_Font_Size)

    if !l.state.agent_connected {
        tx := x + px(l, Status_Agent_X)
        text_mid(l, r, tx, l.colors.warn, "未运行", Small_Font_Size)
        br := rect(tx + px(l, Status_Start_X), cy - px(l, Status_Start_H * 0.5), px(l, Status_Start_W), px(l, Status_Start_H))
        im.PushIDInt(600)
        st := press(l, "##start-agent", br, "启动 ws-agent", true)
        fill(d, br, l.colors.hover, sc(l, Status_Pill_Radius))
        if show_focus_ring(st) do stroke(d, br, l.colors.accent, sc(l, Status_Pill_Radius), sc(l, Button_Focus_Stroke))
        text_center(l, br, l.colors.text if st.hovered else l.colors.faint, "启动 ws-agent", Small_Font_Size)
        if st.pressed do emit0(l, .Start_Agent)
        im.PopID()
    }

    ex := r.max.x - px(l, Content_Pad_X + 54)
    icons := [3]Icon{.Bolt, .Network, .Wifi}
    for i in 0..<3 {
        col := l.colors.accent if i == 0 && l.state.outlets[i] else l.colors.text
        if !l.state.outlets[i] do col = alpha(l.colors.muted, Muted_Disabled_Alpha)
        draw_icon(l, d, {ex + f32(i) * px(l, Status_Outlet_Gap), cy}, px(l, Icon_Small_Size), col, icons[i])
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
        sw := px(l, Sidebar_Width)
        top_inset := px(l, Caption_Top_Inset)
        d := im.GetWindowDrawList()
        // Outer shell background = surface (Rex nested-canvas style)
        fill(d, Rect{pos, {pos.x + size.x, pos.y + size.y}}, l.colors.surface)
        draw_sidebar(l, Rect{pos, {pos.x + sw, pos.y + size.y}})

        // Nested main canvas with 8px top gutter and 10px top-left rounded corner + crisp top/left border
        main_canvas := Rect{{pos.x + sw, pos.y + top_inset}, {pos.x + size.x, pos.y + size.y}}
        main_rad := sc(l, Card_Radius)
        fill(d, main_canvas, l.colors.bg, main_rad, {.RoundCornersTopLeft})
        // Draw clean 1px top & left border including the 10px top-left curve without bottom/right edges
        im.DrawList_PushClipRect(d, main_canvas.min, main_canvas.max, true)
        stroke(d, Rect{main_canvas.min, {main_canvas.max.x + px(l, 4), main_canvas.max.y + px(l, 4)}}, l.colors.divider, main_rad, max(1, px(l, Hairline)), {.RoundCornersTopLeft})
        im.DrawList_PopClipRect(d)

        work := Rect{{pos.x + sw, pos.y}, {pos.x + size.x, pos.y + size.y}}
        cap := Rect{{pos.x, pos.y + top_inset}, {pos.x + size.x, pos.y + top_inset + px(l, Caption_Height)}}
        draw_caption(l, cap, work.min.x)
        header := Rect{{work.min.x, pos.y + top_inset + px(l, Caption_Height + Content_Pad_Y)}, {work.max.x, pos.y + top_inset + px(l, Caption_Height + Content_Pad_Y + Header_H)}}
        draw_header(l, header)
        draw_cards(l, work)
        draw_status(l, Rect{{work.min.x + max(1, px(l, Hairline)), pos.y + size.y - px(l, Status_H)}, work.max})
        if l.view.overlay != nil do draw_overlay(l, Rect{pos, {pos.x + size.x, pos.y + size.y}})
    }
    im.End()
    im.PopStyleVar(2)
}
