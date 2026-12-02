//! macOS IOAVService DDC/CI backend. Only external DCPAVServiceProxy services are used.

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2_core_graphics::{CGDisplayIsMain, CGDisplayIsOnline, CGError, CGGetOnlineDisplayList};

use crate::display::{DdcBackend, DdcError, DisplayInfo, VcpValue, edid_hash};

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFDataRef = *const c_void;
type CFUUIDRef = *const c_void;
type CFTypeID = usize;
type IOReturn = i32;
type IoObjectT = u32;
type IoIteratorT = u32;
type IoServiceT = u32;
type IoRegistryEntryT = u32;

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT64_TYPE: i32 = 4;
const IO_REGISTRY_ITERATE_RECURSIVELY: u32 = 1;
const K_IO_SUCCESS: IOReturn = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFDataGetTypeID() -> CFTypeID;
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        cstr: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFDictionaryGetKeysAndValues(
        dict: CFDictionaryRef,
        keys: *mut CFTypeRef,
        values: *mut CFTypeRef,
    );
    fn CFDictionaryGetCount(dict: CFDictionaryRef) -> isize;
    fn CFNumberGetValue(number: CFTypeRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> bool;
    fn CFDataGetLength(data: CFDataRef) -> isize;
    fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
    fn CFUUIDCreateString(alloc: CFAllocatorRef, uuid: CFUUIDRef) -> CFStringRef;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegistryGetRootEntry(master_port: u32) -> IoRegistryEntryT;
    fn IORegistryEntryCreateIterator(
        entry: IoRegistryEntryT,
        plane: *const c_char,
        options: u32,
        iterator: *mut IoIteratorT,
    ) -> IOReturn;
    fn IOIteratorNext(iterator: IoIteratorT) -> IoObjectT;
    fn IOObjectRelease(object: IoObjectT) -> IOReturn;
    fn IOObjectRetain(object: IoObjectT) -> IOReturn;
    fn IOObjectGetClass(object: IoObjectT, class_name: *mut c_char) -> IOReturn;
    fn IORegistryEntryGetPath(
        entry: IoRegistryEntryT,
        plane: *const c_char,
        path: *mut c_char,
    ) -> IOReturn;
    fn IORegistryEntryCreateCFProperty(
        entry: IoRegistryEntryT,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
}

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display_id: u32) -> CFUUIDRef;
}

struct CfOwned(CFTypeRef);

