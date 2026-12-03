// SPDX-License-Identifier: GPL-3.0-or-later
package ui

Mock :: struct {
    selected: Host_Id,
    nav: Nav,
    input: Video_Input,
    mode: Stream_Mode,
    agent_connected: bool,
    clip_master, clip_text, clip_image: bool,
    rules_enabled: [3]bool,
}

mock_new :: proc(offline: bool) -> Mock {
    return {
        selected = .Mac,
        nav = .Overview,
        input = .Hdmi_1,
        mode = .Windowed,
        agent_connected = !offline,
        clip_master = true,
        clip_text = true,
        clip_image = true,
        rules_enabled = {true, true, false},
    }
}

mac_entries := [?]Nav{.Overview, .Display, .Stream, .Clipboard}
arch_entries := [?]Nav{.Stream, .Checklist}
local_entries := [?]Nav{.Display}
mock_hosts: [3]Host_View
mock_inputs: [2]Display_Input_View
mock_clipboard_entries := [?]Clipboard_Entry_View{
    {kind = .Text, direction = .Received, size = "26 B", age = "2 分钟", hash_prefix = "a1b2c3d4"},
    {kind = .Image, direction = .Sent, size = "1.2 MB", age = "6 分钟", hash_prefix = nil},
}
mock_policy_rows := [?]Policy_Row_View{
    {id = "usb-to-local", trigger = "USB Hub 到达", action = "切到本机", trigger_icon = .Usb, action_icon = .Monitor, can_enable = true},
    {id = "unlock-wake", trigger = "本机解锁", action = "唤醒 Mac", trigger_icon = .Lock, action_icon = .Sun, can_enable = true},
    {id = "display-off-sleep", trigger = "本机熄屏", action = "Mac 熄屏", trigger_icon = .Moon, action_icon = .Moon, can_enable = false, display_sleep = true},
}
mock_event_rows := [?]Event_Row_View{
    {category = .Channel, time = "10:42:07", summary = "有线 → 雷电"},
    {category = .Display, time = "10:41:55", summary = "视频源 = Mac mini M4"},
    {category = .Clipboard, time = "10:36:20", summary = "PNG · 1.2 MB → Mac"},
    {category = .Policy, time = "10:30:02", summary = "本机解锁 → 唤醒 Mac"},
    {category = .Host, time = "10:29:58", summary = "Arch Linux 130 清单 6/8"},
}

mock_snapshot :: proc(m: Mock) -> Ui_State {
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
    s.clipboard_editable = mac_cards
    s.clipboard_entries = mock_clipboard_entries[:] if mac_cards else nil
    s.has_policies = mac_cards
    s.has_events = mac_cards
    for row, i in mock_policy_rows {
        mock_policy_rows[i].enabled = m.rules_enabled[i]
    }
    s.policies = mock_policy_rows[:] if mac_cards else nil
    s.events = mock_event_rows[:] if mac_cards else nil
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
        if m.agent_connected && m.selected == .Mac do m.clip_master = i.enabled
    case .Clipboard_Text:
        if m.agent_connected && m.selected == .Mac do m.clip_text = i.enabled
    case .Clipboard_Image:
        if m.agent_connected && m.selected == .Mac do m.clip_image = i.enabled
    case .Set_Policy:
        if m.agent_connected && m.selected == .Mac {
            for row, idx in mock_policy_rows {
                if string(row.id) == string(i.rule_id) && (i.enabled == false || row.can_enable) {
                    m.rules_enabled[idx] = i.enabled
                }
            }
        }
    case:
    }
}
