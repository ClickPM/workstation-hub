// SPDX-License-Identifier: GPL-3.0-or-later
package ui

Mock :: struct {
    selected: Host_Id,
    nav: Nav,
    input: Video_Input,
    mode: Stream_Mode,
    agent_connected: bool,
}

mock_new :: proc(offline: bool) -> Mock {
    return {
        selected = .Mac,
        nav = .Overview,
        input = .Hdmi_1,
        mode = .Windowed,
        agent_connected = !offline,
    }
}

mac_entries := [?]Nav{.Overview, .Display, .Stream, .Clipboard}
arch_entries := [?]Nav{.Stream, .Checklist}
local_entries := [?]Nav{.Display}
mock_hosts: [3]Host_View
mock_inputs: [2]Display_Input_View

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
    case:
    }
}
