// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

// Shared geometry.
Design_Width :: 1440
Design_Height :: 900
Min_Client_Width :: 680
Min_Client_Height :: 465
Dpi_Base :: 96

Body_Font_Size :: 13
Small_Font_Size :: 12
Title_Font_Size :: 20
Icon_Normal_Size :: 16
Icon_Small_Size :: 14
Icon_Viewbox :: 24
Stroke :: 1.6

Square_Radius :: 0
Hairline :: 1
Transparent_Alpha :: 0
Muted_Disabled_Alpha :: 140
Accent_Outline_Alpha :: 110
Focus_Stroke :: 1.3
Selected_Stroke :: 1.5
Topology_Stroke :: 2
Monitor_Stroke :: 2
Shadow_Y :: 1
Shadow_Blur :: 2

// Sidebar.
Sidebar_Width :: 240
Sidebar_Pad_X :: 10
Sidebar_Top :: 8
Sidebar_Header_H :: 44
Sidebar_Brand_Size :: 16
Sidebar_Brand_Inset :: 8
Sidebar_Menu_Offset :: 38
Sidebar_Top_Icon_Gap :: 34
Sidebar_Command_Offset :: 34
Sidebar_Plus_Offset :: 68
Sidebar_Top_Right_W :: 92
Sidebar_Host_H :: 30
Sidebar_Nav_H :: 32
Sidebar_Nav_Gap :: 2
Sidebar_Child_Indent :: 12
Sidebar_Group_Gap :: 14
Sidebar_Bottom_H :: 28
Sidebar_Row_Radius :: 6
Sidebar_Row_Icon_X :: 14
Sidebar_Row_Label_X :: 28
Sidebar_Row_Label_Y :: 8
Sidebar_Online_Size :: 6
Sidebar_Online_X :: 20
Sidebar_Online_Y :: 20
Sidebar_Host_Label_X :: 28
Sidebar_Host_Label_Y :: 8
Sidebar_Host_Glyph_Size :: 12
Sidebar_Bolt_X :: 14
Sidebar_Badge_W :: 22
Sidebar_Badge_H :: 18
Sidebar_Badge_Right :: 28
Sidebar_Badge_Text_X :: 7
Sidebar_Badge_Text_Y :: 8
Sidebar_Bottom_Icon_X :: 16
Sidebar_Network_Right :: 62
Sidebar_Theme_Right :: 42
Sidebar_Theme_Y_Inset :: 10
Sidebar_Theme_W :: 28
Sidebar_Theme_H :: 20

// Caption and page header.
Caption_Top_Inset :: 8
Caption_Height :: 36
Caption_Reserved_Right :: 226
Caption_Action_Width :: 46
Caption_Icon_X :: 8
Caption_Label_Inset :: 22
Caption_Text_Y :: 7
Caption_Section_First :: 16
Caption_Section_Second :: 48

Content_Pad_X :: 24
Content_Pad_Y :: 14
Header_H :: 32
Header_Gap :: 16
Header_Status_X :: 4
Header_Status_Radius :: 3.5
Header_Title_X :: 15
Header_Title_Y :: 14
Header_OS_Gap :: 12
Header_OS_Y :: 7
Header_Action_W :: 30
Header_Action_Right :: 38
Header_Action_Gap :: 38

// Cards and shared title row.
Card_Gap :: 14
Card_Min_Width :: 440
Card_Pad_X :: 16
Card_Pad_Y :: 14
Card_Radius :: 10
Card_Title_Y :: 17
Card_Title_Icon_X :: 7
Card_Title_Text_X :: 20
Card_Title_Text_Y :: 8
Card_Title_Right :: 90
Card_Action_Size :: 28
Card_Action_Y :: 7
Channel_Card_H :: 164
Display_Card_H :: 164
Stream_Card_H :: 175
Clipboard_Card_H :: Stream_Card_H
Policy_Card_H :: 188
Events_Card_H :: Policy_Card_H
R5_Card_Body_Y :: 43
Clipboard_Row_H :: 34
Clipboard_Time_W :: 56
Clipboard_Icon_Pitch :: 34
Clipboard_Action_W :: 30
Clipboard_Action_Gap :: 4
R5_Row_Gap :: 8
Policy_Row_H :: 42
Policy_Chip_H :: 26
Policy_Chip_Pad :: 9
Toggle_W :: 36
Toggle_H :: 20
Toggle_Knob_W :: 16
Toggle_Pad :: 2
Event_Row_H :: 21
Event_Time_W :: 67
Event_Category_W :: 54
Clipboard_Max_Rows :: 3
Clipboard_Row_Icon_X :: 8
Clipboard_Row_Text_X :: 24
Clipboard_Meta_Gap :: 8
Clipboard_Direction_Inset :: 12
Clipboard_Meta_Right_Inset :: 24
R5_Action_Inset :: 2
R5_Action_Inset_Y :: 4
Policy_Max_Rows :: 3
Policy_Arrow_W :: 26
Policy_Right_Inset :: 28
Policy_Chip_Gap :: 6
Policy_Chip_Text_X :: Policy_Chip_Pad + Icon_Small_Size + Policy_Chip_Gap
Policy_Chip_Width_Extra :: Policy_Chip_Text_X + Policy_Chip_Pad
Policy_Lock_X :: 13
Events_Max_Rows :: 5
Event_Summary_Gap :: 4

// Channel card topology.
Channel_End_W :: 76
Channel_Icon_Box :: 44
Channel_Pill_H :: 26
Channel_Line_Gap :: 12
Channel_Dash :: 8
Channel_Dash_Gap :: 6
Channel_Topology_Y :: 58
Channel_End_Inset :: 18
Channel_End_Glyph_Size :: 18
Channel_End_Radius :: 8
Channel_Pill_Pad_X :: 42
Channel_Pill_Icon_X :: 10
Channel_Pill_Text_X :: 28
Channel_Standby_Pad_X :: 44
Channel_Standby_Gap_Y :: 42
Channel_Standby_H :: 24

