//! Windows 本地显示器枚举、注册表只读 EDID 散列与 `dxva2.dll` DDC/CI（E13）。

use thiserror::Error;
use ws_proto::local::LocalVcpReadback;

/// E13 实测：非当前视频源调 `GetVCPFeatureAndVCPReply` 时的 Win32 错误码。
pub const ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND: u32 = 0xC026_2589;

/// Windows 本机枚举到的显示器条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win32Display {
    /// GDI 显示器设备名（如 `\\.\DISPLAY6`）。
    pub device_name: String,
    /// PnP 设备接口路径或设备 ID。
    pub device_id: String,
    /// 跨端 EDID 散列（由 `ws_proto::edid::edid_hash` 计算）。
    pub edid_hash: Option<String>,
    /// 显示器友好描述（来自物理显示器或 GDI）。
    pub friendly_name: Option<String>,
    /// 是否具备物理显示器 DDC 句柄。
    pub ddc_capable: bool,
    /// Windows `0x60` 读回可靠性标注（E13：恒为 `active_only`）。
    pub vcp_readback: LocalVcpReadback,
}

/// Windows DDC 操作错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum Win32DdcError {
    /// 未找到匹配该 `edid_hash` 的显示器。
    #[error("display not found for edid_hash")]
    NotFound,
    /// 多台显示器匹配同一 `edid_hash`，拒绝猜测（02 § 3.2）。
    #[error("edid_hash matches multiple displays")]
    Ambiguous,
    /// 非当前视频源（`0xC0262589`: `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND`）。
    #[error("display is not on this active input source (0xC0262589)")]
    NotActiveSource,
    /// 显示器不支持 DDC/CI。
    #[error("display is not DDC capable: {0}")]
    NotCapable(String),
    /// 底层 Win32 / dxva2 错误。
    #[error("Win32 DDC error: {0}")]
    Os(String),
    /// 非 Windows 平台不可用。
    #[error("Win32 DDC is only available on Windows")]
    UnsupportedPlatform,
}

/// 将 `dxva2` 的 `GetLastError` 映射为语义错误。
pub fn classify_ddc_last_error(code: u32, op: &str) -> Win32DdcError {
    if code == ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND {
        Win32DdcError::NotActiveSource
    } else {
        Win32DdcError::Os(format!("{op} failed with Win32 error 0x{code:08X}"))
    }
}

