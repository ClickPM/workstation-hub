// SPDX-License-Identifier: GPL-3.0-or-later
package ui

import "core:fmt"

MOCK_MAX_POLICIES :: 8
MOCK_MAX_ACTIONS :: 4

Mock_Endpoint :: struct {
    id, address, via, binding, rtt: cstring,
    link: Link,
    role: Endpoint_Role_View,
    has_link: bool,
    owned_address: [80]u8,
    owned: bool,
}

Mock :: struct {
    selected: Host_Id,
    nav: Nav,
    input: Video_Input,
    mode: Stream_Mode,
    agent_connected: bool,
    clip_master, clip_text, clip_image, clip_auto_fetch: bool,
    file_state: Clipboard_File_State,
    clipboard_entries: [3]Clipboard_Entry_View,
    rules_enabled: [MOCK_MAX_POLICIES]bool,
    ssh_phase: Ssh_Phase,
    trusted_arch: bool,
    endpoints: [8]Mock_Endpoint,
    endpoint_count: int,
    endpoint_view_rows: [8]Endpoint_Row_View,
    endpoint_view_scratch: [8][80]u8,
    discover_merged: bool,
    pair_attempts_remaining, pair_seconds_remaining: int,
    pair_message: cstring,
    pair_message_error: bool,
    policy_selected: int,
    policy_editor: Policy_Draft,
    policy_next_id: int,
    policy_rows: [MOCK_MAX_POLICIES]Policy_Row_View,
    policy_rules: [MOCK_MAX_POLICIES]Policy_Draft,
    policy_row_count: int,
    policy_action_views: [MOCK_MAX_ACTIONS]Policy_Action_View,
    policy_id_scratch: [96]u8,
    policy_debounce_scratch: [16]u8,
    policy_vid_scratch: [8]u8,
    policy_pid_scratch: [8]u8,
    policy_hook_scratch: [MOCK_MAX_ACTIONS][64]u8,
}

mock_new :: proc(offline: bool) -> Mock {
    m := Mock{
        selected = .Mac,
        nav = .Overview,
        input = .Hdmi_1,
        mode = .Windowed,
        agent_connected = !offline,
        clip_master = true,
        clip_text = true,
        clip_image = true,
        clip_auto_fetch = false,
        file_state = .Pending,
        rules_enabled = {true, true, false, true, false, false, false, false},
        ssh_phase = .Idle,
        trusted_arch = false,
        pair_attempts_remaining = 3,
        pair_seconds_remaining = 96,
        policy_selected = 2,
    }
    mock_endpoint_defaults(&m)
    m.clipboard_entries = {
        {kind = .Text, direction = .Received, size = "26 B", age = "2 分钟", hash_prefix = "a1b2c3d4"},
        {kind = .Image, direction = .Sent, size = "1.2 MB", age = "6 分钟", hash_prefix = nil},
        {kind = .File, direction = .Received, size = "4.2 MB", age = "9 分钟", id = "design-review", name = "设计评审.pdf", file_state = .Pending},
    }
    mock_policy_defaults(&m)
    return m
}

mock_endpoint_defaults :: proc(m: ^Mock) {
    m.endpoints = {}
    m.endpoints[0] = {id = "tb", address = "10.0.0.3:7443", via = "Mac mini", binding = "10.0.0.1", rtt = "0.7 ms", link = .Thunderbolt, role = .Active, has_link = true}
    m.endpoints[1] = {id = "wifi", address = "192.168.100.130:7443", via = "—", binding = "—", rtt = "3.8 ms", link = .Wifi, role = .Standby, has_link = true}
    m.endpoint_count = 2
}

mac_entries := [?]Nav{.Overview, .Display, .Stream, .Clipboard}
arch_entries := [?]Nav{.Stream, .Checklist}
local_entries := [?]Nav{.Display}
mock_hosts: [3]Host_View
mock_inputs: [2]Display_Input_View

mock_policy_hosts := [?]cstring{"Mac mini M4", "Arch Linux 130"}
mock_policy_displays := [?]cstring{"工位主屏 4K", "扩展屏"}
mock_policy_display_choices := [?]Policy_Choice_View{{id="main-4k",label="工位主屏 4K"},{id="second-4k",label="扩展屏"}}
mock_policy_ddc_host_choices := [?]Policy_Choice_View{{id="master-windows",label="本机"},{id="mac-mini-m4",label="Mac mini M4"},{id="arch-130",label="Arch Linux 130"}}
mock_policy_remote_choices := [?]Policy_Choice_View{{id="mac-mini-m4",label="Mac mini M4"},{id="arch-130",label="Arch Linux 130"}}

