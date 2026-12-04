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
    case .Session_Unlocked: return .Lock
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

policy_combo :: proc(l: Board_Layout, o: ^Overlay_View, id: cstring, r: Rect, labels: []cstring, choice: ^int) -> bool {
    if len(labels) == 0 {
        choice^ = 0
        return false
    }
    choice^ = clamp(choice^,0,len(labels)-1)
    im.SetCursorScreenPos(r.min)
    im.SetNextItemWidth(r.max.x-r.min.x)
    im.PushStyleColor(.FrameBg,l.colors.card)
    im.PushStyleColor(.FrameBgHovered,l.colors.hover)
    im.PushStyleColor(.Text,l.colors.text)
    im.PushStyleColor(.Border,l.colors.line)
    im.PushStyleVarVec2(.FramePadding,im.Vec2{sc(l,R6_Field_Pad_X),sc(l,R6_Field_Text_Y)})
    im.PushStyleVar(.FrameRounding,sc(l,R6_Field_Radius))
    im.PushStyleVar(.FrameBorderSize,sc(l,Overlay_Input_Stroke))
    changed := false
    if im.BeginCombo(id,labels[choice^],{}) {
        o.policy_combo_open = true
        for label,i in labels {
            im.PushIDInt(i32(i))
            if im.Selectable(label,i == choice^) {
                choice^ = i
                changed = true
            }
            im.PopID()
        }
        im.EndCombo()
    }
    im.PopStyleVar(3)
    im.PopStyleColor(4)
    return changed
}

