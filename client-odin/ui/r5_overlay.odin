// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:strings"

import im "wsui_deps:imgui"

open_overlay :: proc(o: ^Overlay_View, page: Overlay_Page) {
    if o == nil do return
    old_page := o.page
    if page == .Switcher { o.switch_filter = {}; o.switch_selected = -1; o.focus_switch = true }
    if page == .Settings do o.settings_filter = {}
    if page == .Policies {
        o.settings_filter = {}
        o.policy_synced = false
        o.policy_combo_open = false
    }
    if page != .Discover && old_page == .Discover {
        discover_close_pair(o)
    }
    if page == .Ssh && old_page != .Ssh {
        o.ssh_target = {}
        o.install_daemon = true
        o.pair_sunshine = true
        o.focus_target = true
    }
    if page == .Endpoints && (old_page == .None || old_page == .Switcher || old_page == .Settings) {
        reset_endpoint_draft(o)
    }
    o.page = page
    o.open_requested = old_page == .None
}

overlay_page_entered :: proc(old_page, page, target: Overlay_Page) -> bool {
    return old_page != target && page == target
}

ascii_lower :: proc(c: u8) -> u8 { return c + 32 if c >= 'A' && c <= 'Z' else c }

filter_matches :: proc(query, text: string) -> bool {
    if len(query) == 0 do return true
    if len(query) > len(text) do return false
    for start in 0..=len(text)-len(query) {
        ok := true
        for j in 0..<len(query) {
            if ascii_lower(text[start+j]) != ascii_lower(query[j]) { ok = false; break }
        }
        if ok do return true
    }
    return false
}

buf_string :: proc(b: ^[256]u8) -> string { return string(cstring(&b[0])) }

overlay_press :: proc(l: Board_Layout, id: cstring, r: Rect, tip: cstring, enabled: bool) -> Button_State {
    if enabled do return press(l, id, r, tip, true)
    im.BeginDisabled()
    im.SetCursorScreenPos(r.min)
    _ = im.InvisibleButton(id, {r.max.x-r.min.x, r.max.y-r.min.y}, {.EnableNav})
    hovered := im.IsItemHovered({.AllowWhenDisabled})
    if hovered && tip != nil do im.SetTooltip("%s", tip)
    im.EndDisabled()
    return {false, hovered, false}
}

switcher_open_ssh :: proc(o: ^Overlay_View) {
    query := buf_string(&o.switch_filter)
    start := 5 if strings.has_prefix(query, "ssh://") else 0
    n := min(len(query)-start, len(o.ssh_target)-1)
    o.ssh_target = {}
    for i in 0..<n do o.ssh_target[i] = query[start+i]
    target := o.ssh_target
    open_overlay(o,.Ssh)
    o.ssh_target = target
    o.focus_target = true
}

switcher_matches :: proc(l: Board_Layout, query: string, out: []int) -> int {
    count := 0
    for a, i in l.state.quick_actions {
        valid_host := a.host_index >= 0 && a.host_index < len(l.state.hosts)
        if !valid_host do continue
        host_match := filter_matches(query, string(l.state.hosts[a.host_index].name))
        if (host_match || filter_matches(query, string(a.title))) && count < len(out) {
            out[count] = i
            count += 1
        }
    }
    return count
}

keycap :: proc(l: Board_Layout, r: Rect, text: cstring) {
    d := im.GetWindowDrawList()
    w := measure(nil, Small_Font_Size, text).x + px(l, Switcher_Keycap_Pad_X)
    kr := rect(r.max.x - px(l, Switcher_Keycap_Right) - w, center_y(r) - px(l, 11), w, px(l, 22))
    fill(d, kr, l.colors.card, sc(l, Switcher_Keycap_Radius))
    stroke(d, kr, l.colors.line, sc(l, Switcher_Keycap_Radius), sc(l, Hairline))
    text_center(l, kr, l.colors.muted, text, Small_Font_Size)
}

enter_keycap :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    w := px(l, Switcher_Enter_Keycap_W)
    kr := rect(r.max.x - px(l, Switcher_Keycap_Right) - w, center_y(r) - px(l, 11), w, px(l, 22))
    fill(d, kr, l.colors.card, sc(l, Switcher_Keycap_Radius))
    stroke(d, kr, l.colors.line, sc(l, Switcher_Keycap_Radius), sc(l, Hairline))
    draw_icon(l, d, {center_x(kr), center_y(kr)}, px(l, 13), l.colors.muted, .Enter_Key)
}

