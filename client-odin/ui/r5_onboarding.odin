// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

onboard_buffer_text :: proc(buf: ^u8) -> string { return string(cstring(buf)) }

onboard_button :: proc(l: Board_Layout, id: cstring, r: Rect, label: cstring, icon: Icon, primary, enabled: bool, tip: cstring = nil) -> bool {
    d := im.GetWindowDrawList()
    bg := l.colors.accent if primary && enabled else (l.colors.hover if enabled else l.colors.card)
    fg := l.colors.on_accent if primary && enabled else (l.colors.text if enabled else l.colors.faint)
    fill(d, r, bg, sc(l, Overlay_Field_Radius))
    if !primary do stroke(d, r, l.colors.line, sc(l, Overlay_Field_Radius), sc(l, Hairline))
    st := press(l, id, r, tip, enabled)
    tw := measure(nil, Small_Font_Size, label).x if label != nil else 0
    iw := sc(l, Icon_Small_Size)
    total := tw + (iw+sc(l, Onboard_Button_Icon_Gap) if label != nil else iw)
    x := center_x(r)-total*0.5
    if label != nil {
        draw_icon(l,d,{x+iw*0.5,center_y(r)},iw,fg,icon)
        x += iw+sc(l,Onboard_Button_Icon_Gap)
    } else do draw_icon(l,d,{center_x(r),center_y(r)},iw,fg,icon)
    if label != nil do text_clip(l,r,{x,center_y(r)-sc(l,Endpoint_Text_Y)},fg,label,Small_Font_Size)
    return st.pressed
}

onboard_input :: proc(l: Board_Layout, id: cstring, r: Rect, buf: ^u8, cap: int, hint: cstring, focus: ^bool) -> bool {
    d := im.GetWindowDrawList()
    fill(d,r,l.colors.card,sc(l,Overlay_Field_Radius))
    stroke(d,r,l.colors.line,sc(l,Overlay_Field_Radius),sc(l,Overlay_Input_Stroke))
    im.SetCursorScreenPos({r.min.x+sc(l,Onboard_Input_Pad_X),r.min.y+sc(l,Onboard_Input_Text_Y)})
    im.SetNextItemWidth(r.max.x-r.min.x-sc(l,Onboard_Input_Pad_X*2))
    if focus != nil && focus^ { im.SetKeyboardFocusHere(); focus^ = false }
    return im.InputTextWithHint(id,hint,cstring(buf),uint(cap),{.EnterReturnsTrue})
}