mock_quick_action_rows: [6]Quick_Action_View
mock_clipboard_host_rows := [?]Clipboard_Host_View{
    {name = "Mac mini M4", supported = true, permission = .Unknown},
    {name = "Arch Linux 130", supported = false, permission = .Unknown},
}

mock_event_rows := [?]Event_Row_View{
    {category = .Channel, time = "10:42:07", summary = "有线 → 雷电"},
    {category = .Display, time = "10:41:55", summary = "视频源 = Mac mini M4"},
    {category = .Clipboard, time = "10:36:20", summary = "PNG · 1.2 MB → Mac"},
    {category = .Policy, time = "10:30:02", summary = "本机解锁 → 唤醒 Mac"},
    {category = .Host, time = "10:29:58", summary = "Arch Linux 130 清单 6/8"},
}

mock_via_choices := [?]Endpoint_Choice_View{{id = nil, label = "—"},{id = "mac-mini-m4", label = "Mac mini M4"}}
mock_bind_choices := [?]Endpoint_Choice_View{{id = nil, label = "自动"},{id = "10.0.0.1", label = "10.0.0.1"},{id = "192.168.100.1", label = "192.168.100.1"}}
mock_ssh_lines := [?]cstring{"解析 SSH 目标","核对 SSH 主机密钥","known_hosts 无记录"}
mock_onsite_rows := [?]Onsite_Row_View{
    {title = "强制 EDID 内核参数", ready = true},
    {title = "关闭 gsd / GDM 自动挂起", ready = true},
    {title = "logind 合盖 ignore", ready = true},
    {title = "GDM 自动登录", ready = true},
    {title = "i2c 组", ready = true},
    {title = "Sunshine setcap hook", ready = true},
    {title = "Sunshine 权限", ready = false},
    {title = "enable-linger", command = "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub", ready = false},
}

mock_discover_unbound_addresses := [?]Discover_Address_View{
    {address = "10.0.0.4:7443", link = .Thunderbolt},
    {address = "192.168.100.142:7443", link = .Ethernet},
}
mock_discover_bound_addresses := [?]Discover_Address_View{
    {address = "192.168.100.171:7443", link = .Ethernet, is_new = true},
}
mock_discover_devices := [?]Discover_Device_View{
    {spki = "7b4e2c91…", spki_prefix = "7b4e2c91a1b2c3d4", name = nil, bound = false, addresses = mock_discover_unbound_addresses[:]},
    {spki = "3f1c9a08…", spki_prefix = "3f1c9a08e5f6a7b8", name = "Mac mini M4", bound = true, addresses = mock_discover_bound_addresses[:]},
}

copy_buffer :: proc(dst: []u8, src: string) {
    for i in 0..<len(dst) do dst[i] = 0
    n := min(len(src), len(dst)-1)
    for i in 0..<n do dst[i] = src[i]
}

valid_hex4 :: proc(text: string) -> bool {
    if len(text) != 4 do return false
    for ch in text {
        if !((ch >= '0' && ch <= '9') || (ch >= 'A' && ch <= 'F') || (ch >= 'a' && ch <= 'f')) do return false
    }
    return true
}

policy_debounce_valid :: proc(text: string) -> bool {
    if len(text) == 0 do return false
    for ch in text {
        if ch < '0' || ch > '9' do return false
    }
    return true
}

policy_validate_draft :: proc(d: ^Policy_Draft) -> (Policy_Validation, cstring) {
    if len(string(cstring(&d.id[0]))) == 0 do return .Invalid, "规则 ID 不能为空"
    if d.action_count <= 0 do return .Invalid, "至少需要一个动作"
    if d.trigger == .Usb_Arrived {
        vid := string(cstring(&d.vid[0]))
        pid := string(cstring(&d.pid[0]))
        if len(vid) != 4 || len(pid) != 4 do return .Invalid, "VID/PID 必须为 4 位十六进制"
        if !valid_hex4(vid) || !valid_hex4(pid) do return .Invalid, "VID/PID 必须为 4 位十六进制"
    } else if !policy_debounce_valid(string(cstring(&d.debounce_ms[0]))) {
        return .Invalid, "防抖必须是非负毫秒数"
    }
    for i in 0..<d.action_count {
        if d.actions[i].kind == .Custom_Hook && len(string(cstring(&d.actions[i].hook_name[0]))) == 0 {
            return .Invalid, "Hook 名称不能为空"
        }
    }
    return .Valid, "校验通过"
}

