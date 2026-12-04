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
    w := measure(nil, Small_Font_Size, text).x + sc(l, Switcher_Keycap_Pad_X)
    kr := rect(r.max.x-sc(l, Switcher_Keycap_Right)-w, center_y(r)-sc(l, Switcher_Keycap_H*0.5), w, sc(l, Switcher_Keycap_H))
    fill(d, kr, l.colors.card, sc(l, Switcher_Keycap_Radius))
    stroke(d, kr, l.colors.line, sc(l, Switcher_Keycap_Radius), sc(l, Hairline))
    text_clip(l, kr, {center_x(kr)-measure(nil, Small_Font_Size, text).x*0.5, center_y(kr)-sc(l, Switcher_Keycap_Text_Y)}, l.colors.muted, text, Small_Font_Size)
}

enter_keycap :: proc(l: Board_Layout, r: Rect) {
    d := im.GetWindowDrawList()
    w := sc(l, Switcher_Enter_Keycap_W)
    kr := rect(r.max.x-sc(l, Switcher_Keycap_Right)-w, center_y(r)-sc(l, Switcher_Keycap_H*0.5), w, sc(l, Switcher_Keycap_H))
    fill(d, kr, l.colors.card, sc(l, Switcher_Keycap_Radius))
    stroke(d, kr, l.colors.line, sc(l, Switcher_Keycap_Radius), sc(l, Hairline))
    draw_icon(l, d, {center_x(kr), center_y(kr)}, sc(l, Icon_Small_Size), l.colors.muted, .Enter_Key)
}

