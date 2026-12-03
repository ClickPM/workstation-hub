// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import im "wsui_deps:imgui"

Host_Id :: enum {
    Local,
    Mac,
    Arch,
}

Nav :: enum {
    Overview,
    Display,
    Stream,
    Clipboard,
    Checklist,
}

Link :: enum {
    Thunderbolt,
    Ethernet,
    Wifi,
}

Video_Input :: enum {
    Usb_C,
    Hdmi_1,
}

Stream_Mode :: enum {
    Windowed,
    Borderless,
}

Appearance :: enum {
    Light,
    Dark,
}

Host_View :: struct {
    id: Host_Id,
    name: cstring,
    os: cstring,
    online: bool,
    thunderbolt: bool,
    entries: []Nav,
    pending: cstring,
}

Endpoint_View :: struct {
    address_rtt: cstring,
    link: Link,
}

Display_Input_View :: struct {
    label: cstring,
    port: cstring,
    selected: bool,
}

Clipboard_Kind :: enum { Text, Image }
Clipboard_Direction :: enum { Received, Sent }
Clipboard_Entry_View :: struct {
    kind: Clipboard_Kind,
    direction: Clipboard_Direction,
    size, age, hash_prefix: cstring,
}
Policy_Row_View :: struct {
    id, trigger, action: cstring,
    trigger_icon, action_icon: Icon,
    enabled, can_enable, display_sleep: bool,
}
Event_Category :: enum { Channel, Display, Clipboard, Policy, Host, Warning }
Event_Row_View :: struct {
    category: Event_Category,
    time, summary: cstring,
}

Ui_State :: struct {
    hosts: []Host_View,
    selected_index: int,
    selected: Host_Id,
    nav: Nav,
    agent_connected: bool,
    outlets: [3]bool,
    active: Endpoint_View,
    standby: Endpoint_View,
    has_channels: bool,
    display_name: cstring,
    display_source: cstring,
    inputs: []Display_Input_View,
    has_display: bool,
    stream_resolution: cstring,
    sunshine: cstring,
    moonlight: cstring,
    stream_mode: Stream_Mode,
    stream_action_tip: cstring,
    has_stream: bool,
    has_clipboard, clipboard_master, clipboard_text, clipboard_image, clipboard_editable: bool,
    clipboard_entries: []Clipboard_Entry_View,
    has_policies, has_events: bool,
    policies: []Policy_Row_View,
    events: []Event_Row_View,
}

Intent_Kind :: enum {
    Select_Host,
    Select_Nav,
    Test_Endpoints,
    Edit_Endpoints,
    Select_Input,
    Resync_Input,
    Play,
    Stream_Mode,
    Clipboard_Master,
    Clipboard_Text,
    Clipboard_Image,
    Set_Policy,
    Start_Agent,
    Toggle_Theme,
    Minimize,
    Maximize_Toggle,
    Close,
}

Intent :: struct {
    kind: Intent_Kind,
    host: Host_Id,
    host_index: int,
    nav: Nav,
    input: Video_Input,
    input_index: int,
    mode: Stream_Mode,
    enabled: bool,
    rule_id: cstring,
}

Emit_Intent :: #type proc(intent: Intent)

Board_View :: struct {
    appearance: Appearance,
    scale: f32,
    maximized: bool,
    strong_font: ^im.Font,
    mono_font: ^im.Font,
}
