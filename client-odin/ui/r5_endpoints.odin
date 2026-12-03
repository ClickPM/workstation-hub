// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:fmt"
import "core:net"
import "core:strings"
import im "wsui_deps:imgui"

endpoint_address_text :: proc(o: ^Overlay_View) -> string { return string(cstring(&o.endpoint_address[0])) }

valid_endpoint_addr :: proc(addr: string) -> bool {
	if len(addr) == 0 || len(addr) > 255 do return false
	for ch in addr {
		if ch <= ' ' do return false
	}

	host := addr
	port_text := ""
	has_port := false
	if strings.has_prefix(addr, "[") {
		close := strings.index(addr, "]")
		if close <= 1 || close+1 >= len(addr) || addr[close+1] != ':' do return false
		host = addr[1:close]
		port_text = addr[close+2:]
		has_port = true
		if !strings.contains(host, ":") do return false
	} else if strings.count(addr, ":") == 1 {
		colon := strings.index(addr, ":")
		if colon <= 0 do return false
		host = addr[:colon]
		port_text = addr[colon+1:]
		has_port = true
	}

	if has_port {
		if len(port_text) == 0 do return false
		port := 0
		for b in port_text {
			if b < '0' || b > '9' do return false
			port = port*10 + int(b-'0')
			if port > 65535 do return false
		}
		if port == 0 do return false
	}

	if strings.contains(host, ":") {
		ip6, ok := net.parse_ip6_address(host)
		return ok && ip6 != {}
	}
	ip4, ok := net.parse_ip4_address(host)
	return ok && ip4 != {0, 0, 0, 0}
}

reset_endpoint_draft :: proc(o: ^Overlay_View) {
    o.endpoint_address = {}
    o.via_choice = 0
    o.bind_choice = 0
    o.endpoint_open = false
    o.endpoint_combo_open = false
    o.focus_endpoint = false
}

try_accept_endpoint_draft :: proc(o: ^Overlay_View, editable: bool, emit: proc(Intent), via_id, bind_ip: cstring) -> bool {
    if !editable || !valid_endpoint_addr(endpoint_address_text(o)) do return false
    emit({kind=.Endpoints_Add,text=cstring(&o.endpoint_address[0]),via_id=via_id,bind_ip=bind_ip})
    reset_endpoint_draft(o)
    return true
}

endpoint_column_x :: proc(l: Board_Layout, x: f32) -> [6]f32 {
    return {
        x+sc(l,Endpoint_Col_Priority),
        x+sc(l,Endpoint_Col_Priority+Endpoint_Col_Address),
        x+sc(l,Endpoint_Col_Priority+Endpoint_Col_Address+Endpoint_Col_Link),
        x+sc(l,Endpoint_Col_Priority+Endpoint_Col_Address+Endpoint_Col_Link+Endpoint_Col_Via),
        x+sc(l,Endpoint_Col_Priority+Endpoint_Col_Address+Endpoint_Col_Link+Endpoint_Col_Via+Endpoint_Col_Bind),
        x+sc(l,Endpoint_Col_Priority+Endpoint_Col_Address+Endpoint_Col_Link+Endpoint_Col_Via+Endpoint_Col_Bind+Endpoint_Col_RTT),
    }
}

endpoint_temp_int :: proc(v: int) -> cstring {
    text := fmt.tprintf("%d",v)
    out,err := strings.clone_to_cstring(text,context.temp_allocator)
    return out if err == nil else "?"
}

endpoint_count_text :: proc(ready,total: int) -> cstring {
    text := fmt.tprintf("%d/%d",ready,total)
    out,err := strings.clone_to_cstring(text,context.temp_allocator)
    return out if err == nil else "?"
}

