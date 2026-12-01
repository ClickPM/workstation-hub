//! G1-SNS event-capture probe: hidden normal top-level window on its own
//! thread, GetMessage loop, registers session / power / device-interface /
//! network change notifications. Every event is one JSON line on stdout and
//! in out/events-<timestamp>.jsonl.

use std::collections::HashSet;
use std::fs::{File, create_dir_all};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
    CM_Register_Notification, CM_Unregister_Notification, CONFIGRET, HCMNOTIFICATION,
};
use windows::Win32::Devices::Display::GUID_DEVINTERFACE_MONITOR;
use windows::Win32::Devices::Usb::{GUID_DEVINTERFACE_USB_DEVICE, GUID_DEVINTERFACE_USB_HUB};
use windows::Win32::Foundation::{GetLastError, HANDLE, HWND, LPARAM, LRESULT, SYSTEMTIME, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, GetIfEntry2, MIB_IF_ROW2, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
    MIB_UNICASTIPADDRESS_ROW, MibAddInstance, MibDeleteInstance, MibInitialNotification,
    MibParameterNotification, NotifyIpInterfaceChange, NotifyUnicastIpAddressChange,
};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
    PowerRegisterSuspendResumeNotification,
    PowerUnregisterSuspendResumeNotification, RegisterPowerSettingNotification,
    RegisterSuspendResumeNotification, UnregisterPowerSettingNotification,
    UnregisterSuspendResumeNotification,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_LIDSWITCH_STATE_CHANGE,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DEVICE_NOTIFY_CALLBACK, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, IsWindowVisible, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WM_CLOSE, WM_DESTROY,
    WM_POWERBROADCAST, WM_QUIT, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
    WTS_SESSION_LOCK, WTS_SESSION_LOGOFF, WTS_SESSION_LOGON, WTS_SESSION_UNLOCK,
};
use windows::core::BOOL;
use windows::core::{GUID, w};

// ---------- logging ----------

struct LogSink {
    file: Option<File>,
}

static SINK: OnceLock<Mutex<LogSink>> = OnceLock::new();

fn local_timestamp() -> String {
    // SAFETY: GetLocalTime is always safe to call; it writes a SYSTEMTIME value.
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn log_event(src: &str, event: &str, detail: &str, initial: bool) {
    let line = format!(
        "{{\"t\":\"{}\",\"src\":\"{}\",\"event\":\"{}\",\"detail\":\"{}\",\"initial\":{}}}",
        local_timestamp(),
        json_escape(src),
        json_escape(event),
        json_escape(detail),
        initial
    );
    println!("{line}");
    if let Some(sink) = SINK.get()
        && let Ok(mut guard) = sink.lock()
        && let Some(f) = guard.file.as_mut()
    {
        let _ = writeln!(f, "{line}");
        let _ = f.flush();
    }
}

// ---------- helpers ----------

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn luid_value(luid: &NET_LUID_LH) -> u64 {
    // SAFETY: reading the Value field of the NET_LUID_LH union is always valid.
    unsafe { luid.Value }
}

fn iface_detail(luid: &NET_LUID_LH, index: u32) -> String {
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: *luid,
        InterfaceIndex: index,
        ..Default::default()
    };
    // SAFETY: row is a valid, properly initialized out-buffer per GetIfEntry2 docs.
    let rc = unsafe { GetIfEntry2(&mut row) };
    if rc.0 != 0 {
        return format!("GetIfEntry2 failed rc={} ifindex={index}", rc.0);
    }
    format!(
        "ifindex={} luid={:#x} alias={:?} desc={:?} operstatus={} type={} mediatype={} physicalmedium={}",
        row.InterfaceIndex,
        luid_value(luid),
        wide_to_string(&row.Alias),
        wide_to_string(&row.Description),
        row.OperStatus.0,
        row.Type,
        row.MediaType.0,
        row.PhysicalMediumType.0,
    )
}

fn notif_type_name(t: MIB_NOTIFICATION_TYPE) -> &'static str {
    if t == MibParameterNotification {
        "MibParameterNotification"
    } else if t == MibAddInstance {
        "MibAddInstance"
    } else if t == MibDeleteInstance {
        "MibDeleteInstance"
    } else if t == MibInitialNotification {
        "MibInitialNotification"
    } else {
        "unknown"
    }
}

