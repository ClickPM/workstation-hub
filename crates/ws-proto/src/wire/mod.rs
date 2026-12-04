//! 控制连接线协议类型。

pub mod event;
pub mod hello;
pub mod ids;
pub mod message;
pub mod pair;
pub mod presence;
pub mod rpc;

pub use event::{ControlStateSnapshot, Event, EventBody};
pub use hello::{Capability, ClientHello, HelloReject, Resume, ResumeResult, ServerHello};
pub use ids::{EdidHash, InstanceId, OfferId, RequestId, SessionId};
pub use message::ControlMessage;
pub use pair::{
    PairChallenge, PairFinish, PairListenAddrs, PairMessage, PairOs, PairReject, PairResponse,
    PairStart,
};
pub use presence::PresenceLease;
pub use rpc::{Delivery, Request, Response, RpcCall, RpcMethod, RpcResult, WireError};