impl CfOwned {
    fn new(ptr: CFTypeRef) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    fn ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfOwned {
    fn drop(&mut self) {
        // SAFETY: CfOwned 只包装 Create/Copy 规则得到的 +1 非空 CFTypeRef，且唯一 owner 在这里释放一次。
        unsafe { CFRelease(self.0) };
    }
}

#[derive(Debug)]
struct IoObject(IoObjectT);

impl IoObject {
    fn owned(object: IoObjectT) -> Option<Self> {
        (object != 0).then_some(Self(object))
    }
}

impl Clone for IoObject {
    fn clone(&self) -> Self {
        // SAFETY: object 是仍由 self 持有的有效 IOKit object；Retain 只增加引用计数。
        unsafe { IOObjectRetain(self.0) };
        Self(self.0)
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        // SAFETY: object 来自 IOIteratorNext/IOObjectRetain 的 +1 引用，唯一 owner 在这里释放一次。
        unsafe { IOObjectRelease(self.0) };
    }
}

#[derive(Clone, Copy)]
struct PrivateSymbols {
    display_info: unsafe extern "C" fn(u32) -> CFDictionaryRef,
    service_create: unsafe extern "C" fn(CFAllocatorRef, IoServiceT) -> CFTypeRef,
    copy_edid: unsafe extern "C" fn(CFTypeRef, *mut CFDataRef) -> IOReturn,
    read_i2c: unsafe extern "C" fn(CFTypeRef, u32, u32, *mut c_void, u32) -> IOReturn,
    write_i2c: unsafe extern "C" fn(CFTypeRef, u32, u32, *const c_void, u32) -> IOReturn,
}

fn private_symbols() -> Result<&'static PrivateSymbols, DdcError> {
    static SYMBOLS: OnceLock<Result<PrivateSymbols, String>> = OnceLock::new();
    SYMBOLS
        .get_or_init(|| {
            // SAFETY: 初始化块只解析动态加载系统 framework 的符号；具体调用的不变量在调用处注明。
            unsafe {
                let core_display =
                    CString::new("/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay")
                        .expect("static path has no NUL");
                let iokit = CString::new("/System/Library/Frameworks/IOKit.framework/IOKit")
                    .expect("static path has no NUL");
                // SAFETY: 路径是固定 NUL 结尾系统 framework；句柄有意常驻进程，避免卸载时函数指针失效。
                let cd = libc::dlopen(core_display.as_ptr(), libc::RTLD_LAZY);
                if cd.is_null() {
                    return Err("dlopen CoreDisplay failed".to_owned());
                }
                // SAFETY: 同上行。
                let io = libc::dlopen(iokit.as_ptr(), libc::RTLD_LAZY);
                if io.is_null() {
                    return Err("dlopen IOKit failed".to_owned());
                }
                macro_rules! sym {
                ($handle:expr, $name:literal, $ty:ty) => {{
                    let name = concat!($name, "\0");
                    // SAFETY: name 是静态 NUL 结尾符号名；transmute 只把 dlsym 地址解释为本模块声明的 ABI 签名。
                    let ptr = libc::dlsym($handle, name.as_ptr().cast());
                    if ptr.is_null() {
                        return Err(format!("missing private symbol {}", $name));
                    }
                    std::mem::transmute::<*mut c_void, $ty>(ptr)
                }};
            }
                Ok(PrivateSymbols {
                    display_info: sym!(
                        cd,
                        "CoreDisplay_DisplayCreateInfoDictionary",
                        unsafe extern "C" fn(u32) -> CFDictionaryRef
                    ),
                    service_create: sym!(
                        io,
                        "IOAVServiceCreateWithService",
                        unsafe extern "C" fn(CFAllocatorRef, IoServiceT) -> CFTypeRef
                    ),
                    copy_edid: sym!(
                        io,
                        "IOAVServiceCopyEDID",
                        unsafe extern "C" fn(CFTypeRef, *mut CFDataRef) -> IOReturn
                    ),
                    read_i2c: sym!(
                        io,
                        "IOAVServiceReadI2C",
                        unsafe extern "C" fn(CFTypeRef, u32, u32, *mut c_void, u32) -> IOReturn
                    ),
                    write_i2c: sym!(
                        io,
                        "IOAVServiceWriteI2C",
                        unsafe extern "C" fn(CFTypeRef, u32, u32, *const c_void, u32) -> IOReturn
                    ),
                })
            }
        })
        .as_ref()
        .map_err(|e| DdcError::Unavailable(e.clone()))
}

fn cf_string(value: &str) -> Option<CfOwned> {
    let c = CString::new(value).ok()?;
    // SAFETY: c 在调用期间有效；返回对象遵循 Create 规则，由 CfOwned 释放。
    CfOwned::new(unsafe {
        CFStringCreateWithCString(ptr::null(), c.as_ptr(), CF_STRING_ENCODING_UTF8)
    })
}

fn cf_string_to_rust(value: CFTypeRef) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: value 的 CFTypeID 与 CFString 相同后才调用 CFString API。
    if unsafe { CFGetTypeID(value) } != unsafe { CFStringGetTypeID() } {
        return None;
    }
    let mut buf = vec![0 as c_char; 512];
    // SAFETY: buf 对 512 字节可写；CFStringGetCString 不越界。
    // SAFETY: value 已确认是 CFString，buffer 对 buf.len() 字节可写。
    let ok = unsafe {
        CFStringGetCString(
            value.cast(),
            buf.as_mut_ptr(),
            buf.len() as isize,
            CF_STRING_ENCODING_UTF8,
        )
    };
    if !ok {
        return None;
    }
    // SAFETY: 成功返回保证 buffer 中有 NUL 结尾 C 字符串。
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn dict_value(dict: CFDictionaryRef, key: &str) -> CFTypeRef {
    let Some(key) = cf_string(key) else {
        return ptr::null();
    };
    // SAFETY: dict 与 key 在调用期间有效；返回值遵循 Get 规则，不转移所有权。
    unsafe { CFDictionaryGetValue(dict, key.ptr()) }
}

