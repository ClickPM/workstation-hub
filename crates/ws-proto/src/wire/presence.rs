//! PresenceLease 续租消息。

wire_struct! {
    /// 主控端在 Stream 2 上周期性发送的存在租约。
    pub struct PresenceLease {
        req {
            /// 租约存活时间（毫秒）。
            ttl_ms: u32 = "ttl_ms",
        }
        opt {}
    }
}
