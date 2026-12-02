//! macOS privacy-related read-only probes. Never reads pasteboard contents or writes TCC state.

use objc2::{ClassType, sel};
use objc2_app_kit::{NSPasteboard, NSPasteboardAccessBehavior};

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
    map_access_behavior(NSPasteboard::generalPasteboard().accessBehavior())
}

pub(crate) fn map_access_behavior(value: NSPasteboardAccessBehavior) -> PasteboardAccess {
    match value {
        NSPasteboardAccessBehavior::Default => PasteboardAccess::Default,
        NSPasteboardAccessBehavior::Ask => PasteboardAccess::Ask,
        NSPasteboardAccessBehavior::AlwaysAllow => PasteboardAccess::AlwaysAllow,
        NSPasteboardAccessBehavior::AlwaysDeny => PasteboardAccess::AlwaysDeny,
        other => PasteboardAccess::Unknown(other.0 as i64),
    }
}

/// Probe through the AppKit main loop with an autoreleasepool; unavailable before the loop starts.
pub async fn pasteboard_access_behavior_main() -> PasteboardAccess {
    crate::platform::macos::mainloop::on_main(|_| {
        objc2::rc::autoreleasepool(|_| pasteboard_access_behavior())
    })
    .await
    .unwrap_or(PasteboardAccess::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_access_behavior_named_enum_mapping() {
        assert_eq!(
            map_access_behavior(NSPasteboardAccessBehavior::Default),
            PasteboardAccess::Default
        );
        assert_eq!(
            map_access_behavior(NSPasteboardAccessBehavior::Ask),
            PasteboardAccess::Ask
        );
        assert_eq!(
            map_access_behavior(NSPasteboardAccessBehavior::AlwaysAllow),
            PasteboardAccess::AlwaysAllow
        );
        assert_eq!(
            map_access_behavior(NSPasteboardAccessBehavior::AlwaysDeny),
            PasteboardAccess::AlwaysDeny
        );
        assert_eq!(
            map_access_behavior(NSPasteboardAccessBehavior(9)),
            PasteboardAccess::Unknown(9)
        );
    }
}
