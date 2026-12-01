//! Private CGVirtualDisplay lifecycle. Objects are created, used, and released only on the AppKit main thread.

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::Mutex;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{
    CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGGetOnlineDisplayList,
};
use objc2_foundation::{NSArray, NSString};
use thiserror::Error;

use crate::platform::macos::mainloop;

type CFTypeRef = *const c_void;
type CFUUIDRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFUUIDCreateString(alloc: CFTypeRef, uuid: CFUUIDRef) -> CFTypeRef;
    fn CFStringGetCString(
        string: CFTypeRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
}

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display_id: u32) -> CFUUIDRef;
}

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
pub const VIRTUAL_VENDOR_ID: u32 = 0x5753;
pub const VIRTUAL_PRODUCT_ID: u32 = 0x0001;
pub const VIRTUAL_SERIAL: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDisplaySpec {
    pub width_px: u32,
    pub height_px: u32,
    pub hz: u32,
    pub hidpi: bool,
}

impl Default for VirtualDisplaySpec {
    fn default() -> Self {
        Self {
            width_px: 2880,
            height_px: 1800,
            hz: 60,
            hidpi: true,
        }
    }
}

#[derive(Debug, Error)]
pub enum VirtualDisplayError {
    #[error("private CGVirtualDisplay API unavailable: {0}")]
    Unavailable(String),
    #[error("CGVirtualDisplay initWithDescriptor returned nil")]
    InitFailed,
    #[error("CGVirtualDisplay applySettings failed")]
    ApplySettingsFailed,
    #[error("not running on the AppKit main thread")]
    NotMainThread,
}

struct DisplayState {
    _object: Retained<AnyObject>,
    spec: VirtualDisplaySpec,
    display_id: u32,
    uuid: String,
}

thread_local! {
    static CURRENT: RefCell<Option<DisplayState>> = const { RefCell::new(None) };
}

static LAST_UUID: Mutex<Option<String>> = Mutex::new(None);