/// 从 `EnumDisplayDevicesW(..., EDD_GET_DEVICE_INTERFACE_NAME)` 的 `DeviceID`
///（形如 `\\?\DISPLAY#XMI27A1#5&e66c370&0&UID4352#{e6f07b5f-...}`）解析 `(hardware_id, instance_id)`。
pub fn parse_display_interface_id(device_id: &str) -> Option<(&str, &str)> {
    let mut parts = device_id.split('#');
    let head = parts.next()?;
    if !head.to_ascii_uppercase().ends_with("DISPLAY") {
        return None;
    }
    let hw_id = parts.next()?;
    let instance_id = parts.next()?;
    if hw_id.is_empty() || instance_id.is_empty() {
        return None;
    }
    Some((hw_id, instance_id))
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
        SetVCPFeature,
    };
    use windows::Win32::Foundation::{GetLastError, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
        MONITORINFOEXW,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_BINARY, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows::core::{BOOL, PCWSTR};

    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 0x0000_0001;

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn utf16_z_to_string(slice: &[u16]) -> String {
        let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        String::from_utf16_lossy(&slice[..len])
    }

    struct PhysicalMonitorsGuard(Vec<PHYSICAL_MONITOR>);

    impl PhysicalMonitorsGuard {
        fn open(hmonitor: HMONITOR) -> Result<Self, Win32DdcError> {
            let mut count = 0u32;
            // SAFETY: `hmonitor` 来自同一线程刚枚举的有效 `HMONITOR`。
            unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count) }.map_err(
                |e| {
                    Win32DdcError::NotCapable(format!(
                        "GetNumberOfPhysicalMonitorsFromHMONITOR: {e}"
                    ))
                },
            )?;
            if count == 0 {
                return Err(Win32DdcError::NotCapable("0 physical monitors".into()));
            }
            let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
            // SAFETY: `monitors` 长度等于 `count`，返回句柄由 `Drop` 调用 `DestroyPhysicalMonitors` 释放。
            unsafe { GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut monitors) }.map_err(|e| {
                Win32DdcError::NotCapable(format!("GetPhysicalMonitorsFromHMONITOR: {e}"))
            })?;
            Ok(Self(monitors))
        }

        fn monitors(&self) -> &[PHYSICAL_MONITOR] {
            &self.0
        }
    }

    impl Drop for PhysicalMonitorsGuard {
        fn drop(&mut self) {
            if !self.0.is_empty() {
                // SAFETY: `self.0` 由 `GetPhysicalMonitorsFromHMONITOR` 填充，只销毁一次。
                let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
            }
        }
    }

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` 由 `RegOpenKeyExW` 打开，只关闭一次。
                let _ = unsafe { RegCloseKey(self.0) };
            }
        }
    }

    fn read_edid_from_registry(hw_id: &str, instance_id: &str) -> Option<Vec<u8>> {
        // 只读打开 HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY\<hw_id>\<instance_id>\Device Parameters
        let subkey = format!(
            r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{hw_id}\{instance_id}\Device Parameters"
        );
        let subkey_w = wide_null(OsStr::new(&subkey));
        let mut hkey = HKEY::default();
        // SAFETY: 以只读权限 `KEY_READ` 打开已存在注册表项，由 `RegKeyGuard` 关闭。
        let open_err = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR::from_raw(subkey_w.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if open_err.0 != 0 {
            return None;
        }
        let _guard = RegKeyGuard(hkey);

        let value_name = wide_null(OsStr::new("EDID"));
        let mut value_type = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: 首次查询传空缓冲获取 `EDID` 字节长度与类型。
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::from_raw(value_name.as_ptr()),
                None,
                Some(&mut value_type),
                None,
                Some(&mut size),
            )
        };
        if rc.0 != 0 || value_type != REG_BINARY || !(128..=65_536).contains(&size) {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` 长度等于 `size`，接收注册表 `REG_BINARY` 数据。
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::from_raw(value_name.as_ptr()),
                None,
                Some(&mut value_type),
                Some(buf.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if rc.0 != 0 || value_type != REG_BINARY {
            return None;
        }
        buf.truncate(size as usize);
        Some(buf)
    }

    unsafe extern "system" fn enum_monitors_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        // SAFETY: `lparam` 是 `enumerate_hmonitors` 在栈上传入的 `&mut Vec<HMONITOR>` 指针，
        // 且 `EnumDisplayMonitors` 在同线程同步回调。
        let list = unsafe { &mut *(lparam.0 as *mut Vec<HMONITOR>) };
        list.push(hmonitor);
        BOOL(1)
    }

    fn enumerate_hmonitors() -> Result<Vec<HMONITOR>, Win32DdcError> {
        let mut list: Vec<HMONITOR> = Vec::new();
        let ptr = (&mut list as *mut Vec<HMONITOR>) as isize;
        // SAFETY: `EnumDisplayMonitors` 同步执行回调，`list` 在调用期间有效。
        let ok = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitors_proc), LPARAM(ptr)) };
        if !ok.as_bool() {
            // SAFETY: 获取刚失败的 Win32 错误码。
            let code = unsafe { GetLastError().0 };
            return Err(classify_ddc_last_error(code, "EnumDisplayMonitors"));
        }
        Ok(list)
    }

    struct EnumeratedMonitor {
        hmonitor: HMONITOR,
        info: Win32Display,
    }

    fn enumerate_monitors() -> Result<Vec<EnumeratedMonitor>, Win32DdcError> {
        let hmonitors = enumerate_hmonitors()?;
        let mut out = Vec::new();
        for hmonitor in hmonitors {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize =
                u32::try_from(std::mem::size_of::<MONITORINFOEXW>()).expect("MONITORINFOEXW size");
            // SAFETY: `mi` 已设置 `cbSize`，`GetMonitorInfoW` 接受指向基结构体的指针。
            let ok = unsafe { GetMonitorInfoW(hmonitor, (&mut mi as *mut MONITORINFOEXW).cast()) };
            if !ok.as_bool() {
                continue;
            }
            let device_name = utf16_z_to_string(&mi.szDevice);
            let dev_w = wide_null(OsStr::new(&device_name));

            let mut dd = DISPLAY_DEVICEW {
                cb: u32::try_from(std::mem::size_of::<DISPLAY_DEVICEW>())
                    .expect("DISPLAY_DEVICEW size"),
                ..Default::default()
            };
            // SAFETY: `dev_w` 为合法 NUL 结尾 UTF-16 设备名，`dd.cb` 已设置。
            let has_iface = unsafe {
                EnumDisplayDevicesW(
                    PCWSTR::from_raw(dev_w.as_ptr()),
                    0,
                    &mut dd,
                    EDD_GET_DEVICE_INTERFACE_NAME,
                )
            }
            .as_bool();
            let device_id = if has_iface {
                utf16_z_to_string(&dd.DeviceID)
            } else {
                String::new()
            };
            let gdi_name = if has_iface {
                let s = utf16_z_to_string(&dd.DeviceString);
                (!s.is_empty()).then_some(s)
            } else {
                None
            };

            let edid_hash = parse_display_interface_id(&device_id)
                .and_then(|(hw, inst)| read_edid_from_registry(hw, inst))
                .and_then(|edid| ws_proto::edid::edid_hash(&edid));

            let (ddc_capable, phys_name) = match PhysicalMonitorsGuard::open(hmonitor) {
                Ok(guard) => {
                    let desc = guard
                        .monitors()
                        .first()
                        .map(|m| {
                            // PHYSICAL_MONITOR 为 packed 结构，先按值拷贝到局部数组避免未对齐引用。
                            let raw = m.szPhysicalMonitorDescription;
                            utf16_z_to_string(&raw)
                        })
                        .filter(|s| !s.is_empty());
                    (true, desc)
                }
                Err(_) => (false, None),
            };

            out.push(EnumeratedMonitor {
                hmonitor,
                info: Win32Display {
                    device_name,
                    device_id,
                    edid_hash,
                    friendly_name: phys_name.or(gdi_name),
                    ddc_capable,
                    vcp_readback: LocalVcpReadback::ActiveOnly,
                },
            });
        }
        Ok(out)
    }

    pub fn list_displays() -> Result<Vec<Win32Display>, Win32DdcError> {
        Ok(enumerate_monitors()?.into_iter().map(|m| m.info).collect())
    }

    fn find_unique_monitor(edid_hash: &str) -> Result<HMONITOR, Win32DdcError> {
        let mut matched: Vec<HMONITOR> = enumerate_monitors()?
            .into_iter()
            .filter(|m| m.info.edid_hash.as_deref() == Some(edid_hash))
            .map(|m| m.hmonitor)
            .collect();
        match matched.len() {
            0 => Err(Win32DdcError::NotFound),
            1 => Ok(matched.remove(0)),
            _ => Err(Win32DdcError::Ambiguous),
        }
    }

    pub fn read_vcp(edid_hash: &str, code: u8) -> Result<(u16, u16), Win32DdcError> {
        let hmonitor = find_unique_monitor(edid_hash)?;
        let guard = PhysicalMonitorsGuard::open(hmonitor)?;
        let hphys = guard.monitors()[0].hPhysicalMonitor;
        let mut current = 0u32;
        let mut maximum = 0u32;
        // SAFETY: `hphys` 由 `PhysicalMonitorsGuard` 保持有效，`current` 与 `maximum` 为合法可写变量。
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(hphys, code, None, &mut current, Some(&mut maximum))
        };
        if ok == 0 {
            // SAFETY: 读取刚失败的 Win32 错误码。
            let err_code = unsafe { GetLastError().0 };
            return Err(classify_ddc_last_error(
                err_code,
                "GetVCPFeatureAndVCPReply",
            ));
        }
        Ok((current as u16, maximum as u16))
    }

    pub fn write_vcp(edid_hash: &str, code: u8, value: u16) -> Result<(), Win32DdcError> {
        let hmonitor = find_unique_monitor(edid_hash)?;
        let guard = PhysicalMonitorsGuard::open(hmonitor)?;
        let hphys = guard.monitors()[0].hPhysicalMonitor;
        // SAFETY: `hphys` 由 `PhysicalMonitorsGuard` 保持有效。
        let ok = unsafe { SetVCPFeature(hphys, code, u32::from(value)) };
        if ok == 0 {
            // SAFETY: 读取刚失败的 Win32 错误码。
            let err_code = unsafe { GetLastError().0 };
            return Err(classify_ddc_last_error(err_code, "SetVCPFeature"));
        }
        Ok(())
    }
}

