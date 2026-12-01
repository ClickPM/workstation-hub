//! 线协议中的固定长度标识符。

wire_bytes_newtype! {
    /// RPC 请求的 128 位幂等标识。
    pub struct RequestId([u8; 16]);
}

wire_bytes_newtype! {
    /// 服务端分配的 128 位会话标识。
    pub struct SessionId([u8; 16]);
}

wire_bytes_newtype! {
    /// daemon/agent 进程实例的 128 位标识。
    pub struct InstanceId([u8; 16]);
}

wire_bytes_newtype! {
    /// 剪贴板 offer 的 128 位标识。
    pub struct OfferId([u8; 16]);
}

wire_bytes_newtype! {
    /// EDID 的 32 字节哈希。
    pub struct EdidHash([u8; 32]);
}