// Display card.
Display_Body_Y :: 42
Display_Narrow_W :: 430
Monitor_W :: 148
Monitor_H :: 84
Monitor_Narrow_W :: 104
Monitor_Screen_Inset :: 4
Monitor_Screen_Radius :: 4
Monitor_Neck_H :: 8
Monitor_Neck_W :: 5
Monitor_Base_W :: 52
Monitor_Base_H :: 3
Radio_Row_H :: 40
Monitor_Row_Gap :: 18
Display_Row_Gap :: 5
Display_Min_Row_W :: 120
Input_Label_X :: 20
Input_Radio_X :: 5
Input_Radio_Radius :: 7
Input_Radio_Ring_Radius :: 6
Input_Radio_Center_X :: 15
Input_Row_Radius :: 6
Input_Radio_Inner :: 3

// Stream card.
Stream_Body_Y :: 43
Stream_Info_Gap_X :: 20
Stream_Info_Y :: 12
Stream_Info_Row_H :: 27
Stream_Info_Label_X :: 20
Stream_Segmented_W :: 64
Stream_Segmented_H :: 26
Segmented_Control_Radius :: 5
Preview_W :: 168
Preview_H :: 105
Preview_Radius :: 8
Preview_Top_Bar_H :: 7
Preview_Back_X :: 14
Preview_Back_Y :: 20
Preview_Back_W :: 76
Preview_Back_H :: 50
Preview_Front_X :: 70
Preview_Front_Y :: 36
Preview_Front_W :: 82
Preview_Front_H :: 54
Preview_Shadow_X :: 3
Preview_Shadow_Y :: 4
Play_Diameter :: 40
Play_Icon_Size :: 18
Play_Hover_Ring_Extra :: 3

// Status bar.
Status_H :: 28
Status_Dot_Size :: 6
Status_Dot_X :: 26
Status_Text_X :: 38
Status_Text_Y :: 7
Status_Outlets_Width :: 76
Status_Outlet_Gap :: 24


// Small interaction and clipping metrics.
Button_Focus_Stroke :: 1
Card_Title_H :: 34
Channel_End_Label_H :: 18
Channel_End_Label_Gap :: 5
Channel_End_Label_X :: 8
Channel_Pill_Icon_Size :: 12
Channel_Standby_Radius :: 12
Channel_Standby_Stroke :: 1.5
Input_Row_Text_Y :: 8
Input_Right_Pad :: 10
Input_Right_Gap :: 12
Input_Row_Icon_X :: 34
Input_Row_Label_X :: 50
Input_Row_Port_W :: 66
Monitor_Inner_Icon_Y :: 8
Monitor_Name_Offset_Y :: 4
Stream_Segment_Inset :: 2
Stream_Segment_W :: 29
Stream_Segment_H :: 22
Stream_Segment_Second_X :: 33
Stream_Info_Icon_X :: 7
Stream_Info_Icon_Y :: 7
Stream_Info_Text_H :: 18
Status_Agent_X :: 82
Status_Start_X :: 54
Status_Start_W :: 86
Status_Start_H :: 20
Status_Pill_Radius :: 5
Status_Start_Text_X :: 9
Cards_Bottom_Inset :: 8
Cards_Content_Bottom :: 24
Cards_Two_Column_Bottom :: 40

Overlay_Side_W :: Sidebar_Width
Overlay_Margin :: 16
Overlay_W :: 1080
Overlay_H :: 700
Overlay_Close_Top :: 10
Overlay_Close_Right :: 10
Overlay_Close_W :: 32
Overlay_Side_Pad :: 14
Overlay_Tab_H :: 34
Overlay_Tab_Gap :: 2
Overlay_Field_Radius :: 6
Overlay_Field_Pad :: 10
Switcher_W :: 560
Switcher_Top :: 150
Switcher_Pad :: 6
Switcher_Search_H :: 38
Switcher_Group_H :: 28
Switcher_Action_H :: 36
Switcher_Footer_H :: 40
Switcher_Group_Gap :: 4
Switcher_Keycap_Pad_X :: 12
Switcher_Keycap_Right :: 10
Switcher_Keycap_H :: 18
Switcher_Keycap_Radius :: 4
Switcher_Keycap_Text_Y :: 6
Switcher_Enter_Keycap_W :: 24
Switcher_Input_Text_Y :: 7
Switcher_Group_Icon_X :: 16
Switcher_Group_Icon_Size :: 11
Switcher_Group_Text_X :: 29
Switcher_Group_Text_Y :: 6
Switcher_Row_Icon_X :: 18
Switcher_Row_Text_X :: 36
Switcher_Row_Text_Y :: 7
Switcher_Check_Right :: 22
Switcher_Pending_Right :: 30
Switcher_Pending_W :: 18
Switcher_Pending_Text_Y :: 6
Settings_Right_Pad :: 48
Settings_Top :: 30
Settings_Intro_H :: 66
Settings_Gap :: 18
Settings_Row_H :: 46
Settings_Choice_W :: 150
Settings_Badge_W :: 24
Overlay_Input_Stroke :: 1
Settings_Intro_Icon_W :: 36
Settings_Intro_Pad :: 16
Settings_Intro_Toggle_Gap :: f32(8)
Settings_Intro_Gap :: 10
Settings_After_Intro :: 18
Settings_Host_Title_Gap :: 26
Settings_Host_Row_Gap :: 8
Settings_Search_H :: 34
Settings_File_H :: 30
Settings_Badge_Gap :: 4
Settings_Lock_Pad :: 6
Settings_Section_Pad :: 14
Settings_Text_X :: 10
Settings_Icon_X :: 12
Settings_Control_Right :: 12
Settings_Row_Icon_Center_X :: 8
Settings_Row_Label_X :: 28
Settings_Intro_Icon_Size :: 18
Settings_Intro_Arrow_Y_Offset :: 3
Settings_Intro_Arrow_Thickness :: 1.8
Settings_Host_Title_H :: 16
Settings_Search_Icon_X :: 17
Settings_Search_Text_X :: 30
Settings_Search_Right :: 38
Settings_Search_Text_Y :: 6
Settings_Search_Gap :: 10
Settings_Tab_Icon_X :: 18
Settings_Tab_Text_X :: 36
Settings_Title_H :: 24
Settings_Row_Text_X :: 36
Settings_Row_Text_Y :: 7
Settings_Intro_Text_Gap :: 24
Settings_File_Text_X :: 10
Settings_File_Chevron_Right :: 16
Settings_Lock_Right :: 24
Settings_Host_Glyph_X :: 22
Settings_Host_Text_X :: 42
Settings_Host_Name_Gap :: f32(8)
Settings_Unsupported_Right :: f32(58)
Settings_Host_Adjust_W :: 28
Settings_Host_Adjust_Right :: 42
Settings_Permission_Right :: 153
Settings_Badge_Text_Right :: 123
Settings_Badge_Image_Right :: 95
Settings_Badge_File_Right :: 67
Settings_Badge_Radius :: 5
Settings_Badge_Icon_Size :: 13
Settings_Intro_Well_Radius :: 8
Settings_Intro_Arrow_W :: 19
Settings_Intro_Arrow_Gap :: 26
Settings_Text_Arrow_W :: 14
Settings_Bottom_Pad :: 24

