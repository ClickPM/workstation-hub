//! Windows 感知子系统：隐藏顶层窗口（非 `HWND_MESSAGE`）+ WTS / Power / CM / IP Helper / NLM（G1-SNS）。
//!
//! 关键不变量（R0 G1-SNS 结论）：
//! 1. 窗口使用 `WS_OVERLAPPEDWINDOW` 且从不显示，绝不使用 `HWND_MESSAGE`（否则收不到广播）。
//! 2. `GUID_CONSOLE_DISPLAY_STATE` 与 `GUID_LIDSWITCH_STATE_CHANGE` 按 GUID 记录首次回调为
//!    `initial = true`（只初始化状态，绝不触发策略）。
//! 3. `PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, ...)` 的 `Recipient` 必须指向
//!    `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback, Context }`，其生存期严格长于注册期，
//!    仅在 `PowerUnregisterSuspendResumeNotification` 之后释放。
//! 4. `NotifyIpInterfaceChange` / `NotifyUnicastIpAddressChange` 的 `MibInitialNotification` 中
//!    `Row` 为 NULL，绝不解引用；非初始通知按关心 LUID 过滤并去抖。
//! 5. `INetworkListManagerEvents` 运行在独立 STA 线程（`COINIT_APARTMENTTHREADED`）。

use std::collections::HashSet;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc;
#[cfg(windows)]
use tokio::sync::watch;

/// 感知事件有界通道默认容量（规则 12）。
pub const SENSOR_CHANNEL_CAPACITY: usize = 256;

/// 感知子系统错误。
#[derive(Debug, Error)]
pub enum SensorError {
    /// Win32 注册或初始化失败。
    #[error("Win32 sensor error: {0}")]
    Win32(String),
    /// 非 Windows 平台不可用。
    #[error("Win32 sensors are only available on Windows")]
    UnsupportedPlatform,
}

/// `CM_Register_Notification` 关注的设备接口类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceInterfaceClass {
    /// 显示器（`GUID_DEVINTERFACE_MONITOR`）。
    Monitor,
    /// USB Hub（`GUID_DEVINTERFACE_USB_HUB`）。
    UsbHub,
    /// USB 设备（`GUID_DEVINTERFACE_USB_DEVICE`）。
    UsbDevice,
}

/// 网络变更通知来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkNotifySource {
    /// `NotifyIpInterfaceChange`。
    IpInterface,
    /// `NotifyUnicastIpAddressChange`。
    UnicastAddress,
    /// `INetworkListManagerEvents`。
    NetworkListManager,
}

/// 隐藏顶层窗口属性快照（用于单测验证非 `HWND_MESSAGE` 与不可见性）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowDiagnostics {
    /// 是否可见（必须为 `false`）。
    pub visible: bool,
    /// 是否具备 `WS_OVERLAPPEDWINDOW` 样式（必须为 `true`）。
    pub overlapped: bool,
    /// 是否为 `HWND_MESSAGE`（必须为 `false`）。
    pub message_only: bool,
}

/// 感知子系统输出的事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SensorEvent {
    /// `WTS_SESSION_LOCK`。
    SessionLocked,
    /// `WTS_SESSION_UNLOCK`。
    SessionUnlocked,
    /// `GUID_CONSOLE_DISPLAY_STATE`：`0`=熄屏、`1`=亮屏、`2`=调暗。
    DisplayState {
        /// 原始状态值。
        state: u32,
        /// `true` 表示注册即回调的初始状态，不得触发策略。
        initial: bool,
    },
    /// `GUID_LIDSWITCH_STATE_CHANGE`：`open = true` 开盖、`false` 合盖。
    LidState {
        /// 盖子是否打开。
        open: bool,
        /// `true` 表示注册即回调的初始状态，不得触发策略。
        initial: bool,
    },
    /// `PBT_APMSUSPEND`。
    Suspend {
        /// `true` 来自 `PowerRegisterSuspendResumeNotification` 回调，`false` 来自窗口消息。
        from_callback: bool,
    },
    /// `PBT_APMRESUMEAUTOMATIC`。
    ResumeAutomatic {
        /// 是否来自电源回调路径。
        from_callback: bool,
    },
    /// `PBT_APMRESUMESUSPEND`。
    ResumeSuspend {
        /// 是否来自电源回调路径。
        from_callback: bool,
    },
    /// 设备接口到达。
    DeviceArrival {
        /// 接口类别。
        class: DeviceInterfaceClass,
        /// 符号链接路径（含 VID/PID）。
        symbolic_link: String,
    },
    /// 设备接口移除。
    DeviceRemoval {
        /// 接口类别。
        class: DeviceInterfaceClass,
        /// 符号链接路径。
        symbolic_link: String,
    },
    /// 网络接口 / 地址 / 连通性变更。
    NetworkChanged {
        /// 通知来源。
        source: NetworkNotifySource,
        /// 若可用，对应接口的 `NET_LUID` 值；`MibInitialNotification` 下为 `None`。
        luid: Option<u64>,
        /// 是否为初始枚举提示回调。
        initial: bool,
    },
}

/// 感知配置。
#[derive(Clone, Debug)]
pub struct SensorConfig {
    /// 事件通道容量（默认 256）。
    pub channel_capacity: usize,
    /// IP Helper 通知去抖窗口（默认 100 ms）。
    pub net_debounce: Duration,
    /// 可选过滤的 LUID 集合；空集合表示不过滤（全部透传）。
    pub watched_luids: Arc<StdMutex<HashSet<u64>>>,
}

