//! Linux DDC/CI backend: DRM connector enumeration plus runtime-loaded libddcutil.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::display::{DdcBackend, DdcError, DisplayInfo, VcpValue, edid_hash};

const DDCRC_OK: c_int = 0;
/// `ddcutil_status_codes.h`: `-(3000 + 5)` DDC reply says unsupported.
const DDCRC_REPORTED_UNSUPPORTED: c_int = -3005;
/// `ddcutil_status_codes.h`: `-(3000 + 12)` feature determined to be unsupported.
const DDCRC_DETERMINED_UNSUPPORTED: c_int = -3012;
const DDCA_SYSLOG_NEVER: c_int = 0;
const DDCA_INIT_OPTIONS_DISABLE_CONFIG_FILE: c_int = 1;
const DDCA_IO_I2C: c_int = 0;
const DISPLAY_INFO_LIST_INFO_OFFSET: usize = 8;

#[repr(C)]
#[derive(Clone, Copy)]
struct DdcaIoPath {
    io_mode: c_int,
    i2c_busno: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DdcaMccsVersionSpec {
    major: u8,
    minor: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DdcaDisplayInfo {
    marker: [c_char; 4],
    dispno: c_int,
    path: DdcaIoPath,
    usb_bus: c_int,
    usb_device: c_int,
    mfg_id: [c_char; 4],
    model_name: [c_char; 14],
    sn: [c_char; 14],
    product_code: u16,
    edid_bytes: [u8; 128],
    vcp_version: DdcaMccsVersionSpec,
    dref: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DdcaNonTableVcpValue {
    mh: u8,
    ml: u8,
    sh: u8,
    sl: u8,
}

#[cfg(target_pointer_width = "64")]
mod layout_asserts {
    use super::*;

    const _: () = assert!(size_of::<DdcaIoPath>() == 8);
    const _: () = assert!(size_of::<DdcaDisplayInfo>() == 200);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, dispno) == 4);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, path) == 8);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, usb_bus) == 16);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, usb_device) == 20);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, mfg_id) == 24);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, model_name) == 28);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, sn) == 42);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, product_code) == 56);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, edid_bytes) == 58);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, vcp_version) == 186);
    const _: () = assert!(offset_of!(DdcaDisplayInfo, dref) == 192);
    const _: () = assert!(size_of::<DdcaNonTableVcpValue>() == 4);
}

type Init2 = unsafe extern "C" fn(*const c_char, c_int, c_int, *mut *mut *mut c_char) -> c_int;
type GetDisplayInfoList2 = unsafe extern "C" fn(bool, *mut *mut c_void) -> c_int;
type FreeDisplayInfoList = unsafe extern "C" fn(*mut c_void);
type OpenDisplay2 = unsafe extern "C" fn(*mut c_void, bool, *mut *mut c_void) -> c_int;
type CloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
type GetNonTableVcpValue =
    unsafe extern "C" fn(*mut c_void, u8, *mut DdcaNonTableVcpValue) -> c_int;
type SetNonTableVcpValue2 = unsafe extern "C" fn(*mut c_void, u8, u8, u8) -> c_int;
type RcName = unsafe extern "C" fn(c_int) -> *const c_char;
type VersionString = unsafe extern "C" fn() -> *const c_char;
type RedetectDisplays = unsafe extern "C" fn() -> c_int;

struct DdcutilApi {
    init2: Init2,
    get_display_info_list2: GetDisplayInfoList2,
    free_display_info_list: FreeDisplayInfoList,
    open_display2: OpenDisplay2,
    close_display: CloseDisplay,
    get_non_table_vcp_value: GetNonTableVcpValue,
    set_non_table_vcp_value2: SetNonTableVcpValue2,
    rc_name: RcName,
    version_string: VersionString,
    redetect_displays: RedetectDisplays,
}

static API: OnceLock<Result<&'static DdcutilApi, String>> = OnceLock::new();
static LIB_CALLS: Mutex<()> = Mutex::new(());
/// 上一次 display detection 时的外接连接器签名；只在持有 LIB_CALLS 时访问。
static LAST_DETECTION_SIGNATURE: Mutex<Option<ConnectorSignature>> = Mutex::new(None);

/// 已连接外接连接器签名：排序后的 platform_id + edid_hash。
type ConnectorSignature = Vec<(String, Option<String>)>;

