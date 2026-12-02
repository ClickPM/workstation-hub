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

Ui_State :: struct {
    hosts: [3]Host_View,
    selected: Host_Id,
    nav: Nav,
    agent_connected: bool,
    outlets: [3]bool,
    active: Endpoint_View,
    standby: Endpoint_View,
    has_channels: bool,
    display_name: cstring,
    selected_input: Video_Input,
    input_labels: [2]cstring,
    input_ports: [2]cstring,
    has_display: bool,
    stream_resolution: cstring,
    sunshine: cstring,
    moonlight: cstring,
    stream_mode: Stream_Mode,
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
    Toggle_Theme,
    Minimize,
    Maximize_Toggle,
    Close,
}

Intent :: struct {
    kind: Intent_Kind,
    host: Host_Id,
    nav: Nav,
    input: Video_Input,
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