draw_switcher :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    x := r.min.x+sc(l, Switcher_Pad); y := r.min.y+sc(l, Switcher_Pad)
    width := r.max.x-r.min.x-sc(l, Switcher_Pad*2)
    sr := rect(x, y, width, sc(l, Switcher_Search_H))
    d := im.GetWindowDrawList()
    stroke(d, sr, l.colors.line, sc(l, Overlay_Field_Radius), sc(l, Overlay_Input_Stroke))
    im.SetCursorScreenPos({sr.min.x+sc(l, Overlay_Field_Pad), sr.min.y+sc(l, Switcher_Input_Text_Y)})
    im.SetNextItemWidth(sr.max.x-sr.min.x-sc(l, Overlay_Field_Pad*2))
    if o.focus_switch { im.SetKeyboardFocusHere(); o.focus_switch = false }
    im.PushStyleColor(.FrameBg, l.colors.card)
    submit := im.InputTextWithHint("##switch-filter", "筛选或添加…", cstring(&o.switch_filter[0]), len(o.switch_filter), {.EnterReturnsTrue})
    im.PopStyleColor()
    query := buf_string(&o.switch_filter)
    found := make([]int, len(l.state.quick_actions), context.temp_allocator)
    count := switcher_matches(l, query, found)
    total := count+1
    if o.switch_selected < 0 do o.switch_selected = 0
    if im.IsKeyPressed(.DownArrow, true) do o.switch_selected = (o.switch_selected+1)%total
    if im.IsKeyPressed(.UpArrow, true) do o.switch_selected = (o.switch_selected+total-1)%total
    if o.switch_selected >= total do o.switch_selected = 0

    list_top := sr.max.y+sc(l, Switcher_Group_Gap)
    list_h := r.max.y-sc(l, Switcher_Pad)-list_top
    groups := 0
    present := make([]bool, len(l.state.hosts), context.temp_allocator)
    for mi in 0..<count {
        a := l.state.quick_actions[found[mi]]
        present[a.host_index] = true
    }
    for v in present do if v do groups += 1
    virtual_h := f32(count)*sc(l, Switcher_Action_H)+f32(groups)*sc(l, Switcher_Group_H+Switcher_Group_Gap)+sc(l, Switcher_Group_Gap+Switcher_Footer_H)
    need_scroll := virtual_h > list_h+sc(l, Hairline)
    child_flags := im.WindowFlags{.NoBackground} if need_scroll else im.WindowFlags{.NoBackground,.NoScrollbar,.NoScrollWithMouse}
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
            gr := rect(x, yy, width, sc(l, Switcher_Group_H))
            paint_host_glyph(cd, {gr.min.x+sc(l, Switcher_Group_Icon_X), center_y(gr)}, sc(l, Switcher_Group_Icon_Size), l.scale, l.colors.muted, host.id)
            text_clip(l, gr, {gr.min.x+sc(l, Switcher_Group_Text_X), center_y(gr)-sc(l, Switcher_Group_Text_Y)}, l.colors.muted, host.name, Small_Font_Size)
            yy += sc(l, Switcher_Group_H)
            for mi in 0..<count {
                a := l.state.quick_actions[found[mi]]
                if a.host_index != host_index do continue
                rr := rect(x, yy, width, sc(l, Switcher_Action_H))
                enabled := true
                im.PushIDInt(i32(found[mi]))
                st := overlay_press(l, "##sw-action", rr, nil, enabled)
                im.PopID()
                if st.hovered && (im.GetIO().MouseDelta.x != 0 || im.GetIO().MouseDelta.y != 0) do o.switch_selected = ordinal
                if ordinal == o.switch_selected do fill(cd, rr, l.colors.hover, sc(l, Overlay_Field_Radius))
                ic := Icon.Monitor if a.kind == .Input else (Icon.Play if a.kind == .Stream else (Icon.File if a.kind == .Pull_File else Icon.Checklist))
                col := l.colors.text if enabled else l.colors.faint
                draw_icon(l, cd, {rr.min.x+sc(l, Switcher_Row_Icon_X), center_y(rr)}, sc(l, Icon_Normal_Size), l.colors.muted, ic)
                text_clip(l, rr, {rr.min.x+sc(l, Switcher_Row_Text_X), center_y(rr)-sc(l, Switcher_Row_Text_Y)}, col, a.title, Small_Font_Size)
                if a.meta != nil {
                    meta_r := Rect{{rr.max.x-sc(l,Switcher_File_Meta_W),rr.min.y},{rr.max.x-sc(l,Switcher_Keycap_Right),rr.max.y}}
                    text_right(l,meta_r,l.colors.faint,a.meta,Small_Font_Size)
                }
                if a.current do draw_icon(l, cd, {rr.max.x-sc(l, Switcher_Check_Right), center_y(rr)}, sc(l, Icon_Normal_Size), l.colors.text, .Check)
                if a.shortcut != nil do keycap(l, rr, a.shortcut)
                if a.kind == .Stream && ordinal == o.switch_selected do enter_keycap(l, rr)
                if a.kind == .Checklist && host.pending != nil {
                    pr := rect(rr.max.x-sc(l, Switcher_Pending_Right), center_y(rr)-sc(l, Switcher_Keycap_H*0.5), sc(l, Switcher_Pending_W), sc(l, Switcher_Keycap_H))
                    fill(cd, pr, l.colors.warn_soft, sc(l, Switcher_Keycap_H*0.5))
                    text_clip(l, pr, {center_x(pr)-measure(nil, Small_Font_Size, host.pending).x*0.5, center_y(pr)-sc(l, Switcher_Pending_Text_Y)}, l.colors.warn, host.pending, Small_Font_Size)
                }
                if st.pressed do activate = found[mi]
                ordered[written] = found[mi]
                written += 1
                ordinal += 1
                yy += sc(l, Switcher_Action_H)
            }
            yy += sc(l, Switcher_Group_Gap)
        }
        hline(cd, x, x+width, yy, l.colors.line, sc(l, Hairline))
        yy += sc(l, Switcher_Group_Gap)
        fr := rect(x, yy, width, sc(l, Switcher_Footer_H))
        fsts := overlay_press(l, "##sw-add", fr, nil if l.state.onboarding_available else "暂未开放", l.state.onboarding_available)
        if fsts.hovered && (im.GetIO().MouseDelta.x != 0 || im.GetIO().MouseDelta.y != 0) do o.switch_selected = count
        if fsts.pressed && l.state.onboarding_available { switcher_open_ssh(o); l.emit({kind = .Bootstrap_Open}) }
        if count == o.switch_selected do fill(cd, fr, l.colors.hover, sc(l, Overlay_Field_Radius))
        draw_icon(l, cd, {fr.min.x+sc(l, Switcher_Row_Icon_X), center_y(fr)}, sc(l, Icon_Normal_Size), l.colors.muted, .Plus)
        text_clip(l, fr, {fr.min.x+sc(l, Switcher_Row_Text_X), center_y(fr)-sc(l, Switcher_Row_Text_Y)}, l.colors.faint, "添加主机", Small_Font_Size)
        keycap(l, fr, "Ctrl+Shift+N")
        yy += sc(l, Switcher_Footer_H)
        im.SetCursorScreenPos(origin)
        im.Dummy({width, yy-origin.y})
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
            l.emit({kind=.Quick_Action, quick_action=a})
        } else if a.kind == .Pull_File {
            l.emit({kind=.Clipboard_Pull_File,file_id=a.file_id,file_index=2,host_index=a.host_index})
            o.page = .None
            im.CloseCurrentPopup()
        } else {
            l.emit({kind=.Quick_Action, quick_action=a})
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
    return sc(l, Switcher_Pad*2+Switcher_Search_H+Switcher_Footer_H+Switcher_Group_Gap*f32(groups+2)) + f32(rows)*sc(l, Switcher_Action_H) + f32(groups)*sc(l, Switcher_Group_H)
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
    ww := min(sc(l, Switcher_W if o.page == .Switcher else Overlay_W), screen.max.x-screen.min.x-sc(l, Overlay_Margin*2))
    hh := switcher_height(l, o) if o.page == .Switcher else min(sc(l, Overlay_H), screen.max.y-screen.min.y-sc(l, Overlay_Margin*2))
    hh = min(hh, screen.max.y-screen.min.y-sc(l, Overlay_Margin*2))
    pos := im.Vec2{center_x(screen)-ww*0.5, center_y(screen)-hh*0.5}
    if o.page == .Switcher do pos.y = min(screen.min.y+sc(l, Switcher_Top), screen.max.y-hh-sc(l, Overlay_Margin))
    im.SetNextWindowPos(pos, .Always)
    im.SetNextWindowSize({ww, hh}, .Always)
    im.PushStyleColor(.ModalWindowDimBg, l.colors.quick_scrim if o.page == .Switcher else l.colors.scrim)
    im.PushStyleColor(.PopupBg, l.colors.dialog)
    im.PushStyleVarVec2(.WindowPadding, {})
    im.PushStyleVar(.PopupRounding, sc(l, Card_Radius))
    open := im.BeginPopupModal("##r5-overlay", nil, {.NoTitleBar,.NoMove,.NoResize,.NoSavedSettings,.NoScrollbar,.NoScrollWithMouse})
    if open {
        defer im.EndPopup()
        wp := im.GetWindowPos(); ws := im.GetWindowSize()
        r := Rect{wp, {wp.x+ws.x, wp.y+ws.y}}
        stroke(im.GetWindowDrawList(), r, l.colors.line, sc(l, Card_Radius), sc(l, Hairline))
        if im.IsKeyPressed(.Escape, false) && (o.page == .Switcher || (!im.IsAnyItemActive() && !o.endpoint_combo_open && !o.settings_file_combo_open && !o.policy_combo_open)) && im.IsWindowFocused(im.FOCUSED_FLAGS_ROOT_AND_CHILD_WINDOWS) {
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
    im.PopStyleVar(2)
    im.PopStyleColor(2)
}