onboard_left :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> Rect {
    d := im.GetWindowDrawList(); sw := sc(l,Overlay_Side_W)
    side := Rect{r.min,{r.min.x+sw,r.max.y}}
    fill(d,side,l.colors.dialog_side,sc(l,Card_Radius))
    im.DrawList_AddLineV(d,side.max.x,side.min.y,side.max.y,l.colors.line,sc(l,Hairline))
    names := [3]cstring{"SSH 引导","端点","局域网发现"}
    icons := [3]Icon{.Terminal,.Network,.Wifi}
    ssh_busy := l.state.onboarding.ssh.phase == .Running || l.state.onboarding.ssh.phase == .Needs_Confirmation
    x := side.min.x+sc(l,Overlay_Side_Pad); w := sw-sc(l,Overlay_Side_Pad*2); y := side.min.y+sc(l,Onboard_Tab_Top)
    for i in 0..<3 {
        rr := rect(x,y+f32(i)*sc(l,Onboard_Tab_H+Overlay_Tab_Gap),w,sc(l,Onboard_Tab_H))
        selected := (i == 0 && o.page == .Ssh) || (i == 1 && o.page == .Endpoints) || (i == 2 && o.page == .Discover)
        if selected do fill(d,rr,l.colors.hover,sc(l,Overlay_Field_Radius))
        enabled := i == 0 || (i == 1 && l.state.onboarding.has_spki && !ssh_busy) || i == 2
        col := l.colors.text if selected else (l.colors.muted if enabled else l.colors.faint)
        draw_icon(l,d,{rr.min.x+sc(l,Settings_Tab_Icon_X),center_y(rr)},sc(l,Icon_Normal_Size),col,icons[i])
        text_clip(l,rr,{rr.min.x+sc(l,Settings_Tab_Text_X),center_y(rr)-sc(l,Settings_Row_Text_Y)},col,names[i],Small_Font_Size)
        im.PushIDInt(i32(930+i))
        if i == 0 && press(l,"##onboard-tab",rr,nil,true).pressed && !selected {
            open_overlay(o,.Ssh)
            l.emit({kind=.Bootstrap_Open})
        }
        if i == 1 && press(l,"##onboard-tab",rr,nil,enabled).pressed && !selected do open_overlay(o,.Endpoints)
        if i == 2 && press(l,"##onboard-tab",rr,nil,true).pressed && !selected do open_overlay(o,.Discover)
        im.PopID()
        if i == 0 && l.state.onboarding.ssh.phase == .Complete do draw_icon(l,d,{rr.max.x-sc(l,Settings_Tab_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.ok,.Check)
        if i == 2 {
            label := l.state.discover.unbound_label if l.state.discover.unbound_label != nil else "0"
            bw := max(sc(l,Onboard_LAN_Badge_W),measure(nil,Small_Font_Size,label).x+sc(l,R6_Badge_Pad_X*2))
            br := rect(rr.max.x-sc(l,Onboard_LAN_Badge_Right)-bw+sc(l,Onboard_LAN_Badge_W),center_y(rr)-sc(l,R6_Badge_H*R6_Half),bw,sc(l,R6_Badge_H))
            fill(d,br,l.colors.accent,sc(l,R6_Badge_H*R6_Half))
            text_clip(l,br,{center_x(br)-measure(nil,Small_Font_Size,label).x*R6_Half,center_y(br)-sc(l,Switcher_Keycap_Text_Y)},l.colors.on_accent,label,Small_Font_Size,l.view.mono_font)
        }
    }
    return Rect{{side.max.x,r.min.y},r.max}
}

onboarding_close :: proc(l: Board_Layout, o: ^Overlay_View) {
    if o.page == .Discover do discover_close_pair(o)
    if o.page == .Ssh && (l.state.onboarding.ssh.phase == .Running || l.state.onboarding.ssh.phase == .Needs_Confirmation) {
        l.emit({kind=.Bootstrap_Cancel})
    }
    o.page=.None
    im.CloseCurrentPopup()
}

onboard_close :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    cr := rect(r.max.x-sc(l,Overlay_Close_Right+Overlay_Close_W),r.min.y+sc(l,Overlay_Close_Top),sc(l,Overlay_Close_W),sc(l,Overlay_Close_W))
    im.SetCursorScreenPos(cr.min)
    if im.BeginChild("##onboard-close-layer",{cr.max.x-cr.min.x,cr.max.y-cr.min.y},{},{.NoBackground,.NoScrollbar,.NoScrollWithMouse}) {
        if press(l,"##onboard-close",cr,"关闭",true).pressed do onboarding_close(l,o)
        draw_icon(l,im.GetWindowDrawList(),{center_x(cr),center_y(cr)},sc(l,Icon_Small_Size),l.colors.text,.Close)
    }
    im.EndChild()
}

onboard_footer :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    if o.page == .Ssh {
        br := rect(r.max.x-sc(l,Onboard_Right_Pad+Onboard_Cancel_W),center_y(r)-sc(l,Onboard_Button_H*0.5),sc(l,Onboard_Cancel_W),sc(l,Onboard_Button_H))
        if onboard_button(l,"##ssh-cancel",br,"取消",.Close,false,true) do onboarding_close(l,o)
    } else {
        sr := rect(r.max.x-sc(l,Onboard_Right_Pad+Onboard_Save_W),center_y(r)-sc(l,Onboard_Button_H*0.5),sc(l,Onboard_Save_W),sc(l,Onboard_Button_H))
        tr := rect(r.min.x+sc(l,Onboard_Right_Pad),sr.min.y,sc(l,Onboard_Test_W),sc(l,Onboard_Button_H))
        editable := l.state.onboarding.endpoint_editable
        save_tip: cstring
        if editable {
            save_tip = l.state.onboarding.endpoint_save_tip
        } else {
            save_tip = "暂不可保存"
        }
        if onboard_button(l,"##endpoint-save",sr,"保存",.Check,true,editable,save_tip) do l.emit({kind=.Endpoints_Save})
        test_enabled := l.state.onboarding.endpoint_available && !l.state.onboarding.endpoint_checking && (!o.endpoint_open || valid_endpoint_addr(endpoint_address_text(o)))
        if onboard_button(l,"##endpoint-test",tr,"测试端点",.Sync,false,test_enabled) {
            if o.endpoint_open {
                l.emit({kind=.Endpoints_Test,text=cstring(&o.endpoint_address[0]),via_id=endpoint_choice_id(l.state.onboarding.via_choices,o.via_choice),bind_ip=endpoint_choice_id(l.state.onboarding.bind_choices,o.bind_choice)})
            } else {
                l.emit({kind=.Endpoints_Test})
            }
        }
    }
}