draw_switcher :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    d := im.GetWindowDrawList()
    pad := px(l, Switcher_Pad)
    // Seamless full-bleed top search bar matching Switcher.png (no blue outline or double box)
    sr := rect(r.min.x + pad, r.min.y + pad, r.max.x - r.min.x - pad * 2, px(l, Switcher_Search_H))
    fill(d, sr, l.colors.card, sc(l, 6))
    stroke(d, sr, l.colors.line, sc(l, 6), sc(l, Hairline))
    submit, _ := styled_input(
        l, "##switch-filter", sr, &o.switch_filter[0], len(o.switch_filter),
        "筛选或添加…", l.colors.line, px(l, 12), px(l, 12),
        &o.focus_switch, {.EnterReturnsTrue}, nil, Body_Font_Size, 0, false,
    )
    query := buf_string(&o.switch_filter)
    found := make([]int, len(l.state.quick_actions), context.temp_allocator)
    count := switcher_matches(l, query, found)
    total := count + 1
    if o.switch_selected < 0 do o.switch_selected = 0
    if im.IsKeyPressed(.DownArrow, true) do o.switch_selected = (o.switch_selected + 1) % total
    if im.IsKeyPressed(.UpArrow, true) do o.switch_selected = (o.switch_selected + total - 1) % total
    if o.switch_selected >= total do o.switch_selected = 0

    x := r.min.x + pad
    width := r.max.x - r.min.x - pad * 2
    list_top := sr.max.y + px(l, Switcher_Group_Gap)
    list_h := r.max.y - pad - list_top
    groups := 0
    present := make([]bool, len(l.state.hosts), context.temp_allocator)
    for mi in 0..<count {
        a := l.state.quick_actions[found[mi]]
        present[a.host_index] = true
    }
    for v in present do if v do groups += 1
    virtual_h := f32(count) * px(l, Switcher_Action_H) + f32(groups) * px(l, Switcher_Group_H + Switcher_Group_Gap) + px(l, Switcher_Group_Gap + Switcher_Footer_H)
    need_scroll := virtual_h > list_h + px(l, Hairline)
    child_flags := im.WindowFlags{.NoBackground} if need_scroll else im.WindowFlags{.NoBackground, .NoScrollbar, .NoScrollWithMouse}
    im.SetCursorScreenPos({x, list_top})
    activate := -1
    ordered := make([]int, len(l.state.quick_actions), context.temp_allocator)
    written := 0
    if im.BeginChild("##switcher-scroll", {width, list_h}, {}, child_flags) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        yy := origin.y
        ordinal := 0
        for host_index in 0..<len(l.state.hosts) {
            group_count := 0
            for mi in 0..<count do if l.state.quick_actions[found[mi]].host_index == host_index do group_count += 1
            if group_count == 0 do continue
            host := l.state.hosts[host_index]
            gr := rect(x, yy, width, px(l, Switcher_Group_H))
            draw_host_glyph(l, cd, {gr.min.x + px(l, Switcher_Group_Icon_X), center_y(gr)}, px(l, 13), l.colors.muted, host.id)
            text_mid(l, gr, gr.min.x + px(l, Switcher_Group_Text_X), l.colors.muted, host.name, Small_Font_Size)
            yy += px(l, Switcher_Group_H)
            for mi in 0..<count {
                a := l.state.quick_actions[found[mi]]
                if a.host_index != host_index do continue
                rr := rect(x, yy, width, px(l, Switcher_Action_H))
                enabled := true
                im.PushIDInt(i32(found[mi]))
                st := overlay_press(l, "##sw-action", rr, nil, enabled)
                im.PopID()
                if st.hovered && (im.GetIO().MouseDelta.x != 0 || im.GetIO().MouseDelta.y != 0) do o.switch_selected = ordinal
                if ordinal == o.switch_selected do fill(cd, rr, l.colors.hover, sc(l, Overlay_Field_Radius))
                ic := Icon.Monitor if a.kind == .Input else (Icon.Play if a.kind == .Stream else (Icon.Download if a.kind == .Pull_File else Icon.Checklist))
                col := l.colors.text if enabled else l.colors.faint
                draw_icon(l, cd, {rr.min.x + px(l, Switcher_Row_Icon_X), center_y(rr)}, px(l, Icon_Normal_Size), l.colors.text, ic)
                text_mid(l, rr, rr.min.x + px(l, Switcher_Row_Text_X), col, a.title, Body_Font_Size)
                if a.meta != nil {
                    meta_r := Rect{{rr.max.x - px(l, Switcher_File_Meta_W), rr.min.y}, {rr.max.x - px(l, Switcher_Keycap_Right), rr.max.y}}
                    text_right(l, meta_r, l.colors.faint, a.meta, Small_Font_Size)
                }
                if a.current do draw_icon(l, cd, {rr.max.x - px(l, Switcher_Check_Right), center_y(rr)}, px(l, 15), l.colors.text, .Check)
                if a.shortcut != nil do keycap(l, rr, a.shortcut)
                if a.kind == .Stream && ordinal == o.switch_selected do enter_keycap(l, rr)
                if a.kind == .Checklist && host.pending != nil {
                    pw := max(px(l, 18), measure(l.view.strong_font, Small_Font_Size, host.pending).x + px(l, 10))
                    pr := rect(rr.max.x - px(l, Switcher_Keycap_Right) - pw, center_y(rr) - px(l, 9), pw, px(l, 18))
                    fill(cd, pr, l.colors.warn_soft, sc(l, 9))
                    text_center(l, pr, l.colors.warn, host.pending, Small_Font_Size, l.view.strong_font)
                }
                if st.pressed do activate = found[mi]
                ordered[written] = found[mi]
                written += 1
                ordinal += 1
                yy += px(l, Switcher_Action_H)
            }
            yy += px(l, Switcher_Group_Gap)
        }
        hline(cd, r.min.x, r.max.x, yy, l.colors.line, sc(l, Hairline))
        yy += px(l, Switcher_Group_Gap)
        fr := rect(x, yy, width, px(l, Switcher_Footer_H))
        fsts := overlay_press(l, "##sw-add", fr, nil if l.state.onboarding_available else "暂未开放", l.state.onboarding_available)
        if fsts.hovered && (im.GetIO().MouseDelta.x != 0 || im.GetIO().MouseDelta.y != 0) do o.switch_selected = count
        if fsts.pressed && l.state.onboarding_available { switcher_open_ssh(o); l.emit({kind = .Bootstrap_Open}) }
        if count == o.switch_selected do fill(cd, fr, l.colors.hover, sc(l, Overlay_Field_Radius))
        draw_icon(l, cd, {fr.min.x + px(l, Switcher_Row_Icon_X), center_y(fr)}, px(l, Icon_Normal_Size), l.colors.text, .Plus)
        text_mid(l, fr, fr.min.x + px(l, Switcher_Row_Text_X), l.colors.text if l.state.onboarding_available else l.colors.faint, "添加主机", Body_Font_Size)
        keycap(l, fr, "Ctrl+Shift+N")
        yy += px(l, Switcher_Footer_H)
        im.SetCursorScreenPos(origin)
        im.Dummy({width, yy - origin.y})
    }
    im.EndChild()
    if activate < 0 && (submit || (!im.IsAnyItemActive() && im.IsKeyPressed(.Enter, false))) {
        if strings.has_prefix(query, "ssh://") {
            if l.state.onboarding_available {
                switcher_open_ssh(o)
                l.emit({kind = .Bootstrap_Open})
            }
        } else if o.switch_selected < count && o.switch_selected < written {
            activate = ordered[o.switch_selected]
        } else if o.switch_selected == count && l.state.onboarding_available {
            switcher_open_ssh(o)
            l.emit({kind = .Bootstrap_Open})
        }
    }
    if activate >= 0 {
        a := l.state.quick_actions[activate]
        if a.kind == .Checklist {
            open_overlay(o, .Endpoints)
            l.emit({kind = .Quick_Action, quick_action = a})
        } else if a.kind == .Pull_File {
            l.emit({kind = .Clipboard_Pull_File, file_id = a.file_id, file_index = 2, host_index = a.host_index})
            o.page = .None
            im.CloseCurrentPopup()
        } else {
            l.emit({kind = .Quick_Action, quick_action = a})
            o.page = .None
            im.CloseCurrentPopup()
        }
    }
}

