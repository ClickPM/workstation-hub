// SPDX-License-Identifier: GPL-3.0-or-later
package ui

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
    clip_master, clip_text, clip_image: bool,
    rules_enabled: [3]bool,
    ssh_phase: Ssh_Phase,
    trusted_arch: bool,
    endpoints: [8]Mock_Endpoint,
    endpoint_count: int,
    endpoint_view_rows: [8]Endpoint_Row_View,
    endpoint_view_scratch: [8][80]u8,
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
        rules_enabled = {true, true, false},
        ssh_phase = .Idle,
        trusted_arch = false,
    }
    mock_endpoint_defaults(&m)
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
mock_clipboard_entries := [?]Clipboard_Entry_View{
    {kind = .Text, direction = .Received, size = "26 B", age = "2 分钟", hash_prefix = "a1b2c3d4"},
    {kind = .Image, direction = .Sent, size = "1.2 MB", age = "6 分钟", hash_prefix = nil},
}
mock_policy_rows := [?]Policy_Row_View{
    {id = "usb-to-local", trigger = "USB Hub 到达", action = "切到本机", trigger_icon = .Usb, action_icon = .Monitor, can_enable = true},
    {id = "unlock-wake", trigger = "本机解锁", action = "唤醒 Mac", trigger_icon = .Lock, action_icon = .Sun, can_enable = true},
    {id = "display-off-sleep", trigger = "本机熄屏", action = "Mac 熄屏", trigger_icon = .Moon, action_icon = .Moon, can_enable = false, display_sleep = true},
}

mock_quick_action_rows: [5]Quick_Action_View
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
    s.clipboard_editable = mac_cards
    s.clipboard_text_editable = mac_cards && m.clip_master
    s.clipboard_image_editable = mac_cards && m.clip_master
    s.clipboard_settings_master = m.clip_master if m.agent_connected else false
    s.clipboard_settings_text = m.clip_text if m.agent_connected else false
    s.clipboard_settings_image = m.clip_image if m.agent_connected else false
    s.clipboard_settings_editable = m.agent_connected
    s.clipboard_settings_text_editable = m.agent_connected && m.clip_master
    s.clipboard_settings_image_editable = m.agent_connected && m.clip_master
    s.onboarding_available = true
    s.clipboard_entries = mock_clipboard_entries[:] if mac_cards else nil
    s.has_policies = mac_cards
    s.has_events = mac_cards
    for row, i in mock_policy_rows {
        mock_policy_rows[i].enabled = m.rules_enabled[i]
    }
    s.policies = mock_policy_rows[:] if mac_cards else nil
    s.events = mock_event_rows[:] if mac_cards else nil

    if m.agent_connected {
        mock_quick_action_rows[0] = {kind = .Input, host_index = 0, input_index = 0, title = "显示器切到本机", current = m.input == .Usb_C, shortcut = "Ctrl+Alt+1"}
        mock_quick_action_rows[1] = {kind = .Input, host_index = 1, input_index = 1, title = "显示器切到 Mac mini M4", current = m.input == .Hdmi_1}
        mock_quick_action_rows[2] = {kind = .Stream, host_index = 1, title = "串流 Mac mini M4"}
        mock_quick_action_rows[3] = {kind = .Stream, host_index = 2, title = "串流 Arch Linux 130"}
        mock_quick_action_rows[4] = {kind = .Checklist, host_index = 2, title = "现场清单"}
        s.quick_actions = mock_quick_action_rows[:]
        mock_clipboard_host_rows[0].text = m.clip_master && m.clip_text
        mock_clipboard_host_rows[0].image = m.clip_master && m.clip_image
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
            for row, idx in mock_policy_rows {
                if string(row.id) == string(i.rule_id) && (i.enabled == false || row.can_enable) {
                    m.rules_enabled[idx] = i.enabled
                }
            }
        }
    case:
    }
}