/// 只有在已经做过至少一次 detection（last 为 Some）且连接器集合变化时才 redetect。
fn detection_needs_redetect(
    last: Option<&ConnectorSignature>,
    current: &ConnectorSignature,
) -> bool {
    last.is_some_and(|last| last != current)
}

unsafe fn load_symbol<T>(handle: *mut c_void, name: &'static CStr) -> Result<T, String>
where
    T: Copy,
{
    // SAFETY: handle 来自成功的 dlopen；name 是静态 NUL 结尾符号名。
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if ptr.is_null() {
        return Err(format!(
            "missing libddcutil symbol {}",
            name.to_string_lossy()
        ));
    }
    // SAFETY: dlsym 返回对象/函数符号地址；调用方只以 libddcutil 公开 ABI 的确切函数指针类型实例化 T。
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

macro_rules! ddca_symbol {
    ($handle:expr, $name:literal, $ty:ty) => {{
        // SAFETY: handle 来自有效 dlopen；调用点把符号转录为 libddcutil 5 公开 ABI 的确切类型。
        unsafe { load_symbol::<$ty>($handle, $name) }
    }};
}

fn load_api_inner() -> Result<&'static DdcutilApi, String> {
    let mut errors = Vec::new();
    // 只加载 ABI 5：结构体布局按 libddcutil 5 断言，unversioned soname 可能是别的大版本。
    for library in ["libddcutil.so.5\0"] {
        // SAFETY: library 是 NUL 结尾字符串；dlopen 不改变传入内存。
        let handle =
            unsafe { libc::dlopen(library.as_ptr().cast(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            // SAFETY: dlerror 返回线程局部静态字符串或 NULL，仅在本次调用期间读取并立即拷贝。
            let err = unsafe {
                let p = libc::dlerror();
                if p.is_null() {
                    "unknown dlopen error".to_owned()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            errors.push(err);
            continue;
        }
        let loaded = (|| {
            Ok::<_, String>(DdcutilApi {
                init2: ddca_symbol!(handle, c"ddca_init2", Init2)?,
                get_display_info_list2: ddca_symbol!(
                    handle,
                    c"ddca_get_display_info_list2",
                    GetDisplayInfoList2
                )?,
                free_display_info_list: ddca_symbol!(
                    handle,
                    c"ddca_free_display_info_list",
                    FreeDisplayInfoList
                )?,
                open_display2: ddca_symbol!(handle, c"ddca_open_display2", OpenDisplay2)?,
                close_display: ddca_symbol!(handle, c"ddca_close_display", CloseDisplay)?,
                get_non_table_vcp_value: ddca_symbol!(
                    handle,
                    c"ddca_get_non_table_vcp_value",
                    GetNonTableVcpValue
                )?,
                set_non_table_vcp_value2: ddca_symbol!(
                    handle,
                    c"ddca_set_non_table_vcp_value2",
                    SetNonTableVcpValue2
                )?,
                rc_name: ddca_symbol!(handle, c"ddca_rc_name", RcName)?,
                version_string: ddca_symbol!(
                    handle,
                    c"ddca_ddcutil_version_string",
                    VersionString
                )?,
                redetect_displays: ddca_symbol!(
                    handle,
                    c"ddca_redetect_displays",
                    RedetectDisplays
                )?,
            })
        })();
        match loaded {
            Ok(api) => {
                // SAFETY: 函数指针来自已解析的 libddcutil 5 ABI；所有输出指针形状与 C API 相同。
                let rc = unsafe {
                    (api.init2)(
                        std::ptr::null(),
                        DDCA_SYSLOG_NEVER,
                        DDCA_INIT_OPTIONS_DISABLE_CONFIG_FILE,
                        std::ptr::null_mut(),
                    )
                };
                if rc != DDCRC_OK {
                    // SAFETY: handle 有效；初始化失败时不保留库引用。
                    unsafe { libc::dlclose(handle) };
                    return Err(format!("ddca_init2 failed: {rc}"));
                }
                // 故意不 dlclose：API 生命周期是进程级 OnceLock。
                return Ok(Box::leak(Box::new(api)));
            }
            Err(e) => {
                // SAFETY: handle 有效；符号装载失败时不保留库引用。
                unsafe { libc::dlclose(handle) };
                return Err(e);
            }
        }
    }
    Err(format!("libddcutil not available: {}", errors.join("; ")))
}

fn api() -> Result<&'static DdcutilApi, DdcError> {
    API.get_or_init(load_api_inner)
        .as_ref()
        .map_err(|e| DdcError::Unavailable(e.clone()))
        .copied()
}

fn rc_name(api: &DdcutilApi, rc: c_int) -> String {
    // SAFETY: ddca_rc_name 返回静态 NUL 结尾字符串或 NULL；这里立即拷贝，不释放。
    unsafe {
        let ptr = (api.rc_name)(rc);
        if ptr.is_null() {
            format!("status {rc}")
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

fn map_status_error(
    operation: &str,
    rc: c_int,
    rc_label: impl FnOnce(c_int) -> String,
) -> DdcError {
    match rc {
        DDCRC_REPORTED_UNSUPPORTED | DDCRC_DETERMINED_UNSUPPORTED => DdcError::UnsupportedVcp,
        _ => DdcError::Io(format!("{operation}: {}", rc_label(rc))),
    }
}

fn status_error(api: &DdcutilApi, operation: &str, rc: c_int) -> DdcError {
    map_status_error(operation, rc, |code| rc_name(api, code))
}

unsafe fn copy_display_info_list(list: *const c_void) -> Vec<DdcaDisplayInfo> {
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: libddcutil ABI 规定 list 首字段是 i32 ct，info flexible array 从 offset 8 开始。
    let ct = unsafe { *(list as *const c_int) };
    if !(0..64).contains(&ct) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(ct as usize);
    for index in 0..ct as usize {
        // SAFETY: ct 来自库返回的列表；offset/size 用编译期断言固定在 libddcutil 5 x86_64 ABI。
        let ptr = unsafe {
            (list as *const u8)
                .add(DISPLAY_INFO_LIST_INFO_OFFSET + index * size_of::<DdcaDisplayInfo>())
                .cast::<DdcaDisplayInfo>()
        };
        // SAFETY: ptr 指向库分配的有效 DDCA_Display_Info；按值复制后原列表可立即释放。
        out.push(unsafe { ptr.read() });
    }
    out
}

fn lib_display_entries_locked(api: &DdcutilApi) -> Result<Vec<DdcaDisplayInfo>, DdcError> {
    let mut list = std::ptr::null_mut();
    // SAFETY: out 指针有效；libddcutil 在成功时分配列表并由 free_display_info_list 释放。
    let rc = unsafe { (api.get_display_info_list2)(false, &mut list) };
    if rc != DDCRC_OK {
        return Err(status_error(api, "ddca_get_display_info_list2", rc));
    }
    // SAFETY: list 是 libddcutil 刚返回的有效列表。
    let entries = unsafe { copy_display_info_list(list) };
    // SAFETY: list 只释放一次；条目已按值复制。
    unsafe { (api.free_display_info_list)(list) };
    Ok(entries)
}

#[derive(Debug, Clone)]
struct ConnectorRecord {
    platform_id: String,
    connector: String,
    edid: Option<Vec<u8>>,
    edid_hash: Option<String>,
    name: Option<String>,
    i2c_bus: Option<i32>,
    i2c_access: Option<bool>,
}

fn external_connector_name(entry_name: &str) -> Option<&str> {
    let (_, connector) = entry_name.split_once('-')?;
    if connector.starts_with("eDP") || connector.starts_with("LVDS") || connector.starts_with("DSI")
    {
        None
    } else {
        Some(connector)
    }
}

fn edid_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    for block in edid[54..126].as_chunks::<18>().0 {
        if block[..5] == [0, 0, 0, 0xfc, 0] {
            let raw = &block[5..];
            let end = raw
                .iter()
                .position(|b| *b == 0 || *b == b'\n')
                .unwrap_or(raw.len());
            let name = String::from_utf8_lossy(&raw[..end]).trim().to_owned();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn i2c_bus_for_connector(path: &Path) -> Option<i32> {
    let link = path.join("ddc");
    let target = std::fs::read_link(&link).ok()?;
    let name = target.file_name()?.to_str()?;
    name.strip_prefix("i2c-")?.parse().ok()
}

fn node_accessible(bus: i32) -> bool {
    let node = CString::new(format!("/dev/i2c-{bus}")).expect("i2c path has no NUL");
    // SAFETY: node 是有效 NUL 结尾路径；access 不修改内存。
    unsafe { libc::access(node.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
}

fn scan_connectors() -> Result<Vec<ConnectorRecord>, DdcError> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir("/sys/class/drm")
        .map_err(|e| DdcError::Io(format!("read /sys/class/drm: {e}")))?;
    for entry in entries {
        let entry = entry.map_err(|e| DdcError::Io(format!("read drm entry: {e}")))?;
        let file_name = entry.file_name();
        let Some(platform_id) = file_name.to_str() else {
            continue;
        };
        let Some(connector) = external_connector_name(platform_id) else {
            continue;
        };
        let path = entry.path();
        if !std::fs::read_to_string(path.join("status"))
            .map(|s| s.trim() == "connected")
            .unwrap_or(false)
        {
            continue;
        }
        let edid = std::fs::read(path.join("edid")).ok();
        let hash = edid.as_deref().and_then(edid_hash);
        let name = edid.as_deref().and_then(edid_name);
        let i2c_bus = i2c_bus_for_connector(&path);
        let i2c_access = i2c_bus.map(node_accessible);
        out.push(ConnectorRecord {
            platform_id: platform_id.to_owned(),
            connector: connector.to_owned(),
            edid,
            edid_hash: hash,
            name,
            i2c_bus,
            i2c_access,
        });
    }
    out.sort_by(|a, b| a.platform_id.cmp(&b.platform_id));
    Ok(out)
}

struct LinuxDisplayMatch {
    info: DisplayInfo,
    dref: Option<*mut c_void>,
}

fn base_display_info(connector: &ConnectorRecord) -> DisplayInfo {
    DisplayInfo {
        platform_id: connector.platform_id.clone(),
        edid_hash: connector.edid_hash.clone(),
        uuid: None,
        name: connector.name.clone(),
        connector: Some(connector.connector.clone()),
        hpd: Some(true),
        is_main: None,
        is_virtual: false,
        ours: false,
        ddc_capable: false,
        ddc_note: None,
    }
}

fn connector_signature(connectors: &[ConnectorRecord]) -> ConnectorSignature {
    connectors
        .iter()
        .map(|c| (c.platform_id.clone(), c.edid_hash.clone()))
        .collect()
}

/// 在持有 LIB_CALLS 的前提下按签名决定是否 redetect，并记录本次 detection 签名。
fn detect_displays_locked(
    api: &DdcutilApi,
    connectors: &[ConnectorRecord],
) -> Result<(), DdcError> {
    let current = connector_signature(connectors);
    let mut last = LAST_DETECTION_SIGNATURE
        .lock()
        .expect("detection signature mutex poisoned");
    if detection_needs_redetect(last.as_ref(), &current) {
        // SAFETY: ddca_redetect_displays 无参数；调用已按 libddcutil 要求在进程内串行化。
        // redetect 会使既有 DDCA_Display_Ref 失效——调用方不得在锁外持有任何 dref。
        let rc = unsafe { (api.redetect_displays)() };
        if rc != DDCRC_OK {
            return Err(status_error(api, "ddca_redetect_displays", rc));
        }
    }
    *last = Some(current);
    Ok(())
}

/// 调用前必须持有 LIB_CALLS；返回的 dref 只在持锁期间有效。
fn enumerate_matches_locked() -> Result<Vec<LinuxDisplayMatch>, DdcError> {
    let connectors = scan_connectors()?;
    if connectors.is_empty() {
        return Ok(Vec::new());
    }
    let lib_result = api().and_then(|api| {
        detect_displays_locked(api, &connectors)?;
        lib_display_entries_locked(api).map(|entries| (api, entries))
    });
    let mut out = Vec::new();
    for connector in connectors {
        let mut info = base_display_info(&connector);
        let mut dref = None;
        match &lib_result {
            Err(e) => {
                info.ddc_note = Some(e.to_string());
            }
            Ok((_, entries)) => {
                let entry = entries
                    .iter()
                    .find(|entry| {
                        connector.edid.as_deref().is_some_and(|edid| {
                            edid.len() >= 128 && edid[..128] == entry.edid_bytes
                        })
                    })
                    .or_else(|| {
                        entries.iter().find(|entry| {
                            entry.path.io_mode == DDCA_IO_I2C
                                && Some(entry.path.i2c_busno) == connector.i2c_bus
                        })
                    });
                if let Some(entry) = entry {
                    info.ddc_capable = true;
                    dref = Some(entry.dref);
                } else {
                    let mut reasons = vec!["no matching libddcutil display".to_owned()];
                    if connector.i2c_access == Some(false)
                        && let Some(bus) = connector.i2c_bus
                    {
                        reasons.push(format!("no access to /dev/i2c-{bus}"));
                    }
                    info.ddc_note = Some(reasons.join("; "));
                }
            }
        }
        out.push(LinuxDisplayMatch { info, dref });
    }
    Ok(out)
}

fn enumerate_matches() -> Result<Vec<LinuxDisplayMatch>, DdcError> {
    let _guard = LIB_CALLS.lock().expect("libddcutil mutex poisoned");
    enumerate_matches_locked()
}

/// 调用前必须持有 LIB_CALLS；返回的 dref 只在持锁期间有效。
fn find_display_locked(edid_hash: &str) -> Result<LinuxDisplayMatch, DdcError> {
    let matches = enumerate_matches_locked()?
        .into_iter()
        .filter(|item| item.info.edid_hash.as_deref() == Some(edid_hash))
        .collect::<Vec<_>>();
    match matches.len() {
        0 => Err(DdcError::NotFound),
        1 => Ok(matches.into_iter().next().expect("len checked")),
        _ => Err(DdcError::Ambiguous),
    }
}

/// 调用前必须持有 LIB_CALLS：dref 在 redetect 后失效，锁必须覆盖 enumerate→open→op→close 全程。
fn with_open_display_locked<T>(
    dref: *mut c_void,
    f: impl FnOnce(&DdcutilApi, *mut c_void) -> Result<T, DdcError>,
) -> Result<T, DdcError> {
    let api = api()?;
    let mut handle = std::ptr::null_mut();
    // SAFETY: dref 来自当前进程同一 libddcutil 实例的有效 display info；handle 输出指针有效。
    let rc = unsafe { (api.open_display2)(dref, false, &mut handle) };
    if rc != DDCRC_OK {
        return Err(status_error(api, "ddca_open_display2", rc));
    }
    let result = f(api, handle);
    // SAFETY: handle 由 open_display2 返回且只关闭一次。
    let close_rc = unsafe { (api.close_display)(handle) };
    match result {
        Ok(value) if close_rc == DDCRC_OK => Ok(value),
        Ok(_) => Err(status_error(api, "ddca_close_display", close_rc)),
        Err(e) => Err(e),
    }
}

pub struct LibProbe {
    pub version: String,
    pub valid_displays: usize,
}

pub struct LinuxDdc;

impl LinuxDdc {
    pub fn new() -> Self {
        Self
    }

    pub fn library_probe_attempted() -> bool {
        API.get().is_some()
    }

    pub fn probe_library() -> Result<LibProbe, DdcError> {
        let api = api()?;
        let _guard = LIB_CALLS.lock().expect("libddcutil mutex poisoned");
        let entries = lib_display_entries_locked(api)?;
        // SAFETY: version_string 返回库内静态 NUL 结尾字符串；立即拷贝，不释放。
        let version = unsafe {
            let ptr = (api.version_string)();
            if ptr.is_null() {
                "unknown".to_owned()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        Ok(LibProbe {
            version,
            valid_displays: entries.len(),
        })
    }
}

impl Default for LinuxDdc {
    fn default() -> Self {
        Self::new()
    }
}

impl DdcBackend for LinuxDdc {
    fn list(&self) -> Result<Vec<DisplayInfo>, DdcError> {
        Ok(enumerate_matches()?
            .into_iter()
            .map(|item| item.info)
            .collect())
    }

    fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<VcpValue, DdcError> {
        let _guard = LIB_CALLS.lock().expect("libddcutil mutex poisoned");
        let display = find_display_locked(edid_hash)?;
        if !display.info.ddc_capable {
            return Err(DdcError::NotCapable(
                display
                    .info
                    .ddc_note
                    .unwrap_or_else(|| "not DDC capable".to_owned()),
            ));
        }
        let dref = display.dref.ok_or_else(|| {
            DdcError::NotCapable("missing libddcutil display reference".to_owned())
        })?;
        with_open_display_locked(dref, |api, handle| {
            let mut value = DdcaNonTableVcpValue {
                mh: 0,
                ml: 0,
                sh: 0,
                sl: 0,
            };
            // SAFETY: handle 有效；value 指向可写的完整 DDCA_Non_Table_Vcp_Value。
            let rc = unsafe { (api.get_non_table_vcp_value)(handle, code, &mut value) };
            if rc != DDCRC_OK {
                return Err(status_error(api, "ddca_get_non_table_vcp_value", rc));
            }
            Ok(VcpValue {
                value: u16::from_be_bytes([value.sh, value.sl]),
                max: u16::from_be_bytes([value.mh, value.ml]),
            })
        })
    }

    fn write_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), DdcError> {
        let _guard = LIB_CALLS.lock().expect("libddcutil mutex poisoned");
        let display = find_display_locked(edid_hash)?;
        if !display.info.ddc_capable {
            return Err(DdcError::NotCapable(
                display
                    .info
                    .ddc_note
                    .unwrap_or_else(|| "not DDC capable".to_owned()),
            ));
        }
        let dref = display.dref.ok_or_else(|| {
            DdcError::NotCapable("missing libddcutil display reference".to_owned())
        })?;
        let [hi, lo] = value.to_be_bytes();
        with_open_display_locked(dref, |api, handle| {
            // SAFETY: handle 有效；hi/lo 是 set_non_table_vcp_value2 要求的单字节值。
            let rc = unsafe { (api.set_non_table_vcp_value2)(handle, code, hi, lo) };
            if rc != DDCRC_OK {
                return Err(status_error(api, "ddca_set_non_table_vcp_value2", rc));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_filtering() {
        assert_eq!(external_connector_name("card1-HDMI-A-1"), Some("HDMI-A-1"));
        assert_eq!(external_connector_name("card1-DP-2"), Some("DP-2"));
        assert_eq!(external_connector_name("card1-eDP-1"), None);
        assert_eq!(external_connector_name("card1-LVDS-1"), None);
        assert_eq!(external_connector_name("card1-DSI-1"), None);
        assert_eq!(external_connector_name("card1"), None);
    }

    #[test]
    fn redetect_decision() {
        let sig_a: ConnectorSignature = vec![
            ("card1-HDMI-A-1".to_owned(), Some("hash-a".to_owned())),
            ("card2-DP-1".to_owned(), Some("hash-b".to_owned())),
        ];
        let sig_b: ConnectorSignature =
            vec![("card1-HDMI-A-1".to_owned(), Some("hash-a".to_owned()))];
        // 首次 detection（无签名）不 redetect。
        assert!(!detection_needs_redetect(None, &sig_a));
        // 签名相同不 redetect。
        assert!(!detection_needs_redetect(Some(&sig_a), &sig_a));
        // 插拔导致签名变化 → redetect。
        assert!(detection_needs_redetect(Some(&sig_a), &sig_b));
        assert!(detection_needs_redetect(Some(&sig_b), &sig_a));
        // edid_hash 变化（同 connector 换显示器）也 redetect。
        let sig_c: ConnectorSignature = vec![
            ("card1-HDMI-A-1".to_owned(), Some("hash-x".to_owned())),
            ("card2-DP-1".to_owned(), Some("hash-b".to_owned())),
        ];
        assert!(detection_needs_redetect(Some(&sig_a), &sig_c));
    }

    #[test]
    fn edid_monitor_name_descriptor() {
        let mut edid = vec![0u8; 128];
        edid[54..59].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        edid[59..59 + 10].copy_from_slice(b"Mi Monitor");
        assert_eq!(edid_name(&edid).as_deref(), Some("Mi Monitor"));
        assert_eq!(edid_name(&[0u8; 128]), None);
    }

    // (review-2 #13) libddcutil 明确表示不支持该 VCP 码的状态必须映射为 UnsupportedVcp（线上 not_supported）。
    #[test]
    fn unsupported_vcp_status_codes_map_to_unsupported_vcp() {
        for rc in [DDCRC_REPORTED_UNSUPPORTED, DDCRC_DETERMINED_UNSUPPORTED] {
            let err = map_status_error("ddca_get_non_table_vcp_value", rc, |c| format!("rc {c}"));
            assert_eq!(
                err,
                DdcError::UnsupportedVcp,
                "rc {rc} must map to UnsupportedVcp"
            );
            let rpc = crate::rpc::RpcError::from(err);
            assert_eq!(rpc.code, ws_proto::error_code::ErrorCode::NotSupported);
        }
        let other = map_status_error("ddca_get_non_table_vcp_value", -3007, |_| {
            "DDCRC_RETRIES".to_owned()
        });
        assert!(matches!(other, DdcError::Io(_)));
    }
}