Onboard_Tab_Top :: 16
Onboard_Tab_H :: 36
Onboard_Right_Pad :: 36
Onboard_Top :: 28
Onboard_Bottom :: 20
Onboard_Gap :: 20
Onboard_Footer_H :: 32
Onboard_Field_H :: 36
Onboard_Field_Min :: 280
Onboard_Field_Gap_X :: 18
Onboard_Field_Gap_Y :: 12
Onboard_Step_D :: 20
Onboard_Step_Stroke :: 2
Onboard_Step_Gap :: 6
Onboard_Host_Badge_H :: 24
Onboard_Confirm_Pad_X :: 18
Onboard_Confirm_Pad_Y :: 16
Onboard_Confirm_Gap :: 12
Onboard_Confirm_Cols_Gap :: 10
Onboard_Confirm_Field_Min :: 300
Onboard_Confirm_Field_H :: 44
Onboard_Confirm_Action_H :: 34
Onboard_Logs_Min :: 110
Onboard_Logs_Pad_X :: 14
Onboard_Logs_Pad_Y :: 10
Onboard_Logs_Line_H :: 21
Onboard_Button_H :: 32
Onboard_Button_Pad_X :: 13
Onboard_Button_Gap :: 8
Onboard_Button_Icon_Gap :: 6
Onboard_Input_Pad_X :: 10
Onboard_Input_Text_Y :: 8
Onboard_Title_H :: 24
Onboard_Subtitle_H :: 18
Onboard_Label_H :: 18
Onboard_Card_Pad :: 16
Onboard_Step_Line_W :: 18
Onboard_Step_Row_H :: 24
Onboard_Confirm_H :: 178
Endpoint_Table_Min :: 640
Endpoint_Table_Open_Min :: 700
Endpoint_Header_H :: 34
Endpoint_Row_H :: 44
Endpoint_Draft_H :: 52
Endpoint_Col_Priority :: 44
Endpoint_Col_Address :: 188
Endpoint_Col_Link :: 67
Endpoint_Col_Via :: 126
Endpoint_Col_Bind :: 122
Endpoint_Col_RTT :: 75
Endpoint_Action_W :: 30
Endpoint_Action_Gap :: 6
Endpoint_Draft_Line :: 3
Endpoint_Draft_Field_W :: 176
Endpoint_Combo_Via_W :: 116
Endpoint_Combo_Bind_W :: 112
Endpoint_Status_Pill_H :: 24
Endpoint_Status_Pill_PAD_X :: 9
Endpoint_Onsite_Progress_W :: 96
Endpoint_Onsite_Progress_H :: 4
Endpoint_Onsite_Row_H :: 36
Endpoint_Onsite_Col_Min :: 320
Endpoint_Table_Pad :: 12
Endpoint_Small_Gap :: 8
Endpoint_Tiny_Inset :: 4
Endpoint_Control_Size :: 30
Endpoint_Section_H :: 28
Endpoint_Badge_Gap :: 8
Endpoint_Badge_Y :: 1
Endpoint_Badge_Pad_X :: 10
Endpoint_Badge_Icon_Gap :: 6
Endpoint_Header_Badges_Gap :: 12
Endpoint_Table_Scrollbar_Allowance :: 10
Endpoint_Bottom_Pad :: 8
Endpoint_Onsite_Card_Pad :: 14
Endpoint_Onsite_Header_H :: 44
Endpoint_Onsite_Header_Gap :: 12
Endpoint_Onsite_Progress_Y :: 18
Endpoint_Onsite_Count_Y :: 12
Endpoint_Onsite_Recheck_Y :: 8
Endpoint_Onsite_Icon_X :: 12
Endpoint_Onsite_Text_X :: 28
Onboard_Checkbox_Box_W :: 18
Onboard_Checkbox_Text_Gap :: 6
Onboard_Checkbox_Gap :: 24
Onboard_Step_Track_Stroke :: 2
Onboard_Confirm_Title_Row_H :: 24
Onboard_Copy_W :: 30
Onboard_Content_Min_H :: 620
Endpoint_Scrollbar_Allowance :: 12
Onboard_Test_W :: 92
Onboard_Save_W :: 72
Onboard_Cancel_W :: 72
Onboard_Target_Prefix_X :: 7
Onboard_Target_Input_X :: 48
Onboard_Target_Input_Right :: 58
Onboard_Step_Block_H :: 58
Onboard_Confirm_Title_Y :: 2
Onboard_Confirm_Fields_Y :: 48
Onboard_Confirm_Action_W :: 96
Onboard_Logs_Bottom_Inset :: 4
Onboard_LAN_Badge_Right :: 42
Onboard_LAN_Badge_W :: 30
Endpoint_Control_Half :: 15
Endpoint_Link_Icon_X :: 20
Endpoint_Link_Text_X :: 34
Endpoint_RTT_Check_X :: 18
Endpoint_RTT_Text_X :: 32
Endpoint_Port_Suffix_Right :: 42
Endpoint_Table_Header_Y :: 8
Endpoint_Text_Y :: 7
Endpoint_Grip_X :: 15
Endpoint_Ordinal_X :: 28