policy_editor_chip :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, icon: Icon, label: cstring, selected: bool) {
    fill(d,r,l.colors.card if selected else l.colors.hover,sc(l,R6_Field_Radius))
    draw_icon(l,d,{r.min.x+sc(l,R6_Policy_Chip_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(r)},sc(l,Icon_Small_Size),l.colors.muted,icon)
    text_clip(l,r,{r.min.x+sc(l,R6_Policy_Chip_Pad_X+Icon_Small_Size+R6_Policy_Chip_Gap),center_y(r)-sc(l,Endpoint_Text_Y)},l.colors.text,label,Small_Font_Size)
}

policy_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, row: Policy_Row_View, index: int) {
    r := rect(x,y,w,sc(l,R6_Policy_Row_H))
    selected := index == o.policy_selected
    im.PushIDInt(i32(11000+index))
    st := press(l,"##policy-row",r,nil,true)
    im.PopID()
    if selected {
        fill(d,r,l.colors.accent_soft,Square_Radius)
        im.DrawList_AddRectFilled(d,r.min,{r.min.x+sc(l,R6_Accent_Bar_W),r.max.y},l.colors.accent)
    } else if st.hovered {
        fill(d,r,l.colors.hover,Square_Radius)
    }
    if st.focused do stroke(d,r,l.colors.accent,Square_Radius,sc(l,Button_Focus_Stroke))
    hline(d,x,x+w,r.max.y,l.colors.line,sc(l,Hairline))
    if st.pressed {
        o.policy_selected = index
        o.policy_synced = false
        l.emit({kind=.Policy_Select,policy_index=index})
    }

    right_w := sc(l,Toggle_W+R6_Policy_Delete_W+R6_Policy_Time_W+R6_Small_Gap*3)
    avail := w-sc(l,R6_Device_Pad_Left)-right_w
    chip_cap := max((avail-sc(l,Policy_Arrow_W))*R6_Half,sc(l,R6_Policy_Chip_H))
    trigger_w := min(measure(nil,Small_Font_Size,row.trigger).x+sc(l,Policy_Chip_Width_Extra),chip_cap)
    action_w := min(measure(nil,Small_Font_Size,row.action).x+sc(l,Policy_Chip_Width_Extra),chip_cap)
    c1 := rect(x+sc(l,R6_Device_Pad_Left),center_y(r)-sc(l,R6_Policy_Chip_H*R6_Half),trigger_w,sc(l,R6_Policy_Chip_H))
    policy_editor_chip(l,d,c1,row.trigger_icon,row.trigger,selected)
    draw_icon(l,d,{c1.max.x+sc(l,Policy_Arrow_W*R6_Half),center_y(r)},sc(l,Icon_Small_Size),l.colors.faint,.Arrow_Right)
    c2 := rect(c1.max.x+sc(l,Policy_Arrow_W),c1.min.y,action_w,sc(l,R6_Policy_Chip_H))
    policy_editor_chip(l,d,c2,row.action_icon,row.action,selected)
    if row.display_sleep {
        draw_icon(l,d,{c2.max.x+sc(l,R6_Policy_Chip_Gap)+sc(l,Icon_Small_Size*R6_Half),center_y(r)},sc(l,Icon_Small_Size),l.colors.warn,.Lock)
    }
    if row.custom_hook {
        badge_label := cstring("at_most_once")
        badge_w := measure(l.view.mono_font,Small_Font_Size,badge_label).x+sc(l,R6_Policy_At_Most_Once_Pad_X*2)
        badge := rect(c2.max.x+sc(l,R6_Policy_Chip_Gap),center_y(r)-sc(l,R6_Badge_H*R6_Half),badge_w,sc(l,R6_Badge_H))
        stroke(d,badge,l.colors.line,sc(l,Settings_Badge_Radius),sc(l,Hairline))
        text_clip(l,badge,{badge.min.x+sc(l,R6_Policy_At_Most_Once_Pad_X),center_y(badge)-sc(l,Endpoint_Text_Y)},l.colors.muted,badge_label,Small_Font_Size,l.view.mono_font)
    }
    time_r := Rect{{r.max.x-sc(l,Toggle_W+R6_Policy_Delete_W+R6_Policy_Time_W+R6_Small_Gap*2),r.min.y},{r.max.x-sc(l,Toggle_W+R6_Policy_Delete_W+R6_Small_Gap*2),r.max.y}}
    text_right(l,time_r,l.colors.faint,row.last_triggered if row.last_triggered != nil else "—",Small_Font_Size,l.view.mono_font)
    toggle_r := rect(r.max.x-sc(l,Toggle_W+R6_Policy_Delete_W+R6_Small_Gap),center_y(r)-sc(l,Toggle_H*R6_Half),sc(l,Toggle_W),sc(l,Toggle_H))
    im.PushIDInt(i32(11100+index))
    can_toggle := row.can_enable || row.enabled
    if toggle_button(l,"##policy-toggle",toggle_r,can_toggle,row.enabled,"启用规则") {
        l.emit({kind=.Set_Policy,enabled=!row.enabled,rule_id=row.id})
    }
    im.PopID()
    delete_r := rect(r.max.x-sc(l,R6_Policy_Delete_W),center_y(r)-sc(l,R6_Policy_Delete_W*R6_Half),sc(l,R6_Policy_Delete_W),sc(l,R6_Policy_Delete_W))
    im.PushIDInt(i32(11200+index))
    if icon_button(l,"##policy-delete",delete_r,.Trash,"删除规则",true,false) {
        l.emit({kind=.Policy_Delete,policy_index=index})
        o.policy_synced = false
    }
    im.PopID()
}

