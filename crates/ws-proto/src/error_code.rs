//! 线协议与本地协议共享的错误码目录。

wire_enum! {
    /// 机器可读错误码；未知文本解码为 `Unknown`。
    pub enum ErrorCode {
        /// 对端证书 SPKI 与锚定指纹不符。
        PinnedKeyMismatch = "pinned_key_mismatch",
        /// 事件重放范围不足，必须重新获取快照。
        SnapshotRequired = "snapshot_required",
        /// `at_most_once` 请求已落账但响应结果未知。
        UnknownOutcome = "unknown_outcome",
        /// 端点依赖的 `via_host` 不可用。
        BlockedByDependency = "blocked_by_dependency",
        /// 本机没有可达该端点的出口接口。
        NotReachableFromHere = "not_reachable_from_here",
        /// 指定的 custom hook 不存在。
        UnknownHook = "unknown_hook",
        /// 两端 API revision 区间不兼容。
        VersionIncompatible = "version_incompatible",
        /// 帧长度超过协议上限。
        FrameTooLarge = "frame_too_large",
        /// `display.set_vcp` 的 `expected_owner` 比较失败。
        CasMismatch = "cas_mismatch",
        /// 显示器切换冷却时间尚未结束。
        CooldownActive = "cooldown_active",
        /// 请求的方法名未知。
        UnknownMethod = "unknown_method",
        /// 请求参数缺失、类型错误或语义非法。
        InvalidParams = "invalid_params",
        /// 对端未声明所需能力或不支持该操作。
        NotSupported = "not_supported",
        /// 特权方法只能经本地 IPC 调用，远端 QUIC 拒绝。
        LocalOnly = "local_only",
        /// Sunshine 没有可匹配的待配对会话。
        PairNoPendingSession = "pair_no_pending_session",
        /// Sunshine 有多个可匹配的待配对会话。
        PairAmbiguous = "pair_ambiguous",
        /// Sunshine 拒绝提交的 PIN。
        PinRejected = "pin_rejected",
        /// `pair_begin` 被 `sunshine.pair_cancel` 取消。
        PairCancelled = "pair_cancelled",
        /// 已有另一个在途的 `pair_begin` 或已打开 CPace 配对窗口。
        PairBusy = "pair_busy",
        /// CPace 配对连续失败 3 次，当前窗口已锁定关闭。
        PairLocked = "pair_locked",
        /// CPace 配对窗口已成功、过期或被手动关闭。
        PairWindowClosed = "pair_window_closed",
        /// 一次性传输 ticket 已过期或无效。
        TicketExpired = "ticket_expired",
        /// 操作超时。
        Timeout = "timeout",
        /// 未进一步分类的内部错误。
        Internal = "internal",
    }
}
