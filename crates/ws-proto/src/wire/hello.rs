//! 控制连接 Hello 与能力协商类型。

use crate::error_code::ErrorCode;
use crate::wire::ids::{InstanceId, SessionId};

wire_enum! {
    /// 对端声明支持的可选能力。
    pub enum Capability {
        /// DDC/CI 显示器控制。
        Ddc = "ddc",
        /// 显示器电源控制。
        PowerDisplay = "power_display",
        /// 富剪贴板同步。
        Clipboard = "clipboard",
        /// Sunshine 托管与串流。
        Sunshine = "sunshine",
        /// 虚拟显示器采集目标。
        VirtualDisplay = "virtual_display",
    }
}

wire_struct! {
    /// 客户端重连时请求恢复的会话位置。
    pub struct Resume {
        req {
            /// 要恢复的会话标识。
            session_id: SessionId = "session_id",
            /// 客户端已收到的最后事件序号。
            last_event_seq: u64 = "last_event_seq",
        }
        opt {}
    }
}

wire_enum! {
    /// 服务端处理会话恢复请求的结果。
    pub enum ResumeResult {
        /// 缺失事件已从重放环补发。
        Replayed = "replayed",
        /// 重放范围不足，需要全量快照。
        SnapshotRequired = "snapshot_required",
    }
}

wire_struct! {
    /// 客户端在 mTLS 握手后发送的第一个消息。
    pub struct ClientHello {
        req {
            /// 客户端当前实现的 API revision。
            api_revision: u32 = "api_revision",
            /// 客户端兼容的最低 API revision。
            api_min_revision: u32 = "api_min_revision",
            /// 客户端能力列表。
            capabilities: Vec<Capability> = "capabilities",
        }
        opt {
            /// 可选的会话恢复请求。
            resume: Option<Resume> = "resume",
        }
    }
}

wire_struct! {
    /// 服务端接受连接后返回的 Hello。
    pub struct ServerHello {
        req {
            /// 服务端当前实现的 API revision。
            api_revision: u32 = "api_revision",
            /// 服务端兼容的最低 API revision。
            api_min_revision: u32 = "api_min_revision",
            /// 服务端能力列表。
            capabilities: Vec<Capability> = "capabilities",
            /// 服务端进程实例标识。
            instance_id: InstanceId = "instance_id",
            /// 本次会话标识。
            session_id: SessionId = "session_id",
            /// 会话恢复结果。
            resume_result: ResumeResult = "resume_result",
        }
        opt {}
    }
}

wire_struct! {
    /// 版本不兼容时服务端代替 `ServerHello` 发送的拒绝消息。
    pub struct HelloReject {
        req {
            /// 拒绝原因；当前固定为 `version_incompatible`。
            code: ErrorCode = "code",
            /// 服务端当前实现的 API revision。
            api_revision: u32 = "api_revision",
            /// 服务端兼容的最低 API revision。
            api_min_revision: u32 = "api_min_revision",
            /// 面向用户的升级提示。
            message: String = "message",
        }
        opt {}
    }
}