policy_draft_has_display_sleep :: proc(d: ^Policy_Draft) -> bool {
    for i in 0..<d.action_count {
        if d.actions[i].kind == .Display_Sleep do return true
    }
    return false
}

policy_draft_display_sleep_host :: proc(d: ^Policy_Draft) -> cstring {
    for i in 0..<d.action_count {
        if d.actions[i].kind == .Display_Sleep {
            idx := clamp(d.actions[i].host_index, 0, len(mock_policy_hosts)-1)
            return mock_policy_hosts[idx]
        }
    }
    return nil
}

mock_policy_defaults :: proc(m: ^Mock) {
    m.policy_rows = {}
    m.policy_rules = {}
    m.policy_row_count = 4
    m.policy_rows[0] = {id = "usb-to-local", trigger = "USB Hub 到达", action = "切到本机", last_triggered = "09:12", trigger_icon = .Usb, action_icon = .Monitor, can_enable = true}
    m.policy_rows[1] = {id = "unlock-wake", trigger = "本机解锁", action = "唤醒 Mac", last_triggered = "10:30", trigger_icon = .Unlock, action_icon = .Sun, can_enable = true}
    m.policy_rows[2] = {id = "display-off-sleep", trigger = "本机熄屏", action = "Mac 熄屏", trigger_icon = .Moon, action_icon = .Moon, can_enable = false, display_sleep = true}
    m.policy_rows[3] = {id = "lock-hook", trigger = "本机锁屏", action = "Arch · pause-jobs", trigger_icon = .Lock, action_icon = .Host_Stack, can_enable = true, custom_hook = true}

    copy_buffer(m.policy_rules[0].id[:], "usb-to-local")
    m.policy_rules[0].enabled = true
    m.policy_rules[0].trigger = .Usb_Arrived
    copy_buffer(m.policy_rules[0].vid[:], "0DDA")
    copy_buffer(m.policy_rules[0].pid[:], "0001")
    m.policy_rules[0].action_count = 1
    m.policy_rules[0].actions[0] = {kind = .Ddc_Switch, host_index = 1, display_index = 0}

    copy_buffer(m.policy_rules[1].id[:], "unlock-wake")
    m.policy_rules[1].enabled = true
    m.policy_rules[1].trigger = .Session_Unlocked
    copy_buffer(m.policy_rules[1].debounce_ms[:], "300")
    m.policy_rules[1].action_count = 1
    m.policy_rules[1].actions[0] = {kind = .Display_Wake, host_index = 0}

    copy_buffer(m.policy_rules[2].id[:], "master-sleep-save-display")
    m.policy_rules[2].enabled = false
    m.policy_rules[2].trigger = .Display_Off
    copy_buffer(m.policy_rules[2].debounce_ms[:], "1200")
    m.policy_rules[2].action_count = 1
    m.policy_rules[2].actions[0] = {kind = .Display_Sleep, host_index = 0}

    copy_buffer(m.policy_rules[3].id[:], "lock-pause-jobs")
    m.policy_rules[3].enabled = true
    m.policy_rules[3].trigger = .Session_Locked
    copy_buffer(m.policy_rules[3].debounce_ms[:], "500")
    m.policy_rules[3].action_count = 1
    m.policy_rules[3].actions[0] = {kind = .Custom_Hook, host_index = 1}
    copy_buffer(m.policy_rules[3].actions[0].hook_name[:], "pause-jobs")
    m.policy_next_id = 1
    mock_policy_reset_editor(m)
}

mock_policy_reset_editor :: proc(m: ^Mock) {
    m.policy_selected = clamp(m.policy_selected, 0, max(0, m.policy_row_count-1))
    m.policy_editor = m.policy_rules[m.policy_selected]
    m.policy_editor.is_new = false
}

mock_policy_new_editor :: proc(m: ^Mock) {
    m.policy_editor = {}
    id := fmt.tprintf("new-rule-%d", m.policy_next_id)
    m.policy_next_id += 1
    copy_buffer(m.policy_editor.id[:], id)
    m.policy_editor.enabled = true
    m.policy_editor.trigger = .Usb_Arrived
    copy_buffer(m.policy_editor.vid[:], "0DDA")
    copy_buffer(m.policy_editor.pid[:], "0001")
    m.policy_editor.action_count = 1
    m.policy_editor.actions[0] = {kind = .Ddc_Switch, host_index = 1, display_index = 0}
    m.policy_editor.is_new = true
}