// R6 shared discovery and policy geometry.
R6_Gap :: 18
R6_Small_Gap :: 8
R6_Tiny_Gap :: 6
R6_Header_H :: 32
R6_Button_H :: 32
R6_Button_Pad_X :: 14
R6_Icon_Button_Size :: 32
R6_Card_Pad_X :: 18
R6_Card_Pad_Y :: 16
R6_Card_Gap :: 16
R6_Field_H :: 34
R6_Field_H_Large :: 40
R6_Field_Radius :: 6
R6_Field_Pad_X :: 10
R6_Field_Text_Y :: 8
R6_Input_Text_X :: 12
R6_Input_Right_Pad :: 74
R6_Device_Row_H :: 64
R6_Device_Row_Narrow_H :: 116
R6_Device_Icon_Box :: 36
R6_Device_Icon_Size :: 20
R6_Device_Gap :: 12
R6_Device_Pad_Left :: 17
R6_Device_Pad_Right :: 14
R6_Accent_Bar_W :: 3
R6_Badge_H :: 18
R6_Badge_Pad_X :: 7
R6_Status_H :: 24
R6_Status_Pad_X :: 10
R6_Address_H :: 24
R6_Address_Pad_X :: 9
R6_Address_Gap :: 6
R6_Pair_Pad_X :: 21
R6_Pair_Pad_Y :: 16
R6_Pair_Gap :: 14
R6_Step_D :: 22
R6_Step_Gap :: 12
R6_Terminal_H :: 40
R6_Terminal_Pad_Left :: 12
R6_Terminal_Pad_Right :: 6
R6_Copy_Button :: 30
R6_Countdown_D :: 26
R6_Countdown_Right :: 18
R6_Code_Check_Right :: 52
R6_Countdown_Stroke :: 2.5
R6_Attempt_Dot :: 7
R6_Attempt_Gap :: 4
R6_Attempt_Pad_X :: 9
R6_Attempts_W :: 88
R6_Footer_H :: 32
R6_Interface_H :: 28
R6_Interface_Pad_X :: 10
R6_Interface_Icon_Gap :: 8
R6_Interface_Slash_Inset :: 3
R6_Narrow_Threshold :: 560
R6_Row_Narrow_Threshold :: 620
R6_Pair_Fields_Narrow_Threshold :: 700
R6_Pair_Code_Min :: 200
R6_Alias_W :: 150
R6_Confirm_W :: 104
R6_Cancel_W :: 72
R6_Pair_Card_H :: 232
R6_Pair_Card_Narrow_H :: 320
R6_Pair_Ttl :: 120
R6_Full_Circle :: 6.283185307179586
R6_Half :: 0.5
R6_Quarter :: 0.25
R6_Dash :: 4
R6_Dash_Gap :: 3
R6_Policy_Row_H :: 46
R6_Policy_Chip_H :: 26
R6_Policy_Chip_Pad_X :: 9
R6_Policy_Chip_Gap :: 6
R6_Policy_Time_W :: 44
R6_Policy_Delete_W :: 28
R6_Policy_Label_W :: 40
R6_Policy_Grid_Gap_X :: 12
R6_Policy_Grid_Gap_Y :: 10
R6_Policy_Action_Gap :: 8
R6_Policy_Action_H :: 34
R6_Policy_Action_Delete_W :: 34
R6_Policy_Combo_Min :: 220
R6_Policy_Host_Min :: 180
R6_Policy_ID_Min :: 280
R6_Policy_VidPid_W :: 64
R6_Policy_At_Most_Once_Pad_X :: 7
R6_Policy_Warning_Min_H :: 34
R6_Policy_Warning_Pad_X :: 10
R6_Policy_Warning_Pad_Y :: 6
R6_Policy_Add_Action_H :: 30
R6_Policy_Footer_Pad_Top :: 12
R6_Policy_Editor_Top_Gap :: 14
R6_Policy_Editor_Base_H :: 250
R6_Policy_Editor_Action_H :: 42
R6_Policy_Editor_Action_Narrow_H :: 92
R6_Policy_Editor_Narrow_Threshold :: 620
R6_Policy_ID_Prefix_W :: 32
R6_Policy_Validation_Max_W :: 220
R6_Policy_Condition_W :: 120
R6_Policy_Condition_Label_W :: 48
R6_Policy_Debounce_Suffix_W :: 28
R6_Policy_Hook_Badge_W :: 92
R6_Policy_Action_Type_Ratio :: 0.45
Clipboard_File_Button_W :: 28
Clipboard_File_Button_H :: 26
Clipboard_File_State_W :: 56
Switcher_File_Meta_W :: 120

// Diagnostics-only IME probe geometry (not part of theme documents).
Ime_X :: 24
Ime_Y :: 24
Ime_W :: 420
Ime_H :: 90

Palette :: struct {
    surface, hover, divider, text, muted, faint: u32,
    accent, on_accent, accent_soft: u32,
    bg, card, line, selected, mono: u32,
    ok, ok_soft, warn, warn_soft, err, err_soft: u32,
    track, shadow, logo_accent: u32,
    preview_base, preview_bar: u32,
    preview_window_back, preview_window_front, preview_shadow: u32,
    dialog, dialog_side, scrim, quick_scrim, terminal_text: u32,
}