fn class(name: &std::ffi::CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

fn check_api() -> Result<(), VirtualDisplayError> {
    let missing = |name: &str| VirtualDisplayError::Unavailable(format!("missing class {name}"));
    let desc = class(c"CGVirtualDisplayDescriptor")
        .ok_or_else(|| missing("CGVirtualDisplayDescriptor"))?;
    let mode = class(c"CGVirtualDisplayMode").ok_or_else(|| missing("CGVirtualDisplayMode"))?;
    let settings =
        class(c"CGVirtualDisplaySettings").ok_or_else(|| missing("CGVirtualDisplaySettings"))?;
    let display = class(c"CGVirtualDisplay").ok_or_else(|| missing("CGVirtualDisplay"))?;
    let requirements: &[(&AnyClass, &[objc2::runtime::Sel])] = &[
        (
            desc,
            &[
                sel!(setName:),
                sel!(setMaxPixelsWide:),
                sel!(setMaxPixelsHigh:),
                sel!(setSizeInMillimeters:),
                sel!(setSerialNum:),
                sel!(setProductID:),
                sel!(setVendorID:),
            ],
        ),
        (mode, &[sel!(initWithWidth:height:refreshRate:)]),
        (settings, &[sel!(setModes:), sel!(setHiDPI:)]),
        (
            display,
            &[
                sel!(initWithDescriptor:),
                sel!(displayID),
                sel!(applySettings:),
            ],
        ),
    ];
    for (class, selectors) in requirements {
        for selector in *selectors {
            if !class.responds_to(*selector) {
                return Err(VirtualDisplayError::Unavailable(format!(
                    "{} does not respond to {:?}",
                    class.name().to_string_lossy(),
                    selector
                )));
            }
        }
    }
    Ok(())
}

pub fn uuid_for_display(display_id: u32) -> Option<String> {
    // SAFETY: display_id 是 u32 值；返回遵循 Create 规则，成功后只 release 一次。
    let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(display_id) };
    if uuid.is_null() {
        return None;
    }
    // SAFETY: uuid 非空且来自 Create 规则；text 返回同样遵循 Create 规则。
    let text = unsafe { CFUUIDCreateString(ptr::null(), uuid) };
    // SAFETY: uuid 是上方 Create 的 +1 对象，只在这里释放。
    unsafe { CFRelease(uuid) };
    if text.is_null() {
        return None;
    }
    let mut buf = vec![0 as c_char; 128];
    // SAFETY: text 是有效 CFString；buf 对 128 字节可写。
    let ok = unsafe {
        CFStringGetCString(
            text,
            buf.as_mut_ptr(),
            buf.len() as isize,
            CF_STRING_ENCODING_UTF8,
        )
    };
    // SAFETY: text 是上方 Create 的 +1 对象，只在这里释放。
    unsafe { CFRelease(text) };
    if !ok {
        return None;
    }
    // SAFETY: 成功返回保证 buf 中有 NUL 结尾字符串。
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn online_ids() -> Vec<u32> {
    let mut count = 0u32;
    // SAFETY: null 查询模式由 API 明确支持；count 指针有效。
    let rc = unsafe { CGGetOnlineDisplayList(0, ptr::null_mut(), &mut count) };
    if rc != CGError::Success {
        return Vec::new();
    }
    let mut ids = vec![0u32; count as usize];
    // SAFETY: ids 对 count 个元素可写；count 指针有效。
    let rc = unsafe { CGGetOnlineDisplayList(count, ids.as_mut_ptr(), &mut count) };
    if rc != CGError::Success {
        return Vec::new();
    }
    ids.truncate(count as usize);
    ids
}

pub fn display_is_online(display_id: u32) -> bool {
    online_ids().contains(&display_id)
}

fn create_on_main(spec: VirtualDisplaySpec) -> Result<DisplayState, VirtualDisplayError> {
    check_api()?;
    let desc_cls = class(c"CGVirtualDisplayDescriptor").expect("checked");
    let mode_cls = class(c"CGVirtualDisplayMode").expect("checked");
    let settings_cls = class(c"CGVirtualDisplaySettings").expect("checked");
    let display_cls = class(c"CGVirtualDisplay").expect("checked");

    // SAFETY: 上方已确认类与实例 selector 存在；所有对象都按 Objective-C 所有权规则处理。
    unsafe {
        let desc: Retained<AnyObject> = msg_send![desc_cls, new];
        let name = NSString::from_str("Workstation Hub Virtual");
        let _: () = msg_send![&desc, setName: &*name];
        let _: () = msg_send![&desc, setMaxPixelsWide: spec.width_px];
        let _: () = msg_send![&desc, setMaxPixelsHigh: spec.height_px];
        let ppi = if spec.hidpi { 220.0 } else { 110.0 };
        let mm = CGSize::new(
            f64::from(spec.width_px) * 25.4 / ppi,
            f64::from(spec.height_px) * 25.4 / ppi,
        );
        let _: () = msg_send![&desc, setSizeInMillimeters: mm];
        let _: () = msg_send![&desc, setSerialNum: VIRTUAL_SERIAL];
        let _: () = msg_send![&desc, setProductID: VIRTUAL_PRODUCT_ID];
        let _: () = msg_send![&desc, setVendorID: VIRTUAL_VENDOR_ID];
        if desc_cls.responds_to(sel!(setDispatchQueue:)) {
            let queue = dispatch2::DispatchQueue::main();
            let _: () = msg_send![&desc, setDispatchQueue: queue];
        }

        let mode_alloc: *mut AnyObject = msg_send![mode_cls, alloc];
        let mode_raw: *mut AnyObject = msg_send![
            mode_alloc,
            initWithWidth: spec.width_px,
            height: spec.height_px,
            refreshRate: f64::from(spec.hz)
        ];
        let mode = Retained::from_raw(mode_raw).ok_or(VirtualDisplayError::InitFailed)?;
        let mut mode_objects = vec![mode];
        if spec.hidpi {
            // macOS 只在同时提供半分辨率模式时把主模式作为 Retina backing；单模式会实际降到半分辨率。
            let half_alloc: *mut AnyObject = msg_send![mode_cls, alloc];
            let half_raw: *mut AnyObject = msg_send![
                half_alloc,
                initWithWidth: spec.width_px / 2,
                height: spec.height_px / 2,
                refreshRate: f64::from(spec.hz)
            ];
            let half = Retained::from_raw(half_raw).ok_or(VirtualDisplayError::InitFailed)?;
            mode_objects.push(half);
        }
        let modes = NSArray::from_retained_slice(&mode_objects);
        let settings: Retained<AnyObject> = msg_send![settings_cls, new];
        let _: () = msg_send![&settings, setHiDPI: u32::from(spec.hidpi)];
        let _: () = msg_send![&settings, setModes: &*modes];

        let display_alloc: *mut AnyObject = msg_send![display_cls, alloc];
        let display_raw: *mut AnyObject = msg_send![display_alloc, initWithDescriptor: &*desc];
        let display = Retained::from_raw(display_raw).ok_or(VirtualDisplayError::InitFailed)?;
        let display_id: u32 = msg_send![&display, displayID];
        let applied: bool = msg_send![&display, applySettings: &*settings];
        if !applied {
            return Err(VirtualDisplayError::ApplySettingsFailed);
        }
        let uuid = uuid_for_display(display_id).unwrap_or_default();
        if let Some(previous) = LAST_UUID.lock().expect("uuid mutex poisoned").as_ref()
            && !uuid.is_empty()
            && previous != &uuid
        {
            tracing::warn!(previous = %previous, current = %uuid, "virtual display UUID changed across recreation");
        }
        *LAST_UUID.lock().expect("uuid mutex poisoned") = Some(uuid.clone());
        Ok(DisplayState {
            _object: display,
            spec,
            display_id,
            uuid,
        })
    }
}

/// 确保虚拟显示器存在。返回 `(display_id, uuid, created)`。
pub fn ensure(
    mtm: MainThreadMarker,
    spec: VirtualDisplaySpec,
) -> Result<(u32, String, bool), VirtualDisplayError> {
    let _ = mtm;
    CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        if let Some(state) = current.as_ref()
            && state.spec == spec
            && display_is_online(state.display_id)
        {
            return Ok((state.display_id, state.uuid.clone(), false));
        }
        *current = None;
        let state = create_on_main(spec)?;
        let result = (state.display_id, state.uuid.clone(), true);
        *current = Some(state);
        Ok(result)
    })
}