policy_draft_from_intent :: proc(p: Policy_Draft_Intent) -> Policy_Draft {
    d := Policy_Draft{
        enabled = p.enabled,
        trigger = p.trigger,
        action_count = clamp(p.action_count, 0, MOCK_MAX_ACTIONS),
        actions = p.actions,
    }
    d.id = p.id
    d.debounce_ms = p.debounce_ms
    d.vid = p.vid
    d.pid = p.pid
    return d
}

mock_policy_commit :: proc(m: ^Mock) {
    validation, _ := policy_validate_draft(&m.policy_editor)
    if validation != .Valid do return
    if m.policy_editor.is_new {
        if m.policy_row_count >= MOCK_MAX_POLICIES do return
        m.policy_selected = m.policy_row_count
        m.policy_row_count += 1
        m.policy_rows[m.policy_selected] = {id = cstring(&m.policy_rules[m.policy_selected].id[0]), trigger = "USB Hub 到达", action = "切到本机", trigger_icon = .Usb, action_icon = .Monitor, can_enable = true}
        m.rules_enabled[m.policy_selected] = m.policy_editor.enabled
    } else {
        m.rules_enabled[m.policy_selected] = m.policy_editor.enabled
        m.policy_rows[m.policy_selected].enabled = m.policy_editor.enabled
    }
    m.policy_rules[m.policy_selected] = m.policy_editor
    m.policy_rules[m.policy_selected].is_new = false
    m.policy_editor.is_new = false
}

mock_policy_delete :: proc(m: ^Mock, index: int) {
    if index < 0 || index >= m.policy_row_count do return
    for i := index; i < m.policy_row_count-1; i += 1 {
        m.policy_rules[i] = m.policy_rules[i+1]
        m.policy_rows[i] = m.policy_rows[i+1]
        m.rules_enabled[i] = m.rules_enabled[i+1]
    }
    m.policy_row_count -= 1
    m.policy_rules[m.policy_row_count] = {}
    m.policy_rows[m.policy_row_count] = {}
    m.rules_enabled[m.policy_row_count] = false
    m.policy_selected = clamp(index, 0, max(0, m.policy_row_count-1))
    mock_policy_reset_editor(m)
}