switcher_height :: proc(l: Board_Layout, o: ^Overlay_View) -> f32 {
    found := make([]int, len(l.state.quick_actions), context.temp_allocator)
    query := buf_string(&o.switch_filter)
    rows := switcher_matches(l, query, found)
    groups := 0
    present := make([]bool, len(l.state.hosts), context.temp_allocator)
    for mi in 0..<rows do present[l.state.quick_actions[found[mi]].host_index] = true
    for v in present do if v do groups += 1
    return px(l, Switcher_Pad * 2 + Switcher_Search_H + Switcher_Footer_H + Switcher_Group_Gap * f32(groups + 2)) + f32(rows) * px(l, Switcher_Action_H) + f32(groups) * px(l, Switcher_Group_H)
}

draw_overlay :: proc(l: Board_Layout, screen: Rect) {
    o := l.view.overlay
    if o == nil do return
    io := im.GetIO()
    if l.state.onboarding_available && io.KeyCtrl && io.KeyShift && im.IsKeyPressed(.N, false) && (o.page == .None || o.page == .Switcher) {
        o.ssh_target = {}
        open_overlay(o, .Ssh)
        l.emit({kind = .Bootstrap_Open})
    }
    if o.page == .None && io.KeyCtrl && !io.KeyShift && im.IsKeyPressed(.K, false) do open_overlay(o, .Switcher)
    if o.page == .None do return
    if o.open_requested {
        o.open_requested = false
        im.OpenPopup("##r5-overlay")
    }
    is_switcher := o.page == .Switcher
    ww := min(px(l, Switcher_W if is_switcher else Overlay_W), screen.max.x - screen.min.x - px(l, Overlay_Margin * 2))
    hh := switcher_height(l, o) if is_switcher else min(px(l, Overlay_H), screen.max.y - screen.min.y - px(l, Overlay_Margin * 2))
    hh = min(hh, screen.max.y - screen.min.y - px(l, Overlay_Margin * 2))
    pos := im.Vec2{snap(center_x(screen) - ww * 0.5), snap(center_y(screen) - hh * 0.5)}
    if is_switcher do pos.y = snap(min(screen.min.y + px(l, Switcher_Top), screen.max.y - hh - px(l, Overlay_Margin)))
    im.SetNextWindowPos(pos, .Always)
    im.SetNextWindowSize({ww, hh}, .Always)
    im.PushStyleColor(.ModalWindowDimBg, l.colors.quick_scrim if is_switcher else l.colors.scrim)
    im.PushStyleColor(.PopupBg, l.colors.clear)
    im.PushStyleColor(.Border, l.colors.clear)
    im.PushStyleVarVec2(.WindowPadding, {})
    im.PushStyleVar(.PopupRounding, sc(l, Card_Radius))
    im.PushStyleVar(.PopupBorderSize, 0)
    open := im.BeginPopupModal("##r5-overlay", nil, {.NoTitleBar, .NoMove, .NoResize, .NoSavedSettings, .NoScrollbar, .NoScrollWithMouse})
    if open {
        defer im.EndPopup()
        wp := im.GetWindowPos(); ws := im.GetWindowSize()
        r := Rect{wp, {wp.x + ws.x, wp.y + ws.y}}
        d := im.GetWindowDrawList()
        rad := sc(l, 12 if is_switcher else Card_Radius)
        // Wide feathered drop shadow bleeding cleanly outside modal bounds above scrim
        im.DrawList_PushClipRectFullScreen(d)
        if is_switcher {
            draw_soft_shadow(d, r.min, r.max, rad, sc(l, 16), sc(l, 32), 0.22, 10)
        } else {
            draw_soft_shadow(d, r.min, r.max, rad, sc(l, 22), sc(l, 44), 0.24, 12)
        }
        im.DrawList_PopClipRect(d)
        fill(d, r, l.colors.switcher_bg if is_switcher else l.colors.dialog, rad)
        stroke(d, r, l.colors.line, rad, sc(l, Hairline))
        if im.IsKeyPressed(.Escape, false) && (is_switcher || (!im.IsAnyItemActive() && !o.endpoint_combo_open && !o.settings_file_combo_open && !o.policy_combo_open)) && im.IsWindowFocused(im.FOCUSED_FLAGS_ROOT_AND_CHILD_WINDOWS) {
            if o.page == .Ssh || o.page == .Endpoints || o.page == .Discover { onboarding_close(l, o) } else { o.page = .None; im.CloseCurrentPopup() }
        }
        #partial switch o.page {
        case .Switcher: draw_switcher(l, o, r)
        case .Settings: draw_clipboard_settings(l, o, r)
        case .Policies: draw_policies(l, o, r)
        case .Ssh, .Endpoints: draw_onboarding(l, o, r)
        case .Discover: draw_discover(l, o, r)
        case:
        }
    } else if o.page != .None {
        if o.page == .Discover do discover_close_pair(o)
        o.page = .None
    }
    im.PopStyleVar(3)
    im.PopStyleColor(3)
}