policy_validation_pill :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, validation: Policy_Validation, message: cstring) {
    label := cstring("校验通过") if validation == .Valid else message
    if validation == .Unknown do label = "尚待校验"
    if label == nil do label = "校验失败"
    col := l.colors.ok if validation == .Valid else (l.colors.muted if validation == .Unknown else l.colors.err)
    w := min(measure(nil,Small_Font_Size,label).x+sc(l,R6_Status_Pad_X*2+Icon_Small_Size+R6_Tiny_Gap),r.max.x-r.min.x)
    pill := rect(r.max.x-w,center_y(r)-sc(l,R6_Status_H*R6_Half),w,sc(l,R6_Status_H))
    fill(d,pill,l.colors.ok_soft if validation == .Valid else (l.colors.hover if validation == .Unknown else l.colors.err_soft),sc(l,R6_Status_H*R6_Half))
    draw_icon(l,d,{pill.min.x+sc(l,R6_Status_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(pill)},sc(l,Icon_Small_Size),col,.Check if validation == .Valid else .Warning)
    text_clip(l,pill,{pill.min.x+sc(l,R6_Status_Pad_X+Icon_Small_Size+R6_Tiny_Gap),center_y(pill)-sc(l,Endpoint_Text_Y)},col,label,Small_Font_Size)
}

policy_id_field :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> bool {
    d := im.GetWindowDrawList()
    fill(d,r,l.colors.card,sc(l,R6_Field_Radius))
    stroke(d,r,l.colors.line,sc(l,R6_Field_Radius),sc(l,Overlay_Input_Stroke))
    text_clip(l,r,{r.min.x+sc(l,R6_Field_Pad_X),center_y(r)-sc(l,Endpoint_Text_Y)},l.colors.faint,"id",Small_Font_Size,l.view.mono_font)
    im.SetCursorScreenPos({r.min.x+sc(l,R6_Policy_ID_Prefix_W),r.min.y+sc(l,R6_Field_Text_Y)})
    im.SetNextItemWidth(r.max.x-r.min.x-sc(l,R6_Policy_ID_Prefix_W+R6_Field_Pad_X))
    im.PushStyleColor(.FrameBg,l.colors.card)
    im.PushStyleColor(.Text,l.colors.mono)
    changed := im.InputTextWithHint("##policy-id","rule-id",cstring(&o.policy_id[0]),len(o.policy_id),{})
    im.PopStyleColor(2)
    return changed
}

policy_condition_field :: proc(l: Board_Layout, o: ^Overlay_View, x, y, w: f32) {
    if o.policy_trigger == int(Policy_Trigger.Usb_Arrived) {
        gap := sc(l,R6_Small_Gap)
        half := (w-gap)*R6_Half
        vid_r := rect(x,y,half,sc(l,R6_Field_H))
        pid_r := rect(x+half+gap,y,half,sc(l,R6_Field_H))
        if r6_input(l,"##policy-vid",vid_r,&o.policy_vid[0],len(o.policy_vid),"VID",l.colors.line) {
            l.emit({kind=.Policy_Draft_Update,policy_field=.Vid,text=cstring(&o.policy_vid[0])})
        }
        if r6_input(l,"##policy-pid",pid_r,&o.policy_pid[0],len(o.policy_pid),"PID",l.colors.line) {
            l.emit({kind=.Policy_Draft_Update,policy_field=.Pid,text=cstring(&o.policy_pid[0])})
        }
    } else {
        r := rect(x,y,w,sc(l,R6_Field_H))
        d := im.GetWindowDrawList()
        fill(d,r,l.colors.card,sc(l,R6_Field_Radius))
        stroke(d,r,l.colors.line,sc(l,R6_Field_Radius),sc(l,Overlay_Input_Stroke))
        label_w := sc(l,R6_Policy_Condition_Label_W)
        fill(d,rect(r.min.x,r.min.y,label_w,r.max.y-r.min.y),l.colors.surface,sc(l,R6_Field_Radius))
        text_clip(l,r,{r.min.x+sc(l,R6_Field_Pad_X),center_y(r)-sc(l,Endpoint_Text_Y)},l.colors.muted,"防抖",Small_Font_Size)
        im.SetCursorScreenPos({r.min.x+label_w,r.min.y+sc(l,R6_Field_Text_Y)})
        im.SetNextItemWidth(w-label_w-sc(l,R6_Policy_Debounce_Suffix_W+R6_Field_Pad_X))
        im.PushStyleColor(.FrameBg,l.colors.card)
        im.PushStyleColor(.Text,l.colors.mono)
        if im.InputTextWithHint("##policy-debounce","0",cstring(&o.policy_debounce[0]),len(o.policy_debounce),{}) {
            l.emit({kind=.Policy_Draft_Update,policy_field=.Debounce,text=cstring(&o.policy_debounce[0])})
        }
        im.PopStyleColor(2)
        suffix_r := Rect{{r.max.x-sc(l,R6_Policy_Debounce_Suffix_W),r.min.y},{r.max.x-sc(l,R6_Field_Pad_X),r.max.y}}
        text_right(l,suffix_r,l.colors.faint,"ms",Small_Font_Size,l.view.mono_font)
    }
}

policy_action_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, index: int) -> f32 {
    action := &o.policy_actions[index]
    narrow := w < sc(l,R6_Policy_Editor_Narrow_Threshold)
    row_h := sc(l,R6_Policy_Editor_Action_Narrow_H if narrow else R6_Policy_Editor_Action_H)
    delete_r := rect(x+w-sc(l,R6_Policy_Action_Delete_W),y,sc(l,R6_Policy_Action_Delete_W),sc(l,R6_Policy_Action_H))
    if icon_button(l,"##remove-policy-action",delete_r,.Close,"删除动作",true,false) {
        for j := index; j < o.policy_action_count-1; j += 1 do o.policy_actions[j] = o.policy_actions[j+1]
        o.policy_action_count -= 1
        o.policy_actions[o.policy_action_count] = {}
        l.emit({kind=.Policy_Draft_Remove_Action,action_index=index})
        return row_h
    }
    avail := w-sc(l,R6_Policy_Action_Delete_W+R6_Policy_Action_Gap)
    type_w := avail if narrow else max(sc(l,R6_Policy_Combo_Min),avail*R6_Policy_Action_Type_Ratio)
    type_r := rect(x,y,type_w,sc(l,R6_Policy_Action_H))
    action_labels := [?]cstring{"切显示器输入 · ddc_switch","唤醒显示 · display_wake","熄灭显示器 · display_sleep","自定义 Hook · custom_hook"}
    im.PushIDInt(i32(12000+index))
    action_choice := int(action.kind)
    if policy_combo(l,o,"##policy-action-type",type_r,action_labels[:],&action_choice) {
        action.kind = Policy_Action_Kind(action_choice)
        l.emit({kind=.Policy_Draft_Set_Action,action_index=index,policy_action=action.kind})
    }
    im.PopID()
    params_x := x if narrow else type_r.max.x+sc(l,R6_Policy_Action_Gap)
    params_y := y+sc(l,R6_Policy_Action_H+R6_Policy_Action_Gap) if narrow else y
    params_w := w if narrow else avail-type_w-sc(l,R6_Policy_Action_Gap)
    remote_choices := l.state.policy_editor.remote_host_choices
    display_choices := l.state.policy_editor.display_choices
    ddc_choices := l.state.policy_editor.ddc_host_choices
    host_labels := make([]cstring,len(remote_choices),context.temp_allocator)
    display_labels := make([]cstring,len(display_choices),context.temp_allocator)
    ddc_host_labels := make([]cstring,len(ddc_choices),context.temp_allocator)
    for choice,i in remote_choices do host_labels[i] = choice.label
    for choice,i in display_choices do display_labels[i] = choice.label
    for choice,i in ddc_choices do ddc_host_labels[i] = choice.label
    if action.kind == .Ddc_Switch {
        half := (params_w-sc(l,R6_Policy_Action_Gap))*R6_Half
        display_r := rect(params_x,params_y,half,sc(l,R6_Policy_Action_H))
        host_r := rect(params_x+half+sc(l,R6_Policy_Action_Gap),params_y,half,sc(l,R6_Policy_Action_H))
        im.PushIDInt(i32(12100+index))
        if policy_combo(l,o,"##policy-display",display_r,display_labels,&action.display_index) {
            l.emit({kind=.Policy_Draft_Set_Display,action_index=index,host_index=action.display_index})
        }
        if policy_combo(l,o,"##policy-host",host_r,ddc_host_labels,&action.host_index) {
            l.emit({kind=.Policy_Draft_Set_Host,action_index=index,host_index=action.host_index})
        }
        im.PopID()
    } else if action.kind == .Custom_Hook {
        badge_w := sc(l,R6_Policy_Hook_Badge_W)
        host_w := min(sc(l,R6_Policy_Host_Min),max(sc(l,R6_Field_H),params_w*R6_Half))
        host_r := rect(params_x,params_y,host_w,sc(l,R6_Policy_Action_H))
        hook_r := rect(params_x+host_w+sc(l,R6_Policy_Action_Gap),params_y,params_w-host_w-sc(l,R6_Policy_Action_Gap),sc(l,R6_Policy_Action_H))
        im.PushIDInt(i32(12200+index))
        if policy_combo(l,o,"##policy-hook-host",host_r,host_labels,&action.host_index) {
            l.emit({kind=.Policy_Draft_Set_Host,action_index=index,host_index=action.host_index})
        }
        if r6_input(l,"##policy-hook",hook_r,&action.hook_name[0],len(action.hook_name),"hook 名称",l.colors.line,sc(l,R6_Policy_Hook_Badge_W+R6_Field_Pad_X)) {
            l.emit({kind=.Policy_Draft_Update,policy_field=.Hook_Name,action_index=index,text=cstring(&action.hook_name[0])})
        }
        badge := rect(hook_r.max.x-badge_w,hook_r.min.y,badge_w,hook_r.max.y-hook_r.min.y)
        fill(d,badge,l.colors.hover,sc(l,R6_Field_Radius))
        text_clip(l,badge,{center_x(badge)-measure(l.view.mono_font,Small_Font_Size,"at_most_once").x*R6_Half,center_y(badge)-sc(l,Endpoint_Text_Y)},l.colors.muted,"at_most_once",Small_Font_Size,l.view.mono_font)
        im.PopID()
    } else {
        host_r := rect(params_x,params_y,params_w,sc(l,R6_Policy_Action_H))
        im.PushIDInt(i32(12300+index))
        if policy_combo(l,o,"##policy-target-host",host_r,host_labels,&action.host_index) {
            l.emit({kind=.Policy_Draft_Set_Host,action_index=index,host_index=action.host_index})
        }
        im.PopID()
    }
    return row_h
}