// ---------- threadpool callbacks ----------

unsafe extern "system" fn ip_interface_change_cb(
    _context: *const core::ffi::c_void,
    row: *const MIB_IPINTERFACE_ROW,
    notificationtype: MIB_NOTIFICATION_TYPE,
) {
    // SAFETY: per NotifyIpInterfaceChange contract, row is valid for the
    // duration of the callback when non-null.
    unsafe {
        let initial = notificationtype == MibInitialNotification;
        if row.is_null() {
            log_event(
                "ipinterface",
                notif_type_name(notificationtype),
                "row=null",
                initial,
            );
            return;
        }
        let r = &*row;
        let detail = format!(
            "family={} {}",
            r.Family.0,
            iface_detail(&r.InterfaceLuid, r.InterfaceIndex)
        );
        log_event(
            "ipinterface",
            notif_type_name(notificationtype),
            &detail,
            initial,
        );
    }
}

unsafe extern "system" fn unicast_addr_change_cb(
    _context: *const core::ffi::c_void,
    row: *const MIB_UNICASTIPADDRESS_ROW,
    notificationtype: MIB_NOTIFICATION_TYPE,
) {
    // SAFETY: same contract as ip_interface_change_cb.
    unsafe {
        let initial = notificationtype == MibInitialNotification;
        if row.is_null() {
            log_event(
                "unicastaddr",
                notif_type_name(notificationtype),
                "row=null",
                initial,
            );
            return;
        }
        let r = &*row;
        let addr = match r.Address.si_family {
            f if f == AF_INET => {
                let b = r.Address.Ipv4.sin_addr.S_un.S_un_b;
                format!("{}.{}.{}.{}", b.s_b1, b.s_b2, b.s_b3, b.s_b4)
            }
            f if f == AF_INET6 => {
                let b = r.Address.Ipv6.sin6_addr.u.Byte;
                format!(
                    "{:x}:{:x}...",
                    u16::from_be_bytes([b[0], b[1]]),
                    u16::from_be_bytes([b[2], b[3]])
                )
            }
            f => format!("family={}", f.0),
        };
        let detail = format!(
            "addr={addr} family={} {}",
            r.Address.si_family.0,
            iface_detail(&r.InterfaceLuid, r.InterfaceIndex)
        );
        log_event(
            "unicastaddr",
            notif_type_name(notificationtype),
            &detail,
            initial,
        );
    }
}

unsafe extern "system" fn cm_notify_cb(
    _hnotify: HCMNOTIFICATION,
    _context: *const core::ffi::c_void,
    action: CM_NOTIFY_ACTION,
    eventdata: *const CM_NOTIFY_EVENT_DATA,
    eventdatasize: u32,
) -> u32 {
    // SAFETY: eventdata is valid for eventdatasize bytes per CM_Register_Notification contract.
    unsafe {
        let action_name = match action {
            CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => "deviceinterface-arrival",
            CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => "deviceinterface-removal",
            other => {
                log_event("cm", &format!("action-{}", other.0), "", false);
                return 0;
            }
        };
        if eventdata.is_null() || eventdatasize < 26 {
            log_event("cm", action_name, "eventdata-null-or-short", false);
            return 0;
        }
        let ed = &*eventdata;
        let class_guid = ed.u.DeviceInterface.ClassGuid;
        // SymbolicLink is a variable-length wide string starting at offset
        // (FilterType + Reserved + ClassGuid) = 8 + 16 = 24 bytes into the event data.
        let base = eventdata as *const u8;
        let link_start = base.add(24) as *const u16;
        let max_units = ((eventdatasize - 24) / 2) as usize;
        let mut len = 0usize;
        while len < max_units && *link_start.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(link_start, len);
        let link = String::from_utf16_lossy(slice);
        log_event(
            "cm",
            action_name,
            &format!("class={class_guid:?} symboliclink={link:?}"),
            false,
        );
        0
    }
}

fn pbt_name(t: u32) -> &'static str {
    match t {
        PBT_APMSUSPEND => "PBT_APMSUSPEND",
        PBT_APMRESUMEAUTOMATIC => "PBT_APMRESUMEAUTOMATIC",
        PBT_APMRESUMESUSPEND => "PBT_APMRESUMESUSPEND",
        PBT_POWERSETTINGCHANGE => "PBT_POWERSETTINGCHANGE",
        _ => "other",
    }
}

