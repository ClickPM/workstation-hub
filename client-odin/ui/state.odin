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
    None,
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

Overlay_Page :: enum { None, Switcher, Settings, Ssh, Endpoints }
Overlay_View :: struct {
    page: Overlay_Page,
    switch_filter, settings_filter: [256]u8,
    ssh_target: [512]u8,
    switch_selected: int,
    endpoint_open: bool,
    endpoint_combo_open: bool,
    endpoint_address: [80]u8,
    via_choice, bind_choice: int,
    install_daemon, pair_sunshine: bool,
    open_requested, focus_switch, focus_target, focus_endpoint: bool,
}
Quick_Action_Kind :: enum { Input, Stream, Checklist }
Quick_Action_View :: struct {
    kind: Quick_Action_Kind,
    host_index, input_index: int,
    title: cstring,
    current: bool,
    shortcut: cstring,
}
Clipboard_Permission_View :: enum { Unknown, Granted, Denied }
Clipboard_Host_View :: struct {
    name: cstring,
    supported, text, image: bool,
    permission: Clipboard_Permission_View,
}
Ssh_Phase :: enum { Idle, Needs_Confirmation, Running, Cancelled, Failed, Complete }
Ssh_View :: struct { phase: Ssh_Phase, step: int, fingerprint, key_type, key_command, title: cstring, safe_lines: []cstring }
Endpoint_Role_View :: enum { None, Active, Standby }
Endpoint_Row_View :: struct { id, address, via, binding, rtt: cstring, link: Link, role: Endpoint_Role_View, has_link: bool }
Endpoint_Choice_View :: struct { id, label: cstring }
Endpoint_Draft_View :: struct { rtt, checked_addr, checked_via, checked_bind: cstring, link: Link, reachable, has_link: bool }
Onsite_Row_View :: struct { title, command: cstring, ready: bool }
Onboarding_View :: struct { ssh: Ssh_View, host_name, endpoint_save_tip: cstring, has_spki, has_sunshine, endpoint_available, endpoint_editable, endpoint_checking, onsite_available, onsite_has_total: bool, endpoints: []Endpoint_Row_View, via_choices, bind_choices: []Endpoint_Choice_View, draft: Endpoint_Draft_View, onsite: []Onsite_Row_View }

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
    clipboard_text_editable, clipboard_image_editable: bool,
    clipboard_entries: []Clipboard_Entry_View,
    has_policies, has_events: bool,
    policies: []Policy_Row_View,
    events: []Event_Row_View,
    quick_actions: []Quick_Action_View,
    clipboard_hosts: []Clipboard_Host_View,
    clipboard_peer: cstring,
    clipboard_settings_master, clipboard_settings_text, clipboard_settings_image, clipboard_settings_editable: bool,
    clipboard_settings_text_editable, clipboard_settings_image_editable: bool,
    onboarding_available: bool,
    onboarding: Onboarding_View,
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
    Quick_Action,
    Bootstrap_Open,
    Bootstrap_Start,
    Bootstrap_Confirm,
    Bootstrap_Reject,
    Bootstrap_Cancel,
    Endpoints_Move,
    Endpoints_Add,
    Endpoints_Test,
    Endpoints_Draft_Reset,
    Endpoints_Save,
    Onsite_Recheck,
    Copy_Instructions,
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
    quick_action: Quick_Action_View,
    text, via_id, bind_ip: cstring,
    from_index, to_index: int,
    install_daemon, pair_sunshine: bool,
    clipboard_settings: bool,
}

Emit_Intent :: #type proc(intent: Intent)

Board_View :: struct {
    appearance: Appearance,
    scale: f32,
    maximized: bool,
    strong_font: ^im.Font,
    mono_font: ^im.Font,
    overlay: ^Overlay_View,
}