/// 销毁当前虚拟显示器；返回是否存在对象被销毁。
pub fn destroy(mtm: MainThreadMarker) -> bool {
    let _ = mtm;
    CURRENT.with(|current| current.borrow_mut().take().is_some())
}

/// 等待 display id online/offline；供 off-main async 流程调用。
pub async fn wait_online(display_id: u32, want_online: bool, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if display_is_online(display_id) == want_online {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayModeSummary {
    pub width_points: usize,
    pub height_points: usize,
    pub width_px: usize,
    pub height_px: usize,
    pub refresh_hz: f64,
}

/// 当前 display mode 的 points/pixels/refresh 摘要。
pub fn display_mode_summary(display_id: u32) -> Option<DisplayModeSummary> {
    let mode = CGDisplayCopyDisplayMode(display_id);
    let mode = mode.as_deref()?;
    Some(DisplayModeSummary {
        width_points: CGDisplayMode::width(Some(mode)),
        height_points: CGDisplayMode::height(Some(mode)),
        width_px: CGDisplayMode::pixel_width(Some(mode)),
        height_px: CGDisplayMode::pixel_height(Some(mode)),
        refresh_hz: CGDisplayMode::refresh_rate(Some(mode)),
    })
}

/// 供 capture-cycle 记录 generation，避免测试直接依赖 mainloop 私有细节。
pub fn display_generation() -> u64 {
    *mainloop::display_changes().borrow()
}