unsafe extern "system" fn device_notify_cb(
    _context: *const core::ffi::c_void,
    r#type: u32,
    _setting: *const core::ffi::c_void,
) -> u32 {
    // SAFETY: no dereference of pointers; only the type code is logged.
    log_event(
        "power-callback",
        pbt_name(r#type),
        &format!("type={type}"),
        false,
    );
    0
}

// ---------- window procedure ----------

static SEEN_POWERSETTING_GUIDS: OnceLock<Mutex<HashSet<GUID>>> = OnceLock::new();

fn wts_name(code: u32) -> &'static str {
    match code {
        x if x == WTS_SESSION_LOCK => "WTS_SESSION_LOCK",
        x if x == WTS_SESSION_UNLOCK => "WTS_SESSION_UNLOCK",
        x if x == WTS_CONSOLE_CONNECT => "WTS_CONSOLE_CONNECT",
        x if x == WTS_CONSOLE_DISCONNECT => "WTS_CONSOLE_DISCONNECT",
        x if x == WTS_REMOTE_CONNECT => "WTS_REMOTE_CONNECT",
        x if x == WTS_REMOTE_DISCONNECT => "WTS_REMOTE_DISCONNECT",
        x if x == WTS_SESSION_LOGON => "WTS_SESSION_LOGON",
        x if x == WTS_SESSION_LOGOFF => "WTS_SESSION_LOGOFF",
        _ => "other",
    }
}

fn power_setting_detail(setting: &POWERBROADCAST_SETTING) -> (String, GUID) {
    let guid = setting.PowerSetting;
    // SAFETY: Data is the first byte of a DataLength-sized inline payload.
    let value = unsafe {
        if setting.DataLength >= 4 {
            u32::from_le_bytes([
                setting.Data[0],
                *setting.Data.as_ptr().add(1),
                *setting.Data.as_ptr().add(2),
                *setting.Data.as_ptr().add(3),
            ])
        } else if setting.DataLength >= 1 {
            setting.Data[0] as u32
        } else {
            u32::MAX
        }
    };
    let meaning = if guid == GUID_CONSOLE_DISPLAY_STATE {
        match value {
            0 => "display-off",
            1 => "display-on",
            2 => "display-dimmed",
            _ => "display-unknown",
        }
        .to_string()
    } else if guid == GUID_LIDSWITCH_STATE_CHANGE {
        match value {
            0 => "lid-closed",
            1 => "lid-open",
            _ => "lid-unknown",
        }
        .to_string()
    } else {
        "untracked-guid".to_string()
    };
    (format!("{meaning} value={value} guid={guid:?}"), guid)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE => {
            let code = wparam.0 as u32;
            log_event(
                "wts",
                wts_name(code),
                &format!("code={code} session={}", lparam.0),
                false,
            );
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let t = wparam.0 as u32;
            if t == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
                // SAFETY: for PBT_POWERSETTINGCHANGE lparam points to a
                // POWERBROADCAST_SETTING valid for the duration of the message.
                let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                let (detail, guid) = power_setting_detail(setting);
                let set = SEEN_POWERSETTING_GUIDS.get_or_init(|| Mutex::new(HashSet::new()));
                let initial = {
                    let mut g = set.lock().unwrap();
                    g.insert(guid)
                };
                log_event("powerbroadcast", "PBT_POWERSETTINGCHANGE", &detail, initial);
            } else {
                log_event("powerbroadcast", pbt_name(t), &format!("type={t}"), false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: hwnd is our own window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------- memory ----------

fn log_memory(tag: &str) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: PROCESS_MEMORY_COUNTERS_EX extends PROCESS_MEMORY_COUNTERS and the
    // API accepts it when cb is set to the extended size; GetCurrentProcess is a
    // pseudo-handle that is always valid.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
            counters.cb,
        )
    };
    match ok {
        Ok(()) => log_event(
            "memory",
            tag,
            &format!(
                "workingset={} privateusage={}",
                counters.WorkingSetSize, counters.PrivateUsage
            ),
            false,
        ),
        Err(e) => log_event(
            "memory",
            tag,
            &format!("GetProcessMemoryInfo failed: {e}"),
            false,
        ),
    }
}

// ---------- globals for shutdown ----------

