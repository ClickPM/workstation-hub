//! 传输无关的 RPC 处理器；不含 ws-core 与分发循环。

pub mod display;
pub mod host;
pub mod sunshine;
pub mod types;
pub mod wire;

use crate::display::DdcError;

/// 处理器错误：错误码目录来自 ws-proto。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code:?}: {message}")]
pub struct RpcError {
    pub code: ws_proto::error_code::ErrorCode,
    pub message: String,
}

impl From<RpcError> for ws_proto::wire::rpc::WireError {
    fn from(value: RpcError) -> Self {
        Self {
            code: value.code,
            message: value.message,
        }
    }
}

impl From<DdcError> for RpcError {
    fn from(value: DdcError) -> Self {
        use ws_proto::error_code::ErrorCode;
        let (code, detail) = match &value {
            DdcError::NotFound => (ErrorCode::InvalidParams, "display not found".to_owned()),
            DdcError::Ambiguous => (
                ErrorCode::InvalidParams,
                "edid_hash is ambiguous".to_owned(),
            ),
            DdcError::NotCapable(note) => (
                ErrorCode::NotSupported,
                format!("display is not DDC capable: {note}"),
            ),
            DdcError::UnsupportedVcp => (
                ErrorCode::NotSupported,
                "monitor does not support this VCP code".to_owned(),
            ),
            DdcError::Unavailable(note) => {
                (ErrorCode::NotSupported, format!("DDC unavailable: {note}"))
            }
            DdcError::InvalidReply => (ErrorCode::Internal, "invalid DDC reply".to_owned()),
            DdcError::Io(note) => (ErrorCode::Internal, format!("DDC I/O error: {note}")),
        };
        Self {
            code,
            message: detail,
        }
    }
}