impl Default for SensorConfig {
    fn default() -> Self {
        Self {
            channel_capacity: SENSOR_CHANNEL_CAPACITY,
            net_debounce: Duration::from_millis(100),
            watched_luids: Arc::new(StdMutex::new(HashSet::new())),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc as std_mpsc;
    use std::thread::JoinHandle;
    use std::time::Instant;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
        CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
    };
    use windows::Win32::Devices::Display::GUID_DEVINTERFACE_MONITOR;
    use windows::Win32::Devices::Usb::{GUID_DEVINTERFACE_USB_DEVICE, GUID_DEVINTERFACE_USB_HUB};
    use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
        MIB_UNICASTIPADDRESS_ROW, MibInitialNotification, NotifyIpInterfaceChange,
        NotifyUnicastIpAddressChange,
    };
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, INetworkListManagerEvents, INetworkListManagerEvents_Impl,
        NLM_CONNECTIVITY, NetworkListManager,
    };
    use windows::Win32::Networking::WinSock::AF_UNSPEC;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        IConnectionPointContainer,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, GetPwrCapabilities, HPOWERNOTIFY,
        POWERBROADCAST_SETTING, PowerRegisterSuspendResumeNotification,
        PowerUnregisterSuspendResumeNotification, RegisterPowerSettingNotification,
        RegisterSuspendResumeNotification, SYSTEM_POWER_CAPABILITIES,
        UnregisterPowerSettingNotification, UnregisterSuspendResumeNotification,
    };
    use windows::Win32::System::RemoteDesktop::{
        NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
    };
    use windows::Win32::System::SystemServices::{
        GUID_CONSOLE_DISPLAY_STATE, GUID_LIDSWITCH_STATE_CHANGE,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
        GetMessageW, GetWindowLongPtrW, IsWindowVisible, MSG, PBT_APMRESUMEAUTOMATIC,
        PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, PostMessageW,
        PostQuitMessage, PostThreadMessageW, REGISTER_NOTIFICATION_FLAGS, RegisterClassW,
        SetWindowLongPtrW, TranslateMessage, UnregisterClassW, WM_APP, WM_CLIPBOARDUPDATE,
        WM_CLOSE, WM_DESTROY, WM_POWERBROADCAST, WM_QUIT, WM_WTSSESSION_CHANGE, WNDCLASSW,
        WS_OVERLAPPEDWINDOW, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };
    use windows::core::{GUID, Interface, PCWSTR, implement};

    const WM_APP_SHUTDOWN: u32 = WM_APP + 1;

    const DEVICE_NOTIFY_WINDOW_HANDLE_FLAG: REGISTER_NOTIFICATION_FLAGS =
        REGISTER_NOTIFICATION_FLAGS(0);
    const DEVICE_NOTIFY_CALLBACK_FLAG: REGISTER_NOTIFICATION_FLAGS = REGISTER_NOTIFICATION_FLAGS(2);

    static CLASS_SEQ: AtomicU64 = AtomicU64::new(1);

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn system_has_lid_switch() -> bool {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        // SAFETY: `caps` 已零初始化，`GetPwrCapabilities` 只写入其指向的结构体。
        let ok = unsafe { GetPwrCapabilities(&mut caps) };
        ok && caps.LidPresent
    }

    struct CallbackContext {
        tx: mpsc::Sender<SensorEvent>,
        watched_luids: Arc<StdMutex<HashSet<u64>>>,
        net_debounce: Duration,
        last_ip_notify: StdMutex<Option<Instant>>,
        last_addr_notify: StdMutex<Option<Instant>>,
    }

    impl CallbackContext {
        fn emit(&self, event: SensorEvent) {
            // 有界通道 try_send，满时丢弃而不是在 Win32 回调里阻塞（规则 12）。
            let _ = self.tx.try_send(event);
        }

        fn should_emit_net(
            &self,
            luid: Option<u64>,
            initial: bool,
            last_slot: &StdMutex<Option<Instant>>,
        ) -> bool {
            if initial {
                return true;
            }
            if let Some(luid_val) = luid {
                let watched = self.watched_luids.lock().expect("watched_luids");
                if !watched.is_empty() && !watched.contains(&luid_val) {
                    return false;
                }
            }
            let now = Instant::now();
            let mut last = last_slot.lock().expect("debounce slot");
            if let Some(prev) = *last
                && now.duration_since(prev) < self.net_debounce
            {
                return false;
            }
            *last = Some(now);
            true
        }
    }

    struct CmCallbackContext {
        class: DeviceInterfaceClass,
        shared: Arc<CallbackContext>,
    }

    struct WindowState {
        ctx: Arc<CallbackContext>,
        clipboard_tx: Option<watch::Sender<u32>>,
        seen_display_initial: bool,
        seen_lid_initial: bool,
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: `GWLP_USERDATA` 在窗口创建后指向有效 `WindowState`，销毁前清零。
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
        match msg {
            WM_WTSSESSION_CHANGE if !ptr.is_null() => {
                // SAFETY: `ptr` 由本线程的 `WindowState` 所有，窗口销毁前保持有效。
                let state = unsafe { &mut *ptr };
                match wparam.0 as u32 {
                    WTS_SESSION_LOCK => state.ctx.emit(SensorEvent::SessionLocked),
                    WTS_SESSION_UNLOCK => state.ctx.emit(SensorEvent::SessionUnlocked),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_POWERBROADCAST if !ptr.is_null() => {
                // SAFETY: `ptr` 指向本线程有效的 `WindowState`。
                let state = unsafe { &mut *ptr };
                match wparam.0 as u32 {
                    PBT_APMSUSPEND => {
                        state.ctx.emit(SensorEvent::Suspend {
                            from_callback: false,
                        });
                    }
                    PBT_APMRESUMEAUTOMATIC => {
                        state.ctx.emit(SensorEvent::ResumeAutomatic {
                            from_callback: false,
                        });
                    }
                    PBT_APMRESUMESUSPEND => {
                        state.ctx.emit(SensorEvent::ResumeSuspend {
                            from_callback: false,
                        });
                    }
                    PBT_POWERSETTINGCHANGE if lparam.0 != 0 => {
                        // SAFETY: `PBT_POWERSETTINGCHANGE` 下 `lparam` 指向 Win32 提供的 `POWERBROADCAST_SETTING`。
                        let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                        if setting.DataLength >= 4 {
                            // SAFETY: `DataLength >= 4` 保证 `Data` 起始处至少有 4 字节 DWORD 载荷。
                            let val =
                                unsafe { ptr::read_unaligned(setting.Data.as_ptr().cast::<u32>()) };
                            if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                                let initial = !state.seen_display_initial;
                                state.seen_display_initial = true;
                                state.ctx.emit(SensorEvent::DisplayState {
                                    state: val,
                                    initial,
                                });
                            } else if setting.PowerSetting == GUID_LIDSWITCH_STATE_CHANGE {
                                let initial = !state.seen_lid_initial;
                                state.seen_lid_initial = true;
                                state.ctx.emit(SensorEvent::LidState {
                                    open: val != 0,
                                    initial,
                                });
                            }
                        }
                    }
                    _ => {}
                }
                LRESULT(1)
            }
            WM_CLIPBOARDUPDATE if !ptr.is_null() => {
                // 绝不读取内容：仅转发最新系统序列号（send_replace 天然合并高频更新）。
                // SAFETY: `ptr` 指向本线程有效的 `WindowState`。
                let state = unsafe { &mut *ptr };
                if let Some(tx) = &state.clipboard_tx {
                    // SAFETY: 仅查询系统序列号，无前置不变量。
                    tx.send_replace(unsafe {
                        windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
                    });
                }
                LRESULT(0)
            }
            WM_APP_SHUTDOWN | WM_CLOSE => {
                // 先退出消息循环，让 run_window_thread 在 hwnd 仍有效时逆序注销 WTS/Power 通知，再 DestroyWindow。
                // SAFETY: 通知当前线程消息循环退出。
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: 兜底确保窗口若被外部销毁也能退出消息循环。
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: 其余消息交回 Win32 默认窗口过程。
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    use std::ptr;

    unsafe extern "system" fn power_suspend_callback(
        context: *const c_void,
        event_type: u32,
        _setting: *const c_void,
    ) -> u32 {
        if !context.is_null() {
            // SAFETY: `context` 指向 `Arc<CallbackContext>` 内部对象，注册注销前绝不释放。
            let ctx = unsafe { &*(context as *const CallbackContext) };
            match event_type {
                PBT_APMSUSPEND => ctx.emit(SensorEvent::Suspend {
                    from_callback: true,
                }),
                PBT_APMRESUMEAUTOMATIC => ctx.emit(SensorEvent::ResumeAutomatic {
                    from_callback: true,
                }),
                PBT_APMRESUMESUSPEND => ctx.emit(SensorEvent::ResumeSuspend {
                    from_callback: true,
                }),
                _ => {}
            }
        }
        0
    }

    unsafe extern "system" fn cm_notify_callback(
        _hnotify: HCMNOTIFICATION,
        context: *const c_void,
        action: CM_NOTIFY_ACTION,
        event_data: *const CM_NOTIFY_EVENT_DATA,
        event_data_size: u32,
    ) -> u32 {
        if context.is_null()
            || event_data.is_null()
            || (event_data_size as usize) < std::mem::size_of::<CM_NOTIFY_EVENT_DATA>()
        {
            return 0;
        }
        // SAFETY: `context` 指向 `Box<CmCallbackContext>`，在 `CM_Unregister_Notification` 后才释放。
        let cm_ctx = unsafe { &*(context as *const CmCallbackContext) };
        // SAFETY: `event_data` 非空且大小覆盖 `CM_NOTIFY_EVENT_DATA`，设备接口过滤下 `DeviceInterface` 分支有效。
        let sym_link = unsafe {
            let start =
                (&(*event_data).u.DeviceInterface.SymbolicLink as *const [u16; 1]).cast::<u16>();
            let base = event_data as usize;
            let offset = (start as usize).saturating_sub(base);
            let max_u16 = (event_data_size as usize).saturating_sub(offset) / 2;
            let slice = std::slice::from_raw_parts(start, max_u16);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            String::from_utf16_lossy(&slice[..len])
        };
        if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL {
            cm_ctx.shared.emit(SensorEvent::DeviceArrival {
                class: cm_ctx.class,
                symbolic_link: sym_link,
            });
        } else if action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL {
            cm_ctx.shared.emit(SensorEvent::DeviceRemoval {
                class: cm_ctx.class,
                symbolic_link: sym_link,
            });
        }
        0
    }

    unsafe extern "system" fn ip_interface_callback(
        caller_context: *const c_void,
        row: *const MIB_IPINTERFACE_ROW,
        notification_type: MIB_NOTIFICATION_TYPE,
    ) {
        if caller_context.is_null() {
            return;
        }
        // SAFETY: `caller_context` 指向由 `CancelMibChangeNotify2` 保护的 `CallbackContext`。
        let ctx = unsafe { &*(caller_context as *const CallbackContext) };
        let initial = notification_type == MibInitialNotification;
        // 关键不变量：MibInitialNotification 时 `row` 为 NULL，绝不解引用。
        let luid = if !row.is_null() {
            // SAFETY: `row` 非空且由 IP Helper 传入，读取 `InterfaceLuid.Value`。
            Some(unsafe { (*row).InterfaceLuid.Value })
        } else {
            None
        };
        if ctx.should_emit_net(luid, initial, &ctx.last_ip_notify) {
            ctx.emit(SensorEvent::NetworkChanged {
                source: NetworkNotifySource::IpInterface,
                luid,
                initial,
            });
        }
    }

    unsafe extern "system" fn unicast_addr_callback(
        caller_context: *const c_void,
        row: *const MIB_UNICASTIPADDRESS_ROW,
        notification_type: MIB_NOTIFICATION_TYPE,
    ) {
        if caller_context.is_null() {
            return;
        }
        // SAFETY: `caller_context` 指向由 `CancelMibChangeNotify2` 保护的 `CallbackContext`。
        let ctx = unsafe { &*(caller_context as *const CallbackContext) };
        let initial = notification_type == MibInitialNotification;
        // 关键不变量：MibInitialNotification 时 `row` 为 NULL，绝不解引用。
        let luid = if !row.is_null() {
            // SAFETY: `row` 非空且由 IP Helper 传入，读取 `InterfaceLuid.Value`。
            Some(unsafe { (*row).InterfaceLuid.Value })
        } else {
            None
        };
        if ctx.should_emit_net(luid, initial, &ctx.last_addr_notify) {
            ctx.emit(SensorEvent::NetworkChanged {
                source: NetworkNotifySource::UnicastAddress,
                luid,
                initial,
            });
        }
    }

    #[implement(INetworkListManagerEvents)]
    struct NlmSink {
        ctx: Arc<CallbackContext>,
    }

    impl INetworkListManagerEvents_Impl for NlmSink_Impl {
        fn ConnectivityChanged(
            &self,
            _new_connectivity: NLM_CONNECTIVITY,
        ) -> windows::core::Result<()> {
            self.ctx.emit(SensorEvent::NetworkChanged {
                source: NetworkNotifySource::NetworkListManager,
                luid: None,
                initial: false,
            });
            Ok(())
        }
    }

    fn spawn_nlm_sta_thread(
        ctx: Arc<CallbackContext>,
    ) -> Result<(u32, JoinHandle<()>), SensorError> {
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Result<u32, String>>(1);
        let handle = std::thread::Builder::new()
            .name("ws-sensor-nlm-sta".into())
            .spawn(move || {
                // SAFETY: 独立线程首次初始化 STA COM 套间，退出前成对调用 `CoUninitialize`。
                let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                if hr.is_err() {
                    let _ = ready_tx.send(Err(format!("CoInitializeEx failed: {hr:?}")));
                    return;
                }
                // SAFETY: 获取当前线程 ID 用于退出时 `PostThreadMessageW(WM_QUIT)`。
                let tid = unsafe { GetCurrentThreadId() };

                let setup = (|| -> Result<_, String> {
                    // SAFETY: COM 已在本线程初始化为 STA。
                    let nlm: INetworkListManager =
                        unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }
                            .map_err(|e| format!("CoCreateInstance(NetworkListManager): {e}"))?;
                    let cpc: IConnectionPointContainer = nlm
                        .cast()
                        .map_err(|e| format!("cast IConnectionPointContainer: {e}"))?;
                    // SAFETY: 查询标准 `INetworkListManagerEvents` 连接点。
                    let cp = unsafe { cpc.FindConnectionPoint(&INetworkListManagerEvents::IID) }
                        .map_err(|e| format!("FindConnectionPoint: {e}"))?;
                    let sink: INetworkListManagerEvents = NlmSink { ctx }.into();
                    // SAFETY: `sink` 实现 `INetworkListManagerEvents` COM 接口，退出前成对 `Unadvise`。
                    let cookie = unsafe { cp.Advise(&sink) }
                        .map_err(|e| format!("IConnectionPoint::Advise: {e}"))?;
                    Ok((nlm, cp, sink, cookie))
                })();

                match setup {
                    Ok((_nlm, cp, _sink, cookie)) => {
                        let _ = ready_tx.send(Ok(tid));
                        let mut msg = MSG::default();
                        // SAFETY: 本线程标准 STA 消息循环，收到 `WM_QUIT` 时返回 0 退出。
                        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                            // SAFETY: 派发本线程消息。
                            unsafe {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                        // SAFETY: `cookie` 来自上述 `Advise`，在释放 COM 对象与 `CoUninitialize` 前注销。
                        let _ = unsafe { cp.Unadvise(cookie) };
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }

                // SAFETY: 与开头 `CoInitializeEx` 严格配对，此时所有 COM 对象已析构。
                unsafe { CoUninitialize() };
            })
            .map_err(|e| SensorError::Win32(format!("spawn STA thread: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(tid)) => Ok((tid, handle)),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(SensorError::Win32(e))
            }
            Err(_) => {
                let _ = handle.join();
                Err(SensorError::Win32(
                    "NLM STA thread exited prematurely".into(),
                ))
            }
        }
    }

    fn register_cm(
        guid: GUID,
        class: DeviceInterfaceClass,
        shared: Arc<CallbackContext>,
    ) -> Result<(HCMNOTIFICATION, Box<CmCallbackContext>), SensorError> {
        let ctx_box = Box::new(CmCallbackContext { class, shared });
        let filter = CM_NOTIFY_FILTER {
            cbSize: u32::try_from(std::mem::size_of::<CM_NOTIFY_FILTER>())
                .expect("CM_NOTIFY_FILTER size"),
            Flags: 0,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Reserved: 0,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: guid },
            },
        };
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: `ctx_box` 在 `CM_Unregister_Notification` 之后才释放，`filter` 在调用期间有效。
        let cr = unsafe {
            CM_Register_Notification(
                &filter,
                Some((&*ctx_box as *const CmCallbackContext).cast()),
                Some(cm_notify_callback),
                &mut handle,
            )
        };
        if cr != CR_SUCCESS {
            return Err(SensorError::Win32(format!(
                "CM_Register_Notification({class:?}) failed: CR={}",
                cr.0
            )));
        }
        Ok((handle, ctx_box))
    }

    struct WindowThreadReady {
        hwnd_raw: isize,
        diagnostics: WindowDiagnostics,
        clipboard_registered: bool,
    }

    /// 正在运行的 Win32 感知子系统句柄；`shutdown` 或 `Drop` 时完整注销所有通知并 join 线程。
    pub struct SensorHub {
        hwnd_raw: Option<isize>,
        win_thread: Option<JoinHandle<()>>,
        nlm_tid: Option<u32>,
        nlm_thread: Option<JoinHandle<()>>,
        diagnostics: WindowDiagnostics,
    }

    impl SensorHub {
        /// 启动 Win32 感知线程与全部通知注册，返回 `(SensorHub, Receiver<SensorEvent>)`。
        pub fn start(
            config: SensorConfig,
        ) -> Result<(Self, mpsc::Receiver<SensorEvent>), SensorError> {
            let (hub, rx, _) = Self::start_inner(config, false)?;
            Ok((hub, rx))
        }

        /// 启动感知并附带剪贴板监听端口；`AddClipboardFormatListener` 失败仅降级为 `None`，不影响 R3 功能。
        pub fn start_with_clipboard(
            config: SensorConfig,
        ) -> Result<
            (
                Self,
                mpsc::Receiver<SensorEvent>,
                Option<crate::win32::clipboard::ClipboardPort>,
            ),
            SensorError,
        > {
            Self::start_inner(config, true)
        }

        fn start_inner(
            config: SensorConfig,
            with_clipboard: bool,
        ) -> Result<
            (
                Self,
                mpsc::Receiver<SensorEvent>,
                Option<crate::win32::clipboard::ClipboardPort>,
            ),
            SensorError,
        > {
            let clipboard_pair = with_clipboard.then(|| {
                let (tx, rx) = watch::channel(0u32);
                let state = std::sync::Arc::new(std::sync::Mutex::new(
                    crate::win32::clipboard::WinWriteState::default(),
                ));
                (tx, rx, state)
            });
            let clipboard_tx = clipboard_pair.as_ref().map(|(tx, _, _)| tx.clone());
            let (tx, rx) = mpsc::channel(config.channel_capacity.max(16));
            let shared_ctx = Arc::new(CallbackContext {
                tx,
                watched_luids: config.watched_luids,
                net_debounce: config.net_debounce,
                last_ip_notify: StdMutex::new(None),
                last_addr_notify: StdMutex::new(None),
            });

            let (nlm_tid, nlm_thread) = spawn_nlm_sta_thread(shared_ctx.clone())?;

            let (ready_tx, ready_rx) =
                std_mpsc::sync_channel::<Result<WindowThreadReady, String>>(1);
            let win_ctx = shared_ctx.clone();
            let win_clipboard_tx = clipboard_tx.clone();
            let win_thread = match std::thread::Builder::new()
                .name("ws-sensor-win32".into())
                .spawn(move || {
                    run_window_thread(win_ctx, ready_tx, win_clipboard_tx);
                }) {
                Ok(t) => t,
                Err(e) => {
                    // 清理已启动的 NLM STA 线程。
                    // SAFETY: 向已就绪 STA 线程投递 WM_QUIT 令其退出。
                    let _ = unsafe { PostThreadMessageW(nlm_tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    let _ = nlm_thread.join();
                    return Err(SensorError::Win32(format!("spawn window thread: {e}")));
                }
            };

            match ready_rx.recv() {
                Ok(Ok(ready)) => {
                    let port = clipboard_pair.and_then(|(_, crx, state)| {
                        ready.clipboard_registered.then(|| {
                            crate::win32::clipboard::ClipboardPort::new(ready.hwnd_raw, crx, state)
                        })
                    });
                    Ok((
                        Self {
                            hwnd_raw: Some(ready.hwnd_raw),
                            win_thread: Some(win_thread),
                            nlm_tid: Some(nlm_tid),
                            nlm_thread: Some(nlm_thread),
                            diagnostics: ready.diagnostics,
                        },
                        rx,
                        port,
                    ))
                }
                Ok(Err(e)) => {
                    let _ = win_thread.join();
                    // SAFETY: 清理已启动的 STA 线程。
                    let _ = unsafe { PostThreadMessageW(nlm_tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    let _ = nlm_thread.join();
                    Err(SensorError::Win32(e))
                }
                Err(_) => {
                    let _ = win_thread.join();
                    // SAFETY: 清理已启动的 STA 线程。
                    let _ = unsafe { PostThreadMessageW(nlm_tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    let _ = nlm_thread.join();
                    Err(SensorError::Win32(
                        "window sensor thread exited before becoming ready".into(),
                    ))
                }
            }
        }

        /// 返回隐藏顶层窗口的创建诊断属性。
        pub fn diagnostics(&self) -> WindowDiagnostics {
            self.diagnostics
        }

        /// 显式关闭感知子系统，注销全部 Win32 句柄并等待工作线程退出。
        pub fn shutdown(mut self) {
            self.shutdown_inner();
        }

        fn shutdown_inner(&mut self) {
            if let Some(hwnd_raw) = self.hwnd_raw.take() {
                let hwnd = HWND(hwnd_raw as *mut c_void);
                // SAFETY: 异步投递 `WM_APP_SHUTDOWN` 到隐藏窗口，退出消息循环并在窗口销毁前逆序注销全部句柄。
                let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_SHUTDOWN, WPARAM(0), LPARAM(0)) };
            }
            if let Some(t) = self.win_thread.take() {
                let _ = t.join();
            }
            if let Some(tid) = self.nlm_tid.take() {
                // SAFETY: 向 STA 线程投递 `WM_QUIT` 触发 `Unadvise` + `CoUninitialize`。
                let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
            if let Some(t) = self.nlm_thread.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for SensorHub {
        fn drop(&mut self) {
            self.shutdown_inner();
        }
    }

    fn run_window_thread(
        ctx: Arc<CallbackContext>,
        ready_tx: std_mpsc::SyncSender<Result<WindowThreadReady, String>>,
        clipboard_tx: Option<watch::Sender<u32>>,
    ) {
        let seq = CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
        let class_name = format!("WorkstationHubSensorWindow_{}_{}", std::process::id(), seq);
        let class_w = wide_null(OsStr::new(&class_name));
        let title_w = wide_null(OsStr::new("WorkstationHubSensor"));

        // SAFETY: 传 `None` 获取当前可执行模块句柄。
        let hmodule = match unsafe { GetModuleHandleW(None) } {
            Ok(h) => h,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("GetModuleHandleW: {e}")));
                return;
            }
        };
        let hinstance = HINSTANCE(hmodule.0);

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR::from_raw(class_w.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `wc` 指向本进程有效的 `wnd_proc` 与 NUL 结尾窗口类名，退出前 `UnregisterClassW`。
        let atom = unsafe { RegisterClassW(&wc) };
        if atom == 0 {
            let _ = ready_tx.send(Err("RegisterClassW returned 0".into()));
            return;
        }

        // 必须是普通顶层窗口（WS_OVERLAPPEDWINDOW，无 parent，绝不用 HWND_MESSAGE），且从不 ShowWindow。
        // SAFETY: 窗口类已注册，所有指针在调用期间有效。
        let hwnd = match unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR::from_raw(class_w.as_ptr()),
                PCWSTR::from_raw(title_w.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance),
                None,
            )
        } {
            Ok(h) => h,
            Err(e) => {
                // SAFETY: 注销刚注册的窗口类。
                let _ = unsafe {
                    UnregisterClassW(PCWSTR::from_raw(class_w.as_ptr()), Some(hinstance))
                };
                let _ = ready_tx.send(Err(format!("CreateWindowExW: {e}")));
                return;
            }
        };

        let mut win_state = Box::new(WindowState {
            ctx: ctx.clone(),
            clipboard_tx,
            seen_display_initial: false,
            seen_lid_initial: false,
        });
        // SAFETY: 将本线程栈上管理的 `Box<WindowState>` 指针绑定到 `hwnd`，销毁前清零。
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&mut *win_state as *mut WindowState) as isize,
            );
        }

        // SAFETY: 查询窗口可见性，确认从未显示。
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let diagnostics = WindowDiagnostics {
            visible,
            overlapped: true,
            message_only: false,
        };

        // 注册全部 6 类系统通知，并保存句柄以便严格逆序注销。
        let mut wts_registered = false;
        let mut display_notify: Option<HPOWERNOTIFY> = None;
        let mut lid_notify: Option<HPOWERNOTIFY> = None;
        let mut win_suspend_notify: Option<HPOWERNOTIFY> = None;
        let mut cb_suspend_notify: Option<HPOWERNOTIFY> = None;
        let mut cb_subscribe_params: Option<Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>> = None;
        let mut cm_handles: Vec<(HCMNOTIFICATION, Box<CmCallbackContext>)> = Vec::new();
        let mut ip_handle: Option<HANDLE> = None;
        let mut addr_handle: Option<HANDLE> = None;

        let reg_result: Result<(), String> = (|| {
            // 1. WTS 会话锁屏 / 解锁
            // SAFETY: `hwnd` 为当前线程有效的顶层窗口句柄。
            unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }
                .map_err(|e| format!("WTSRegisterSessionNotification: {e}"))?;
            wts_registered = true;

            // 2. 电源设置：显示器状态 & 合盖状态（首次回调由 wnd_proc 标为 initial=true）
            // SAFETY: `hwnd` 为有效顶层窗口，返回句柄在退出前注销。
            let h_disp = unsafe {
                RegisterPowerSettingNotification(
                    HANDLE(hwnd.0),
                    &GUID_CONSOLE_DISPLAY_STATE,
                    DEVICE_NOTIFY_WINDOW_HANDLE_FLAG,
                )
            }
            .map_err(|e| format!("RegisterPowerSettingNotification(display): {e}"))?;
            display_notify = Some(h_disp);

            // SAFETY: 同上，注册合盖状态通知。
            let h_lid = unsafe {
                RegisterPowerSettingNotification(
                    HANDLE(hwnd.0),
                    &GUID_LIDSWITCH_STATE_CHANGE,
                    DEVICE_NOTIFY_WINDOW_HANDLE_FLAG,
                )
            }
            .map_err(|e| format!("RegisterPowerSettingNotification(lid): {e}"))?;
            lid_notify = Some(h_lid);

            // 3. 窗口路径现代待机挂起 / 恢复
            // SAFETY: `hwnd` 为有效窗口句柄，返回句柄在退出前注销。
            let h_ws = unsafe {
                RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE_FLAG)
            }
            .map_err(|e| format!("RegisterSuspendResumeNotification: {e}"))?;
            win_suspend_notify = Some(h_ws);

            // 4. 回调路径现代待机挂起 / 恢复：Recipient 必须指向生命周期覆盖注册期的 DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS
            let params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(power_suspend_callback),
                Context: Arc::as_ptr(&ctx) as *mut c_void,
            });
            let params_ptr =
                (&*params as *const DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS).cast::<c_void>();
            cb_subscribe_params = Some(params);
            let mut h_cb_raw: *mut c_void = ptr::null_mut();
            // SAFETY: `params_ptr` 指向堆上 `cb_subscribe_params`，直到 `PowerUnregisterSuspendResumeNotification` 后才释放。
            let rc = unsafe {
                PowerRegisterSuspendResumeNotification(
                    DEVICE_NOTIFY_CALLBACK_FLAG,
                    HANDLE(params_ptr.cast_mut()),
                    &mut h_cb_raw,
                )
            };
            if rc.0 != 0 {
                return Err(format!(
                    "PowerRegisterSuspendResumeNotification failed: {}",
                    rc.0
                ));
            }
            cb_suspend_notify = Some(HPOWERNOTIFY(h_cb_raw as isize));

            // 5. CM 设备接口通知：MONITOR / USB_HUB / USB_DEVICE
            for (guid, class) in [
                (GUID_DEVINTERFACE_MONITOR, DeviceInterfaceClass::Monitor),
                (GUID_DEVINTERFACE_USB_HUB, DeviceInterfaceClass::UsbHub),
                (
                    GUID_DEVINTERFACE_USB_DEVICE,
                    DeviceInterfaceClass::UsbDevice,
                ),
            ] {
                let entry = register_cm(guid, class, ctx.clone()).map_err(|e| e.to_string())?;
                cm_handles.push(entry);
            }

            // 6. IP Helper 网卡与单播地址变更通知（InitialNotification = true）
            let mut h_ip = HANDLE::default();
            // SAFETY: `Arc::as_ptr(&ctx)` 在 `CancelMibChangeNotify2` 返回后仍由 `ctx` 持有。
            let err_ip = unsafe {
                NotifyIpInterfaceChange(
                    AF_UNSPEC,
                    Some(ip_interface_callback),
                    Some(Arc::as_ptr(&ctx).cast()),
                    true,
                    &mut h_ip,
                )
            };
            if err_ip.0 != 0 {
                return Err(format!("NotifyIpInterfaceChange failed: {}", err_ip.0));
            }
            ip_handle = Some(h_ip);

            let mut h_addr = HANDLE::default();
            // SAFETY: 同上，注册单播 IP 地址变更通知。
            let err_addr = unsafe {
                NotifyUnicastIpAddressChange(
                    AF_UNSPEC,
                    Some(unicast_addr_callback),
                    Some(Arc::as_ptr(&ctx).cast()),
                    true,
                    &mut h_addr,
                )
            };
            if err_addr.0 != 0 {
                return Err(format!(
                    "NotifyUnicastIpAddressChange failed: {}",
                    err_addr.0
                ));
            }
            addr_handle = Some(h_addr);
            Ok(())
        })();

        // 剪贴板监听在全部感知注册成功后、ready 前注册一次；失败仅降级（port=None），不影响 R3。
        let mut clipboard_registered = false;
        if reg_result.is_ok() && win_state.clipboard_tx.is_some() {
            clipboard_registered = crate::win32::clipboard::imp::add_listener(hwnd.0 as isize);
        }

        if let Err(err) = reg_result {
            teardown_all(
                hwnd,
                clipboard_registered,
                wts_registered,
                display_notify,
                lid_notify,
                win_suspend_notify,
                cb_suspend_notify,
                cb_subscribe_params,
                cm_handles,
                ip_handle,
                addr_handle,
                &class_w,
                hinstance,
                true,
            );
            let _ = ready_tx.send(Err(err));
            return;
        }

        let _ = ready_tx.send(Ok(WindowThreadReady {
            hwnd_raw: hwnd.0 as isize,
            diagnostics,
            clipboard_registered,
        }));

        let mut msg = MSG::default();
        // SAFETY: 本线程标准 Win32 消息循环，收到 `WM_QUIT`（来自 `WM_DESTROY`）后退出。
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            // SAFETY: 派发消息至 `wnd_proc`。
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // 在 hwnd 仍然有效时逆序注销 WTS / Power / CM / IP Helper 通知，最后销毁窗口与注销窗口类。
        teardown_all(
            hwnd,
            clipboard_registered,
            wts_registered,
            display_notify,
            lid_notify,
            win_suspend_notify,
            cb_suspend_notify,
            cb_subscribe_params,
            cm_handles,
            ip_handle,
            addr_handle,
            &class_w,
            hinstance,
            true,
        );
        drop(win_state);
    }

    #[allow(clippy::too_many_arguments)]
    fn teardown_all(
        hwnd: HWND,
        clipboard_registered: bool,
        wts_registered: bool,
        display_notify: Option<HPOWERNOTIFY>,
        lid_notify: Option<HPOWERNOTIFY>,
        win_suspend_notify: Option<HPOWERNOTIFY>,
        cb_suspend_notify: Option<HPOWERNOTIFY>,
        cb_subscribe_params: Option<Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>>,
        cm_handles: Vec<(HCMNOTIFICATION, Box<CmCallbackContext>)>,
        ip_handle: Option<HANDLE>,
        addr_handle: Option<HANDLE>,
        class_w: &[u16],
        hinstance: HINSTANCE,
        destroy_hwnd: bool,
    ) {
        if let Some(h) = addr_handle {
            // SAFETY: `h` 来自 `NotifyUnicastIpAddressChange`，先注销确保不再触发回调。
            let _ = unsafe { CancelMibChangeNotify2(h) };
        }
        if let Some(h) = ip_handle {
            // SAFETY: `h` 来自 `NotifyIpInterfaceChange`。
            let _ = unsafe { CancelMibChangeNotify2(h) };
        }
        for (h, _cm_ctx) in cm_handles {
            // SAFETY: 先注销 CM 通知，再在此作用域末尾释放 `_cm_ctx`。
            let _ = unsafe { CM_Unregister_Notification(h) };
        }
        if let Some(h) = cb_suspend_notify {
            // SAFETY: 先注销电源回调，再在下一行释放 `cb_subscribe_params`。
            let _ = unsafe { PowerUnregisterSuspendResumeNotification(h) };
        }
        drop(cb_subscribe_params);
        if let Some(h) = win_suspend_notify {
            // SAFETY: 注销窗口级挂起恢复通知。
            let _ = unsafe { UnregisterSuspendResumeNotification(h) };
        }
        if let Some(h) = lid_notify {
            // SAFETY: 注销合盖电源设置通知。
            let _ = unsafe { UnregisterPowerSettingNotification(h) };
        }
        if let Some(h) = display_notify {
            // SAFETY: 注销显示器电源设置通知。
            let _ = unsafe { UnregisterPowerSettingNotification(h) };
        }
        if wts_registered {
            // SAFETY: 注销 WTS 会话通知（窗口若已销毁则返回错误并安全忽略）。
            let _ = unsafe { WTSUnRegisterSessionNotification(hwnd) };
        }
        if clipboard_registered {
            // 仅在窗口仍有效且曾注册成功时移除监听（正常与错误路径一致，先于 DestroyWindow）。
            crate::win32::clipboard::imp::remove_listener(hwnd.0 as isize);
        }
        if destroy_hwnd {
            // SAFETY: 清空 `GWLP_USERDATA` 并销毁窗口。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
        // SAFETY: 注销本线程注册的窗口类，避免同进程重复创建冲突。
        let _ = unsafe { UnregisterClassW(PCWSTR::from_raw(class_w.as_ptr()), Some(hinstance)) };
    }
}