static HWND_SLOT: AtomicIsize = AtomicIsize::new(0);
static CTRL_C: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ctrl_handler(ctrltype: u32) -> BOOL {
    if ctrltype == 0 {
        // CTRL_C_EVENT
        CTRL_C.store(true, Ordering::SeqCst);
        let raw = HWND_SLOT.load(Ordering::SeqCst);
        if raw != 0 {
            // SAFETY: hwnd belongs to this process and remains valid until the
            // window thread exits; worst case PostMessage fails harmlessly.
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return BOOL(1);
    }
    BOOL(0)
}

// ---------- registration bundle ----------

struct Registrations {
    power_setting_handles: Vec<HPOWERNOTIFY>,
    suspend_resume: Option<HPOWERNOTIFY>,
    power_cb_handle: Option<HANDLE>,
    cm_handles: Vec<HCMNOTIFICATION>,
    ip_if_handle: HANDLE,
    unicast_handle: HANDLE,
}

fn setup_registrations(hwnd: HWND) -> Registrations {
    // SAFETY: hwnd is a valid window owned by this thread; all out-handles are
    // valid pointers. Win32 handles are closed in teardown_registrations.
    unsafe {
        if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            log_event("setup", "wts-register-failed", &format!("{e}"), false);
        } else {
            log_event("setup", "wts-registered", "", false);
        }

        let mut power_setting_handles = Vec::new();
        for guid in [GUID_CONSOLE_DISPLAY_STATE, GUID_LIDSWITCH_STATE_CHANGE] {
            match RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &guid,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                Ok(h) => {
                    power_setting_handles.push(h);
                    log_event(
                        "setup",
                        "power-setting-registered",
                        &format!("{guid:?}"),
                        false,
                    );
                }
                Err(e) => log_event(
                    "setup",
                    "power-setting-register-failed",
                    &format!("{guid:?} {e}"),
                    false,
                ),
            }
        }

        let suspend_resume =
            RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE).ok();
        log_event(
            "setup",
            if suspend_resume.is_some() {
                "suspend-resume-registered"
            } else {
                "suspend-resume-failed"
            },
            "",
            false,
        );

        // With DEVICE_NOTIFY_CALLBACK the recipient is a pointer to
        // DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, not the callback itself (passing the
        // function pointer made the process die on the first real suspend). The
        // struct must outlive the registration, so it is leaked for the process
        // lifetime.
        let params: &'static mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS =
            Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(device_notify_cb),
                Context: std::ptr::null_mut(),
            }));
        let mut power_cb_handle: *mut core::ffi::c_void = std::ptr::null_mut();
        let rc = PowerRegisterSuspendResumeNotification(
            DEVICE_NOTIFY_CALLBACK,
            HANDLE(params as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS as *mut core::ffi::c_void),
            &mut power_cb_handle,
        );
        log_event(
            "setup",
            if rc.0 == 0 {
                "power-callback-registered"
            } else {
                "power-callback-failed"
            },
            &format!("rc={}", rc.0),
            false,
        );

        let mut cm_handles = Vec::new();
        for guid in [
            GUID_DEVINTERFACE_MONITOR,
            GUID_DEVINTERFACE_USB_HUB,
            GUID_DEVINTERFACE_USB_DEVICE,
        ] {
            let filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                Flags: 0,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                Reserved: 0,
                u: CM_NOTIFY_FILTER_0 {
                    DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: guid },
                },
            };
            let mut hcm = HCMNOTIFICATION::default();
            let cr: CONFIGRET =
                CM_Register_Notification(&filter, None, Some(cm_notify_cb), &mut hcm);
            if cr.0 == 0 {
                cm_handles.push(hcm);
                log_event("setup", "cm-registered", &format!("{guid:?}"), false);
            } else {
                log_event(
                    "setup",
                    "cm-register-failed",
                    &format!("{guid:?} cr={}", cr.0),
                    false,
                );
            }
        }

        let mut ip_if_handle = HANDLE::default();
        let rc1 = NotifyIpInterfaceChange(
            AF_UNSPEC,
            Some(ip_interface_change_cb),
            None,
            true,
            &mut ip_if_handle,
        );
        log_event(
            "setup",
            if rc1.0 == 0 {
                "ipinterface-registered"
            } else {
                "ipinterface-failed"
            },
            &format!("rc={}", rc1.0),
            false,
        );

        let mut unicast_handle = HANDLE::default();
        let rc2 = NotifyUnicastIpAddressChange(
            AF_UNSPEC,
            Some(unicast_addr_change_cb),
            None,
            true,
            &mut unicast_handle,
        );
        log_event(
            "setup",
            if rc2.0 == 0 {
                "unicast-registered"
            } else {
                "unicast-failed"
            },
            &format!("rc={}", rc2.0),
            false,
        );

        Registrations {
            power_setting_handles,
            suspend_resume,
            power_cb_handle: if power_cb_handle.is_null() {
                None
            } else {
                Some(HANDLE(power_cb_handle))
            },
            cm_handles,
            ip_if_handle,
            unicast_handle,
        }
    }
}