endpoint_head :: proc(l: Board_Layout, d: ^im.DrawList, x,y,w: f32) {
    labels := [7]cstring{"优先级","地址","出口","经由","绑定","RTT","状态"}
    xs := endpoint_column_x(l,x)
    for i in 0..<7 {
        xx := x if i == 0 else xs[i-1]
        text_clip(l,rect(xx,y,w,sc(l,Endpoint_Header_H)),{xx+sc(l,Endpoint_Table_Pad),y+sc(l,Endpoint_Table_Header_Y)},l.colors.faint,labels[i],Small_Font_Size)
    }
    hline(d,x,x+w,y+sc(l,Endpoint_Header_H),l.colors.line,sc(l,Hairline))
}

draw_endpoint_rows :: proc(l: Board_Layout, x,y,w: f32) -> f32 {
    d := im.GetWindowDrawList(); yy := y
    for row,idx in l.state.onboarding.endpoints {
        rr := rect(x,yy,w,sc(l,Endpoint_Row_H)); xs := endpoint_column_x(l,x)
        im.PushIDInt(i32(1000+idx))
        _ = press(l,"##endpoint-row",rr,nil,true)
        if l.state.onboarding.endpoint_editable && im.BeginDragDropSource({.SourceNoPreviewTooltip}) {
            payload := i32(idx); im.SetDragDropPayload("ws-endpoint-row",&payload,size_of(payload),{}); im.EndDragDropSource()
        }
        if l.state.onboarding.endpoint_editable && im.BeginDragDropTarget() {
            payload := im.AcceptDragDropPayload("ws-endpoint-row",{})
            if payload != nil && payload.Data != nil && payload.DataSize == size_of(i32) && payload.Delivery {
                from := int((^i32)(payload.Data)^); l.emit({kind=.Endpoints_Move,from_index=from,to_index=idx})
            }
            im.EndDragDropTarget()
        }
        draw_icon(l,d,{rr.min.x+sc(l,Endpoint_Grip_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.faint,.Grip)
        ordinal := endpoint_temp_int(idx+1)
        text_clip(l,rr,{rr.min.x+sc(l,Endpoint_Ordinal_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,ordinal,Small_Font_Size,l.view.mono_font)
        text_clip(l,rect(xs[0],rr.min.y,xs[1]-xs[0],sc(l,Endpoint_Row_H)),{xs[0]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.mono,row.address,Small_Font_Size,l.view.mono_font)
        if row.has_link {
            draw_icon(l,d,{xs[1]+sc(l,Endpoint_Link_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.muted,link_icon(row.link))
            lt := cstring("雷电") if row.link == .Thunderbolt else (cstring("Wi‑Fi") if row.link == .Wifi else cstring("有线"))
            text_clip(l,rr,{xs[1]+sc(l,Endpoint_Link_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.text,lt,Small_Font_Size)
        } else {
            draw_icon(l,d,{xs[1]+sc(l,Endpoint_Link_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.faint,.Network)
            text_clip(l,rr,{xs[1]+sc(l,Endpoint_Link_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,"未知",Small_Font_Size)
        }
        text_clip(l,rect(xs[2],rr.min.y,xs[3]-xs[2],sc(l,Endpoint_Row_H)),{xs[2]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.text,row.via,Small_Font_Size)
        text_clip(l,rect(xs[3],rr.min.y,xs[4]-xs[3],sc(l,Endpoint_Row_H)),{xs[3]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.mono,row.binding,Small_Font_Size,l.view.mono_font)
        text_clip(l,rect(xs[4],rr.min.y,xs[5]-xs[4],sc(l,Endpoint_Row_H)),{xs[4]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.mono,row.rtt,Small_Font_Size,l.view.mono_font)
        if row.role != .None {
            label := cstring("Active") if row.role == .Active else cstring("Standby")
            active := row.role == .Active
            pr := rect(xs[5]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Status_Pill_H*0.5),measure(nil,Small_Font_Size,label).x+sc(l,Endpoint_Status_Pill_PAD_X*2),sc(l,Endpoint_Status_Pill_H))
            fill(d,pr,l.colors.accent if active else l.colors.hover,sc(l,Endpoint_Status_Pill_H*0.5))
            text_clip(l,pr,{center_x(pr)-measure(nil,Small_Font_Size,label).x*0.5,center_y(pr)-sc(l,Endpoint_Text_Y)},l.colors.on_accent if active else l.colors.muted,label,Small_Font_Size)
        }
        hline(d,x,x+w,rr.max.y,l.colors.line,sc(l,Hairline)); im.PopID(); yy += sc(l,Endpoint_Row_H)
    }
    return yy
}

endpoint_choice_index :: proc(choice: int, count: int) -> int {
    if count <= 0 do return 0
    return clamp(choice,0,count-1)
}

endpoint_choice_id :: proc(choices: []Endpoint_Choice_View, i: int) -> cstring {
    if i < 0 || i >= len(choices) do return nil
    return choices[i].id
}

endpoint_cstring_equal :: proc(a, b: cstring) -> bool {
    if a == nil || b == nil do return a == b
    return string(a) == string(b)
}

draw_endpoint_choice :: proc(l: Board_Layout, o: ^Overlay_View, pos: im.Vec2, width: f32, label: cstring, choices: []Endpoint_Choice_View, choice: ^int, tag: cstring) {
    if len(choices) == 0 {
        rr := rect(pos.x,pos.y,width,sc(l,Endpoint_Control_Size)); d := im.GetWindowDrawList()
        fill(d,rr,l.colors.hover,sc(l,Overlay_Field_Radius)); text_clip(l,rr,{rr.min.x+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,"—",Small_Font_Size)
        choice^ = 0; return
    }
    choice^ = endpoint_choice_index(choice^,len(choices))
    im.SetCursorScreenPos(pos); im.SetNextItemWidth(width)
    if im.BeginCombo(tag,choices[choice^].label,{}) {
        o.endpoint_combo_open = true
        for c,ci in choices {
            im.PushIDInt(i32(2000+ci))
            if im.Selectable(c.label,ci==choice^) do choice^ = ci
            im.PopID()
        }
        im.EndCombo()
    }
}

draw_endpoint_draft :: proc(l: Board_Layout, o: ^Overlay_View, x,y,w: f32) {
    d := im.GetWindowDrawList(); rr := rect(x,y,w,sc(l,Endpoint_Draft_H)); xs := endpoint_column_x(l,x)
    fill(d,rr,l.colors.accent_soft,sc(l,Overlay_Field_Radius))
    im.DrawList_AddRectFilled(d,{rr.min.x,rr.min.y},{rr.min.x+sc(l,Endpoint_Draft_Line),rr.max.y},l.colors.accent)
    im.PushIDInt(9000)
    draw_icon(l,d,{rr.min.x+sc(l,Endpoint_Grip_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.faint,.Grip)
    ordinal := endpoint_temp_int(len(l.state.onboarding.endpoints)+1)
    text_clip(l,rr,{rr.min.x+sc(l,Endpoint_Ordinal_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,ordinal,Small_Font_Size,l.view.mono_font)
    fr := rect(xs[0]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Control_Half),sc(l,Endpoint_Draft_Field_W),sc(l,Endpoint_Control_Size))
    submit := onboard_input(l,"##endpoint-address",fr,&o.endpoint_address[0],len(o.endpoint_address),"地址",&o.focus_endpoint)
    text_clip(l,fr,{fr.max.x-sc(l,Endpoint_Port_Suffix_Right),center_y(fr)-sc(l,Endpoint_Text_Y)},l.colors.faint,":7443",Small_Font_Size,l.view.mono_font)

    draft := l.state.onboarding.draft
    combo_y := center_y(rr)-sc(l,Endpoint_Control_Half)
    draw_endpoint_choice(l,o,{xs[2]+sc(l,Endpoint_Table_Pad),combo_y},sc(l,Endpoint_Combo_Via_W),"##via",l.state.onboarding.via_choices,&o.via_choice,"##via")
    draw_endpoint_choice(l,o,{xs[3]+sc(l,Endpoint_Table_Pad),combo_y},sc(l,Endpoint_Combo_Bind_W),"##bind",l.state.onboarding.bind_choices,&o.bind_choice,"##bind")
    via_id := endpoint_choice_id(l.state.onboarding.via_choices,o.via_choice)
    bind_ip := endpoint_choice_id(l.state.onboarding.bind_choices,o.bind_choice)
    if draft.checked_addr != nil {
        current_addr := cstring(&o.endpoint_address[0])
        if !endpoint_cstring_equal(draft.checked_addr,current_addr) || !endpoint_cstring_equal(draft.checked_via,via_id) || !endpoint_cstring_equal(draft.checked_bind,bind_ip) {
            l.emit({kind=.Endpoints_Draft_Reset})
            draft = {}
        }
    }
    if draft.has_link {
        draw_icon(l,d,{xs[1]+sc(l,Endpoint_Link_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.muted,link_icon(draft.link))
        lt := cstring("雷电") if draft.link == .Thunderbolt else (cstring("Wi‑Fi") if draft.link == .Wifi else cstring("有线"))
        text_clip(l,rr,{xs[1]+sc(l,Endpoint_Link_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.text,lt,Small_Font_Size)
    } else {
        draw_icon(l,d,{xs[1]+sc(l,Endpoint_Link_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.faint,.Network)
        text_clip(l,rr,{xs[1]+sc(l,Endpoint_Link_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,"未知",Small_Font_Size)
    }
    if draft.reachable && draft.rtt != nil {
        draw_icon(l,d,{xs[4]+sc(l,Endpoint_RTT_Check_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.ok,.Check)
        text_clip(l,rr,{xs[4]+sc(l,Endpoint_RTT_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.ok,draft.rtt,Small_Font_Size,l.view.mono_font)
    } else do text_clip(l,rr,{xs[4]+sc(l,Endpoint_Table_Pad),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.faint,"—",Small_Font_Size)
    aw := sc(l,Endpoint_Action_W); cancel := rect(rr.max.x-sc(l,Endpoint_Table_Pad)-aw,center_y(rr)-aw*0.5,aw,aw); accept := rect(cancel.min.x-sc(l,Endpoint_Action_Gap)-aw,cancel.min.y,aw,aw)
    if onboard_button(l,"##endpoint-cancel",cancel,nil,.Close,false,true) {
        l.emit({kind=.Endpoints_Draft_Reset})
        reset_endpoint_draft(o)
    }
    valid := valid_endpoint_addr(endpoint_address_text(o))
    can_accept := l.state.onboarding.endpoint_editable && valid
    accept_tip: cstring = nil if valid else "请输入有效 IP 或 IP:端口"
    if onboard_button(l,"##endpoint-accept",accept,nil,.Check,true,can_accept,accept_tip) || (submit && can_accept) {
        _ = try_accept_endpoint_draft(o,l.state.onboarding.endpoint_editable,l.emit,via_id,bind_ip)
    }
    im.PopID()
    hline(d,x,x+w,rr.max.y,l.colors.line,sc(l,Hairline))
}

draw_onsite :: proc(l: Board_Layout, x,y,w: f32) -> f32 {
    d := im.GetWindowDrawList(); rows := l.state.onboarding.onsite; ready := 0
    for row in rows do if row.ready do ready += 1
    cols := 2 if w >= sc(l,Endpoint_Onsite_Col_Min*2+Onboard_Gap) else 1
    rows_per_col := (len(rows)+cols-1)/cols
    card_h := sc(l,Endpoint_Onsite_Header_H)+f32(rows_per_col)*sc(l,Endpoint_Onsite_Row_H)+sc(l,Endpoint_Onsite_Card_Pad)
    card := rect(x,y,w,card_h); fill(d,card,l.colors.card,sc(l,Card_Radius)); stroke(d,card,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
    ix := card.min.x+sc(l,Endpoint_Onsite_Card_Pad); iw := w-sc(l,Endpoint_Onsite_Card_Pad*2)
    text_clip(l,card,{ix,y+sc(l,Endpoint_Onsite_Card_Pad)},l.colors.text,"现场清单",Body_Font_Size,l.view.strong_font)
    label_w := measure(nil,Body_Font_Size,"现场清单").x
    pr := rect(ix+label_w+sc(l,Endpoint_Onsite_Header_Gap),y+sc(l,Endpoint_Onsite_Progress_Y),sc(l,Endpoint_Onsite_Progress_W),sc(l,Endpoint_Onsite_Progress_H))
    fill(d,pr,l.colors.track,sc(l,Endpoint_Onsite_Progress_H*0.5))
    if l.state.onboarding.onsite_has_total do fill(d,rect(pr.min.x,pr.min.y,(pr.max.x-pr.min.x)*f32(ready)/f32(max(1,len(rows))),pr.max.y-pr.min.y),l.colors.ok,sc(l,Endpoint_Onsite_Progress_H*0.5))
    count_text := endpoint_count_text(ready,len(rows)) if l.state.onboarding.onsite_has_total else cstring("—")
    text_clip(l,card,{pr.max.x+sc(l,Endpoint_Small_Gap),y+sc(l,Endpoint_Onsite_Count_Y)},l.colors.muted,count_text,Small_Font_Size)
    ir := rect(card.max.x-sc(l,Endpoint_Onsite_Card_Pad+Endpoint_Control_Size),y+sc(l,Endpoint_Onsite_Recheck_Y),sc(l,Endpoint_Control_Size),sc(l,Endpoint_Control_Size))
    if onboard_button(l,"##onsite-recheck",ir,nil,.Sync,false,l.state.onboarding.onsite_available,"重新检查") do l.emit({kind=.Onsite_Recheck})
    yy := y+sc(l,Endpoint_Onsite_Header_H); colw := (iw-sc(l,Onboard_Gap*f32(cols-1)))/f32(cols)
    for row,idx in rows {
        cx := ix+f32(idx%cols)*(colw+sc(l,Onboard_Gap)); cy := yy+f32(idx/cols)*sc(l,Endpoint_Onsite_Row_H)
        rr := rect(cx,cy,colw,sc(l,Endpoint_Onsite_Row_H))
        im.PushIDInt(i32(idx))
        draw_icon(l,d,{rr.min.x+sc(l,Endpoint_Onsite_Icon_X),center_y(rr)},sc(l,Icon_Small_Size),l.colors.ok if row.ready else l.colors.warn,.Check if row.ready else .Warning)
        copy_space := sc(l,Endpoint_Control_Size+Endpoint_Table_Pad) if !row.ready && row.command != nil else 0
        text_clip(l,Rect{rr.min,{rr.max.x-copy_space,rr.max.y}},{rr.min.x+sc(l,Endpoint_Onsite_Text_X),center_y(rr)-sc(l,Endpoint_Text_Y)},l.colors.text,row.title,Small_Font_Size)
        if !row.ready && row.command != nil {
            cr := rect(rr.max.x-sc(l,Endpoint_Control_Size),center_y(rr)-sc(l,Endpoint_Control_Size*0.5),sc(l,Endpoint_Control_Size),sc(l,Endpoint_Control_Size))
            if onboard_button(l,"##copy-instruction",cr,nil,.Copy,false,true,"复制检查指令") do l.emit({kind=.Copy_Instructions,text=row.command})
        }
        im.PopID()
    }
    return card.max.y
}

endpoint_badge_width :: proc(l: Board_Layout, label: cstring, present: bool) -> f32 {
    icon := sc(l,Icon_Small_Size+Endpoint_Badge_Icon_Gap) if present else 0
    return measure(nil,Small_Font_Size,label).x+sc(l,Endpoint_Badge_Pad_X*2)+icon
}

draw_endpoint_content :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) -> f32 {
    o.endpoint_combo_open = false
    d := im.GetWindowDrawList(); x := r.min.x+sc(l,Onboard_Right_Pad); w := r.max.x-r.min.x-sc(l,Onboard_Right_Pad*2); y := r.min.y+sc(l,Onboard_Top)
    spki_w := endpoint_badge_width(l,"SPKI",l.state.onboarding.has_spki)
    sun_w := endpoint_badge_width(l,"Sunshine",l.state.onboarding.has_sunshine)
    badges_w := spki_w+sun_w+sc(l,Endpoint_Badge_Gap)
    title_right := x+w-badges_w-sc(l,Endpoint_Header_Badges_Gap)
    text_clip(l,rect(x,y,title_right-x,sc(l,Onboard_Title_H)),{x,y},l.colors.text,l.state.onboarding.host_name,Title_Font_Size,l.view.strong_font)
    bx := x+w-badges_w
    for i in 0..<2 {
        label := cstring("SPKI") if i == 0 else cstring("Sunshine"); ok := l.state.onboarding.has_spki if i == 0 else l.state.onboarding.has_sunshine
        bw := spki_w if i == 0 else sun_w; br := rect(bx,y+sc(l,Endpoint_Badge_Y),bw,sc(l,Onboard_Host_Badge_H))
        fill(d,br,l.colors.ok_soft if ok else l.colors.hover,sc(l,Onboard_Host_Badge_H*0.5))
        tx := br.min.x+sc(l,Endpoint_Badge_Pad_X)
        if ok {
            draw_icon(l,d,{tx+sc(l,Icon_Small_Size*0.5),center_y(br)},sc(l,Icon_Small_Size),l.colors.ok,.Check)
            tx += sc(l,Icon_Small_Size+Endpoint_Badge_Icon_Gap)
        }
        text_clip(l,br,{tx,center_y(br)-sc(l,Endpoint_Text_Y)},l.colors.ok if ok else l.colors.faint,label,Small_Font_Size)
        bx += bw+sc(l,Endpoint_Badge_Gap)
    }
    y += sc(l,Onboard_Title_H+Onboard_Gap)
    text_at(l,{x,y},l.colors.text,"端点",Body_Font_Size,l.view.strong_font)
    ar := rect(x+w-sc(l,Endpoint_Control_Size),y-sc(l,Endpoint_Tiny_Inset),sc(l,Endpoint_Control_Size),sc(l,Endpoint_Control_Size))
    if onboard_button(l,"##endpoint-open-add",ar,nil,.Plus,false,l.state.onboarding.endpoint_available,"添加端点") {
        l.emit({kind=.Endpoints_Draft_Reset})
        reset_endpoint_draft(o); o.endpoint_open=true; o.focus_endpoint=true
    }
    y += sc(l,Endpoint_Section_H)
    table_w := max(w,sc(l,Endpoint_Table_Open_Min if o.endpoint_open else Endpoint_Table_Min))
    table_h := sc(l,Endpoint_Header_H)+f32(len(l.state.onboarding.endpoints))*sc(l,Endpoint_Row_H)+(sc(l,Endpoint_Draft_H) if o.endpoint_open else 0)
    child_h := table_h+sc(l,Endpoint_Table_Scrollbar_Allowance)
    im.SetCursorScreenPos({x,y})
    table_bottom := y+child_h
    if im.BeginChild("##endpoint-table",{w,child_h},{},{.NoBackground,.HorizontalScrollbar}) {
        origin := im.GetCursorScreenPos(); tx := origin.x; ty := origin.y
        cd := im.GetWindowDrawList()
        table := rect(tx,ty,table_w,table_h); fill(cd,table,l.colors.card,sc(l,Card_Radius)); stroke(cd,table,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
        endpoint_head(l,cd,tx,ty,table_w)
        yy := draw_endpoint_rows(l,tx,ty+sc(l,Endpoint_Header_H),table_w)
        if o.endpoint_open do draw_endpoint_draft(l,o,tx,yy,table_w)
        im.SetCursorScreenPos(origin)
        im.Dummy({table_w,table_h})
    }
    im.EndChild()
    bottom := draw_onsite(l,x,table_bottom+sc(l,Onboard_Gap),w)
    return bottom+sc(l,Endpoint_Bottom_Pad)
}