draw_ssh_content :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> f32 {
    d := im.GetWindowDrawList(); x := r.min.x+sc(l,Onboard_Right_Pad); w := r.max.x-r.min.x-sc(l,Onboard_Right_Pad*2); y := r.min.y+sc(l,Onboard_Top)
    busy := l.state.onboarding.ssh.phase == .Needs_Confirmation || l.state.onboarding.ssh.phase == .Running
    text_at(l,{x,y},l.colors.text,"添加主机",Title_Font_Size,l.view.strong_font)
    y += sc(l,Onboard_Title_H+Onboard_Gap)

    install_w := measure(nil,Small_Font_Size,"安装 ws-daemon").x
    pair_w := measure(nil,Small_Font_Size,"配对 Sunshine").x
    check_w := install_w+pair_w+sc(l,Onboard_Checkbox_Box_W*2+Onboard_Checkbox_Text_Gap*2+Onboard_Checkbox_Gap)
    wide := w >= sc(l,Onboard_Field_Min+Onboard_Field_Gap_X)+check_w
    fw := w-check_w-sc(l,Onboard_Field_Gap_X) if wide else w
    fr := rect(x,y,fw,sc(l,Onboard_Field_H))
    fill(d,fr,l.colors.card,sc(l,Overlay_Field_Radius)); stroke(d,fr,l.colors.line,sc(l,Overlay_Field_Radius),sc(l,Overlay_Input_Stroke))
    text_clip(l,fr,{fr.min.x+sc(l,Onboard_Target_Prefix_X),fr.min.y+sc(l,Onboard_Input_Text_Y)},l.colors.faint,"ssh://",Small_Font_Size,l.view.mono_font)
    im.SetCursorScreenPos({fr.min.x+sc(l,Onboard_Target_Input_X),fr.min.y+sc(l,Onboard_Input_Text_Y)})
    im.SetNextItemWidth(fr.max.x-fr.min.x-sc(l,Onboard_Target_Input_Right))
    if o.focus_target { im.SetKeyboardFocusHere(); o.focus_target=false }
    im.PushStyleColor(.FrameBg,l.colors.card)
    flags := im.InputTextFlags{.EnterReturnsTrue,.ReadOnly} if busy else im.InputTextFlags{.EnterReturnsTrue}
    submit := im.InputTextWithHint("##ssh-target","user@host:port 或别名",cstring(&o.ssh_target[0]),len(o.ssh_target),flags)
    im.PopStyleColor()
    cy := y
    if !wide {
        y += sc(l,Onboard_Field_H+Onboard_Field_Gap_Y)
        cy = y
    }
    cx := fr.max.x+sc(l,Onboard_Field_Gap_X) if wide else x
    if busy do im.BeginDisabled()
    im.SetCursorScreenPos({cx,cy+sc(l,Onboard_Input_Text_Y)}); _ = im.Checkbox("安装 ws-daemon",&o.install_daemon)
    cx += install_w+sc(l,Onboard_Checkbox_Box_W+Onboard_Checkbox_Text_Gap+Onboard_Checkbox_Gap)
    if cx+pair_w > x+w { cx = x; cy += sc(l,Onboard_Field_H) }
    im.SetCursorScreenPos({cx,cy+sc(l,Onboard_Input_Text_Y)}); _ = im.Checkbox("配对 Sunshine",&o.pair_sunshine)
    if busy do im.EndDisabled()
    if submit && len(onboard_buffer_text(&o.ssh_target[0])) > 0 && !busy {
        l.emit({kind=.Bootstrap_Start,text=cstring(&o.ssh_target[0]),install_daemon=o.install_daemon,pair_sunshine=o.pair_sunshine})
    }
    y = max(y+sc(l,Onboard_Field_H),cy+sc(l,Onboard_Field_H))+sc(l,Onboard_Gap)

    labels := [8]cstring{"解析","主机密钥","探测","安装","注册服务","信任交换","端点","自检"}
    step := l.state.onboarding.ssh.step; pitch := w/f32(len(labels)); cy0 := y+sc(l,Onboard_Step_D*0.5)
    first := x+pitch*0.5; last := x+(f32(len(labels))-0.5)*pitch
    im.DrawList_AddLineH(d,first,last,cy0,l.colors.line,sc(l,Onboard_Step_Track_Stroke))
    for i in 0..<len(labels) {
        cx0 := x+(f32(i)+0.5)*pitch
        complete := i < step; active := i == step && l.state.onboarding.ssh.phase != .Complete
        if complete {
            im.DrawList_AddCircleFilled(d,{cx0,cy0},sc(l,Onboard_Step_D*0.5),l.colors.ok,0)
            draw_icon(l,d,{cx0,cy0},sc(l,Icon_Small_Size),l.colors.card,.Check)
        } else {
            im.DrawList_AddCircle(d,{cx0,cy0},sc(l,Onboard_Step_D*0.5),l.colors.accent if active else l.colors.faint,0,sc(l,Onboard_Step_Stroke))
            if active do im.DrawList_AddCircleFilled(d,{cx0,cy0},sc(l,Onboard_Step_D*0.22),l.colors.accent,0)
        }
        cell := rect(x+f32(i)*pitch,y+sc(l,Onboard_Step_D+Onboard_Step_Gap),pitch,sc(l,Onboard_Label_H))
        col := l.colors.ok if complete else (l.colors.accent if active else l.colors.faint)
        text_clip(l,cell,{cx0-measure(nil,Small_Font_Size,labels[i]).x*0.5,cell.min.y},col,labels[i],Small_Font_Size)
    }
    y += sc(l,Onboard_Step_Block_H)
    if l.state.onboarding.ssh.phase == .Needs_Confirmation {
        inner_w := w-sc(l,Onboard_Confirm_Pad_X*2)
        side_by_side := inner_w >= sc(l,Onboard_Confirm_Field_Min*2+Onboard_Confirm_Cols_Gap)
        confirm_h := sc(l,Onboard_Confirm_H)+(sc(l,Onboard_Confirm_Field_H+Onboard_Confirm_Gap) if !side_by_side else 0)
        cr := rect(x,y,w,confirm_h); fill(d,cr,l.colors.card,sc(l,Card_Radius)); stroke(d,cr,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
        tx := cr.min.x+sc(l,Onboard_Confirm_Pad_X); ty := cr.min.y+sc(l,Onboard_Confirm_Pad_Y)
        draw_icon(l,d,{tx+sc(l,Icon_Normal_Size*0.5),ty+sc(l,Onboard_Confirm_Title_Row_H*0.5)},sc(l,Icon_Normal_Size),l.colors.accent,.Shield)
        title_x := tx+sc(l,Icon_Normal_Size+Onboard_Button_Icon_Gap)
        text_clip(l,cr,{title_x,ty+sc(l,Onboard_Confirm_Title_Y)},l.colors.text,l.state.onboarding.ssh.title,Body_Font_Size,l.view.strong_font)
        text_right(l,rect(tx,ty,cr.max.x-sc(l,Onboard_Confirm_Pad_X)-tx,sc(l,Onboard_Confirm_Title_Row_H)),l.colors.muted,l.state.onboarding.ssh.key_type,Small_Font_Size)
        fy := ty+sc(l,Onboard_Confirm_Fields_Y)
        colw := (inner_w-sc(l,Onboard_Confirm_Cols_Gap))*0.5 if side_by_side else inner_w
        for i in 0..<2 {
            rowy := fy if side_by_side else fy+f32(i)*sc(l,Onboard_Confirm_Field_H+Onboard_Confirm_Gap)
            rowx := tx if !side_by_side || i == 0 else tx+colw+sc(l,Onboard_Confirm_Cols_Gap)
            fr2 := rect(rowx,rowy,colw,sc(l,Onboard_Confirm_Field_H))
            fill(d,fr2,l.colors.surface,sc(l,Overlay_Field_Radius))
            command := l.state.onboarding.ssh.key_command
            txt := l.state.onboarding.ssh.fingerprint if i == 0 else command
            has_copy := i == 1 && command != nil
            right_pad := sc(l,Onboard_Input_Pad_X) if i == 0 || !has_copy else sc(l,Onboard_Input_Pad_X+Onboard_Copy_W)
            if txt != nil do text_clip(l,Rect{fr2.min,{fr2.max.x-right_pad,fr2.max.y}},{fr2.min.x+sc(l,Onboard_Input_Pad_X),center_y(fr2)-sc(l,Endpoint_Text_Y)},l.colors.mono,txt,Small_Font_Size)
            if has_copy {
                cr2 := rect(fr2.max.x-sc(l,Onboard_Copy_W),center_y(fr2)-sc(l,Onboard_Copy_W*0.5),sc(l,Onboard_Copy_W),sc(l,Onboard_Copy_W))
                if onboard_button(l,"##copy-key-command",cr2,nil,.Copy,false,true,"复制检查指令") do l.emit({kind=.Copy_Instructions,text=command})
            }
        }
        ay := fy+sc(l,Onboard_Confirm_Field_H+Onboard_Confirm_Gap) if side_by_side else fy+sc(l,Onboard_Confirm_Field_H*2+Onboard_Confirm_Gap*2)
        aw := sc(l,Onboard_Confirm_Action_W); ar := rect(tx,ay,aw,sc(l,Onboard_Confirm_Action_H))
        if onboard_button(l,"##ssh-confirm",ar,"一致，继续",.Check,true,true) do l.emit({kind=.Bootstrap_Confirm})
        rr := rect(ar.max.x+sc(l,Onboard_Button_Gap),ay,aw,sc(l,Onboard_Confirm_Action_H))
        fill(d,rr,l.colors.card,sc(l,Overlay_Field_Radius)); stroke(d,rr,l.colors.err,sc(l,Overlay_Field_Radius),sc(l,Hairline))
        if press(l,"##ssh-reject",rr,nil,true).pressed do l.emit({kind=.Bootstrap_Reject})
        text_clip(l,rr,{center_x(rr)-measure(nil,Small_Font_Size,"不一致").x*0.5,center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.err,"不一致",Small_Font_Size)
        y += confirm_h+sc(l,Onboard_Gap)
    }
    bottom := r.max.y-sc(l,Onboard_Logs_Bottom_Inset)
    lh := max(sc(l,Onboard_Logs_Min),bottom-y); lr := rect(x,y,w,lh)
    terminal_bg := l.colors.card if l.view.appearance == .Light else l.colors.preview_base
    terminal_fg := l.colors.muted if l.view.appearance == .Light else l.colors.terminal_text
    fill(d,lr,terminal_bg,sc(l,Overlay_Field_Radius)); stroke(d,lr,l.colors.line,sc(l,Overlay_Field_Radius),sc(l,Hairline))
    yy := lr.min.y+sc(l,Onboard_Logs_Pad_Y)
    for line in l.state.onboarding.ssh.safe_lines {
        if yy+sc(l,Onboard_Logs_Line_H) > lr.max.y do break
        text_clip(l,lr,{lr.min.x+sc(l,Onboard_Logs_Pad_X),yy},terminal_fg,line,Small_Font_Size)
        yy += sc(l,Onboard_Logs_Line_H)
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