fn teardown_registrations(hwnd: HWND, regs: Registrations) {
    // SAFETY: all handles were obtained from successful registrations above.
    unsafe {
        let _ = WTSUnRegisterSessionNotification(hwnd);
        for h in regs.power_setting_handles {
            let _ = UnregisterPowerSettingNotification(h);
        }
        if let Some(h) = regs.suspend_resume {
            let _ = UnregisterSuspendResumeNotification(h);
        }
        for h in regs.cm_handles {
            let _ = CM_Unregister_Notification(h);
        }
        if !regs.ip_if_handle.is_invalid() {
            let _ = CancelMibChangeNotify2(regs.ip_if_handle);
        }
        if !regs.unicast_handle.is_invalid() {
            let _ = CancelMibChangeNotify2(regs.unicast_handle);
        }
        if let Some(h) = regs.power_cb_handle {
            let _ = PowerUnregisterSuspendResumeNotification(HPOWERNOTIFY(h.0 as _));
        }
    }
    log_event("setup", "unregistered", "", false);
}

// ---------- main ----------

fn parse_secs() -> u64 {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--secs"
            && let Some(v) = args.next()
            && let Ok(n) = v.parse()
        {
            return n;
        }
    }
    0
}

fn main() -> anyhow::Result<()> {
    create_dir_all("out")?;
    let stamp = local_timestamp().replace([':', '-'], "");
    let file = File::create(format!("out/events-{stamp}.jsonl"))?;
    let _ = SINK.set(Mutex::new(LogSink { file: Some(file) }));
    let _ = SEEN_POWERSETTING_GUIDS.set(Mutex::new(HashSet::new()));

    let secs = parse_secs();
    log_event(
        "setup",
        "startup",
        &format!("secs={secs} pid={}", std::process::id()),
        false,
    );
    log_memory("at-start");

    // SAFETY: handler is a valid extern fn; it stays registered for process lifetime.
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }

    let win_thread = std::thread::spawn(|| {
        // SAFETY: standard single-threaded Win32 window creation on this thread;
        // instance handle from GetModuleHandleW is always valid for the exe.
        unsafe {
            let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .expect("module handle");
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("g1sns-hidden-class"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                log_event(
                    "setup",
                    "register-class-failed",
                    &format!("err={:?}", GetLastError()),
                    false,
                );
                return;
            }
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("g1sns-hidden-class"),
                w!("g1sns-hidden"),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW failed");
            let visible = IsWindowVisible(hwnd).as_bool();
            log_event(
                "setup",
                "window-created",
                &format!("visible={visible} overlapped=true message-only=false"),
                false,
            );
            assert!(!visible, "hidden window must not be visible at start");
            HWND_SLOT.store(hwnd.0 as isize, Ordering::SeqCst);

            let regs = setup_registrations(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_QUIT {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            teardown_registrations(hwnd, regs);
            HWND_SLOT.store(0, Ordering::SeqCst);
        }
    });

    // main thread: wait for duration or ctrl-c
    let start = std::time::Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        if CTRL_C.load(Ordering::SeqCst) {
            log_event("setup", "ctrl-c", "", false);
            break;
        }
        if secs != 0 && start.elapsed().as_secs() >= secs {
            break;
        }
        if win_thread.is_finished() {
            break;
        }
    }

    // ask the window thread to quit
    let raw = HWND_SLOT.load(Ordering::SeqCst);
    if raw != 0 {
        // SAFETY: hwnd belongs to this process; if already destroyed, PostMessage just fails.
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let _ = win_thread.join();

    log_memory("at-exit");
    log_event("setup", "shutdown", "", false);
    Ok(())
}