policy_editor_height :: proc(l: Board_Layout, o: ^Overlay_View, w: f32) -> f32 {
    narrow := w < sc(l,R6_Policy_Editor_Narrow_Threshold)
    draft := policy_overlay_draft(o)
    h := sc(l,R6_Policy_Editor_Base_H)
    h += f32(max(0,o.policy_action_count-1))*sc(l,R6_Policy_Editor_Action_Narrow_H if narrow else R6_Policy_Editor_Action_H)
    if policy_draft_has_display_sleep(&draft) do h += sc(l,R6_Policy_Warning_Min_H+R6_Policy_Grid_Gap_Y)
    return h
}

policy_overlay_sleep_host :: proc(l: Board_Layout, o: ^Overlay_View) -> cstring {
    draft := policy_overlay_draft(o)
    for i in 0..<draft.action_count {
        if draft.actions[i].kind != .Display_Sleep do continue
        choices := l.state.policy_editor.remote_host_choices
        if len(choices) == 0 do return "远端主机"
        idx := clamp(draft.actions[i].host_index,0,len(choices)-1)
        return choices[idx].label
    }
    return "远端主机"
}

policy_warning :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, host: cstring, requires_auth, remote_allowed: bool) {
    fill(d,r,l.colors.warn_soft,sc(l,R6_Field_Radius))
    stroke(d,r,alpha(l.colors.warn,Accent_Outline_Alpha),sc(l,R6_Field_Radius),sc(l,Hairline))
    draw_icon(l,d,{r.min.x+sc(l,R6_Policy_Warning_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(r)},sc(l,Icon_Small_Size),l.colors.warn,.Lock)
    text := fmt.tprintf("熄屏不会锁定远端系统；需在 %s 的 daemon.toml 启用 allow_remote_display_sleep = true。",string(host))
    if requires_auth {
        if remote_allowed {
            text = "熄屏不会锁定远端系统；远端熄屏授权已确认。"
        } else {
            text = fmt.tprintf("熄屏不会锁定远端系统；远端熄屏尚未授权，请先在 %s 的 daemon.toml 启用 allow_remote_display_sleep = true。",string(host))
        }
    }
    text_c,err := strings.clone_to_cstring(text,context.temp_allocator)
    if err == nil {
        text_clip(l,r,{r.min.x+sc(l,R6_Policy_Warning_Pad_X+Icon_Small_Size+R6_Tiny_Gap),center_y(r)-sc(l,Endpoint_Text_Y)},l.colors.text,text_c,Small_Font_Size)
    }
}

policy_editor_card :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32) -> f32 {
    h := policy_editor_height(l,o,w)
    card := rect(x,y,w,h)
    fill(d,card,l.colors.card,sc(l,Card_Radius))
    stroke(d,card,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
    px := card.min.x+sc(l,R6_Card_Pad_X)
    py := card.min.y+sc(l,R6_Card_Pad_Y)
    inner_w := w-sc(l,R6_Card_Pad_X*2)
    narrow := inner_w < sc(l,R6_Policy_Editor_Narrow_Threshold)

    toggle_w := sc(l,Toggle_W)
    validation_w := min(sc(l,R6_Policy_Validation_Max_W),inner_w*R6_Policy_Action_Type_Ratio)
    id_w := inner_w-toggle_w-validation_w-sc(l,R6_Small_Gap*2) if !narrow else inner_w
    id_r := rect(px,py,id_w,sc(l,R6_Field_H))
    im.PushIDInt(13000)
    if policy_id_field(l,o,id_r) {
        l.emit({kind=.Policy_Draft_Update,policy_field=.Id,text=cstring(&o.policy_id[0])})
    }
    tr := rect(id_r.max.x+sc(l,R6_Small_Gap),center_y(id_r)-sc(l,Toggle_H*R6_Half),toggle_w,sc(l,Toggle_H))
    if toggle_button(l,"##policy-enabled",tr,true,o.policy_enabled,"启用此规则") {
        o.policy_enabled = !o.policy_enabled
        l.emit({kind=.Policy_Draft_Update,policy_field=.Enabled,enabled=o.policy_enabled})
    }
    draft := policy_overlay_draft(o)
    validation := l.state.policy_editor.validation
    message := l.state.policy_editor.validation_message
    validation_r := Rect{{id_r.max.x+sc(l,R6_Small_Gap),py},{card.max.x-sc(l,R6_Card_Pad_X),py+sc(l,R6_Field_H)}}
    if narrow {
        validation_r = Rect{{px,py+sc(l,R6_Field_H+R6_Tiny_Gap)},{card.max.x-sc(l,R6_Card_Pad_X),py+sc(l,R6_Field_H*2+R6_Tiny_Gap)}}
    }
    policy_validation_pill(l,d,validation_r,validation,message)
    im.PopID()

    y := py+sc(l,R6_Field_H+R6_Policy_Editor_Top_Gap)
    if narrow do y += sc(l,R6_Field_H+R6_Tiny_Gap)
    label_w := sc(l,R6_Policy_Label_W)
    text_clip(l,card,{px,y+sc(l,R6_Field_Text_Y)},l.colors.muted,"触发",Small_Font_Size)
    trigger_labels := [?]cstring{
        "USB Hub 到达 · master_usb_arrived",
        "本机熄屏 · master_display_off",
        "本机解锁 · master_session_unlocked",
        "本机锁屏 · master_session_locked",
        "本机合盖 · master_lid_closed",
    }
    condition_w := sc(l,R6_Policy_Condition_W)
    trigger_x := px+label_w+sc(l,R6_Policy_Grid_Gap_X)
    trigger_w := inner_w-label_w-sc(l,R6_Policy_Grid_Gap_X)-condition_w-sc(l,R6_Policy_Action_Gap) if !narrow else inner_w-label_w-sc(l,R6_Policy_Grid_Gap_X)
    trigger_r := rect(trigger_x,y,trigger_w,sc(l,R6_Field_H))
    im.PushIDInt(13100)
    if policy_combo(l,o,"##policy-trigger",trigger_r,trigger_labels[:],&o.policy_trigger) {
        l.emit({kind=.Policy_Draft_Set_Trigger,policy_trigger=Policy_Trigger(o.policy_trigger)})
    }
    im.PopID()
    condition_x := trigger_r.max.x+sc(l,R6_Policy_Action_Gap) if !narrow else trigger_x
    condition_y := y if !narrow else y+sc(l,R6_Field_H+R6_Policy_Grid_Gap_Y)
    condition_actual_w := condition_w if !narrow else inner_w-label_w-sc(l,R6_Policy_Grid_Gap_X)
    policy_condition_field(l,o,condition_x,condition_y,condition_actual_w)
    y = condition_y+sc(l,R6_Field_H+R6_Policy_Grid_Gap_Y)

    text_clip(l,card,{px,y+sc(l,R6_Field_Text_Y)},l.colors.muted,"动作",Small_Font_Size)
    actions_x := px+label_w+sc(l,R6_Policy_Grid_Gap_X)
    actions_w := inner_w-label_w-sc(l,R6_Policy_Grid_Gap_X)
    action_y := y
    for index in 0..<o.policy_action_count {
        used := policy_action_row(l,o,d,actions_x,action_y,actions_w,index)
        action_y += used+sc(l,R6_Policy_Action_Gap)
    }
    if policy_draft_has_display_sleep(&draft) {
        warning := rect(actions_x,action_y,actions_w,sc(l,R6_Policy_Warning_Min_H))
        policy_warning(l,d,warning,policy_overlay_sleep_host(l,o),l.state.policy_editor.requires_remote_sleep_auth,l.state.policy_editor.remote_sleep_allowed)
        action_y += sc(l,R6_Policy_Warning_Min_H+R6_Policy_Grid_Gap_Y)
    }
    add_label := cstring("添加动作")
    add_text_inset := sc(l,R6_Field_Pad_X+Icon_Small_Size+R6_Tiny_Gap)
    add_w := measure(nil,Small_Font_Size,add_label).x+add_text_inset+sc(l,R6_Button_Pad_X)
    add_r := rect(actions_x,action_y,add_w,sc(l,R6_Policy_Add_Action_H))
    r6_dashed_rect(d,add_r,l.colors.track,l.scale,sc(l,Hairline))
    draw_icon(l,d,{add_r.min.x+sc(l,R6_Field_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(add_r)},sc(l,Icon_Small_Size),l.colors.accent,.Plus)
    text_clip(l,add_r,{add_r.min.x+add_text_inset,center_y(add_r)-sc(l,Endpoint_Text_Y)},l.colors.accent,add_label,Small_Font_Size)
    if press(l,"##add-policy-action",add_r,"添加动作",o.policy_action_count < len(o.policy_actions)).pressed {
        idx := o.policy_action_count
        o.policy_actions[idx] = {kind=.Ddc_Switch,host_index=0,display_index=0}
        o.policy_action_count += 1
        l.emit({kind=.Policy_Draft_Add_Action})
    }

    footer_y := card.max.y-sc(l,R6_Card_Pad_Y+R6_Button_H)
    hline(d,px,card.max.x-sc(l,R6_Card_Pad_X),footer_y-sc(l,R6_Policy_Footer_Pad_Top),l.colors.line,sc(l,Hairline))
    save_w := measure(nil,Small_Font_Size,"保存并热生效").x+sc(l,R6_Button_Pad_X*2)
    reset_w := measure(nil,Small_Font_Size,"还原").x+sc(l,R6_Button_Pad_X*2)
    save_r := rect(card.max.x-sc(l,R6_Card_Pad_X)-save_w,footer_y,save_w,sc(l,R6_Button_H))
    reset_r := rect(save_r.min.x-sc(l,R6_Small_Gap)-reset_w,footer_y,reset_w,sc(l,R6_Button_H))
    if onboard_button(l,"##policy-reset",reset_r,"还原",.Sync_Arrows,false,true) {
        l.emit({kind=.Policy_Draft_Reset})
        o.policy_synced = false
    }
    if onboard_button(l,"##policy-save",save_r,"保存并热生效",.Check,true,l.state.policy_editor.editable && !l.state.policy_editor.busy,"当前 Agent 不提供完整规则或操作正在进行") {
        l.emit({kind=.Policy_Put,policy_draft=policy_intent_from_overlay(o)})
        o.policy_synced = false
    }
    return h
}

draw_policies :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    o.policy_combo_open = false
    if !o.policy_synced do policy_sync_editor(l,o)
    d := im.GetWindowDrawList()
    right := draw_settings_nav(l,o,r)
    im.SetCursorScreenPos({right.min.x,r.min.y})
    content_w := right.max.x-right.min.x
    if im.BeginChild("##policies-content",{content_w,r.max.y-r.min.y},{},{.NoBackground}) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        x := origin.x+sc(l,Settings_Right_Pad)
        y := origin.y+sc(l,Settings_Top)
        w := content_w-sc(l,Settings_Right_Pad*2)
        text_at(l,{x,y},l.colors.text,"环境策略",Title_Font_Size,l.view.strong_font)
        new_label := cstring("新建规则")
        new_w := measure(nil,Small_Font_Size,new_label).x+sc(l,R6_Button_Pad_X*2+Icon_Small_Size+Onboard_Button_Icon_Gap)
        reload_label := cstring("重载配置")
        reload_w := measure(nil,Small_Font_Size,reload_label).x+sc(l,R6_Button_Pad_X*2)
        new_r := rect(x+w-new_w,y-sc(l,R6_Tiny_Gap),new_w,sc(l,R6_Button_H))
        reload_r := rect(new_r.min.x-sc(l,R6_Small_Gap)-reload_w,new_r.min.y,reload_w,sc(l,R6_Button_H))
        if onboard_button(l,"##policy-reload",reload_r,reload_label,.Sync,false,true) {
            l.emit({kind=.Policy_Reload})
            o.policy_synced = false
        }
        if onboard_button(l,"##policy-new",new_r,new_label,.Plus,true,true) {
            l.emit({kind=.Open_Settings_Policy_New})
            o.policy_synced = false
        }
        y += sc(l,Settings_Title_H+Settings_Gap)
        list_h := sc(l,R6_Policy_Row_H*f32(len(l.state.policies)))
        list := rect(x,y,w,list_h)
        fill(cd,list,l.colors.card,sc(l,Card_Radius))
        stroke(cd,list,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
        for row,index in l.state.policies {
            policy_row(l,o,cd,x,y+f32(index)*sc(l,R6_Policy_Row_H),w,row,index)
        }
        y += list_h+sc(l,R6_Card_Gap)
        y += policy_editor_card(l,o,cd,x,y,w)+sc(l,Settings_Bottom_Pad)
        im.SetCursorScreenPos(origin)
        im.Dummy({content_w,y-origin.y})
    }
    im.EndChild()
    draw_settings_close(l,o,r)
}
