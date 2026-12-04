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

r6_dashed_rect :: proc(d: ^im.DrawList, r: Rect, c: u32, scale: f32, thick: f32 = Hairline) {
    dash := sc(Board_Layout{scale = scale},R6_Dash)
    gap := sc(Board_Layout{scale = scale},R6_Dash_Gap)
    th := sc(Board_Layout{scale = scale},thick)
    dashed(d,r.min.x,r.max.x,r.min.y,c,dash,gap,th)
    dashed(d,r.min.x,r.max.x,r.max.y,c,dash,gap,th)
    y := r.min.y
    for y < r.max.y {
        im.DrawList_AddLineV(d,r.min.x,y,min(y+dash,r.max.y),c,th)
        y += dash+gap
    }
    y = r.min.y
    for y < r.max.y {
        im.DrawList_AddLineV(d,r.max.x,y,min(y+dash,r.max.y),c,th)
        y += dash+gap
    }
}

r6_input :: proc(l: Board_Layout, id: cstring, r: Rect, buf: ^u8, cap: int, hint: cstring, border: u32, right_pad: f32 = R6_Field_Pad_X, focus: ^bool = nil) -> bool {
    d := im.GetWindowDrawList()
    fill(d,r,l.colors.card,sc(l,R6_Field_Radius))
    stroke(d,r,border,sc(l,R6_Field_Radius),sc(l,Overlay_Input_Stroke))
    im.SetCursorScreenPos({r.min.x+sc(l,R6_Input_Text_X),r.min.y+sc(l,R6_Field_Text_Y)})
    im.SetNextItemWidth(r.max.x-r.min.x-sc(l,R6_Input_Text_X)-right_pad)
    if focus != nil && focus^ {
        im.SetKeyboardFocusHere()
        focus^ = false
    }
    im.PushStyleColor(.FrameBg,l.colors.card)
    im.PushStyleColor(.Text,l.colors.text)
    changed := im.InputTextWithHint(id,hint,cstring(buf),uint(cap),{})
    im.PopStyleColor(2)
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
    iw := sc(l,Icon_Small_Size+R6_Tiny_Gap)
    tw := measure(l.view.mono_font,Small_Font_Size,label).x
    w := min(tw+sc(l,R6_Address_Pad_X*2)+iw,max_w)
    r := rect(x,y,w,sc(l,R6_Address_H))
    if address.is_new {
        fill(d,r,l.colors.accent_soft,sc(l,R6_Address_H*R6_Half))
        r6_dashed_rect(d,r,l.colors.accent,l.scale,sc(l,Hairline))
    } else {
        fill(d,r,l.colors.card,sc(l,R6_Address_H*R6_Half))
        stroke(d,r,l.colors.line,sc(l,R6_Address_H*R6_Half),sc(l,Hairline))
    }
    col := l.colors.accent if address.is_new else l.colors.muted
    draw_icon(l,d,{r.min.x+sc(l,R6_Address_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(r)},sc(l,Icon_Small_Size),col,link_icon(address.link))
    tx := r.min.x+sc(l,R6_Address_Pad_X)+iw
    text_clip(l,Rect{{tx,r.min.y},{r.max.x-sc(l,R6_Address_Pad_X),r.max.y}},{tx,center_y(r)-sc(l,Endpoint_Text_Y)},col,label,Small_Font_Size,l.view.mono_font)
    return w
}

discover_address_pills :: proc(l: Board_Layout, d: ^im.DrawList, x, y, w: f32, addresses: []Discover_Address_View) -> f32 {
    xx := x
    yy := y
    pitch := sc(l,R6_Address_H+R6_Tiny_Gap)
    for address in addresses {
        iw := sc(l,Icon_Small_Size+R6_Tiny_Gap)
        pw := measure(l.view.mono_font,Small_Font_Size,address.address).x+sc(l,R6_Address_Pad_X*2)+iw
        if xx > x && xx+pw > x+w {
            xx = x
            yy += pitch
        }
        used := discover_address_pill(l,d,xx,yy,max(sc(l,Hairline),x+w-xx),address)
        xx += used+sc(l,R6_Address_Gap)
    }
    return yy+pitch
}

discover_device_row :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, device: Discover_Device_View, index: int) -> f32 {
    narrow := w < sc(l,R6_Row_Narrow_Threshold)
    row_h := sc(l,R6_Device_Row_Narrow_H if narrow else R6_Device_Row_H)
    r := rect(x,y,w,row_h)
    selected := !device.bound
    if selected do fill(d,r,l.colors.accent_soft,sc(l,Card_Radius))
    if selected do im.DrawList_AddRectFilled(d,r.min,{r.min.x+sc(l,R6_Accent_Bar_W),r.max.y},l.colors.accent)
    stroke(d,r,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
    hline(d,x,x+w,r.max.y,l.colors.line,sc(l,Hairline))

    icon_box := rect(r.min.x+sc(l,R6_Device_Pad_Left),r.min.y+sc(l,R6_Tiny_Gap),sc(l,R6_Device_Icon_Box),sc(l,R6_Device_Icon_Box))
    fill(d,icon_box,l.colors.card if selected else l.colors.hover,sc(l,Sidebar_Row_Radius))
    if device.bound {
        paint_host_glyph(d,{center_x(icon_box),center_y(icon_box)},sc(l,R6_Device_Icon_Size),l.scale,l.colors.text,.Mac)
    } else {
        icon_r := rect(icon_box.min.x+sc(l,R6_Tiny_Gap),icon_box.min.y+sc(l,R6_Tiny_Gap),icon_box.max.x-icon_box.min.x-sc(l,R6_Tiny_Gap*2),icon_box.max.y-icon_box.min.y-sc(l,R6_Tiny_Gap*2))
        r6_dashed_rect(d,icon_r,l.colors.muted,l.scale,Monitor_Stroke)
        im.DrawList_AddLineV(d,center_x(icon_box),icon_box.max.y-sc(l,R6_Tiny_Gap),icon_box.max.y+sc(l,R6_Tiny_Gap),l.colors.muted,sc(l,Monitor_Stroke))
    }

    action_label := cstring("配对") if !device.bound else "合并到端点"
    action_w := measure(nil,Small_Font_Size,action_label).x+sc(l,R6_Button_Pad_X*2)
    info_x := icon_box.max.x+sc(l,R6_Device_Gap)
    info_w := w-sc(l,R6_Device_Pad_Left)-sc(l,R6_Device_Icon_Box)-sc(l,R6_Device_Gap)-sc(l,R6_Device_Pad_Right)
    if !narrow do info_w -= action_w+sc(l,R6_Device_Gap)
    title_y := r.min.y+sc(l,R6_Tiny_Gap)
    tx := info_x
    if device.bound && device.name != nil {
        text_clip(l,Rect{{tx,title_y},{info_x+info_w,title_y+sc(l,R6_Field_H)}},{tx,title_y+sc(l,R6_Field_Text_Y)},l.colors.text,device.name,Body_Font_Size,l.view.strong_font)
        tx += measure(l.view.strong_font,Body_Font_Size,device.name).x+sc(l,R6_Small_Gap)
    }
    spki := fmt.tprintf("spki %s",string(device.spki))
    spki_c,err := strings.clone_to_cstring(spki,context.temp_allocator)
    if err == nil {
        text_clip(l,Rect{{tx,title_y},{info_x+info_w,title_y+sc(l,R6_Field_H)}},{tx,title_y+sc(l,R6_Field_Text_Y)},l.colors.mono,spki_c,Small_Font_Size,l.view.mono_font)
        tx += measure(l.view.mono_font,Small_Font_Size,spki_c).x+sc(l,R6_Small_Gap)
    }
    badge_label := cstring("已绑定") if device.bound else "未绑定"
    badge_w := measure(nil,Small_Font_Size,badge_label).x+sc(l,R6_Badge_Pad_X*2)+(sc(l,Icon_Small_Size+R6_Tiny_Gap) if device.bound else 0)
    badge := rect(tx,title_y+sc(l,R6_Field_Text_Y),badge_w,sc(l,R6_Badge_H))
    fill(d,badge,l.colors.ok_soft if device.bound else l.colors.hover,sc(l,Settings_Badge_Radius))
    bx := badge.min.x+sc(l,R6_Badge_Pad_X)
    if device.bound {
        draw_icon(l,d,{bx+sc(l,Icon_Small_Size*R6_Half),center_y(badge)},sc(l,Icon_Small_Size),l.colors.ok,.Check)
        bx += sc(l,Icon_Small_Size+R6_Tiny_Gap)
    }
    text_clip(l,badge,{bx,center_y(badge)-sc(l,Endpoint_Text_Y)},l.colors.ok if device.bound else l.colors.text,badge_label,Small_Font_Size)

    address_y := title_y+sc(l,R6_Field_H+R6_Tiny_Gap)
    discover_address_pills(l,d,info_x,address_y,info_w,device.addresses)
    action_y := r.min.y+sc(l,R6_Device_Row_H*R6_Half-R6_Button_H*R6_Half) if !narrow else r.max.y-sc(l,R6_Button_H+R6_Tiny_Gap)
    action_x := r.max.x-sc(l,R6_Device_Pad_Right)-action_w if !narrow else info_x
    action := rect(action_x,action_y,action_w,sc(l,R6_Button_H))
    im.PushIDInt(i32(10000+index))
    if device.bound {
        merge_tip := l.state.discover.merge_message if l.state.discover.merge_message_error else nil
        if onboard_button(l,"##discover-merge",action,action_label,.Sync_Arrows,false,true,merge_tip) {
            l.emit({kind=.Discover_Merge_Endpoints,discover_index=index})
        }
    } else if onboard_button(l,"##discover-pair",action,action_label,.Key,true,true) {
        if o.discover_pair_open && o.discover_selected == index {
            discover_close_pair(o)
        } else {
            discover_select_pair_device(o,index,string(device.spki_prefix))
        }
    }
    im.PopID()
    return row_h
}

discover_attempts :: proc(l: Board_Layout, d: ^im.DrawList, r: Rect, remaining: int) {
    label := fmt.tprintf("%d/3",remaining)
    label_c,err := strings.clone_to_cstring(label,context.temp_allocator)
    if err != nil do return
    dots_w := sc(l,R6_Attempt_Dot*3+R6_Attempt_Gap*2)
    text_w := measure(l.view.mono_font,Small_Font_Size,label_c).x
    w := dots_w+text_w+sc(l,R6_Attempt_Pad_X*2+R6_Tiny_Gap)
    pill := rect(r.max.x-w,center_y(r)-sc(l,R6_Status_H*R6_Half),w,sc(l,R6_Status_H))
    stroke(d,pill,l.colors.line,sc(l,R6_Status_H*R6_Half),sc(l,Hairline))
    col := discover_attempt_color(l,remaining)
    xx := pill.min.x+sc(l,R6_Attempt_Pad_X)
    for i in 0..<3 {
        cc := im.Vec2{xx+sc(l,R6_Attempt_Dot*R6_Half),center_y(pill)}
        if i < remaining {
            im.DrawList_AddCircleFilled(d,cc,sc(l,R6_Attempt_Dot*R6_Half),col,0)
        } else {
            im.DrawList_AddCircle(d,cc,sc(l,R6_Attempt_Dot*R6_Half),l.colors.track,0,sc(l,Hairline))
        }
        xx += sc(l,R6_Attempt_Dot+R6_Attempt_Gap)
    }
    text_clip(l,pill,{xx,center_y(pill)-sc(l,Endpoint_Text_Y)},col,label_c,Small_Font_Size,l.view.mono_font)
}

discover_countdown :: proc(l: Board_Layout, d: ^im.DrawList, center: im.Vec2, seconds: int) {
    radius := sc(l,R6_Countdown_D*R6_Half)
    im.DrawList_AddCircle(d,center,radius,l.colors.track,0,sc(l,R6_Countdown_Stroke))
    ratio := clamp(f32(seconds)/f32(R6_Pair_Ttl),0,1)
    if ratio > 0 {
        im.DrawList_PathArcTo(d,center,radius,-R6_Full_Circle*R6_Quarter,-R6_Full_Circle*R6_Quarter+R6_Full_Circle*ratio,0)
        im.DrawList_PathStroke(d,l.colors.accent,sc(l,R6_Countdown_Stroke),{})
    }
    label := r6_temp_int(seconds)
    text_clip(l,rect(center.x-radius,center.y-radius,radius*2,radius*2),{center_x(rect(center.x-radius,center.y-radius,radius*2,radius*2))-measure(l.view.mono_font,Small_Font_Size,label).x*R6_Half,center_y(rect(center.x-radius,center.y-radius,radius*2,radius*2))-sc(l,Endpoint_Text_Y)},l.colors.text,label,Small_Font_Size,l.view.mono_font)
}

discover_pair_card :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, x, y, w: f32, device: Discover_Device_View) -> f32 {
    narrow := w < sc(l,R6_Pair_Fields_Narrow_Threshold)
    card_h := sc(l,R6_Pair_Card_Narrow_H if narrow else R6_Pair_Card_H)
    if l.state.discover.pair_message != nil do card_h += sc(l,R6_Field_H_Large+R6_Tiny_Gap)
    card := rect(x,y,w,card_h)
    fill(d,card,l.colors.card,sc(l,Card_Radius))
    stroke(d,card,l.colors.line,sc(l,Card_Radius),sc(l,Hairline))
    im.DrawList_AddRectFilled(d,card.min,{card.min.x+sc(l,R6_Accent_Bar_W),card.max.y},l.colors.accent)
    px := card.min.x+sc(l,R6_Pair_Pad_X)
    py := card.min.y+sc(l,R6_Pair_Pad_Y)
    draw_icon(l,d,{px+sc(l,Icon_Normal_Size*R6_Half),py+sc(l,R6_Field_H*R6_Half)},sc(l,Icon_Normal_Size),l.colors.accent,.Key)
    title := fmt.tprintf("与 %s 建立 CPace 信任",string(device.spki))
    title_c,err := strings.clone_to_cstring(title,context.temp_allocator)
    if err == nil {
        title_right := card.max.x-sc(l,R6_Pair_Pad_X)-sc(l,R6_Attempts_W)
        text_clip(l,Rect{{px+sc(l,Icon_Normal_Size+R6_Small_Gap),py},{title_right,py+sc(l,R6_Field_H)}},{px+sc(l,Icon_Normal_Size+R6_Small_Gap),py+sc(l,R6_Field_Text_Y)},l.colors.text,title_c,Body_Font_Size,l.view.strong_font)
    }
    discover_attempts(l,d,Rect{{card.max.x-sc(l,R6_Confirm_W),py},{card.max.x-sc(l,R6_Pair_Pad_X),py+sc(l,R6_Field_H)}},l.state.discover.pair_attempts_remaining)

    step1_y := py+sc(l,R6_Pair_Gap+R6_Field_H)
    step_cc := im.Vec2{px+sc(l,R6_Step_D*R6_Half),step1_y+sc(l,R6_Step_D*R6_Half)}
    im.DrawList_AddCircleFilled(d,step_cc,sc(l,R6_Step_D*R6_Half),l.colors.hover,0)
    text_clip(l,rect(step_cc.x-sc(l,R6_Step_D*R6_Half),step_cc.y-sc(l,R6_Step_D*R6_Half),sc(l,R6_Step_D),sc(l,R6_Step_D)),{step_cc.x-measure(nil,Small_Font_Size,"1").x*R6_Half,step_cc.y-sc(l,Endpoint_Text_Y)},l.colors.text,"1",Small_Font_Size,l.view.mono_font)
    terminal := rect(px+sc(l,R6_Step_D+R6_Step_Gap),step1_y,w-sc(l,R6_Pair_Pad_X*2+R6_Step_D+R6_Step_Gap),sc(l,R6_Terminal_H))
    fill(d,terminal,l.colors.preview_base,sc(l,Overlay_Field_Radius))
    draw_icon(l,d,{terminal.min.x+sc(l,R6_Terminal_Pad_Left)+sc(l,Icon_Small_Size*R6_Half),center_y(terminal)},sc(l,Icon_Small_Size),l.colors.terminal_text,.Terminal)
    command := cstring("$ ws pair open --ttl 120")
    text_clip(l,Rect{{terminal.min.x+sc(l,R6_Terminal_Pad_Left+Icon_Small_Size+R6_Tiny_Gap),terminal.min.y},{terminal.max.x-sc(l,R6_Terminal_Pad_Right+R6_Copy_Button),terminal.max.y}},{terminal.min.x+sc(l,R6_Terminal_Pad_Left+Icon_Small_Size+R6_Tiny_Gap),center_y(terminal)-sc(l,Endpoint_Text_Y)},l.colors.terminal_text,command,Small_Font_Size,l.view.mono_font)
    copy_r := rect(terminal.max.x-sc(l,R6_Terminal_Pad_Right+R6_Copy_Button),center_y(terminal)-sc(l,R6_Copy_Button*R6_Half),sc(l,R6_Copy_Button),sc(l,R6_Copy_Button))
    if onboard_button(l,"##copy-pair-command",copy_r,nil,.Copy,false,true,"复制命令") {
        discover_start_countdown(o)
        l.emit({kind=.Discover_Copy_Pair_Command,text="ws pair open --ttl 120"})
    }

    step2_y := step1_y+sc(l,R6_Terminal_H+R6_Pair_Gap)
    step2_cc := im.Vec2{px+sc(l,R6_Step_D*R6_Half),step2_y+sc(l,R6_Field_H_Large*R6_Half)}
    im.DrawList_AddCircleFilled(d,step2_cc,sc(l,R6_Step_D*R6_Half),l.colors.accent,0)
    text_clip(l,rect(step2_cc.x-sc(l,R6_Step_D*R6_Half),step2_cc.y-sc(l,R6_Step_D*R6_Half),sc(l,R6_Step_D),sc(l,R6_Step_D)),{step2_cc.x-measure(nil,Small_Font_Size,"2").x*R6_Half,step2_cc.y-sc(l,Endpoint_Text_Y)},l.colors.on_accent,"2",Small_Font_Size,l.view.mono_font)
    fields_x := px+sc(l,R6_Step_D+R6_Step_Gap)
    fields_w := w-sc(l,R6_Pair_Pad_X*2+R6_Step_D+R6_Step_Gap)
    code_valid := valid_pair_code(string(cstring(&o.discover_pair_code[0])))
    code_border := l.colors.ok if code_valid else l.colors.line
    code_r := rect(fields_x,step2_y,fields_w if narrow else max(sc(l,R6_Pair_Code_Min),fields_w-sc(l,R6_Alias_W+R6_Confirm_W+R6_Cancel_W+R6_Small_Gap*3)),sc(l,R6_Field_H_Large))
    if r6_input(l,"##pair-code",code_r,&o.discover_pair_code[0],len(o.discover_pair_code),"XXXX-XXXX",code_border,sc(l,R6_Input_Right_Pad)) {
        o.discover_pair_code[9] = 0
        discover_start_countdown(o)
    }
    if code_valid do draw_icon(l,d,{code_r.max.x-sc(l,R6_Code_Check_Right),center_y(code_r)},sc(l,Icon_Normal_Size),l.colors.ok,.Check)
    seconds := discover_countdown_seconds(o)
    discover_countdown(l,d,{code_r.max.x-sc(l,R6_Countdown_Right),center_y(code_r)},seconds)

    alias_x := code_r.max.x+sc(l,R6_Small_Gap) if !narrow else fields_x
    alias_y := code_r.min.y if !narrow else code_r.max.y+sc(l,R6_Small_Gap)
    alias_w := sc(l,R6_Alias_W) if !narrow else fields_w
    alias_r := rect(alias_x,alias_y,alias_w,sc(l,R6_Field_H_Large))
    if r6_input(l,"##pair-alias",alias_r,&o.discover_pair_alias[0],len(o.discover_pair_alias),"备注名",l.colors.line) {
        discover_start_countdown(o)
    }
    confirm_x := alias_r.max.x+sc(l,R6_Small_Gap) if !narrow else fields_x
    confirm_y := alias_r.min.y if !narrow else alias_r.max.y+sc(l,R6_Small_Gap)
    confirm_r := rect(confirm_x,confirm_y,sc(l,R6_Confirm_W),sc(l,R6_Field_H_Large))
    can_confirm := code_valid && l.state.discover.pair_attempts_remaining > 0 && !l.state.discover.pairing
    if onboard_button(l,"##pair-confirm",confirm_r,"确认配对",.Shield,true,can_confirm,"请输入有效的 8 位 base32 配对码") {
        if intent, ok := discover_pair_intent(o,l.state.discover.devices,cstring(&o.discover_pair_code[0]),cstring(&o.discover_pair_alias[0])); ok {
            l.emit(intent)
            o.discover_pair_code = {}
        }
    }
    cancel_x := confirm_r.max.x+sc(l,R6_Small_Gap) if !narrow else confirm_r.max.x+sc(l,R6_Small_Gap)
    cancel_y := confirm_r.min.y
    cancel_r := rect(cancel_x,cancel_y,sc(l,R6_Cancel_W),sc(l,R6_Field_H_Large))
    if onboard_button(l,"##pair-cancel",cancel_r,"取消",.Close,false,true) {
        discover_close_pair(o)
    }

    if l.state.discover.pair_message != nil {
        msg := rect(px,card.max.y-sc(l,R6_Field_H_Large+R6_Pair_Pad_Y),w-sc(l,R6_Pair_Pad_X*2),sc(l,R6_Field_H_Large))
        fill(d,msg,l.colors.err_soft if l.state.discover.pair_message_error else l.colors.ok_soft,sc(l,R6_Field_Radius))
        col := l.colors.err if l.state.discover.pair_message_error else l.colors.ok
        draw_icon(l,d,{msg.min.x+sc(l,R6_Field_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(msg)},sc(l,Icon_Small_Size),col,.Warning if l.state.discover.pair_message_error else .Check)
        text_clip(l,msg,{msg.min.x+sc(l,R6_Field_Pad_X+Icon_Small_Size+R6_Tiny_Gap),center_y(msg)-sc(l,Endpoint_Text_Y)},col,l.state.discover.pair_message,Small_Font_Size)
    }
    return card_h
}

discover_footer :: proc(l: Board_Layout, o: ^Overlay_View, d: ^im.DrawList, r: Rect) {
    cy := center_y(r)
    icons := [3]Icon{.Bolt,.Network,.Wifi}
    enabled := [3]bool{l.state.discover.thunderbolt,l.state.discover.ethernet,l.state.discover.wifi}
    pill_w := sc(l,R6_Interface_Pad_X*2+Icon_Small_Size*3+R6_Interface_Icon_Gap*2)
    pill := rect(r.min.x,cy-sc(l,R6_Interface_H*R6_Half),pill_w,sc(l,R6_Interface_H))
    fill(d,pill,l.colors.hover,sc(l,R6_Interface_H*R6_Half))
    for i in 0..<3 {
        cc := im.Vec2{pill.min.x+sc(l,R6_Interface_Pad_X)+sc(l,Icon_Small_Size*R6_Half)+f32(i)*sc(l,Icon_Small_Size+R6_Interface_Icon_Gap),cy}
        col := l.colors.accent if enabled[i] && i < 2 else (l.colors.text if enabled[i] else l.colors.faint)
        draw_icon(l,d,cc,sc(l,Icon_Small_Size),col,icons[i])
        if !enabled[i] {
            im.DrawList_AddLine(d,{cc.x-sc(l,Icon_Small_Size*R6_Half)+sc(l,R6_Interface_Slash_Inset),cc.y+sc(l,Icon_Small_Size*R6_Half)-sc(l,R6_Interface_Slash_Inset)},{cc.x+sc(l,Icon_Small_Size*R6_Half)-sc(l,R6_Interface_Slash_Inset),cc.y-sc(l,Icon_Small_Size*R6_Half)+sc(l,R6_Interface_Slash_Inset)},l.colors.err,sc(l,Hairline))
        }
    }
    text_at(l,{pill.max.x+sc(l,R6_Small_Gap),cy-sc(l,Endpoint_Text_Y)},l.colors.muted,"仅显示允许接口上的广播",Small_Font_Size)
    close_r := rect(r.max.x-sc(l,R6_Cancel_W),cy-sc(l,R6_Button_H*R6_Half),sc(l,R6_Cancel_W),sc(l,R6_Button_H))
    if onboard_button(l,"##discover-close",close_r,"关闭",.Close,false,true) {
        onboarding_close(l,o)
    }
}

draw_discover :: proc(l: Board_Layout, o: ^Overlay_View, r: Rect) {
    d := im.GetWindowDrawList()
    right := onboard_left(l,o,r)
    footer := Rect{{right.min.x,right.max.y-sc(l,Onboard_Bottom+R6_Footer_H)},{right.max.x,right.max.y-sc(l,Onboard_Bottom)}}
    content := Rect{right.min,{right.max.x,footer.min.y}}
    im.SetCursorScreenPos(content.min)
    if im.BeginChild("##discover-content",{content.max.x-content.min.x,content.max.y-content.min.y},{},{.NoBackground}) {
        cd := im.GetWindowDrawList()
        origin := im.GetCursorScreenPos()
        x := origin.x+sc(l,Onboard_Right_Pad)
        y := origin.y+sc(l,Onboard_Top)
        w := content.max.x-content.min.x-sc(l,Onboard_Right_Pad*2)
        narrow := w < sc(l,R6_Narrow_Threshold)
        _ = discover_refresh_pair_target(o,l.state.discover.devices)
        text_at(l,{x,y},l.colors.text,"局域网发现",Title_Font_Size,l.view.strong_font)
        scan_r := rect(x+w-sc(l,R6_Icon_Button_Size),y-sc(l,R6_Tiny_Gap),sc(l,R6_Icon_Button_Size),sc(l,R6_Icon_Button_Size))
        if icon_button(l,"##discover-scan",scan_r,.Sync,"重新扫描",!l.state.discover.scanning,false) do l.emit({kind=.Discover_Scan})
        status_x := x if narrow else x+measure(l.view.strong_font,Title_Font_Size,"局域网发现").x+sc(l,R6_Gap)
        status_y := y+sc(l,Onboard_Title_H+R6_Tiny_Gap) if narrow else y
        status_w := measure(l.view.mono_font,Small_Font_Size,l.state.discover.service).x+sc(l,R6_Status_Pad_X*2+Icon_Small_Size+R6_Tiny_Gap)
        status := rect(status_x,status_y,status_w,sc(l,R6_Status_H))
        fill(cd,status,l.colors.ok_soft,sc(l,R6_Status_H*R6_Half))
        im.DrawList_AddCircleFilled(cd,{status.min.x+sc(l,R6_Status_Pad_X)+sc(l,Icon_Small_Size*R6_Half),center_y(status)},sc(l,Sidebar_Online_Size*R6_Half),l.colors.ok,0)
        text_clip(l,status,{status.min.x+sc(l,R6_Status_Pad_X+Icon_Small_Size+R6_Tiny_Gap),center_y(status)-sc(l,Endpoint_Text_Y)},l.colors.ok,l.state.discover.service,Small_Font_Size,l.view.mono_font)
        y = status_y+sc(l,R6_Status_H+R6_Gap)
        for device,index in l.state.discover.devices {
            y += discover_device_row(l,o,cd,x,y,w,device,index)+sc(l,R6_Small_Gap)
        }
        if o.discover_pair_open {
            if selected := discover_refresh_pair_target(o,l.state.discover.devices); selected >= 0 {
                y += discover_pair_card(l,o,cd,x,y,w,l.state.discover.devices[selected])+sc(l,R6_Card_Gap)
            }
        }
        im.SetCursorScreenPos(origin)
        im.Dummy({content.max.x-content.min.x,max(sc(l,Onboard_Content_Min_H),y-origin.y)})
    }
    im.EndChild()
    discover_footer(l,o,d,footer)
    onboard_close(l,o,r)
}