#[cfg(windows)]
pub use imp::SensorHub;

/// 非 Windows 平台占位实现。
/// 查询本机硬件是否具备合盖开关（Win32 `GetPwrCapabilities().LidPresent`）。
///
/// 笔记本（如 ROG）返回 `true`，无盖台式机与 GitHub Actions `windows-2025` VM 返回 `false`。
pub fn system_has_lid_switch() -> bool {
    #[cfg(windows)]
    {
        imp::system_has_lid_switch()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(not(windows))]
pub struct SensorHub;

#[cfg(not(windows))]
impl SensorHub {
    /// 非 Windows 平台返回 `UnsupportedPlatform`。
    pub fn start(
        _config: SensorConfig,
    ) -> Result<(Self, mpsc::Receiver<SensorEvent>), SensorError> {
        Err(SensorError::UnsupportedPlatform)
    }

    /// 占位关闭。
    pub fn shutdown(self) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rog_live_sensors_smoke_initial_callbacks_and_clean_shutdown() {
        let (hub, mut rx) = SensorHub::start(SensorConfig::default()).expect("start SensorHub");
        let diag = hub.diagnostics();
        assert!(!diag.visible, "hidden window must not be visible");
        assert!(diag.overlapped, "hidden window must be WS_OVERLAPPEDWINDOW");
        assert!(!diag.message_only, "hidden window must NOT be HWND_MESSAGE");

        let mut events = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(rem, rx.recv()).await {
                Ok(Some(ev)) => events.push(ev),
                Ok(None) => break,
                Err(_) => break,
            }
        }

        let lid_present = system_has_lid_switch();
        println!(
            "ROG sensors smoke events ({}, lid_present={lid_present}): {events:?}",
            events.len()
        );
        // 注册即回调的显示器与合盖初始事件必须标为 initial = true。
        let saw_display_init = events
            .iter()
            .any(|e| matches!(e, SensorEvent::DisplayState { initial: true, .. }));
        let saw_lid_init = events
            .iter()
            .any(|e| matches!(e, SensorEvent::LidState { initial: true, .. }));
        let saw_non_init_power = events.iter().any(|e| {
            matches!(
                e,
                SensorEvent::DisplayState { initial: false, .. }
                    | SensorEvent::LidState { initial: false, .. }
            )
        });
        let saw_ip_init = events.iter().any(|e| {
            matches!(
                e,
                SensorEvent::NetworkChanged {
                    source: NetworkNotifySource::IpInterface,
                    luid: None,
                    initial: true,
                }
            )
        });
        let saw_addr_init = events.iter().any(|e| {
            matches!(
                e,
                SensorEvent::NetworkChanged {
                    source: NetworkNotifySource::UnicastAddress,
                    luid: None,
                    initial: true,
                }
            )
        });

        assert!(saw_display_init, "expected initial DisplayState callback");
        if lid_present {
            assert!(
                saw_lid_init,
                "LidPresent=true: expected initial LidState callback"
            );
        }
        assert!(
            !saw_non_init_power,
            "idle smoke must not fire non-initial power policy events: {events:?}"
        );
        assert!(
            saw_ip_init,
            "expected initial IpInterface callback (row=null)"
        );
        assert!(
            saw_addr_init,
            "expected initial UnicastAddress callback (row=null)"
        );

        // 正常注销并 join 全部线程，不得挂起。
        let shut = tokio::task::spawn_blocking(move || hub.shutdown());
        tokio::time::timeout(Duration::from_secs(3), shut)
            .await
            .expect("SensorHub::shutdown timed out")
            .expect("shutdown task panicked");
    }
}
