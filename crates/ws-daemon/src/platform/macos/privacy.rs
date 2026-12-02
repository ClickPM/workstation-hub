//! macOS privacy-related read-only probes. Never reads pasteboard contents or writes TCC state.

use objc2::{ClassType, sel};
use objc2_app_kit::NSPasteboard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteboardAccess {
    Default,
    Ask,
    AlwaysAllow,
    AlwaysDeny,
    Unavailable,
    Unknown(i64),
}

/// General pasteboard programmatic access behavior（只读取 behavior，不读取内容）。
pub fn pasteboard_access_behavior() -> PasteboardAccess {
    if !NSPasteboard::class().responds_to(sel!(accessBehavior)) {
        return PasteboardAccess::Unavailable;
    }
    let value = NSPasteboard::generalPasteboard().accessBehavior().0;
    match value {
        0 => PasteboardAccess::Default,
        1 => PasteboardAccess::Ask,
        2 => PasteboardAccess::AlwaysAllow,
        3 => PasteboardAccess::AlwaysDeny,
        other => PasteboardAccess::Unknown(other as i64),
    }
}