fn dict_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
    cf_string_to_rust(dict_value(dict, key))
}

fn dict_i64(dict: CFDictionaryRef, key: &str) -> Option<i64> {
    let value = dict_value(dict, key);
    if value.is_null() {
        return None;
    }
    // SAFETY: 先比较 CFNumber TypeID，再按 CFNumber API 读取；输出变量对齐且可写。
    if unsafe { CFGetTypeID(value) } != unsafe { CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0i64;
    // SAFETY: value 已确认是 CFNumber；out 是有效对齐的可写 i64。
    let ok = unsafe {
        CFNumberGetValue(
            value,
            CF_NUMBER_SINT64_TYPE,
            (&mut out as *mut i64).cast::<c_void>(),
        )
    };
    ok.then_some(out)
}

fn dict_bool(dict: CFDictionaryRef, key: &str) -> Option<bool> {
    let value = dict_value(dict, key);
    if value.is_null() {
        return None;
    }
    // SAFETY: 只在 TypeID 确认后调用对应 CF API。
    let ty = unsafe { CFGetTypeID(value) };
    // SAFETY: TypeID 函数无输入指针，总是可安全调用。
    let boolean_ty = unsafe { CFBooleanGetTypeID() };
    // SAFETY: TypeID 函数无输入指针，总是可安全调用。
    let number_ty = unsafe { CFNumberGetTypeID() };
    if ty == boolean_ty {
        // SAFETY: value 已确认是 CFBoolean。
        Some(unsafe { CFBooleanGetValue(value) })
    } else if ty == number_ty {
        dict_i64(dict, key).map(|v| v != 0)
    } else {
        None
    }
}

fn first_dict_string(dict: CFDictionaryRef) -> Option<String> {
    // SAFETY: dict 必须已由调用者确认 TypeID；这里再次确认。
    if dict.is_null() || unsafe { CFGetTypeID(dict) } != unsafe { CFDictionaryGetTypeID() } {
        return None;
    }
    // SAFETY: dict 是有效 CFDictionary。
    let count = unsafe { CFDictionaryGetCount(dict) };
    if count <= 0 {
        return None;
    }
    let mut keys = vec![ptr::null::<c_void>(); count as usize];
    let mut values = vec![ptr::null::<c_void>(); count as usize];
    // SAFETY: keys/values 对 count 个元素可写；GetKeysAndValues 返回的对象仍归 dict 持有。
    unsafe { CFDictionaryGetKeysAndValues(dict, keys.as_mut_ptr(), values.as_mut_ptr()) };
    values.into_iter().find_map(cf_string_to_rust)
}

fn display_uuid(display: u32) -> Option<String> {
    // SAFETY: display 是 CG 返回的 display id；返回遵循 Create 规则。
    let uuid = CfOwned::new(unsafe { CGDisplayCreateUUIDFromDisplayID(display) })?;
    // SAFETY: uuid 是有效 CFUUID；返回字符串遵循 Create 规则。
    let text = CfOwned::new(unsafe { CFUUIDCreateString(ptr::null(), uuid.ptr().cast()) })?;
    cf_string_to_rust(text.ptr())
}

#[derive(Clone)]
struct Proxy {
    object: IoObject,
    framebuffer_path: String,
}

fn io_class(object: IoObjectT) -> Option<String> {
    let mut buf = vec![0 as c_char; 128];
    // SAFETY: object 是有效 IOKit object，buf 有固定大小并用于接收 NUL 结尾类名。
    let rc = unsafe { IOObjectGetClass(object, buf.as_mut_ptr()) };
    if rc != K_IO_SUCCESS {
        return None;
    }
    // SAFETY: 成功时 IOKit 写入 NUL 结尾类名。
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn io_path(object: IoObjectT) -> Option<String> {
    let mut buf = vec![0 as c_char; 1024];
    // SAFETY: object 是有效 registry entry，buf 有固定大小并用于接收 NUL 结尾路径。
    let rc = unsafe { IORegistryEntryGetPath(object, c"IOService".as_ptr(), buf.as_mut_ptr()) };
    if rc != K_IO_SUCCESS {
        return None;
    }
    // SAFETY: 成功时 IOKit 写入 NUL 结尾路径。
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn registry_string_property(object: IoObjectT, key: &str) -> Option<String> {
    let key = cf_string(key)?;
    // SAFETY: object/key 有效；CreateCFProperty 返回 +1 对象，由 CfOwned 释放。
    let value = CfOwned::new(unsafe {
        IORegistryEntryCreateCFProperty(object, key.ptr(), ptr::null(), 0)
    })?;
    cf_string_to_rust(value.ptr())
}

fn external_proxies() -> Result<Vec<Proxy>, DdcError> {
    // SAFETY: master port 0 表示 kIOMainPortDefault；root entry 按 IOKit 规则由调用者 release，包进 IoObject。
    let root = IoObject::owned(unsafe { IORegistryGetRootEntry(0) })
        .ok_or_else(|| DdcError::Unavailable("IORegistry root unavailable".to_owned()))?;
    let mut iterator = 0;
    // SAFETY: root 是有效 registry entry；plane 是静态 NUL 结尾字符串；iterator 指针可写。
    let rc = unsafe {
        IORegistryEntryCreateIterator(
            root.0,
            c"IOService".as_ptr(),
            IO_REGISTRY_ITERATE_RECURSIVELY,
            &mut iterator,
        )
    };
    if rc != K_IO_SUCCESS || iterator == 0 {
        return Err(DdcError::Io(format!(
            "IORegistryEntryCreateIterator failed: {rc}"
        )));
    }
    let iterator = IoObject(iterator);
    let mut proxies = Vec::new();
    let mut last_framebuffer: Option<String> = None;
    loop {
        // SAFETY: iterator 有效；返回 object 遵循 IOKit iterator +1 所有权规则。
        let object = unsafe { IOIteratorNext(iterator.0) };
        let Some(object) = IoObject::owned(object) else {
            break;
        };
        let class = io_class(object.0).unwrap_or_default();
        if class == "IOMobileFramebufferShim" {
            if let Some(path) = io_path(object.0) {
                last_framebuffer = Some(path);
            }
        } else if class == "DCPAVServiceProxy"
            && registry_string_property(object.0, "Location").as_deref() == Some("External")
            && let Some(framebuffer_path) = last_framebuffer.clone()
        {
            proxies.push(Proxy {
                object: object.clone(),
                framebuffer_path,
            });
        }
    }
    Ok(proxies)
}

fn copy_edid(proxy: &Proxy) -> Result<Vec<u8>, DdcError> {
    let symbols = private_symbols()?;
    // SAFETY: service object 是有效 DCPAVServiceProxy；返回遵循 Create 规则，由 CfOwned 释放。
    let service = CfOwned::new(unsafe { (symbols.service_create)(ptr::null(), proxy.object.0) })
        .ok_or_else(|| DdcError::Io("IOAVServiceCreateWithService returned NULL".to_owned()))?;
    let mut data = ptr::null();
    // SAFETY: service 有效；data 指针可写。成功时 CFData 遵循 Copy 规则，由 CfOwned 释放。
    let rc = unsafe { (symbols.copy_edid)(service.ptr(), &mut data) };
    if rc != K_IO_SUCCESS {
        return Err(DdcError::Io(format!("IOAVServiceCopyEDID failed: {rc}")));
    }
    let data = CfOwned::new(data)
        .ok_or_else(|| DdcError::Io("IOAVServiceCopyEDID returned NULL".to_owned()))?;
    // SAFETY: data 是有效 CFData；先确认 TypeID，再读取其长度和字节指针。
    if unsafe { CFGetTypeID(data.ptr()) } != unsafe { CFDataGetTypeID() } {
        return Err(DdcError::InvalidReply);
    }
    // SAFETY: data.ptr() 是有效 CFData。
    let len = unsafe { CFDataGetLength(data.ptr().cast()) };
    if len < 0 {
        return Err(DdcError::InvalidReply);
    }
    // SAFETY: data.ptr() 是有效 CFData，返回指针对 len 字节可读。
    let ptr = unsafe { CFDataGetBytePtr(data.ptr().cast()) };
    if ptr.is_null() {
        return Err(DdcError::InvalidReply);
    }
    // SAFETY: ptr/len 来自同一存活 CFData，读取范围有效。
    Ok(unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec())
}

fn edid_identity_matches(edid: &[u8], vendor: i64, product: i64, serial: i64) -> bool {
    if edid.len() < 18 {
        return false;
    }
    let edid_vendor = u16::from_be_bytes([edid[8], edid[9]]) as i64;
    let edid_product = u16::from_le_bytes([edid[10], edid[11]]) as i64;
    let edid_serial = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]) as i64;
    edid_vendor == vendor && edid_product == product && edid_serial == serial
}

fn unique_identity_proxy(
    proxies: &[Proxy],
    skip: Option<IoObjectT>,
    vendor: i64,
    product: i64,
    serial: i64,
) -> Option<(Proxy, Vec<u8>)> {
    let matching: Vec<_> = proxies
        .iter()
        .filter(|p| Some(p.object.0) != skip)
        .filter_map(|p| match copy_edid(p) {
            Ok(edid) if edid_identity_matches(&edid, vendor, product, serial) => {
                Some((p.clone(), edid))
            }
            _ => None,
        })
        .collect();
    (matching.len() == 1).then(|| matching.into_iter().next().expect("len checked"))
}

#[derive(Clone)]
struct Probe {
    info: DisplayInfo,
    proxy: Option<Proxy>,
}

fn online_display_ids() -> Result<Vec<u32>, DdcError> {
    let mut count = 0u32;
    // SAFETY: null 查询模式由 CGGetOnlineDisplayList 明确支持；count 指针有效。
    let rc = unsafe { CGGetOnlineDisplayList(0, ptr::null_mut(), &mut count) };
    if rc != CGError::Success {
        return Err(DdcError::Io(format!(
            "CGGetOnlineDisplayList failed: {:?}",
            rc
        )));
    }
    let mut ids = vec![0u32; count as usize];
    // SAFETY: ids 对 count 个 u32 可写；display count 指针有效。
    let rc = unsafe { CGGetOnlineDisplayList(count, ids.as_mut_ptr(), &mut count) };
    if rc != CGError::Success {
        return Err(DdcError::Io(format!(
            "CGGetOnlineDisplayList failed: {:?}",
            rc
        )));
    }
    ids.truncate(count as usize);
    Ok(ids)
}

fn enumerate() -> Result<Vec<Probe>, DdcError> {
    let symbols = private_symbols()?;
    let proxies = external_proxies()?;
    let mut out = Vec::new();
    for display in online_display_ids()? {
        // SAFETY: display 来自 CG online list；返回遵循 Create 规则，由 CfOwned 释放。
        let info_dict = CfOwned::new(unsafe { (symbols.display_info)(display) });
        let dict = info_dict.as_ref().map(|d| d.ptr()).unwrap_or(ptr::null());
        let location = if dict.is_null() {
            None
        } else {
            dict_string(dict, "IODisplayLocation")
        };
        let vendor = if dict.is_null() {
            None
        } else {
            dict_i64(dict, "DisplayVendorID")
        };
        let product = if dict.is_null() {
            None
        } else {
            dict_i64(dict, "DisplayProductID")
        };
        let serial = if dict.is_null() {
            None
        } else {
            dict_i64(dict, "DisplaySerialNumber")
        };
        let virtual_flag = if dict.is_null() {
            false
        } else {
            dict_bool(dict, "kCGDisplayIsVirtualDevice").unwrap_or(false)
        };
        let product_name = if dict.is_null() {
            None
        } else {
            let value = dict_value(dict, "DisplayProductName");
            let is_dict = !value.is_null() && {
                // SAFETY: value 非空，CFGetTypeID 可安全调用。
                let ty = unsafe { CFGetTypeID(value) };
                // SAFETY: TypeID 函数无输入指针，总是可安全调用。
                ty == unsafe { CFDictionaryGetTypeID() }
            };
            if is_dict {
                dict_string(value, "en").or_else(|| first_dict_string(value))
            } else {
                cf_string_to_rust(value)
            }
        };
        let is_virtual = virtual_flag || location.is_none();
        let mut info = DisplayInfo {
            platform_id: format!("cg:{display}"),
            edid_hash: None,
            uuid: display_uuid(display),
            name: product_name,
            connector: if !dict.is_null() && dict_bool(dict, "IODisplayIsHDMISink").unwrap_or(false)
            {
                Some("HDMI".to_owned())
            } else {
                None
            },
            hpd: Some(CGDisplayIsOnline(display)),
            is_main: Some(CGDisplayIsMain(display)),
            is_virtual,
            ours: vendor == Some(0x5753) && product == Some(1),
            ddc_capable: false,
            ddc_note: None,
        };
        let mut proxy = None;
        if location.is_none() {
            info.ddc_note = Some("no IORegistry path (virtual/AirPlay)".to_owned());
        } else if let (Some(location), Some(vendor), Some(product), Some(serial)) =
            (location, vendor, product, serial)
        {
            let exact = proxies
                .iter()
                .find(|p| p.framebuffer_path == location)
                .cloned();
            let mut selected = None;
            let mut note = "no External DCPAVServiceProxy for framebuffer".to_owned();
            if let Some(candidate) = exact {
                match copy_edid(&candidate) {
                    Ok(edid) if edid_identity_matches(&edid, vendor, product, serial) => {
                        selected = Some((candidate, edid));
                    }
                    Ok(_) => {
                        selected = unique_identity_proxy(
                            &proxies,
                            Some(candidate.object.0),
                            vendor,
                            product,
                            serial,
                        );
                        if selected.is_none() {
                            note =
                                "IOAVService EDID does not match CoreDisplay identity".to_owned();
                        }
                    }
                    Err(e) => note = format!("IOAVServiceCopyEDID failed: {e}"),
                }
            } else {
                selected = unique_identity_proxy(&proxies, None, vendor, product, serial);
                if selected.is_some() {
                    note = String::new();
                }
            }
            if let Some((candidate, edid)) = selected {
                info.edid_hash = edid_hash(&edid);
                info.ddc_capable = info.edid_hash.is_some();
                if info.ddc_capable {
                    info.ddc_note = None;
                    proxy = Some(candidate);
                } else {
                    info.ddc_note = Some("EDID too short or invalid".to_owned());
                }
            } else {
                info.ddc_note = Some(note);
            }
        } else {
            info.ddc_note = Some("missing CoreDisplay identity fields".to_owned());
        }
        out.push(Probe { info, proxy });
    }
    Ok(out)
}

struct BusState {
    last: Instant,
}

/// macOS DDC backend；所有 I2C transaction 由一个进程内 mutex 串行化。
pub struct MacDdc {
    bus: Mutex<BusState>,
}

impl Default for MacDdc {
    fn default() -> Self {
        Self {
            bus: Mutex::new(BusState {
                last: Instant::now() - Duration::from_secs(1),
            }),
        }
    }
}

impl MacDdc {
    pub fn new() -> Self {
        Self::default()
    }

    fn find_capable(&self, hash: &str) -> Result<Probe, DdcError> {
        let matches: Vec<_> = enumerate()?
            .into_iter()
            .filter(|p| p.info.edid_hash.as_deref() == Some(hash))
            .collect();
        match matches.len() {
            0 => Err(DdcError::NotFound),
            1 => {
                let probe = matches.into_iter().next().expect("len checked");
                if probe.proxy.is_none() {
                    Err(DdcError::NotCapable(
                        probe
                            .info
                            .ddc_note
                            .unwrap_or_else(|| "no IOAVService".to_owned()),
                    ))
                } else {
                    Ok(probe)
                }
            }
            _ => Err(DdcError::Ambiguous),
        }
    }

    fn wait_gap(state: &mut BusState) {
        let elapsed = state.last.elapsed();
        if elapsed < Duration::from_millis(50) {
            std::thread::sleep(Duration::from_millis(50) - elapsed);
        }
    }

    fn transact_read(proxy: &Proxy, state: &mut BusState, code: u8) -> Result<VcpValue, DdcError> {
        let symbols = private_symbols()?;
        // SAFETY: proxy object 是有效 DCPAVServiceProxy；返回遵循 Create 规则，由 CfOwned 释放。
        let service =
            CfOwned::new(unsafe { (symbols.service_create)(ptr::null(), proxy.object.0) })
                .ok_or_else(|| {
                    DdcError::Io("IOAVServiceCreateWithService returned NULL".to_owned())
                })?;
        let request = read_request(code);
        Self::wait_gap(state);
        // SAFETY: service 有效；request 对 4 字节可读，与 len 一致。
        let rc = unsafe {
            (symbols.write_i2c)(
                service.ptr(),
                0x37,
                0x51,
                request.as_ptr().cast::<c_void>(),
                request.len() as u32,
            )
        };
        state.last = Instant::now();
        if rc != K_IO_SUCCESS {
            return Err(DdcError::Io(format!("IOAVServiceWriteI2C failed: {rc}")));
        }
        std::thread::sleep(Duration::from_millis(50));
        let mut reply = [0u8; 12];
        // SAFETY: service 有效；reply 对 12 字节可写，与 len 一致。
        let rc = unsafe {
            (symbols.read_i2c)(
                service.ptr(),
                0x37,
                0x51,
                reply.as_mut_ptr().cast::<c_void>(),
                reply.len() as u32,
            )
        };
        state.last = Instant::now();
        if rc != K_IO_SUCCESS {
            return Err(DdcError::Io(format!("IOAVServiceReadI2C failed: {rc}")));
        }
        parse_read_reply(&reply, code)
    }

    fn transact_write(
        proxy: &Proxy,
        state: &mut BusState,
        code: u8,
        value: u16,
    ) -> Result<(), DdcError> {
        let symbols = private_symbols()?;
        // SAFETY: proxy object 是有效 DCPAVServiceProxy；返回遵循 Create 规则，由 CfOwned 释放。
        let service =
            CfOwned::new(unsafe { (symbols.service_create)(ptr::null(), proxy.object.0) })
                .ok_or_else(|| {
                    DdcError::Io("IOAVServiceCreateWithService returned NULL".to_owned())
                })?;
        let request = write_request(code, value);
        Self::wait_gap(state);
        // SAFETY: service 有效；request 对 6 字节可读，与 len 一致。
        let rc = unsafe {
            (symbols.write_i2c)(
                service.ptr(),
                0x37,
                0x51,
                request.as_ptr().cast::<c_void>(),
                request.len() as u32,
            )
        };
        state.last = Instant::now();
        if rc != K_IO_SUCCESS {
            return Err(DdcError::Io(format!("IOAVServiceWriteI2C failed: {rc}")));
        }
        std::thread::sleep(Duration::from_millis(50));
        Ok(())
    }
}

impl DdcBackend for MacDdc {
    fn list(&self) -> Result<Vec<DisplayInfo>, DdcError> {
        Ok(enumerate()?.into_iter().map(|p| p.info).collect())
    }

    fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<VcpValue, DdcError> {
        let probe = self.find_capable(edid_hash)?;
        let proxy = probe.proxy.expect("capable probe has proxy");
        let mut last_error = DdcError::InvalidReply;
        for _ in 0..3 {
            let mut state = self.bus.lock().expect("DDC bus mutex poisoned");
            match Self::transact_read(&proxy, &mut state, code) {
                Ok(v) => return Ok(v),
                Err(e @ DdcError::UnsupportedVcp) => return Err(e),
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }

    fn write_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), DdcError> {
        let probe = self.find_capable(edid_hash)?;
        let proxy = probe.proxy.expect("capable probe has proxy");
        let mut state = self.bus.lock().expect("DDC bus mutex poisoned");
        Self::transact_write(&proxy, &mut state, code, value)
    }
}

fn checksum(parts: &[u8]) -> u8 {
    parts.iter().fold(0x6e ^ 0x51, |acc, b| acc ^ b)
}

fn read_request(code: u8) -> [u8; 4] {
    let body = [0x82, 0x01, code];
    [body[0], body[1], body[2], checksum(&body)]
}

fn write_request(code: u8, value: u16) -> [u8; 6] {
    let body = [0x84, 0x03, code, (value >> 8) as u8, value as u8];
    [body[0], body[1], body[2], body[3], body[4], checksum(&body)]
}

fn parse_read_reply(reply: &[u8], code: u8) -> Result<VcpValue, DdcError> {
    if reply.len() < 11 {
        return Err(DdcError::InvalidReply);
    }
    if reply[0] != 0x6e || reply[1] != 0x88 || reply[2] != 0x02 || reply[4] != code {
        return Err(DdcError::InvalidReply);
    }
    let expected = reply[..10].iter().fold(0x50, |acc, b| acc ^ b);
    if reply[10] != expected {
        return Err(DdcError::InvalidReply);
    }
    if reply[3] != 0 {
        return Err(DdcError::UnsupportedVcp);
    }
    Ok(VcpValue {
        max: u16::from_be_bytes([reply[6], reply[7]]),
        value: u16::from_be_bytes([reply[8], reply[9]]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_request_vectors() {
        assert_eq!(
            read_request(0x10),
            [0x82, 0x01, 0x10, 0x6e ^ 0x51 ^ 0x82 ^ 0x01 ^ 0x10]
        );
        assert_eq!(
            read_request(0x60),
            [0x82, 0x01, 0x60, 0x6e ^ 0x51 ^ 0x82 ^ 0x01 ^ 0x60]
        );
    }

    #[test]
    fn write_request_vector() {
        assert_eq!(
            write_request(0x10, 76),
            [
                0x84,
                0x03,
                0x10,
                0x00,
                0x4c,
                0x6e ^ 0x51 ^ 0x84 ^ 0x03 ^ 0x10 ^ 0x4c
            ]
        );
    }

    #[test]
    fn parses_real_brightness_and_source_replies() {
        let brightness = [
            0x6e, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x4c, 0x8c, 0x00,
        ];
        assert_eq!(
            parse_read_reply(&brightness, 0x10),
            Ok(VcpValue {
                value: 76,
                max: 100
            })
        );
        let source = [
            0x6e, 0x88, 0x02, 0x00, 0x60, 0x00, 0x00, 0x16, 0x00, 0x11, 0xd3, 0x00,
        ];
        assert_eq!(
            parse_read_reply(&source, 0x60),
            Ok(VcpValue { value: 17, max: 22 })
        );
    }

    #[test]
    fn rejects_corrupted_checksum_wrong_opcode_and_unsupported_vcp() {
        let mut bad = [
            0x6e, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x4c, 0x8c,
        ];
        bad[10] ^= 1;
        assert_eq!(parse_read_reply(&bad, 0x10), Err(DdcError::InvalidReply));
        let wrong = [
            0x6e, 0x88, 0x02, 0x00, 0x11, 0x00, 0x00, 0x64, 0x00, 0x4c, 0x8c,
        ];
        assert_eq!(parse_read_reply(&wrong, 0x10), Err(DdcError::InvalidReply));
        let mut unsupported = [
            0x6e, 0x88, 0x02, 0x01, 0x10, 0x00, 0x00, 0x64, 0x00, 0x4c, 0x00,
        ];
        unsupported[10] = unsupported[..10].iter().fold(0x50, |acc, b| acc ^ b);
        assert_eq!(
            parse_read_reply(&unsupported, 0x10),
            Err(DdcError::UnsupportedVcp)
        );
    }

    #[test]
    fn xmi_identity_vector_matches() {
        let edid = [
            0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x61, 0xa9, 0xa1, 0x27, 0x12, 0x01,
            0x00, 0x00, 0x0c, 0x23,
        ];
        assert!(edid_identity_matches(&edid, 0x61a9, 0x27a1, 274));
    }
}