mock_snapshot :: proc(m: ^Mock, endpoint_text: string, via_choice, bind_choice: int) -> Ui_State {
    s: Ui_State
    s.selected_index = int(m.selected)
    s.selected = m.selected
    s.nav = m.nav
    s.agent_connected = m.agent_connected

    mock_hosts[0] = {
        id = .Local,
        name = "CKROG14AIR",
        os = "Windows 11",
        online = false,
        thunderbolt = false,
        entries = local_entries[:],
    }
    mock_hosts[1] = {
        id = .Mac,
        name = "Mac mini M4",
        os = "macOS 27.2.1",
        online = true,
        thunderbolt = true,
        entries = mac_entries[:],
    }
    mock_hosts[2] = {
        id = .Arch,
        name = "Arch Linux 130",
        os = "Arch Linux",
        online = true,
        thunderbolt = true,
        entries = arch_entries[:],
        pending = "2",
    }
    s.hosts = mock_hosts[:]

    s.outlets = {
        m.agent_connected && s.selected != .Local,
        m.agent_connected,
        m.agent_connected,
    }

    if s.selected == .Arch {
        s.active = {address_rtt = "10.0.0.3 · 0.8 ms", link = .Thunderbolt}
        s.standby = {address_rtt = "192.168.100.130 · 1.2 ms", link = .Ethernet}
    } else {
        s.active = {address_rtt = "10.0.0.2 · 0.4 ms", link = .Thunderbolt}
        s.standby = {address_rtt = "192.168.100.169 · 0.9 ms", link = .Ethernet}
    }
    s.has_channels = s.selected != .Local && s.hosts[s.selected_index].online

    s.display_name = "工位主屏 4K"
    mock_inputs[0] = {label = "本机", port = "USB-C", selected = m.input == .Usb_C}
    mock_inputs[1] = {label = "Mac mini M4", port = "HDMI-1", selected = m.input == .Hdmi_1}
    s.inputs = mock_inputs[:]
    s.display_source = mock_inputs[int(m.input)].label
    s.has_display = s.selected != .Arch

    s.stream_resolution = "2880×1800 · 120 Hz"
    s.sunshine = "Sunshine v2026.914"
    s.moonlight = "moonlight-qt"
    s.stream_mode = m.mode
    s.stream_action_tip = "开始串流"
    s.has_stream = s.selected != .Local

    mac_cards := m.agent_connected && s.selected == .Mac
    s.has_clipboard = mac_cards
    s.clipboard_master = m.clip_master
    s.clipboard_text = m.clip_text
    s.clipboard_image = m.clip_image
    s.clipboard_auto_fetch = m.clip_auto_fetch
    s.clipboard_editable = mac_cards
    s.clipboard_text_editable = mac_cards && m.clip_master
    s.clipboard_image_editable = mac_cards && m.clip_master
    s.clipboard_file_editable = mac_cards && m.clip_master
    s.clipboard_settings_master = m.clip_master if m.agent_connected else false
    s.clipboard_settings_text = m.clip_text if m.agent_connected else false
    s.clipboard_settings_image = m.clip_image if m.agent_connected else false
    s.clipboard_settings_auto_fetch = m.clip_auto_fetch
    s.clipboard_settings_file_editable = m.agent_connected
    s.clipboard_settings_editable = m.agent_connected
    s.clipboard_settings_text_editable = m.agent_connected && m.clip_master
    s.clipboard_settings_image_editable = m.agent_connected && m.clip_master
    s.onboarding_available = true
    m.clipboard_entries[2].file_state = m.file_state
    s.clipboard_entries = m.clipboard_entries[:] if mac_cards else nil
    s.has_policies = mac_cards
    s.has_events = mac_cards
    for row, i in m.policy_rows[:m.policy_row_count] {
        m.policy_rows[i].enabled = m.rules_enabled[i]
    }
    s.policies = m.policy_rows[:m.policy_row_count] if mac_cards else nil
    s.events = mock_event_rows[:] if mac_cards else nil

    if m.agent_connected {
        mock_quick_action_rows[0] = {kind = .Input, host_index = 0, input_index = 0, title = "显示器切到本机", current = m.input == .Usb_C, shortcut = "Ctrl+Alt+1"}
        mock_quick_action_rows[1] = {kind = .Input, host_index = 1, input_index = 1, title = "显示器切到 Mac mini M4", current = m.input == .Hdmi_1}
        mock_quick_action_rows[2] = {kind = .Stream, host_index = 1, title = "串流 Mac mini M4"}
        mock_quick_action_rows[3] = {kind = .Pull_File, host_index = 1, title = "拉取 设计评审.pdf", meta = "4.2 MB · 待拉取", file_id = "design-review"}
        mock_quick_action_rows[4] = {kind = .Stream, host_index = 2, title = "串流 Arch Linux 130"}
        mock_quick_action_rows[5] = {kind = .Checklist, host_index = 2, title = "现场清单"}
        s.quick_actions = mock_quick_action_rows[:]
        mock_clipboard_host_rows[0].text = m.clip_master && m.clip_text
        mock_clipboard_host_rows[0].image = m.clip_master && m.clip_image
        mock_clipboard_host_rows[0].file = m.clip_master && m.clip_auto_fetch
        mock_clipboard_host_rows[1].text = false
        mock_clipboard_host_rows[1].image = false
        s.clipboard_hosts = mock_clipboard_host_rows[:]
        s.clipboard_peer = "Mac mini M4"
    }

    s.onboarding.host_name = "Arch Linux 130"
    s.onboarding.has_spki = m.trusted_arch
    s.onboarding.has_sunshine = m.trusted_arch
    s.onboarding.endpoint_available = true
    s.onboarding.endpoint_editable = true
    s.onboarding.onsite_available = true
    s.onboarding.onsite_has_total = true
    s.onboarding.ssh.phase = m.ssh_phase
    s.onboarding.ssh.step = 7 if m.ssh_phase == .Complete else (1 if m.ssh_phase == .Needs_Confirmation else 0)
    s.onboarding.ssh.fingerprint = "SHA256:[服务端主机密钥指纹]"
    s.onboarding.ssh.key_type = "ED25519"
    s.onboarding.ssh.key_command = "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub"
    s.onboarding.ssh.title = "核对 130 的主机指纹"
    s.onboarding.ssh.safe_lines = mock_ssh_lines[:] if m.ssh_phase == .Needs_Confirmation else nil
    for i in 0..<m.endpoint_count {
        ep := &m.endpoints[i]
        source := string(cstring(&ep.owned_address[0])) if ep.owned else string(ep.address)
        m.endpoint_view_scratch[i] = {}
        n := min(len(source), len(m.endpoint_view_scratch[i])-1)
        for k in 0..<n do m.endpoint_view_scratch[i][k] = source[k]
        m.endpoint_view_rows[i] = {id = ep.id, address = cstring(&m.endpoint_view_scratch[i][0]), via = ep.via, binding = ep.binding, rtt = ep.rtt, link = ep.link, role = ep.role, has_link = ep.has_link}
    }
    s.onboarding.endpoints = m.endpoint_view_rows[:m.endpoint_count]
    s.onboarding.via_choices = mock_via_choices[:]
    s.onboarding.bind_choices = mock_bind_choices[:]
    exact_draft := endpoint_text == "192.168.100.135" && via_choice == 0 && bind_choice == 0
    s.onboarding.draft.reachable = exact_draft
    s.onboarding.draft.has_link = exact_draft
    s.onboarding.draft.link = .Ethernet
    s.onboarding.draft.rtt = "1.1 ms" if exact_draft else nil
    s.onboarding.onsite = mock_onsite_rows[:]

    s.discover.service = "_workstation-hub._udp.local."
    s.discover.unbound_label = "1"
    s.discover.scanning = true
    s.discover.pair_open = true
    s.discover.pair_attempts_remaining = m.pair_attempts_remaining
    s.discover.pair_seconds_remaining = m.pair_seconds_remaining
    s.discover.pair_message = m.pair_message
    s.discover.pair_message_error = m.pair_message_error
    s.discover.thunderbolt = true
    s.discover.ethernet = true
    s.discover.wifi = false
    s.discover.devices = mock_discover_devices[:]
    if m.discover_merged {
        mock_discover_bound_addresses[0].is_new = false
    }

    m.policy_action_views = {}
    m.policy_id_scratch = {}
    m.policy_debounce_scratch = {}
    m.policy_vid_scratch = {}
    m.policy_pid_scratch = {}
    m.policy_hook_scratch = {}
    copy_buffer(m.policy_id_scratch[:],string(cstring(&m.policy_editor.id[0])))
    copy_buffer(m.policy_debounce_scratch[:],string(cstring(&m.policy_editor.debounce_ms[0])))
    copy_buffer(m.policy_vid_scratch[:],string(cstring(&m.policy_editor.vid[0])))
    copy_buffer(m.policy_pid_scratch[:],string(cstring(&m.policy_editor.pid[0])))
    for i in 0..<m.policy_editor.action_count {
        action := &m.policy_editor.actions[i]
        host_index := clamp(action.host_index, 0, len(mock_policy_hosts)-1)
        display_index := clamp(action.display_index, 0, len(mock_policy_displays)-1)
        host_label := mock_policy_hosts[host_index]
        if action.kind == .Ddc_Switch {
            host_index = clamp(action.host_index,0,len(mock_policy_ddc_host_choices)-1)
            host_label = mock_policy_ddc_host_choices[host_index].label
        }
        copy_buffer(m.policy_hook_scratch[i][:],string(cstring(&action.hook_name[0])))
        m.policy_action_views[i] = {
            kind = action.kind,
            host = host_label,
            display = mock_policy_displays[display_index],
            hook_name = cstring(&m.policy_hook_scratch[i][0]),
            host_index = host_index,
            display_index = display_index,
        }
    }
    validation, validation_message := policy_validate_draft(&m.policy_editor)
    condition := cstring(&m.policy_debounce_scratch[0])
    if m.policy_editor.trigger == .Usb_Arrived {
        condition = nil
    }
    s.policy_editor = {
        id = cstring(&m.policy_id_scratch[0]),
        condition = condition,
        debounce_ms = cstring(&m.policy_debounce_scratch[0]),
        vid = cstring(&m.policy_vid_scratch[0]),
        pid = cstring(&m.policy_pid_scratch[0]),
        validation_message = validation_message,
        trigger = m.policy_editor.trigger,
        enabled = m.policy_editor.enabled,
        is_new = m.policy_editor.is_new,
        selected_index = m.policy_selected,
        validation = validation,
        editable = true,
        actions = m.policy_action_views[:m.policy_editor.action_count],
        display_choices = mock_policy_display_choices[:],
        ddc_host_choices = mock_policy_ddc_host_choices[:],
        remote_host_choices = mock_policy_remote_choices[:],
    }
    return s
}

