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

Clipboard_Kind :: enum { Text, Image, File }
Clipboard_Direction :: enum { Received, Sent }
Clipboard_File_State :: enum { Pending, Pulling, Completed, Failed, Expired }
Clipboard_Entry_View :: struct {
    kind: Clipboard_Kind,
    direction: Clipboard_Direction,
    size, age, hash_prefix: cstring,
    id, name: cstring,
    file_state: Clipboard_File_State,
}
Policy_Trigger :: enum {
    Usb_Arrived,
    Display_Off,
    Session_Unlocked,
    Session_Locked,
    Lid_Closed,
}
Policy_Action_Kind :: enum {
    Ddc_Switch,
    Display_Wake,
    Display_Sleep,
    Custom_Hook,
}
Policy_Validation :: enum { Unknown, Valid, Invalid }
Policy_Choice_View :: struct { id, label: cstring }
Policy_Action_View :: struct {
    kind: Policy_Action_Kind,
    host, display, hook_name: cstring,
    host_index, display_index: int,
}
Policy_Editor_View :: struct {
    id, condition, validation_message, debounce_ms, vid, pid: cstring,
    trigger: Policy_Trigger,
    enabled, is_new, editable, busy: bool,
    selected_index: int,
    validation: Policy_Validation,
    requires_remote_sleep_auth, remote_sleep_allowed: bool,
    actions: []Policy_Action_View,
    display_choices, ddc_host_choices, remote_host_choices: []Policy_Choice_View,
}
Policy_Row_View :: struct {
    id, trigger, action, last_triggered: cstring,
    trigger_icon, action_icon: Icon,
    enabled, can_enable, display_sleep, custom_hook: bool,
}
Event_Category :: enum { Channel, Display, Clipboard, Policy, Host, Warning }
Event_Row_View :: struct {
    category: Event_Category,
    time, summary: cstring,
}

Overlay_Page :: enum { None, Switcher, Settings, Policies, Ssh, Endpoints, Discover }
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
    discover_pair_open: bool,
    discover_selected: int,
    discover_pair_spki_prefix: [17]u8,
    discover_countdown_started_ms: i64,
    discover_pair_code: [10]u8,
    discover_pair_alias: [64]u8,
    settings_file_combo_open: bool,
    policy_selected, policy_trigger: int,
    policy_enabled, policy_new, policy_synced, policy_combo_open: bool,
    policy_id: [96]u8,
    policy_debounce: [16]u8,
    policy_vid, policy_pid: [8]u8,
    policy_actions: [4]Policy_Action_Edit,
    policy_action_count: int,
}
Quick_Action_Kind :: enum { Input, Stream, Checklist, Pull_File }
Quick_Action_View :: struct {
    kind: Quick_Action_Kind,
    host_index, input_index: int,
    title, meta, file_id: cstring,
    current: bool,
    shortcut: cstring,
}
Clipboard_Permission_View :: enum { Unknown, Granted, Denied }
Clipboard_Host_View :: struct {
    name: cstring,
    supported, text, image, file: bool,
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

Discover_Address_View :: struct {
    address: cstring,
    link: Link,
    is_new: bool,
}
Discover_Device_View :: struct {
    spki, spki_prefix, name: cstring,
    bound: bool,
    addresses: []Discover_Address_View,
}
Discover_View :: struct {
    service, unbound_label, pair_message, merge_message: cstring,
    scanning, pairing, merge_in_flight, pair_open, pair_message_error, merge_message_error: bool,
    pair_attempts_remaining, pair_seconds_remaining: int,
    thunderbolt, ethernet, wifi: bool,
    devices: []Discover_Device_View,
}

Policy_Action_Edit :: struct {
    kind: Policy_Action_Kind,
    host_index, display_index: int,
    hook_name: [64]u8,
}
Policy_Draft :: struct {
    id: [96]u8,
    enabled: bool,
    trigger: Policy_Trigger,
    debounce_ms: [16]u8,
    vid, pid: [8]u8,
    actions: [4]Policy_Action_Edit,
    action_count: int,
    is_new: bool,
}
Policy_Draft_Intent :: struct {
    id: [96]u8,
    enabled: bool,
    trigger: Policy_Trigger,
    debounce_ms: [16]u8,
    vid, pid: [8]u8,
    actions: [4]Policy_Action_Edit,
    action_count: int,
}
Policy_Draft_Field :: enum { Id, Debounce, Vid, Pid, Enabled, Hook_Name }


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
    clipboard_text_editable, clipboard_image_editable, clipboard_file_editable, clipboard_auto_fetch: bool,
    clipboard_entries: []Clipboard_Entry_View,
    has_policies, has_events: bool,
    policies: []Policy_Row_View,
    events: []Event_Row_View,
    quick_actions: []Quick_Action_View,
    clipboard_hosts: []Clipboard_Host_View,
    clipboard_peer: cstring,
    clipboard_settings_master, clipboard_settings_text, clipboard_settings_image, clipboard_settings_auto_fetch, clipboard_settings_editable: bool,
    clipboard_settings_text_editable, clipboard_settings_image_editable, clipboard_settings_file_editable: bool,
    onboarding_available: bool,
    onboarding: Onboarding_View,
    discover: Discover_View,
    policy_editor: Policy_Editor_View,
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
    Clipboard_Toggle_Auto_Fetch,
    Clipboard_Pull_File,
    Set_Policy,
    Policy_Select,
    Policy_Reload,
    Policy_Validate,
    Policy_Put,
    Policy_Delete,
    Policy_Draft_Reset,
    Policy_Draft_Update,
    Policy_Draft_Set_Trigger,
    Policy_Draft_Add_Action,
    Policy_Draft_Remove_Action,
    Policy_Draft_Set_Action,
    Policy_Draft_Set_Host,
    Policy_Draft_Set_Display,
    Open_Settings_Policy_New,
    Discover_Scan,
    Discover_Merge_Endpoints,
    Discover_Pair_Cpace,
    Discover_Copy_Pair_Command,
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
    discover_index, file_index, policy_index, action_index: int,
    discover_spki_prefix: cstring,
    file_id: cstring,
    discover_alias: cstring,
    policy_field: Policy_Draft_Field,
    policy_trigger: Policy_Trigger,
    policy_action: Policy_Action_Kind,
    policy_draft: Policy_Draft_Intent,
}

Ui_Action :: Intent

Emit_Intent :: #type proc(intent: Intent)

Ui_Assets :: struct {
    icons_tex: im.TextureRef,
    logo_tex: im.TextureRef,
    stream_preview_tex: im.TextureRef,
}

Board_View :: struct {
    appearance: Appearance,
    scale: f32,
    maximized: bool,
    strong_font: ^im.Font,
    mono_font: ^im.Font,
    overlay: ^Overlay_View,
    assets: Ui_Assets,
}