Light_Palette :: Palette{
    surface = 0xffe9e6e6,
    hover = 0xffdcd7d7,
    divider = 0x33000000,
    text = 0xff181311,
    muted = 0xff524a52,
    faint = 0xff70665f,
    accent = 0xffda6909,
    on_accent = 0xffffffff,
    accent_soft = 0x1ada6909,
    bg = 0xfffafafa,
    card = 0xffffffff,
    line = 0x1a000000,
    selected = 0xfffafafa,
    mono = 0xff28231f,
    ok = 0xff28640e,
    ok_soft = 0x1a28640e,
    warn = 0xff005ca0,
    warn_soft = 0x1f005ca0,
    err = 0xff2c20d1,
    err_soft = 0x1a2c20d1,
    track = 0xffc2b9b9,
    shadow = 0x14000000,
    logo_accent = 0xff857b1c,
    preview_base = 0xff28231f,
    preview_bar = 0x1affffff,
    preview_window_back = 0x1fffffff,
    preview_window_front = 0x2effffff,
    preview_shadow = 0x59000000,
    dialog = 0xfff6f4f4,
    dialog_side = 0xffeeebeb,
    scrim = 0x8ce9e6e6,
    quick_scrim = 0x1a181311,
    terminal_text = 0xfffafafa,
}

Dark_Palette :: Palette{
    surface = 0xff262626,
    hover = 0xff333333,
    divider = 0xff404040,
    text = 0xffffffff,
    muted = 0xffdbd1d1,
    faint = 0xffb5a9a3,
    accent = 0xffff9c5b,
    on_accent = 0xff20120b,
    accent_soft = 0x29ff9c5b,
    bg = 0xff1e1714,
    card = 0xff281f1b,
    line = 0xff3c312c,
    selected = 0xff333333,
    mono = 0xffe9ded8,
    ok = 0xff66bdb6,
    ok_soft = 0x2466bdb6,
    warn = 0xff73c6f3,
    warn_soft = 0x2473c6f3,
    err = 0xff6467ca,
    err_soft = 0x246467ca,
    track = 0xff5e5555,
    shadow = 0x00000000,
    logo_accent = 0xff857b1c,
    preview_base = 0xff28231f,
    preview_bar = 0x1affffff,
    preview_window_back = 0x1fffffff,
    preview_window_front = 0x2effffff,
    preview_shadow = 0x59000000,
    dialog = 0xff281f1b,
    dialog_side = 0xff262626,
    scrim = 0x8c1e1714,
    quick_scrim = 0x73201814,
    terminal_text = 0xfffafafa,
}

palette :: proc(a: Appearance) -> Palette {
    return Dark_Palette if a == .Dark else Light_Palette
}

vec :: proc(c: u32) -> im.Vec4 {
    return im.ColorConvertU32ToFloat4(c)
}

clear_color :: proc(a: Appearance) -> [4]f32 {
    v := vec(palette(a).bg)
    return {v.x, v.y, v.z, v.w}
}

apply_imgui_colors :: proc(style: ^im.Style, a: Appearance) {
    p := palette(a)
    style.Colors[im.Col.Text] = vec(p.text)
    style.Colors[im.Col.TextDisabled] = vec(p.muted)
    style.Colors[im.Col.WindowBg] = vec(p.bg)
    style.Colors[im.Col.ChildBg] = vec(p.surface)
    style.Colors[im.Col.PopupBg] = vec(p.surface)
    style.Colors[im.Col.Border] = vec(p.divider)
    style.Colors[im.Col.FrameBg] = vec(p.surface)
    style.Colors[im.Col.FrameBgHovered] = vec(p.hover)
    style.Colors[im.Col.Header] = vec(p.selected)
    style.Colors[im.Col.HeaderHovered] = vec(p.hover)
    style.Colors[im.Col.NavCursor] = vec(p.accent)
    style.Colors[im.Col.NavWindowingHighlight] = vec(p.accent_soft)
}

ip :: proc(x, y, px, py, s: f32) -> im.Vec2 {
    return {x + px * s, y + py * s}
}

Icon :: enum {
    Logo, Menu, Search, Command, Plus, Host, Grid, Monitor, Play, Clipboard,
    Checklist, Bolt, Pencil, Sync, More, Windowed, Borderless,
    Minimize, Maximize, Restore, Close, Network, Wifi, Theme, Sliders,
    Text_Kind, Picture, File, Arrow_Left, Arrow_Right, Lock, Terminal,
    External, Download, Moon, Sun, Usb,
    Check, Chevron_Right, Chevron_Down, Shield, Eye_Off, Flag, Warning, Keyboard, Laptop, Adjustments, Sync_Arrows, Enter_Key, Host_Stack, Copy, Grip, Key, Trash,
}

icon_rect_filled :: proc(d: ^im.DrawList, x0, y0, x1, y1: f32, c: u32, r: f32) {
    im.DrawList_AddRectFilled(d, {x0, y0}, {x1, y1}, c, r)
}

icon_rect :: proc(d: ^im.DrawList, x0, y0, x1, y1: f32, c: u32, r, thickness: f32) {
    im.DrawList_AddRect(d, {x0, y0}, {x1, y1}, c, r, thickness)
}

icon_hline :: proc(d: ^im.DrawList, x0, x1, y: f32, c: u32, thickness: f32) {
    im.DrawList_AddLineH(d, x0, x1, y, c, thickness)
}

icon_alpha :: proc(c: u32, a: u32) -> u32 {
    return (c & 0x00ffffff) | (a << 24)
}