mock_apply :: proc(m: ^Mock, i: Intent) {
    #partial switch i.kind {
    case .Select_Host:
        if m.selected != i.host {
            m.selected = i.host
            m.nav = .Overview
            if i.host == .Local do m.nav = .Display
            if i.host == .Arch do m.nav = .Stream
        }
    case .Select_Nav:
        m.selected = i.host
        m.nav = i.nav
    case .Select_Input:
        m.input = .Hdmi_1 if i.input_index == 1 else .Usb_C
    case .Resync_Input:
        m.input = .Hdmi_1
    case .Stream_Mode:
        m.mode = i.mode
    case .Clipboard_Master:
        if m.agent_connected && (m.selected == .Mac || i.clipboard_settings) do m.clip_master = i.enabled
    case .Clipboard_Text:
        if m.agent_connected && (m.selected == .Mac || i.clipboard_settings) do m.clip_text = i.enabled
    case .Clipboard_Image:
        if m.agent_connected && (m.selected == .Mac || i.clipboard_settings) do m.clip_image = i.enabled
    case .Clipboard_Toggle_Auto_Fetch:
        if m.agent_connected do m.clip_auto_fetch = i.enabled
    case .Clipboard_Pull_File:
        if m.agent_connected {
            if m.file_state == .Pulling {
                m.file_state = .Completed
            } else if m.file_state == .Pending || m.file_state == .Failed {
                m.file_state = .Pulling
            }
        }
    case .Quick_Action:
        if m.agent_connected && i.quick_action.host_index >= 0 && i.quick_action.host_index < 3 {
            #partial switch i.quick_action.kind {
            case .Input:
                m.input = .Hdmi_1 if i.quick_action.input_index == 1 else .Usb_C
            case .Stream:
                m.selected = Host_Id(i.quick_action.host_index)
                m.nav = .Stream
            case .Checklist:
                m.selected = .Arch
                m.nav = .Checklist
            case .Pull_File:
                if m.file_state == .Pulling {
                    m.file_state = .Completed
                } else if m.file_state == .Pending || m.file_state == .Failed {
                    m.file_state = .Pulling
                }
            }
        }
    case .Bootstrap_Open:
        m.ssh_phase = .Idle
    case .Bootstrap_Start:
        if len(string(i.text)) > 0 && (m.ssh_phase == .Idle || m.ssh_phase == .Failed || m.ssh_phase == .Cancelled) do m.ssh_phase = .Needs_Confirmation
    case .Bootstrap_Confirm:
        if m.ssh_phase == .Needs_Confirmation {
            m.ssh_phase = .Complete
            m.trusted_arch = true
        }
    case .Bootstrap_Reject, .Bootstrap_Cancel:
        if m.ssh_phase == .Needs_Confirmation || m.ssh_phase == .Running do m.ssh_phase = .Cancelled
    case .Endpoints_Move:
        n := m.endpoint_count
        if i.from_index >= 0 && i.from_index < n && i.to_index >= 0 && i.to_index < n && i.from_index != i.to_index {
            row := m.endpoints[i.from_index]
            if i.from_index < i.to_index {
                for j in i.from_index..<i.to_index do m.endpoints[j] = m.endpoints[j+1]
            } else {
                for j := i.from_index; j > i.to_index; j -= 1 do m.endpoints[j] = m.endpoints[j-1]
            }
            m.endpoints[i.to_index] = row
        }
    case .Endpoints_Add:
        text := string(i.text)
        if len(text) > 0 && m.endpoint_count < len(m.endpoints) {
            ep := &m.endpoints[m.endpoint_count]
            ids := [8]cstring{"custom-1","custom-2","custom-3","custom-4","custom-5","custom-6","custom-7","custom-8"}
            via := cstring("—")
            for c in mock_via_choices {
                if (i.via_id == nil && c.id == nil) || (i.via_id != nil && c.id != nil && string(c.id) == string(i.via_id)) {
                    via = c.label
                    break
                }
            }
            binding := cstring("自动")
            if i.bind_ip != nil {
                for c in mock_bind_choices {
                    if c.id != nil && string(c.id) == string(i.bind_ip) {
                        binding = c.label
                        break
                    }
                }
            }
            verified := text == "192.168.100.135" && i.via_id == nil && i.bind_ip == nil
            ep^ = {id = ids[m.endpoint_count], via = via, binding = binding, link = .Ethernet if verified else .None, role = .None, has_link = verified, owned = true}
            n := min(len(text), len(ep.owned_address)-1)
            for k in 0..<n do ep.owned_address[k] = text[k]
            ep.address = cstring(&ep.owned_address[0])
            if verified {
                ep.rtt = "1.1 ms"
            }
            m.endpoint_count += 1
        }
    case .Endpoints_Test, .Endpoints_Draft_Reset, .Endpoints_Save, .Onsite_Recheck, .Copy_Instructions:
    case .Set_Policy:
        if m.agent_connected && m.selected == .Mac {
            for row, idx in m.policy_rows[:m.policy_row_count] {
                if string(row.id) == string(i.rule_id) && (i.enabled == false || row.can_enable) {
                    m.rules_enabled[idx] = i.enabled
                    m.policy_rules[idx].enabled = i.enabled
                    if idx == m.policy_selected && !m.policy_editor.is_new do m.policy_editor.enabled = i.enabled
                }
            }
        }
    case .Policy_Select:
        if i.policy_index >= 0 && i.policy_index < m.policy_row_count {
            m.policy_selected = i.policy_index
            mock_policy_reset_editor(m)
        }
    case .Policy_Reload, .Policy_Draft_Reset:
        mock_policy_reset_editor(m)
    case .Policy_Validate:
    case .Open_Settings_Policy_New:
        mock_policy_new_editor(m)
    case .Policy_Draft_Update:
        #partial switch i.policy_field {
        case .Id:
            copy_buffer(m.policy_editor.id[:], string(i.text))
        case .Debounce:
            copy_buffer(m.policy_editor.debounce_ms[:], string(i.text))
        case .Vid:
            copy_buffer(m.policy_editor.vid[:], string(i.text))
        case .Pid:
            copy_buffer(m.policy_editor.pid[:], string(i.text))
        case .Enabled:
            m.policy_editor.enabled = i.enabled
        case .Hook_Name:
            if i.action_index >= 0 && i.action_index < m.policy_editor.action_count {
                copy_buffer(m.policy_editor.actions[i.action_index].hook_name[:], string(i.text))
            }
        }
    case .Policy_Draft_Set_Trigger:
        m.policy_editor.trigger = i.policy_trigger
    case .Policy_Draft_Add_Action:
        if m.policy_editor.action_count < MOCK_MAX_ACTIONS {
            idx := m.policy_editor.action_count
            m.policy_editor.actions[idx] = {kind = .Ddc_Switch, host_index = 1, display_index = 0}
            m.policy_editor.action_count += 1
        }
    case .Policy_Draft_Remove_Action:
        if i.action_index >= 0 && i.action_index < m.policy_editor.action_count {
            for j := i.action_index; j < m.policy_editor.action_count-1; j += 1 do m.policy_editor.actions[j] = m.policy_editor.actions[j+1]
            m.policy_editor.action_count -= 1
            m.policy_editor.actions[m.policy_editor.action_count] = {}
        }
    case .Policy_Draft_Set_Action:
        if i.action_index >= 0 && i.action_index < m.policy_editor.action_count {
            m.policy_editor.actions[i.action_index].kind = i.policy_action
        }
    case .Policy_Draft_Set_Host:
        if i.action_index >= 0 && i.action_index < m.policy_editor.action_count {
            action := &m.policy_editor.actions[i.action_index]
            if action.kind == .Ddc_Switch {
                action.host_index = clamp(i.host_index,0,len(mock_policy_ddc_host_choices)-1)
            } else {
                action.host_index = clamp(i.host_index,0,len(mock_policy_remote_choices)-1)
            }
        }
    case .Policy_Draft_Set_Display:
        if i.action_index >= 0 && i.action_index < m.policy_editor.action_count {
            m.policy_editor.actions[i.action_index].display_index = clamp(i.host_index, 0, len(mock_policy_displays)-1)
        }
    case .Policy_Put:
        candidate := policy_draft_from_intent(i.policy_draft)
        validation, _ := policy_validate_draft(&candidate)
        if validation == .Valid {
            was_new := m.policy_editor.is_new
            m.policy_editor = candidate
            m.policy_editor.is_new = was_new
            mock_policy_commit(m)
        }
    case .Policy_Delete:
        mock_policy_delete(m, i.policy_index)
    case .Discover_Scan:
        m.pair_attempts_remaining = 3
        m.pair_seconds_remaining = 96
        m.pair_message = nil
        m.pair_message_error = false
    case .Discover_Merge_Endpoints:
        m.discover_merged = true
    case .Discover_Pair_Cpace:
        if !valid_pair_code(string(i.text)) {
            m.pair_message = "配对码格式无效"
            m.pair_message_error = true
        } else if m.pair_attempts_remaining <= 0 {
            m.pair_message = "尝试次数已用尽，请重新扫描后再试"
            m.pair_message_error = true
        } else {
            m.pair_attempts_remaining -= 1
            if m.pair_attempts_remaining == 0 {
                m.pair_message = "尝试次数已用尽，请重新扫描后再试"
            } else {
                m.pair_message = "配对码无效或已过期，请重试"
            }
            m.pair_message_error = true
        }
    case .Discover_Copy_Pair_Command:
    case:
    }
}