/// 枚举本机活动显示器及其只读注册表 EDID 计算出的 `edid_hash`。
pub fn list_displays() -> Result<Vec<Win32Display>, Win32DdcError> {
    #[cfg(windows)]
    {
        imp::list_displays()
    }
    #[cfg(not(windows))]
    {
        Err(Win32DdcError::UnsupportedPlatform)
    }
}

/// 读取指定 `edid_hash` 显示器的 VCP 当前值与最大值。
pub fn read_vcp(edid_hash: &str, code: u8) -> Result<(u16, u16), Win32DdcError> {
    #[cfg(windows)]
    {
        imp::read_vcp(edid_hash, code)
    }
    #[cfg(not(windows))]
    {
        let _ = (edid_hash, code);
        Err(Win32DdcError::UnsupportedPlatform)
    }
}

/// 写入指定 `edid_hash` 显示器的 VCP 值（注意 E13：返回成功不代表生效，需由读回确认）。
pub fn write_vcp(edid_hash: &str, code: u8, value: u16) -> Result<(), Win32DdcError> {
    #[cfg(windows)]
    {
        imp::write_vcp(edid_hash, code, value)
    }
    #[cfg(not(windows))]
    {
        let _ = (edid_hash, code, value);
        Err(Win32DdcError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_interface_id_and_classify_0xc0262589() {
        let parsed = parse_display_interface_id(
            r"\\?\DISPLAY#XMI27A1#5&e66c370&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        );
        assert_eq!(parsed, Some(("XMI27A1", "5&e66c370&0&UID4352")));
        assert_eq!(parse_display_interface_id("not-a-display"), None);
        assert_eq!(
            classify_ddc_last_error(ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND, "get"),
            Win32DdcError::NotActiveSource
        );
    }

    #[cfg(windows)]
    #[test]
    fn rog_live_read_only_xmi27a1_edid_hash_and_vcp_0x60() {
        let displays = list_displays().expect("enumerate Windows displays");
        println!("ROG live displays ({}): {displays:?}", displays.len());
        assert!(!displays.is_empty(), "expected at least one display");
        for d in &displays {
            assert_eq!(d.vcp_readback, LocalVcpReadback::ActiveOnly);
        }
        // ROG 接有 XMI27A1 时，核对 edid_hash 与 Mac HDMI 完全一致且只读 0x60（绝不切输入）。
        if let Some(xmi) = displays
            .iter()
            .find(|d| d.device_id.to_ascii_uppercase().contains("XMI27A1"))
        {
            assert_eq!(
                xmi.edid_hash.as_deref(),
                Some("xmi27a1-66a124b6238499cd"),
                "ROG XMI27A1 edid_hash must match Mac HDMI"
            );
            let res = read_vcp("xmi27a1-66a124b6238499cd", 0x60);
            println!("ROG XMI27A1 read_vcp(0x60) => {res:?}");
            match res {
                Ok((val, max)) => {
                    assert!(
                        val > 0 && max >= val,
                        "unexpected VCP values ({val}, {max})"
                    );
                }
                Err(Win32DdcError::NotActiveSource) => {
                    // 显示器当前输入切在另一台主机时按 E13 属于合法 active_only 结果。
                }
                Err(other) => panic!("unexpected DDC read error on XMI27A1: {other:?}"),
            }
        }
    }
}