paint_icon :: proc(d: ^im.DrawList, center: im.Vec2, size, scale: f32, c: u32, kind: Icon) {
    s := size / Icon_Viewbox
    x := center.x - size * 0.5
    y := center.y - size * 0.5
    th := max(1, scale * Stroke)
    switch kind {
    case .Logo:
        icon_rect_filled(d, x, y+4*s, x+9*s, y+13*s, c, 2*s)
        icon_rect_filled(d, x+7*s, y+10*s, x+16*s, y+19*s, icon_alpha(c, 180), 2*s)
    case .Menu:
        for i in 0..<3 do icon_hline(d, x+4*s, x+20*s, y+(7+f32(i)*5)*s, c, th)
    case .Search:
        im.DrawList_AddCircle(d, ip(x,y,10,10,s), 5*s, c, 0, th)
        im.DrawList_AddLine(d, ip(x,y,14,14,s), ip(x,y,19,19,s), c, th)
    case .Command:
        icon_rect(d, x+5*s, y+5*s, x+19*s, y+19*s, c, 4*s, th)
        im.DrawList_AddCircle(d, center, 2*s, c, 0, th)
    case .Plus:
        icon_hline(d, x+5*s, x+19*s, center.y, c, th)
        im.DrawList_AddLineV(d, center.x, y+5*s, y+19*s, c, th)
    case .Host, .Monitor:
        icon_rect(d, x+4*s, y+5*s, x+20*s, y+16*s, c, 1.5*s, th)
        icon_hline(d, x+9*s, x+15*s, y+19*s, c, th)
        im.DrawList_AddLineV(d, x+12*s, y+16*s, y+19*s, c, th)
    case .Host_Stack:
        icon_rect(d, x+4*s, y+4*s, x+20*s, y+11*s, c, 1.5*s, th)
        icon_rect(d, x+4*s, y+13*s, x+20*s, y+20*s, c, 1.5*s, th)
        im.DrawList_AddCircleFilled(d, ip(x,y,8,7.5,s), 0.8*s, c, 0)
        im.DrawList_AddCircleFilled(d, ip(x,y,8,16.5,s), 0.8*s, c, 0)
    case .Laptop:
        icon_rect(d, x+4*s, y+5*s, x+20*s, y+16*s, c, 1.5*s, th)
        icon_hline(d, x+2*s, x+22*s, y+19*s, c, th)
    case .Adjustments:
        icon_hline(d, x+4*s, x+13*s, y+7*s, c, th)
        icon_hline(d, x+17*s, x+20*s, y+7*s, c, th)
        icon_hline(d, x+4*s, x+7*s, y+17*s, c, th)
        icon_hline(d, x+11*s, x+20*s, y+17*s, c, th)
        im.DrawList_AddCircle(d, ip(x,y,15,7,s), 2*s, c, 0, th)
        im.DrawList_AddCircle(d, ip(x,y,9,17,s), 2*s, c, 0, th)
    case .Grid:
        for yy in 0..<2 do for xx in 0..<2 do icon_rect(d, x+f32(4+xx*9)*s, y+f32(4+yy*9)*s, x+f32(11+xx*9)*s, y+f32(11+yy*9)*s, c, 1.5*s, th)
    case .Play:
        im.DrawList_AddTriangleFilled(d, ip(x,y,8,5,s), ip(x,y,8,19,s), ip(x,y,18,12,s), c)
    case .Clipboard:
        icon_rect(d, x+6*s, y+5*s, x+18*s, y+20*s, c, 2*s, th)
        icon_rect_filled(d, x+9*s, y+3*s, x+15*s, y+7*s, c, s)
    case .Checklist:
        for i in 0..<3 {
            im.DrawList_AddLine(d, ip(x,y,4,f32(6+i*6),s), ip(x,y,6,f32(8+i*6),s), c, th)
            im.DrawList_AddLine(d, ip(x,y,6,f32(8+i*6),s), ip(x,y,9,f32(4+i*6),s), c, th)
            icon_hline(d, x+11*s, x+20*s, y+f32(6+i*6)*s, c, th)
        }
    case .Bolt:
        im.DrawList_AddTriangleFilled(d, ip(x,y,13,3,s), ip(x,y,7,13,s), ip(x,y,12,13,s), c)
        im.DrawList_AddTriangleFilled(d, ip(x,y,11,11,s), ip(x,y,17,11,s), ip(x,y,10,21,s), c)
    case .Pencil:
        im.DrawList_AddLine(d, ip(x,y,5,19,s), ip(x,y,15,9,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,15,9,s), ip(x,y,19,5,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,5,19,s), ip(x,y,8,20,s), c, th)
    case .Sync:
        im.DrawList_AddCircle(d, center, 7*s, c, 0, th)
        im.DrawList_AddTriangleFilled(d, ip(x,y,17,5,s), ip(x,y,20,10,s), ip(x,y,14,10,s), c)
    case .More:
        for i in 0..<3 do im.DrawList_AddCircleFilled(d, {x+f32(6+i*6)*s, center.y}, 1.4*s, c, 0)
    case .Windowed:
        icon_rect(d, x+5*s, y+6*s, x+19*s, y+18*s, c, 1.5*s, th)
        icon_hline(d, x+5*s, x+19*s, y+9*s, c, th)
    case .Borderless:
        icon_hline(d, x+5*s, x+9*s, y+5*s, c, th)
        icon_hline(d, x+15*s, x+19*s, y+5*s, c, th)
        im.DrawList_AddLineV(d, x+5*s, y+5*s, y+9*s, c, th)
        im.DrawList_AddLineV(d, x+19*s, y+5*s, y+9*s, c, th)
        icon_hline(d, x+5*s, x+9*s, y+19*s, c, th)
        icon_hline(d, x+15*s, x+19*s, y+19*s, c, th)
        im.DrawList_AddLineV(d, x+5*s, y+15*s, y+19*s, c, th)
        im.DrawList_AddLineV(d, x+19*s, y+15*s, y+19*s, c, th)
    case .Minimize:
        icon_hline(d, x+6*s, x+18*s, y+17*s, c, th)
    case .Maximize:
        icon_rect(d, x+6*s, y+6*s, x+18*s, y+18*s, c, Square_Radius, th)
    case .Restore:
        icon_rect(d, x+8*s, y+5*s, x+18*s, y+15*s, c, Square_Radius, th)
        icon_rect(d, x+5*s, y+9*s, x+15*s, y+19*s, c, Square_Radius, th)
    case .Close:
        im.DrawList_AddLine(d, ip(x,y,7,7,s), ip(x,y,17,17,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,7,s), ip(x,y,7,17,s), c, th)
    case .Network:
        im.DrawList_AddCircle(d, center, 3*s, c, 0, th)
        im.DrawList_AddCircle(d, ip(x,y,6,17,s), 2.5*s, c, 0, th)
        im.DrawList_AddCircle(d, ip(x,y,18,17,s), 2.5*s, c, 0, th)
        im.DrawList_AddLine(d, ip(x,y,10,14,s), ip(x,y,7,15,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,14,14,s), ip(x,y,17,15,s), c, th)
    case .Wifi:
        for i in 0..<3 {
            yy := y + f32(8+i*4)*s
            im.DrawList_AddLine(d, ip(x,y,f32(5+i*2),f32(14-i*4),s), {center.x, yy}, c, th)
            im.DrawList_AddLine(d, {center.x, yy}, ip(x,y,f32(19-i*2),f32(14-i*4),s), c, th)
        }
        im.DrawList_AddCircleFilled(d, ip(x,y,12,19,s), 1.5*s, c, 0)
    case .Theme:
        im.DrawList_AddCircle(d, center, 8*s, c, 0, th)
        im.DrawList_AddTriangleFilled(d, {center.x,center.y-8*s}, {center.x,center.y+8*s}, {center.x+8*s,center.y}, c)
    case .Sliders:
        for i in 0..<3 {
            yy := y + f32(7+i*5)*s
            icon_hline(d, x+4*s, x+20*s, yy, c, th)
            im.DrawList_AddCircleFilled(d, {x+f32(8+i*5)*s, yy}, 2*s, c, 0)
        }
    case .Text_Kind:
        icon_hline(d, x+5*s, x+19*s, y+6*s, c, th)
        im.DrawList_AddLineV(d, x+12*s, y+6*s, y+19*s, c, th)
    case .Picture:
        icon_rect(d, x+3*s, y+5*s, x+21*s, y+19*s, c, 2*s, th)
        im.DrawList_AddCircle(d, ip(x,y,9,10,s), 1.5*s, c, 0, th)
        im.DrawList_AddLine(d, ip(x,y,21,16,s), ip(x,y,16,11,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,16,11,s), ip(x,y,8,19,s), c, th)
    case .File:
        im.DrawList_AddLine(d, ip(x,y,14,3,s), ip(x,y,7,3,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,7,3,s), ip(x,y,6,4,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,6,4,s), ip(x,y,6,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,6,20,s), ip(x,y,7,21,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,7,21,s), ip(x,y,17,21,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,21,s), ip(x,y,18,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,18,20,s), ip(x,y,18,7,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,18,7,s), ip(x,y,14,3,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,14,3,s), ip(x,y,14,7,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,14,7,s), ip(x,y,18,7,s), c, th)
    case .Arrow_Left:
        icon_hline(d, x+5*s, x+19*s, y+12*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,10,7,s), ip(x,y,5,12,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,5,12,s), ip(x,y,10,17,s), c, th)
    case .Arrow_Right:
        icon_hline(d, x+5*s, x+19*s, y+12*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,14,7,s), ip(x,y,19,12,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,19,12,s), ip(x,y,14,17,s), c, th)
    case .Lock:
        icon_rect(d, x+5*s, y+11*s, x+19*s, y+21*s, c, 2*s, th)
        im.DrawList_AddBezierCubic(d, ip(x,y,8,11,s), ip(x,y,8,5,s), ip(x,y,16,5,s), ip(x,y,16,11,s), c, th, 0)
    case .Terminal:
        im.DrawList_AddLine(d, ip(x,y,5,7,s), ip(x,y,10,12,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,10,12,s), ip(x,y,5,17,s), c, th)
        icon_hline(d, x+12*s, x+19*s, y+17*s, c, th)
    case .External:
        icon_hline(d, x+14*s, x+20*s, y+4*s, c, th)
        im.DrawList_AddLineV(d, x+20*s, y+4*s, y+10*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,20,4,s), ip(x,y,11,13,s), c, th)
        im.DrawList_AddLineV(d, x+18*s, y+14*s, y+19*s, c, th)
        icon_hline(d, x+5*s, x+18*s, y+19*s, c, th)
        im.DrawList_AddLineV(d, x+5*s, y+7*s, y+19*s, c, th)
        icon_hline(d, x+5*s, x+10*s, y+7*s, c, th)
    case .Download:
        im.DrawList_AddLineV(d, x+12*s, y+4*s, y+14*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,7,10,s), ip(x,y,12,15,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,10,s), ip(x,y,12,15,s), c, th)
        icon_hline(d, x+5*s, x+19*s, y+19*s, c, th)
    case .Moon:
        im.DrawList_AddBezierCubic(d, ip(x,y,20,14.5,s), ip(x,y,15,20,s), ip(x,y,8,18,s), ip(x,y,6,12,s), c, th, 0)
        im.DrawList_AddBezierCubic(d, ip(x,y,6,12,s), ip(x,y,5,7,s), ip(x,y,7,4,s), ip(x,y,9.5,4,s), c, th, 0)
        im.DrawList_AddBezierCubic(d, ip(x,y,9.5,4,s), ip(x,y,9,9,s), ip(x,y,13,14,s), ip(x,y,20,14.5,s), c, th, 0)
    case .Sun:
        im.DrawList_AddCircle(d, center, 4*s, c, 0, th)
        im.DrawList_AddLineV(d, x+12*s, y+3*s, y+5*s, c, th)
        im.DrawList_AddLineV(d, x+12*s, y+19*s, y+21*s, c, th)
        icon_hline(d, x+3*s, x+5*s, y+12*s, c, th)
        icon_hline(d, x+19*s, x+21*s, y+12*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,5.6,5.6,s), ip(x,y,7,7,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,17,s), ip(x,y,18.4,18.4,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,5.6,18.4,s), ip(x,y,7,17,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,7,s), ip(x,y,18.4,5.6,s), c, th)
    case .Usb:
        im.DrawList_AddLineV(d, x+12*s, y+4*s, y+20*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,9.5,6.5,s), ip(x,y,12,4,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,12,4,s), ip(x,y,14.5,6.5,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,12,16,s), ip(x,y,7,13.5,s), c, th)
        im.DrawList_AddLineV(d, x+7*s, y+10*s, y+13.5*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,12,13,s), ip(x,y,17,10.5,s), c, th)
        im.DrawList_AddLineV(d, x+17*s, y+8*s, y+10.5*s, c, th)
        im.DrawList_AddCircleFilled(d, ip(x,y,12,20,s), 1.2*s, c, 0)
    case .Check:
        im.DrawList_AddLine(d, ip(x,y,5,12.5,s), ip(x,y,9.5,17,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,9.5,17,s), ip(x,y,19,7,s), c, th)
    case .Chevron_Right:
        im.DrawList_AddLine(d, ip(x,y,9,6,s), ip(x,y,15,12,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,15,12,s), ip(x,y,9,18,s), c, th)
    case .Chevron_Down:
        im.DrawList_AddLine(d, ip(x,y,6,9,s), ip(x,y,12,15,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,12,15,s), ip(x,y,18,9,s), c, th)
    case .Shield:
        im.DrawList_AddLine(d, ip(x,y,12,3,s), ip(x,y,5,6,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,5,6,s), ip(x,y,6,15,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,6,15,s), ip(x,y,12,21,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,12,21,s), ip(x,y,18,15,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,18,15,s), ip(x,y,19,6,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,19,6,s), ip(x,y,12,3,s), c, th)
    case .Eye_Off:
        im.DrawList_AddBezierCubic(d, ip(x,y,3,12,s), ip(x,y,6,6,s), ip(x,y,18,6,s), ip(x,y,21,12,s), c, th, 0)
        im.DrawList_AddBezierCubic(d, ip(x,y,3,12,s), ip(x,y,6,18,s), ip(x,y,18,18,s), ip(x,y,21,12,s), c, th, 0)
        im.DrawList_AddLine(d, ip(x,y,4,4,s), ip(x,y,20,20,s), c, th)
    case .Flag:
        im.DrawList_AddLineV(d, x+5*s, y+4*s, y+21*s, c, th)
        icon_hline(d, x+5*s, x+16*s, y+4*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,16,4,s), ip(x,y,14,8,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,14,8,s), ip(x,y,16,12,s), c, th)
        icon_hline(d, x+5*s, x+16*s, y+12*s, c, th)
    case .Warning:
        im.DrawList_AddLine(d, ip(x,y,12,4,s), ip(x,y,21,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,21,20,s), ip(x,y,3,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,3,20,s), ip(x,y,12,4,s), c, th)
        im.DrawList_AddLineV(d, x+12*s, y+10*s, y+14*s, c, th)
        im.DrawList_AddCircleFilled(d, ip(x,y,12,17,s), 0.8*s, c, 0)
    case .Sync_Arrows:
        icon_hline(d, x+3*s, x+20*s, y+8*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,17,4,s), ip(x,y,21,8,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,12,s), ip(x,y,21,8,s), c, th)
        icon_hline(d, x+4*s, x+21*s, y+16*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,7,12,s), ip(x,y,3,16,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,7,20,s), ip(x,y,3,16,s), c, th)
    case .Enter_Key:
        im.DrawList_AddLineV(d, x+17*s, y+5*s, y+12*s, c, th)
        icon_hline(d, x+8*s, x+17*s, y+12*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,11,8,s), ip(x,y,8,12,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,11,16,s), ip(x,y,8,12,s), c, th)
    case .Keyboard:
        icon_rect(d, x+3*s, y+6*s, x+21*s, y+18*s, c, 2*s, th)
        for xx in 0..<3 do im.DrawList_AddCircleFilled(d, ip(x,y,f32(7+xx*4),10,s), 0.7*s, c, 0)
        icon_hline(d, x+8*s, x+16*s, y+14*s, c, th)
    case .Copy:
        icon_rect(d, x+8*s, y+4*s, x+20*s, y+16*s, c, 2*s, th)
        icon_rect(d, x+4*s, y+8*s, x+16*s, y+20*s, c, 2*s, th)
    case .Grip:
        for yy in 0..<3 do for xx in 0..<2 do im.DrawList_AddCircleFilled(d, ip(x,y,f32(9+xx*6),f32(6+yy*6),s), 1.1*s, c, 0)
    case .Key:
        im.DrawList_AddCircle(d, ip(x,y,8,15,s), 4*s, c, 0, th)
        im.DrawList_AddLine(d, ip(x,y,11,12,s), ip(x,y,20,3,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,17,6,s), ip(x,y,20,9,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,14,9,s), ip(x,y,17,12,s), c, th)
    case .Trash:
        icon_hline(d, x+4*s, x+20*s, y+7*s, c, th)
        im.DrawList_AddLine(d, ip(x,y,9,7,s), ip(x,y,10,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,15,7,s), ip(x,y,14,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,10,20,s), ip(x,y,14,20,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,9,4,s), ip(x,y,15,4,s), c, th)
        im.DrawList_AddLine(d, ip(x,y,12,4,s), ip(x,y,12,7,s), c, th)
    }
}

paint_host_glyph :: proc(d: ^im.DrawList, center: im.Vec2, size, scale: f32, c: u32, host: Host_Id) {
    if host == .Local {
        paint_icon(d, center, size, scale, c, .Laptop)
        return
    }
    s := size / Icon_Viewbox
    x := center.x - size * 0.5
    y := center.y - size * 0.5
    th := max(1, scale * Stroke)
    if host == .Mac {
        icon_rect(d, x+4*s, y+8*s, x+20*s, y+16*s, c, 3*s, th)
        im.DrawList_AddCircleFilled(d, ip(x,y,17,12,s), 1.2*s, c, 0)
    } else {
        icon_rect(d, x+4*s, y+5*s, x+20*s, y+11*s, c, 1.5*s, th)
        icon_rect(d, x+4*s, y+13*s, x+20*s, y+19*s, c, 1.5*s, th)
        icon_hline(d, x+7*s, x+11*s, y+8*s, c, th)
        icon_hline(d, x+7*s, x+11*s, y+16*s, c, th)
    }
}
