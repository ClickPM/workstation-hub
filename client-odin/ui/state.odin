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
}

Emit_Intent :: #type proc(intent: Intent)

Board_View :: struct {
    appearance: Appearance,
    scale: f32,
    maximized: bool,
    strong_font: ^im.Font,
    mono_font: ^im.Font,
}
