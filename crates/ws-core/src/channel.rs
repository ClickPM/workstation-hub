//! 多端点热备控制信道：单 actor 状态机、单会话、事件排序器、升档门禁。
#![allow(
    clippy::too_many_arguments,
    clippy::large_enum_variant,
    clippy::vec_init_then_push,
    clippy::needless_range_loop,
    clippy::if_same_then_else
)]

use crate::client::{
    CallError, ConnectError, ConnectOptions, ControlClient, Stream1Message, connect_quic,
};
use crate::identity::Identity;
use crate::logic::{Backoff, PromotionGate};
use crate::{ALPN_CONTROL, HostId};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as TokioMutex, Semaphore, mpsc, oneshot, watch};
use ws_proto::config::hosts::LinkKind;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::Capability;
use ws_proto::wire::event::{ControlStateSnapshot, Event};
use ws_proto::wire::hello::Resume;
use ws_proto::wire::ids::{InstanceId, RequestId, SessionId};
use ws_proto::wire::rpc::{Delivery, Request, RpcCall, RpcResult};

/// 端点描述。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointSpec {
    /// 端点 id。
    pub id: String,
    /// 优先级，数值越小越优。
    pub priority: u32,
    /// 对端地址。
    pub addr: SocketAddr,
    /// 依赖中转主机。
    pub via_host: Option<String>,
    /// 本地绑定地址。
    pub bind: Option<IpAddr>,
}

impl From<&ws_proto::config::hosts::EndpointConfig> for EndpointSpec {
    fn from(value: &ws_proto::config::hosts::EndpointConfig) -> Self {
        Self {
            id: value.id.clone(),
            priority: value.priority,
            addr: value.addr,
            via_host: value.via_host.clone(),
            bind: value.bind_local_ip,
        }
    }
}

/// 出口链路。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Egress {
    /// 经指定网卡。
    Interface {
        /// 网卡名。
        name: String,
        /// 链路类型。
        kind: LinkKind,
    },
    /// 本机不可达。
    NotReachableFromHere,
}

/// 网络环境抽象。
pub trait NetEnvironment: Send + Sync + 'static {
    /// 查询到远端地址的出口。
    fn egress(&self, remote: SocketAddr) -> Egress;
    /// 按调用方显式 bind 查询出口；默认忽略 bind，平台实现可覆盖。
    fn egress_with_bind(&self, remote: SocketAddr, _bind: Option<IpAddr>) -> Egress {
        self.egress(remote)
    }
    /// 查询依赖主机是否可用。
    fn host_up(&self, host: &str) -> bool;
    /// 环境变化计数。
    fn changes(&self) -> watch::Receiver<u64>;
}

#[derive(Default)]
struct ManualInner {
    egress: HashMap<SocketAddr, Egress>,
    hosts: HashMap<String, bool>,
}

/// 测试用人工网络环境。
pub struct ManualEnvironment {
    inner: StdMutex<ManualInner>,
    changes: watch::Sender<u64>,
    generation: AtomicU64,
}

impl ManualEnvironment {
    /// 创建默认全可达环境。
    pub fn new() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self {
            inner: StdMutex::new(ManualInner::default()),
            changes: tx,
            generation: AtomicU64::new(0),
        }
    }
    /// 设置出口。
    pub fn set_egress(&self, addr: SocketAddr, egress: Egress) {
        self.inner
            .lock()
            .expect("manual env")
            .egress
            .insert(addr, egress);
        self.bump();
    }
    /// 设置依赖主机可用性。
    pub fn set_host_up(&self, host: impl Into<String>, up: bool) {
        self.inner
            .lock()
            .expect("manual env")
            .hosts
            .insert(host.into(), up);
        self.bump();
    }
    fn bump(&self) {
        let _ = self
            .changes
            .send(self.generation.fetch_add(1, Ordering::Relaxed) + 1);
    }
}

impl Default for ManualEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl NetEnvironment for ManualEnvironment {
    fn egress(&self, remote: SocketAddr) -> Egress {
        self.inner
            .lock()
            .expect("manual env")
            .egress
            .get(&remote)
            .cloned()
            .unwrap_or(Egress::Interface {
                name: "manual".into(),
                kind: LinkKind::Wired,
            })
    }
    fn host_up(&self, host: &str) -> bool {
        self.inner
            .lock()
            .expect("manual env")
            .hosts
            .get(host)
            .copied()
            .unwrap_or(true)
    }
    fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
}

/// 信道参数。
#[derive(Clone, Debug)]
pub struct ChannelParams {
    /// 升档探测间隔。
    pub probe_interval: Duration,
    /// 连续成功次数。
    pub promote_k: u32,
    /// 升档冷却。
    pub promote_cooldown: Duration,
    /// Active keep-alive。
    pub keep_alive: Duration,
    /// Active 存活超时。
    pub liveness_timeout: Duration,
    /// Standby keep-alive。
    pub standby_keep_alive: Duration,
    /// 租约 TTL。
    pub lease_ttl: Duration,
    /// 租约续期。
    pub lease_renew: Duration,
    /// 连接错峰。
    pub connect_stagger: Duration,
    /// 连接超时。
    pub connect_timeout: Duration,
    /// 初始退避。
    pub backoff_initial: Duration,
    /// 最大退避。
    pub backoff_max: Duration,
    /// 传输 idle 兜底。
    pub max_idle_timeout: Duration,
    /// RPC 超时。
    pub rpc_timeout: Duration,
}

impl Default for ChannelParams {
    fn default() -> Self {
        Self {
            probe_interval: Duration::from_millis(1000),
            promote_k: 3,
            promote_cooldown: Duration::from_secs(8),
            keep_alive: Duration::from_millis(1000),
            liveness_timeout: Duration::from_millis(3000),
            standby_keep_alive: Duration::from_millis(5000),
            lease_ttl: Duration::from_secs(15),
            lease_renew: Duration::from_secs(3),
            connect_stagger: Duration::from_millis(250),
            connect_timeout: Duration::from_millis(3000),
            backoff_initial: Duration::from_millis(1000),
            backoff_max: Duration::from_millis(30000),
            max_idle_timeout: Duration::from_millis(15000),
            rpc_timeout: Duration::from_millis(10000),
        }
    }
}

/// 信道配置。
pub struct ChannelConfig {
    /// 本机身份。
    pub identity: Identity,
    /// 对端 host_id。
    pub peer: HostId,
    /// 端点。
    pub endpoints: Vec<EndpointSpec>,
    /// 能力。
    pub capabilities: Vec<Capability>,
    /// 参数。
    pub params: ChannelParams,
    /// 网络环境。
    pub env: Arc<dyn NetEnvironment>,
}

/// 信道事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelEvent {
    /// 服务端事件。
    Event(Event),
    /// 剪贴板 offer：在排序器内用来源连接的已认证 `server_hello`
    /// 同步捕获 `(session, instance)` 路由证明，绝不异步采样路由（避免跨 actor 替换的错配）。
    ClipboardOffer {
        /// offer 元数据。
        offer: ws_proto::wire::rpc::ClipOffer,
        /// 来源控制会话 id。
        session: SessionId,
        /// 来源服务端实例 id。
        instance: InstanceId,
    },
    /// 全量快照。
    Snapshot(ControlStateSnapshot),
}

/// 信道状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelState {
    /// 正在连接。
    Connecting,
    /// 已有 Active。
    Active,
    /// 全部不可用。
    Disconnected,
}

/// 强制切换端点错误。
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ForceEndpointError {
    /// 指定的端点 id 不在当前信道端点列表中。
    #[error("unknown endpoint id: {0}")]
    UnknownEndpoint(String),
    /// 信道管理器已关闭。
    #[error("channel closed")]
    ChannelClosed,
}

/// 端点状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointStatus {
    /// 端点 id。
    pub id: String,
    /// 是否本机不可达。
    pub not_reachable_from_here: bool,
    /// 是否被依赖主机阻断。
    pub blocked_by_dependency: bool,
    /// 最近错误。
    pub last_error: Option<ErrorCode>,
    /// 链路类型。
    pub kind: LinkKind,
    /// 运行时出口网卡名。
    pub egress_interface: Option<String>,
}

/// 切换原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchReason {
    /// 首个 Active。
    Initial,
    /// 存活超时。
    Liveness,
    /// 连接关闭。
    ConnectionLost,
    /// 出口网卡下线。
    EgressDown,
    /// 依赖主机阻断。
    BlockedByDependency,
    /// 高优先级恢复升档。
    Promote,
    /// 人工强制锁定端点。
    Forced,
    /// 动态更新端点配置导致原 Active 移除。
    ConfigChanged,
}

/// 切换记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchRecord {
    /// 原 Active。
    pub from: Option<usize>,
    /// 新 Active。
    pub to: usize,
    /// 原因。
    pub reason: SwitchReason,
    /// 单调时钟时刻。
    pub at: Instant,
    /// 触发升档的连续探测成功次数；非 Promote 原因填 0。
    pub probe_streak: u32,
}

/// 信道状态快照。
#[derive(Clone, Debug)]
pub struct ChannelStatus {
    /// 状态。
    pub state: ChannelState,
    /// Active 端点下标。
    pub active: Option<usize>,
    /// Standby 端点下标。
    pub standby: Option<usize>,
    /// 当前人工强制锁定的端点 id；`None` 表示自动优先级选路。
    pub forced_endpoint: Option<String>,
    /// 端点状态。
    pub endpoints: Vec<EndpointStatus>,
    /// 最近切换。
    pub last_switch: Option<SwitchRecord>,
    /// 切换次数。
    pub switches: u64,
    /// 当前会话 id。
    pub session_id: Option<SessionId>,
    /// 当前 Standby 连续探测成功次数。
    pub probe_streak: u32,
}

impl ChannelStatus {
    /// 返回当前 Active 端点的 id。
    pub fn active_endpoint_id(&self) -> Option<&str> {
        self.active
            .and_then(|i| self.endpoints.get(i))
            .map(|e| e.id.as_str())
    }

    /// 返回当前 Standby 端点的 id。
    pub fn standby_endpoint_id(&self) -> Option<&str> {
        self.standby
            .and_then(|i| self.endpoints.get(i))
            .map(|e| e.id.as_str())
    }
}

enum Command {
    ClipboardRoute {
        reply: oneshot::Sender<Option<ClipboardRoute>>,
    },
    Call(CallJob),
    UpdateEndpoints {
        endpoints: Vec<EndpointSpec>,
        ack: oneshot::Sender<()>,
    },
    ForceEndpoint {
        id: Option<String>,
        ack: oneshot::Sender<Result<(), ForceEndpointError>>,
    },
    Shutdown,
}

struct CallJob {
    req: Request,
    tx: oneshot::Sender<Result<RpcResult, CallError>>,
    permit: tokio::sync::OwnedSemaphorePermit,
}

enum Internal {
    Connected {
        conn_id: u64,
        result: Result<ControlClient, ConnectError>,
        // 成功 Hello 的串行锁 guard：actor 处理完该消息（采纳或关闭）才释放。
        hello_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    },
    ConnClosed {
        conn_id: u64,
    },
    ProbeResult {
        conn_id: u64,
        ok: bool,
    },
    CallDone {
        id: RequestId,
        conn_id: u64,
        result: Result<RpcResult, CallError>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    Idle,
    Connecting,
    Connected,
    SkippedUnreachable,
    SkippedBlocked,
}

struct Slot {
    kind: SlotKind,
    conn_id: Option<u64>,
    client: Option<Arc<ControlClient>>,
    connect_task: Option<tokio::task::AbortHandle>,
    egress_name: Option<String>,
    backoff: Backoff,
    next_attempt: Option<Instant>,
    last_error: Option<ErrorCode>,
    /// 建连时使用的 keep-alive；大于 params.keep_alive 的 Standby 提升后需要应用层 ping。
    keep_alive: Duration,
}

impl Slot {
    fn new(params: &ChannelParams) -> Self {
        Self {
            kind: SlotKind::Idle,
            conn_id: None,
            client: None,
            connect_task: None,
            egress_name: None,
            backoff: Backoff::new(params.backoff_initial, params.backoff_max),
            next_attempt: None,
            last_error: None,
            keep_alive: Duration::ZERO,
        }
    }

    fn abort_connect(&mut self) {
        if let Some(task) = self.connect_task.take() {
            task.abort();
        }
    }
}

struct Inflight {
    req: Request,
    tx: Option<oneshot::Sender<Result<RpcResult, CallError>>>,
    attempt_conn_id: Option<u64>,
    task: Option<tokio::task::AbortHandle>,
    deadline: Instant,
    /// 信道在途许可随条目持有：响应、UnknownOutcome、超时或关停移除条目时释放。
    _permit: tokio::sync::OwnedSemaphorePermit,
}

/// 会话共享状态：actor、连接尝试与排序器共用。
struct SharedSession {
    session: Option<SessionId>,
    last_seq: u64,
    /// 是否已收到本会话的基线快照；未收齐前事件不可信、不得带 resume 重连。
    baseline: bool,
    /// actor 维护：当前是否有 Active；无 Active 时允许采用新会话。
    has_active: bool,
}

type SharedSessionRef = Arc<StdMutex<SharedSession>>;

/// 当前 Active 控制会话对应的剪贴板数据连接路由。
pub struct ClipboardRoute {
    /// 数据连接参数。
    pub options: ConnectOptions,
    /// 控制会话 id。
    pub session_id: SessionId,
    /// 服务端实例 id。
    pub instance_id: InstanceId,
    /// Active 控制连接本体：数据面传输期间必须保持存活，
    /// 控制断开即失去授权上下文（ticket 绑定会话）。
    control: quinn::Connection,
}

impl ClipboardRoute {
    /// 控制连接仍然存活。
    pub fn is_live(&self) -> bool {
        self.control.close_reason().is_none()
    }

    /// 等待控制连接关闭。
    pub async fn closed(&self) {
        let _ = self.control.closed().await;
    }
}

/// 信道句柄。
#[derive(Clone)]
pub struct ChannelHandle {
    tx: mpsc::Sender<Command>,
    status: watch::Receiver<ChannelStatus>,
    inflight_permits: Arc<Semaphore>,
    task: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl ChannelHandle {
    /// 调用 Active；在途上限 32，背压等待。
    pub async fn call(&self, call: RpcCall, delivery: Delivery) -> Result<RpcResult, CallError> {
        let permit = self
            .inflight_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CallError::Closed)?;
        let req = Request {
            request_id: RequestId::from(rand::random::<[u8; 16]>()),
            delivery,
            call,
        };
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::Call(CallJob { req, tx, permit }))
            .await
            .map_err(|_| CallError::Closed)?;
        rx.await.map_err(|_| CallError::Closed)?
    }
    /// 查询当前 Active 的剪贴板数据连接路由；无 Active 或对端未声明能力时为 `None`。
    pub async fn clipboard_route(&self) -> Option<ClipboardRoute> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Command::ClipboardRoute { reply }).await.ok()?;
        rx.await.ok()?
    }

    /// 状态订阅。
    pub fn status(&self) -> watch::Receiver<ChannelStatus> {
        self.status.clone()
    }
    /// 动态更新端点集合；未受影响的已连接端点保持连接不断，被移除或变更目标的端点安全关闭。
    pub async fn update_endpoints(&self, eps: Vec<EndpointSpec>) -> Result<(), CallError> {
        let (ack, rx) = oneshot::channel();
        self.tx
            .send(Command::UpdateEndpoints {
                endpoints: eps,
                ack,
            })
            .await
            .map_err(|_| CallError::Closed)?;
        rx.await.map_err(|_| CallError::Closed)
    }
    /// 强制切换到指定端点（`Some(id)`）或解除强制恢复自动优先级选路（`None`）。
    pub async fn force_endpoint(&self, id: Option<String>) -> Result<(), ForceEndpointError> {
        let (ack, rx) = oneshot::channel();
        self.tx
            .send(Command::ForceEndpoint { id, ack })
            .await
            .map_err(|_| ForceEndpointError::ChannelClosed)?;
        rx.await.map_err(|_| ForceEndpointError::ChannelClosed)?
    }
    /// 优雅关闭：在关闭连接前尽力在 Active 上发送 `LeaseDisarm`（`ttl_ms = 0`）。
    pub async fn shutdown(self) {
        let _ = self.tx.send(Command::Shutdown).await;
        if let Some(task) = self.task.lock().await.take() {
            let _ = task.await;
        }
    }
}

fn availability(
    env: &dyn NetEnvironment,
    ep: &EndpointSpec,
) -> (bool, bool, LinkKind, Option<String>) {
    match env.egress(ep.addr) {
        Egress::NotReachableFromHere => (true, false, LinkKind::Wired, None),
        Egress::Interface { name, kind } => {
            let blocked = ep.via_host.as_ref().is_some_and(|h| !env.host_up(h));
            (false, blocked, kind, Some(name))
        }
    }
}

fn spawn_connect(
    cfg: Arc<ChannelConfig>,
    ep: EndpointSpec,
    conn_id: u64,
    delay: Duration,
    keep_alive: Duration,
    hello_lock: Arc<TokioMutex<()>>,
    shared_session: SharedSessionRef,
    internal: mpsc::Sender<Internal>,
) -> tokio::task::AbortHandle {
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let mut opts = ConnectOptions::new(ep.addr, cfg.identity.clone(), cfg.peer);
        opts.bind = ep.bind;
        opts.capabilities = cfg.capabilities.clone();
        opts.keep_alive = keep_alive;
        opts.connect_timeout = cfg.params.connect_timeout;
        opts.max_idle_timeout = cfg.params.max_idle_timeout;
        // Hello 串行化：成功者的 guard 随消息带回 actor，actor 采纳会话前
        // 下一个 Hello 拿不到锁——会话状态只在 actor 接受该尝试后才发布。
        let (result, hello_guard) = async {
            let quic = match connect_quic(&opts, ALPN_CONTROL).await {
                Ok(quic) => quic,
                Err(e) => return (Err(e), None),
            };
            let guard = hello_lock.clone().lock_owned().await;
            let resume = {
                let state = shared_session.lock().expect("session");
                match (state.session, state.baseline) {
                    (Some(session_id), true) => Some(Resume {
                        session_id,
                        last_event_seq: state.last_seq,
                    }),
                    // 基线快照未收齐：(S,0) 恢复会让服务端按增量补发，永远等不到快照；
                    // 不发 Hello 直接失败，退避后由 fail_active 清会话重走全新握手。
                    (Some(_), false) => {
                        quic.connection()
                            .close(0u32.into(), b"session baseline pending");
                        return (
                            Err(ConnectError::Protocol("session baseline pending".into())),
                            None,
                        );
                    }
                    (None, _) => None,
                }
            };
            match quic.hello(&opts, resume).await {
                Ok(client) => (Ok(client), Some(guard)),
                Err(e) => (Err(e), None),
            }
        }
        .await;
        let _ = internal
            .send(Internal::Connected {
                conn_id,
                result,
                hello_guard,
            })
            .await;
    })
    .abort_handle()
}

fn spawn_conn_closed_watcher(
    client: Arc<ControlClient>,
    conn_id: u64,
    internal: mpsc::Sender<Internal>,
) {
    tokio::spawn(async move {
        client.closed().await;
        let _ = internal.send(Internal::ConnClosed { conn_id }).await;
    });
}

fn spawn_call(
    client: Arc<ControlClient>,
    req: Request,
    conn_id: u64,
    internal: mpsc::Sender<Internal>,
) -> tokio::task::AbortHandle {
    tokio::spawn(async move {
        let result = async {
            let resp = client.send_request(req.clone()).await?;
            resp.outcome.map_err(CallError::Remote)
        }
        .await;
        let _ = internal
            .send(Internal::CallDone {
                id: req.request_id,
                conn_id,
                result,
            })
            .await;
    })
    .abort_handle()
}

fn spawn_probe(
    client: Arc<ControlClient>,
    conn_id: u64,
    timeout: Duration,
    internal: mpsc::Sender<Internal>,
) {
    tokio::spawn(async move {
        let fut = client.call(
            RpcCall::SessionPing(ws_proto::wire::rpc::SessionPingParams {}),
            Delivery::AtMostOnce,
        );
        let ok = matches!(tokio::time::timeout(timeout, fut).await, Ok(Ok(_)));
        let _ = internal.send(Internal::ProbeResult { conn_id, ok }).await;
    });
}

fn spawn_active_ping(
    client: Arc<ControlClient>,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if client
                .call(
                    RpcCall::SessionPing(ws_proto::wire::rpc::SessionPingParams {}),
                    Delivery::AtMostOnce,
                )
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(interval).await;
        }
    })
}

fn spawn_lease_loop(
    client: Arc<ControlClient>,
    ttl: Duration,
    renew: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if client.send_lease(ttl).await.is_err() {
                return;
            }
            tokio::time::sleep(renew).await;
        }
    })
}

/// 排序器输入消息。
struct SeqMsg {
    session_id: SessionId,
    instance_id: InstanceId,
    msg: Stream1Message,
}

fn spawn_stream1_forwarder(
    client: Arc<ControlClient>,
    session_id: SessionId,
    tx: mpsc::Sender<SeqMsg>,
) {
    let instance_id = client.server_hello().instance_id;
    tokio::spawn(async move {
        let Some(mut rx) = client.take_stream1().await else {
            return;
        };
        while let Some(msg) = rx.recv().await {
            if tx
                .send(SeqMsg {
                    session_id,
                    instance_id,
                    msg,
                })
                .await
                .is_err()
            {
                return;
            }
        }
    });
}

async fn sequencer(
    mut rx: mpsc::Receiver<SeqMsg>,
    shared: SharedSessionRef,
    consumer: mpsc::Sender<ChannelEvent>,
) {
    while let Some(item) = rx.recv().await {
        let out = {
            let mut state = shared.lock().expect("session");
            if state.session != Some(item.session_id) {
                continue;
            }
            match item.msg {
                Stream1Message::Event(e) => {
                    if !state.baseline {
                        // 基线快照之前的事件不交付、不推进序号。
                        None
                    } else if e.seq == state.last_seq + 1 {
                        state.last_seq = e.seq;
                        // ClipOffer 在排序器内直接用该消息的已认证会话/实例构造证明。
                        if matches!(e.body, ws_proto::wire::event::EventBody::ClipOffer(_)) {
                            let ws_proto::wire::event::EventBody::ClipOffer(offer) = e.body else {
                                unreachable!("matched above")
                            };
                            Some(ChannelEvent::ClipboardOffer {
                                offer,
                                session: item.session_id,
                                instance: item.instance_id,
                            })
                        } else {
                            Some(ChannelEvent::Event(e))
                        }
                    } else {
                        if e.seq > state.last_seq + 1 {
                            tracing::warn!(
                                seq = e.seq,
                                last = state.last_seq,
                                "event sequence gap; dropping"
                            );
                        }
                        None
                    }
                }
                Stream1Message::Snapshot(s) => {
                    if s.seq >= state.last_seq {
                        state.last_seq = s.seq;
                        state.baseline = true;
                        Some(ChannelEvent::Snapshot(s))
                    } else {
                        None
                    }
                }
            }
        };
        if let Some(out) = out
            && consumer.send(out).await.is_err()
        {
            return;
        }
    }
}

fn make_status(
    env: &dyn NetEnvironment,
    endpoints: &[EndpointSpec],
    slots: &[Slot],
    state: ChannelState,
    active: Option<usize>,
    standby: Option<usize>,
    forced_endpoint: Option<String>,
    last_switch: Option<SwitchRecord>,
    switches: u64,
    session_id: Option<SessionId>,
    probe_streak: u32,
) -> ChannelStatus {
    let ep_statuses = endpoints
        .iter()
        .enumerate()
        .map(|(i, ep)| {
            let (nr, blocked, kind, egress_name) = availability(env, ep);
            EndpointStatus {
                id: ep.id.clone(),
                not_reachable_from_here: nr || slots[i].kind == SlotKind::SkippedUnreachable,
                blocked_by_dependency: blocked || slots[i].kind == SlotKind::SkippedBlocked,
                last_error: slots[i].last_error,
                kind,
                egress_interface: slots[i].egress_name.clone().or(egress_name),
            }
        })
        .collect();
    ChannelStatus {
        state,
        active,
        standby,
        forced_endpoint,
        endpoints: ep_statuses,
        last_switch,
        switches,
        session_id,
        probe_streak,
    }
}

/// 启动信道管理器。
/// actor 全部状态：失效切换、升档、连接评估的唯一事实来源。
struct Actor {
    cfg: Arc<ChannelConfig>,
    endpoints: Vec<EndpointSpec>,
    slots: Vec<Slot>,
    active: Option<usize>,
    standby: Option<usize>,
    forced_endpoint: Option<String>,
    inflight: HashMap<RequestId, Inflight>,
    switches: u64,
    last_switch: Option<SwitchRecord>,
    last_switch_at: Instant,
    /// 当前 Active 接任时刻；存活窗口从接任起算，不用被接任前的 Standby 静默期污染。
    active_since: Instant,
    state: ChannelState,
    gate: PromotionGate,
    next_probe: Option<Instant>,
    probe_streak: u32,
    next_conn_id: u64,
    active_tasks: HashMap<usize, Vec<tokio::task::JoinHandle<()>>>,
    /// 按优先级排序的端点下标。
    order: Vec<usize>,
    internal: mpsc::Sender<Internal>,
    hello_lock: Arc<TokioMutex<()>>,
    shared_session: SharedSessionRef,
    seq_tx: mpsc::Sender<SeqMsg>,
    status_tx: watch::Sender<ChannelStatus>,
}

impl Actor {
    fn publish(&self) {
        let session_id = self.shared_session.lock().expect("session").session;
        let _ = self.status_tx.send(make_status(
            self.cfg.env.as_ref(),
            &self.endpoints,
            &self.slots,
            self.state,
            self.active,
            self.standby,
            self.forced_endpoint.clone(),
            self.last_switch.clone(),
            self.switches,
            session_id,
            self.probe_streak,
        ));
    }

    fn set_has_active(&self, value: bool) {
        self.shared_session.lock().expect("session").has_active = value;
    }

    fn is_forced_index(&self, index: usize) -> bool {
        self.forced_endpoint
            .as_deref()
            .is_some_and(|fid| self.endpoints.get(index).is_some_and(|e| e.id == fid))
    }

    fn clipboard_route(&self) -> Option<ClipboardRoute> {
        let index = self.active?;
        let slot = self.slots.get(index)?;
        if slot.kind != SlotKind::Connected {
            return None;
        }
        let client = slot.client.as_ref()?;
        if client.connection().close_reason().is_some() {
            return None;
        }
        let hello = client.server_hello();
        // 注意：这里只看远端协商能力；本端 clipboard.enabled 由 Coordinator
        // 在合格主机判定中独立执行（status.supported 语义 = 远端 advertised + 后端可用）。
        if !hello.capabilities.contains(&Capability::Clipboard) {
            return None;
        }
        let ep = self.endpoints.get(index)?;
        let mut options = ConnectOptions::new(ep.addr, self.cfg.identity.clone(), self.cfg.peer);
        options.bind = ep.bind;
        options.capabilities = self.cfg.capabilities.clone();
        options.keep_alive = self.cfg.params.keep_alive;
        options.connect_timeout = self.cfg.params.connect_timeout;
        options.max_idle_timeout = self.cfg.params.max_idle_timeout;
        options.stream_receive_window = Some(512 * 1024);
        options.receive_window = Some(1024 * 1024);
        options.max_concurrent_bidi_streams = Some(0);
        options.max_concurrent_uni_streams = Some(0);
        Some(ClipboardRoute {
            options,
            session_id: hello.session_id,
            instance_id: hello.instance_id,
            control: client.connection().clone(),
        })
    }

    fn conn_index(&self, conn_id: u64) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.conn_id == Some(conn_id) && s.kind == SlotKind::Connected)
    }

    fn connecting_index(&self, conn_id: u64) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.conn_id == Some(conn_id) && s.kind == SlotKind::Connecting)
    }

    fn start_connect(&mut self, index: usize, delay: Duration, keep_alive: Duration) {
        let conn_id = self.next_conn_id;
        self.next_conn_id += 1;
        self.slots[index].abort_connect();
        self.slots[index].kind = SlotKind::Connecting;
        self.slots[index].conn_id = Some(conn_id);
        self.slots[index].keep_alive = keep_alive;
        self.slots[index].next_attempt = None;
        let task = spawn_connect(
            self.cfg.clone(),
            self.endpoints[index].clone(),
            conn_id,
            delay,
            keep_alive,
            self.hello_lock.clone(),
            self.shared_session.clone(),
            self.internal.clone(),
        );
        self.slots[index].connect_task = Some(task);
    }

    /// Standby 槽位变空或被替换后：重新评估所有 Idle 端点的补建时刻。
    fn rebuild_standby(&mut self, now: Instant) {
        for index in 0..self.slots.len() {
            if Some(index) == self.active || self.slots[index].kind != SlotKind::Idle {
                continue;
            }
            // 无 Active（如主备经同一 via_host 同时失效）、当前端点为人工强制目标、
            // 或其优先级高于现有 Standby 时参与补建。
            let better = self.active.is_none()
                || self.is_forced_index(index)
                || self
                    .standby
                    .is_none_or(|sb| self.endpoints[index].priority < self.endpoints[sb].priority);
            let (nr, blocked, _, _) = availability(self.cfg.env.as_ref(), &self.endpoints[index]);
            if better && !nr && !blocked && self.slots[index].next_attempt.is_none() {
                self.slots[index].next_attempt = Some(now);
            }
        }
    }

    /// 启动 Active 角色任务：租约流总是开；应用层 ping 只在建连 keep-alive 大于参数时（Standby 提升）启动。
    fn spawn_active_tasks(&mut self, index: usize) {
        let Some(client) = self.slots[index].client.clone() else {
            return;
        };
        let mut tasks = Vec::new();
        if self.slots[index].keep_alive > self.cfg.params.keep_alive {
            tasks.push(spawn_active_ping(
                client.clone(),
                self.cfg.params.keep_alive,
            ));
        }
        tasks.push(spawn_lease_loop(
            client,
            self.cfg.params.lease_ttl,
            self.cfg.params.lease_renew,
        ));
        self.active_tasks.insert(index, tasks);
    }

    fn stop_active_tasks(&mut self, index: usize) {
        if let Some(tasks) = self.active_tasks.remove(&index) {
            for t in tasks {
                t.abort();
            }
        }
    }

    /// 连接 conn_id 失效：中止其在途任务；at_most_once 以 UnknownOutcome 结束，
    /// 其余回到未发出状态等待 dispatch_pending 重发。
    fn fail_conn_inflight(&mut self, conn_id: u64) {
        let ids: Vec<RequestId> = self.inflight.keys().copied().collect();
        for id in ids {
            let dominated = self
                .inflight
                .get(&id)
                .is_some_and(|i| i.attempt_conn_id == Some(conn_id));
            if !dominated {
                continue;
            }
            if let Some(infl) = self.inflight.get_mut(&id)
                && let Some(task) = infl.task.take()
            {
                task.abort();
            }
            let at_most_once = self
                .inflight
                .get(&id)
                .is_some_and(|i| i.req.delivery == Delivery::AtMostOnce);
            if at_most_once {
                if let Some(mut done) = self.inflight.remove(&id)
                    && let Some(tx) = done.tx.take()
                {
                    let _ = tx.send(Err(CallError::UnknownOutcome));
                }
            } else if let Some(infl) = self.inflight.get_mut(&id) {
                infl.attempt_conn_id = None;
                infl.task = None;
            }
        }
    }

    /// 把未发出的在途请求发到当前 Active；保留原 request_id（服务端按 id 去重）。
    fn dispatch_pending(&mut self) {
        let Some(ai) = self.active else { return };
        let Some(client) = self.slots[ai].client.clone() else {
            return;
        };
        let cid = self.slots[ai].conn_id.unwrap_or(0);
        let ids: Vec<RequestId> = self.inflight.keys().copied().collect();
        for id in ids {
            let unsent = self
                .inflight
                .get(&id)
                .is_some_and(|i| i.attempt_conn_id.is_none());
            if !unsent {
                continue;
            }
            // 未发出的条目若调用方已取消（tx 被取走或已关闭）：移除而非发出，
            // 条目移除即归还许可；已发出的保留到结果或截止。
            let cancelled = self
                .inflight
                .get(&id)
                .is_none_or(|i| i.tx.as_ref().is_none_or(|tx| tx.is_closed()));
            if cancelled {
                self.inflight.remove(&id);
                continue;
            }
            if let Some(infl) = self.inflight.get_mut(&id) {
                infl.attempt_conn_id = Some(cid);
                infl.task = Some(spawn_call(
                    client.clone(),
                    infl.req.clone(),
                    cid,
                    self.internal.clone(),
                ));
            }
        }
    }

    /// 唯一失效切换路径：ConnClosed / 存活超时 / 出口变化 / 依赖阻断统一走这里。
    fn fail_active(&mut self, reason: SwitchReason, now: Instant) {
        let Some(ai) = self.active else { return };
        let failed_conn = self.slots[ai].conn_id;
        self.stop_active_tasks(ai);
        if let Some(c) = self.slots[ai].client.take() {
            c.close();
        }
        if self.slots[ai].kind == SlotKind::Connected {
            self.slots[ai].kind = SlotKind::Idle;
            self.slots[ai].next_attempt = Some(now);
        }
        let failed_conn_id = self.slots[ai].conn_id;
        self.slots[ai].conn_id = None;
        let from = self.active;
        let _ = failed_conn;
        // 失效连接的在途：任务中止；at_most_once 结束，其余改回未发出。
        if let Some(cid) = failed_conn_id {
            self.fail_conn_inflight(cid);
        }
        // 基线快照未收齐时丢连接：resume 没有意义，清会话让下次全新 Hello 拿快照。
        {
            let mut shared = self.shared_session.lock().expect("session");
            if !shared.baseline {
                shared.session = None;
                shared.last_seq = 0;
            }
        }

        if let Some(sb) = self.standby.filter(|s| self.slots[*s].client.is_some()) {
            self.active = Some(sb);
            self.standby = None;
            self.switches += 1;
            self.last_switch_at = now;
            self.last_switch = Some(SwitchRecord {
                from,
                to: sb,
                reason,
                at: now,
                probe_streak: 0,
            });
            self.gate.reset();
            self.probe_streak = 0;
            self.next_probe = None;
            self.active_since = now;
            self.spawn_active_tasks(sb);
            self.dispatch_pending();
            self.set_has_active(true);
        } else {
            self.active = None;
            self.standby = None;
            self.state = ChannelState::Connecting;
            self.set_has_active(false);
        }
        // 补建 Standby / 重连。
        self.rebuild_standby(now);
        self.publish();
    }

    /// 升档：Standby 更优且探测门禁通过。
    fn promote(&mut self, now: Instant) {
        let (Some(ai), Some(sb)) = (self.active, self.standby) else {
            return;
        };
        let from = self.active;
        let streak = self.probe_streak;
        self.stop_active_tasks(ai);
        self.active = Some(sb);
        self.standby = Some(ai);
        self.switches += 1;
        self.last_switch_at = now;
        self.last_switch = Some(SwitchRecord {
            from,
            to: sb,
            reason: SwitchReason::Promote,
            at: now,
            probe_streak: streak,
        });
        self.active_since = now;
        self.gate.reset();
        self.probe_streak = 0;
        self.next_probe = None;
        self.spawn_active_tasks(sb);
        // 原 Active 上的在途请求继续等，不重发。
        self.publish();
    }

    /// 丢弃建连成功的 client 前解除会话楔死：基线未齐时只有创建该会话的
    /// 尝试可能持有它，丢弃即无人交付基线，必须清会话让下次全新握手。
    fn release_owned_session(&self, client: &ControlClient) {
        let mut shared = self.shared_session.lock().expect("session");
        if !shared.baseline && shared.session == Some(client.server_hello().session_id) {
            shared.session = None;
            shared.last_seq = 0;
        }
    }

    /// 采纳成功 Hello 的会话（actor 是唯一发布者）：None → 采用；
    /// 不同会话 + 有 Active → 拒绝；不同 + 无 Active → 采用；相同 → 无操作。
    fn adopt_session(&self, client: &ControlClient) -> bool {
        let hello_session = client.server_hello().session_id;
        let mut shared = self.shared_session.lock().expect("session");
        match shared.session {
            None => {
                shared.session = Some(hello_session);
                shared.last_seq = 0;
                shared.baseline = false;
            }
            Some(current) if current != hello_session => {
                if shared.has_active {
                    return false;
                }
                // 无 Active：服务端重启或会话过期，采用新会话，排序器由随后的快照重新开始。
                shared.session = Some(hello_session);
                shared.last_seq = 0;
                shared.baseline = false;
            }
            _ => {}
        }
        true
    }

    fn on_connected(
        &mut self,
        conn_id: u64,
        result: Result<ControlClient, ConnectError>,
        hello_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
        now: Instant,
    ) {
        // guard 存活到本函数返回：下一个 Hello 在 actor 处理完之后才开始。
        let _hello_guard = hello_guard;
        let Some(index) = self.connecting_index(conn_id) else {
            if let Ok(client) = result {
                self.release_owned_session(&client);
                client.close();
            }
            return;
        };
        self.slots[index].connect_task = None;
        // 先采纳会话：与 Active 冲突的按 session mismatch 走既有 Err 分支。
        let result = match result {
            Ok(client) if !self.adopt_session(&client) => {
                client.close();
                Err(ConnectError::Protocol("session mismatch".into()))
            }
            other => other,
        };
        match result {
            Ok(client) => {
                self.slots[index].backoff.reset();
                self.slots[index].last_error = None;
                let (_, _, _, egress_name) =
                    availability(self.cfg.env.as_ref(), &self.endpoints[index]);
                self.slots[index].egress_name = egress_name;
                let client = Arc::new(client);
                spawn_conn_closed_watcher(client.clone(), conn_id, self.internal.clone());
                if let Some(session_id) = self.shared_session.lock().expect("session").session
                    && session_id == client.server_hello().session_id
                {
                    spawn_stream1_forwarder(client.clone(), session_id, self.seq_tx.clone());
                }
                self.slots[index].kind = SlotKind::Connected;
                self.slots[index].client = Some(client.clone());
                self.slots[index].conn_id = Some(conn_id);

                if self.active.is_none() {
                    self.active = Some(index);
                    self.state = ChannelState::Active;
                    self.switches += 1;
                    self.last_switch_at = now;
                    self.last_switch = Some(SwitchRecord {
                        from: None,
                        to: index,
                        reason: if self.is_forced_index(index) {
                            SwitchReason::Forced
                        } else {
                            SwitchReason::Initial
                        },
                        at: now,
                        probe_streak: 0,
                    });
                    self.set_has_active(true);
                    self.active_since = now;
                    self.spawn_active_tasks(index);
                    self.dispatch_pending();
                    self.rebuild_standby(now);
                } else if Some(index) != self.active && self.is_forced_index(index) {
                    // 人工强制端点建连成功：立即接任 Active，原 Active 降为 Standby，原 Standby 关闭。
                    if let Some(old_sb) = self.standby.take()
                        && old_sb != index
                    {
                        if let Some(c) = self.slots[old_sb].client.take() {
                            c.close();
                        }
                        let old_conn = self.slots[old_sb].conn_id;
                        self.slots[old_sb].kind = SlotKind::Idle;
                        self.slots[old_sb].conn_id = None;
                        if let Some(cid) = old_conn {
                            self.fail_conn_inflight(cid);
                        }
                    }
                    let old_active = self.active;
                    if let Some(ai) = old_active {
                        self.stop_active_tasks(ai);
                    }
                    self.active = Some(index);
                    self.standby = old_active;
                    self.state = ChannelState::Active;
                    self.switches += 1;
                    self.last_switch_at = now;
                    self.last_switch = Some(SwitchRecord {
                        from: old_active,
                        to: index,
                        reason: SwitchReason::Forced,
                        at: now,
                        probe_streak: 0,
                    });
                    self.gate.reset();
                    self.probe_streak = 0;
                    self.next_probe = None;
                    self.active_since = now;
                    self.spawn_active_tasks(index);
                    self.dispatch_pending();
                    self.set_has_active(true);
                } else if Some(index) != self.active {
                    let better = self.standby.is_none_or(|sb| {
                        self.endpoints[index].priority < self.endpoints[sb].priority
                    });
                    if better {
                        if let Some(old) = self.standby {
                            if let Some(c) = self.slots[old].client.take() {
                                c.close();
                            }
                            let old_conn = self.slots[old].conn_id;
                            self.slots[old].kind = SlotKind::Idle;
                            self.slots[old].conn_id = None;
                            if let Some(cid) = old_conn {
                                self.fail_conn_inflight(cid);
                                self.dispatch_pending();
                            }
                        }
                        self.standby = Some(index);
                        self.gate.reset();
                        self.probe_streak = 0;
                        self.next_probe = if self.forced_endpoint.is_none() {
                            Some(now + self.cfg.params.probe_interval)
                        } else {
                            None
                        };
                        self.rebuild_standby(now);
                    } else {
                        self.release_owned_session(&client);
                        client.close();
                        self.slots[index].kind = SlotKind::Idle;
                        self.slots[index].client = None;
                        self.slots[index].conn_id = None;
                    }
                }
                self.publish();
            }
            Err(err) => {
                self.slots[index].last_error = Some(err.code());
                self.slots[index].kind = SlotKind::Idle;
                self.slots[index].conn_id = None;
                let delay = self.slots[index].backoff.next_delay();
                self.slots[index].next_attempt = Some(now + delay);
                self.publish();
            }
        }
    }

    fn on_conn_closed(&mut self, conn_id: u64, now: Instant) {
        let Some(index) = self.conn_index(conn_id) else {
            return;
        };
        if Some(index) == self.active {
            self.fail_active(SwitchReason::ConnectionLost, now);
        } else {
            self.slots[index].client = None;
            self.slots[index].kind = SlotKind::Idle;
            self.slots[index].conn_id = None;
            self.slots[index].next_attempt = Some(now);
            self.fail_conn_inflight(conn_id);
            self.dispatch_pending();
            if Some(index) == self.standby {
                self.standby = None;
                self.gate.reset();
                self.probe_streak = 0;
                self.rebuild_standby(now);
            }
            self.publish();
        }
    }

    fn on_probe_result(&mut self, conn_id: u64, ok: bool, now: Instant) {
        if self.forced_endpoint.is_some() {
            self.probe_streak = 0;
            self.next_probe = None;
            return;
        }
        let Some(sb) = self.standby else { return };
        if self.slots[sb].conn_id != Some(conn_id) {
            return;
        }
        if ok {
            self.probe_streak += 1;
        } else {
            self.probe_streak = 0;
        }
        // 探测串行：上一次完成（成功或超时）后再隔 probe_interval 发下一次，
        // 同一时刻至多一个在途探测；K 次连续成功因此需要至少 (K-1) x interval 的连续可达。
        if self.gate.probe(ok, now, self.last_switch_at)
            && self
                .active
                .is_some_and(|ai| self.endpoints[sb].priority < self.endpoints[ai].priority)
        {
            self.publish();
            self.promote(now);
        } else {
            self.next_probe = Some(now + self.cfg.params.probe_interval);
            self.publish();
        }
    }

    fn on_call_done(&mut self, id: RequestId, conn_id: u64, result: Result<RpcResult, CallError>) {
        // 本地失败一律忽略：连接失效路径拥有这些请求（client 保证本地失败即连接将关闭）。
        if result
            .as_ref()
            .err()
            .is_some_and(|e: &CallError| e.is_local_failure())
        {
            let _ = conn_id;
            return;
        }
        // 远端响应先到先得（重发后旧连接的迟到响应也算数），其余结果随任务中止丢弃。
        if let Some(mut infl) = self.inflight.remove(&id) {
            if let Some(task) = infl.task.take() {
                task.abort();
            }
            if let Some(tx) = infl.tx.take() {
                let _ = tx.send(result);
            }
        }
    }

    fn on_call(&mut self, job: CallJob, now: Instant) {
        // 调用方已取消（超时放弃）：直接丢弃，许可随 job 归还。
        if job.tx.is_closed() {
            return;
        }
        let id = job.req.request_id;
        let deadline = now + self.cfg.params.rpc_timeout;
        self.inflight.insert(
            id,
            Inflight {
                req: job.req.clone(),
                tx: Some(job.tx),
                attempt_conn_id: None,
                task: None,
                deadline,
                _permit: job.permit,
            },
        );
        if let Some(ai) = self.active
            && let Some(client) = self.slots[ai].client.clone()
        {
            let conn_id = self.slots[ai].conn_id.unwrap_or(0);
            let task = spawn_call(client, job.req, conn_id, self.internal.clone());
            if let Some(infl) = self.inflight.get_mut(&id) {
                infl.attempt_conn_id = Some(conn_id);
                infl.task = Some(task);
            }
        }
    }

    fn on_update_endpoints(&mut self, new_eps: Vec<EndpointSpec>, now: Instant) {
        let old_endpoints = std::mem::take(&mut self.endpoints);
        let old_slots = std::mem::take(&mut self.slots);
        let mut old_active_tasks = std::mem::take(&mut self.active_tasks);
        let old_active = self.active.take();
        let old_standby = self.standby.take();

        let mut old_slots_opt: Vec<Option<Slot>> = old_slots.into_iter().map(Some).collect();
        let mut new_slots: Vec<Slot> = Vec::with_capacity(new_eps.len());
        let mut new_active: Option<usize> = None;
        let mut new_standby: Option<usize> = None;
        let mut new_active_tasks: HashMap<usize, Vec<tokio::task::JoinHandle<()>>> = HashMap::new();

        for (new_idx, ep) in new_eps.iter().enumerate() {
            // 连接身份按 (id, addr, bind, via_host) 匹配；仅改 priority 不打断既有连接。
            let matched = old_endpoints.iter().enumerate().find(|(old_idx, old_ep)| {
                old_slots_opt[*old_idx].is_some()
                    && old_ep.id == ep.id
                    && old_ep.addr == ep.addr
                    && old_ep.bind == ep.bind
                    && old_ep.via_host == ep.via_host
            });
            if let Some((old_idx, _)) = matched {
                let slot = old_slots_opt[old_idx].take().expect("matched slot");
                new_slots.push(slot);
                if old_active == Some(old_idx) {
                    new_active = Some(new_idx);
                    if let Some(tasks) = old_active_tasks.remove(&old_idx) {
                        new_active_tasks.insert(new_idx, tasks);
                    }
                }
                if old_standby == Some(old_idx) {
                    new_standby = Some(new_idx);
                }
            } else {
                let mut slot = Slot::new(&self.cfg.params);
                let (nr, blocked, _, _) = availability(self.cfg.env.as_ref(), ep);
                if nr {
                    slot.kind = SlotKind::SkippedUnreachable;
                } else if blocked {
                    slot.kind = SlotKind::SkippedBlocked;
                } else {
                    slot.kind = SlotKind::Idle;
                    slot.next_attempt = Some(now);
                }
                new_slots.push(slot);
            }
        }

        // 关闭并清理所有被移除或目标地址变更的旧端点，杜绝连接/任务泄漏。
        for (old_idx, slot_opt) in old_slots_opt.into_iter().enumerate() {
            if let Some(tasks) = old_active_tasks.remove(&old_idx) {
                for t in tasks {
                    t.abort();
                }
            }
            if let Some(mut old_slot) = slot_opt {
                old_slot.abort_connect();
                if let Some(c) = old_slot.client.take() {
                    c.close();
                }
                if let Some(cid) = old_slot.conn_id.take() {
                    self.fail_conn_inflight(cid);
                }
            }
        }

        // 若被强制锁定的端点已不在新列表，自动解除强制。
        if let Some(ref fid) = self.forced_endpoint
            && !new_eps.iter().any(|e| &e.id == fid)
        {
            self.forced_endpoint = None;
        }

        let mut order: Vec<usize> = (0..new_eps.len()).collect();
        order.sort_by_key(|i| new_eps[*i].priority);
        self.endpoints = new_eps;
        self.slots = new_slots;
        self.active = new_active;
        self.standby = new_standby;
        self.active_tasks = new_active_tasks;
        self.order = order;

        // 若原 Active 被移除：立即切换至保留的 Standby，否则回到 Connecting。
        if old_active.is_some() && self.active.is_none() {
            {
                let mut shared = self.shared_session.lock().expect("session");
                if !shared.baseline {
                    shared.session = None;
                    shared.last_seq = 0;
                }
            }
            if let Some(sb) = self.standby.filter(|s| self.slots[*s].client.is_some()) {
                self.active = Some(sb);
                self.standby = None;
                self.state = ChannelState::Active;
                self.switches += 1;
                self.last_switch_at = now;
                self.last_switch = Some(SwitchRecord {
                    from: old_active,
                    to: sb,
                    reason: SwitchReason::ConfigChanged,
                    at: now,
                    probe_streak: 0,
                });
                self.gate.reset();
                self.probe_streak = 0;
                self.next_probe = None;
                self.active_since = now;
                self.spawn_active_tasks(sb);
                self.dispatch_pending();
                self.set_has_active(true);
            } else {
                self.active = None;
                self.standby = None;
                self.state = if self.endpoints.is_empty() {
                    ChannelState::Disconnected
                } else {
                    ChannelState::Connecting
                };
                self.set_has_active(false);
            }
        }

        // 重算 Standby 补建与升档探测。
        self.rebuild_standby(now);
        if self.forced_endpoint.is_none()
            && let (Some(ai), Some(sb)) = (self.active, self.standby)
            && self.endpoints[sb].priority < self.endpoints[ai].priority
            && self.next_probe.is_none()
        {
            self.gate.reset();
            self.probe_streak = 0;
            self.next_probe = Some(now + self.cfg.params.probe_interval);
        } else if self.standby.is_none() {
            self.next_probe = None;
            self.probe_streak = 0;
        }
        self.dispatch_pending();
        self.refresh_state();
        self.publish();
    }

    fn on_force_endpoint(
        &mut self,
        id: Option<String>,
        now: Instant,
    ) -> Result<(), ForceEndpointError> {
        match id {
            Some(target_id) => {
                let Some(target_idx) = self.endpoints.iter().position(|e| e.id == target_id) else {
                    return Err(ForceEndpointError::UnknownEndpoint(target_id));
                };
                self.forced_endpoint = Some(target_id);
                self.next_probe = None;
                self.gate.reset();
                self.probe_streak = 0;

                if self.active == Some(target_idx) {
                    self.publish();
                    return Ok(());
                }

                if self.slots[target_idx].kind == SlotKind::Connected
                    && self.slots[target_idx].client.is_some()
                {
                    let old_active = self.active;
                    if let Some(ai) = old_active {
                        self.stop_active_tasks(ai);
                    }
                    if let Some(old_sb) = self.standby.take()
                        && old_sb != target_idx
                        && Some(old_sb) != old_active
                    {
                        if let Some(c) = self.slots[old_sb].client.take() {
                            c.close();
                        }
                        let old_conn = self.slots[old_sb].conn_id;
                        self.slots[old_sb].kind = SlotKind::Idle;
                        self.slots[old_sb].conn_id = None;
                        if let Some(cid) = old_conn {
                            self.fail_conn_inflight(cid);
                        }
                    }
                    self.active = Some(target_idx);
                    self.standby = old_active;
                    self.state = ChannelState::Active;
                    self.switches += 1;
                    self.last_switch_at = now;
                    self.last_switch = Some(SwitchRecord {
                        from: old_active,
                        to: target_idx,
                        reason: SwitchReason::Forced,
                        at: now,
                        probe_streak: 0,
                    });
                    self.active_since = now;
                    self.spawn_active_tasks(target_idx);
                    self.dispatch_pending();
                    self.set_has_active(true);
                    self.publish();
                    return Ok(());
                }

                // 目标尚未连接：若可达且未被阻断则立即发起连接。
                let (nr, blocked, _, _) =
                    availability(self.cfg.env.as_ref(), &self.endpoints[target_idx]);
                if !nr && !blocked && self.slots[target_idx].kind != SlotKind::Connecting {
                    self.slots[target_idx].backoff.reset();
                    self.start_connect(target_idx, Duration::ZERO, self.cfg.params.keep_alive);
                }
                self.publish();
                Ok(())
            }
            None => {
                self.forced_endpoint = None;
                self.rebuild_standby(now);
                if let (Some(ai), Some(sb)) = (self.active, self.standby)
                    && self.endpoints[sb].priority < self.endpoints[ai].priority
                {
                    self.gate.reset();
                    self.probe_streak = 0;
                    self.next_probe = Some(now + self.cfg.params.probe_interval);
                }
                self.publish();
                Ok(())
            }
        }
    }

    fn on_env_changed(&mut self, now: Instant) {
        let mut active_down: Option<SwitchReason> = None;
        for index in 0..self.slots.len() {
            let (nr, blocked, _, egress_name) =
                availability(self.cfg.env.as_ref(), &self.endpoints[index]);
            let name_changed = self.slots[index].kind == SlotKind::Connected
                && egress_name != self.slots[index].egress_name;
            let down = nr || blocked || name_changed;
            match self.slots[index].kind {
                SlotKind::SkippedUnreachable | SlotKind::SkippedBlocked if !nr && !blocked => {
                    self.slots[index].kind = SlotKind::Idle;
                    self.slots[index].backoff.reset();
                    self.slots[index].next_attempt = Some(now);
                }
                SlotKind::Idle | SlotKind::Connecting | SlotKind::Connected if down => {
                    if Some(index) == self.active {
                        active_down = Some(if blocked {
                            SwitchReason::BlockedByDependency
                        } else {
                            SwitchReason::EgressDown
                        });
                    } else {
                        if let Some(c) = self.slots[index].client.take() {
                            c.close();
                        }
                        if Some(index) == self.standby {
                            self.standby = None;
                            self.gate.reset();
                            self.probe_streak = 0;
                        }
                        let old_conn = self.slots[index].conn_id;
                        self.slots[index].kind = if nr {
                            SlotKind::SkippedUnreachable
                        } else if blocked {
                            SlotKind::SkippedBlocked
                        } else {
                            // 仅网卡名变化（仍可达）：立即重连而非跳过。
                            SlotKind::Idle
                        };
                        if self.slots[index].kind == SlotKind::Idle {
                            self.slots[index].next_attempt = Some(now);
                        } else {
                            self.slots[index].next_attempt = None;
                        }
                        self.slots[index].conn_id = None;
                        if let Some(cid) = old_conn {
                            self.fail_conn_inflight(cid);
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(reason) = active_down {
            // Active 端点失效：确实不可达 / 被阻断才标记跳过；
            // 仅网卡名变化保持 Connected，fail_active 置 Idle + 立即重试。
            if let Some(ai) = self.active {
                let (nr, blocked, _, _) = availability(self.cfg.env.as_ref(), &self.endpoints[ai]);
                if nr {
                    self.slots[ai].kind = SlotKind::SkippedUnreachable;
                    self.slots[ai].next_attempt = None;
                } else if blocked {
                    self.slots[ai].kind = SlotKind::SkippedBlocked;
                    self.slots[ai].next_attempt = None;
                }
            }
            self.fail_active(reason, now);
        } else {
            self.dispatch_pending();
            self.rebuild_standby(now);
            self.publish();
        }
    }

    /// 定时器到期：存活判定、在途超时、端点重试、升档探测、Disconnected 判定。
    fn on_timer(&mut self, now: Instant) {
        if let Some(ai) = self.active {
            let expired = self.slots[ai].client.as_ref().is_some_and(|c| {
                now.duration_since(c.last_rx().max(self.active_since))
                    >= self.cfg.params.liveness_timeout
            });
            if expired {
                self.fail_active(SwitchReason::Liveness, now);
            }
        }
        // 在途超时。
        let expired_ids: Vec<RequestId> = self
            .inflight
            .iter()
            .filter(|(_, i)| i.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired_ids {
            if let Some(mut infl) = self.inflight.remove(&id) {
                if let Some(task) = infl.task.take() {
                    task.abort();
                }
                if let Some(tx) = infl.tx.take() {
                    let err = if infl.attempt_conn_id.is_some() {
                        if infl.req.delivery == Delivery::AtMostOnce {
                            CallError::UnknownOutcome
                        } else {
                            CallError::Timeout
                        }
                    } else if self.state == ChannelState::Disconnected {
                        let all_blocked = !self.slots.is_empty()
                            && self
                                .slots
                                .iter()
                                .all(|s| s.kind == SlotKind::SkippedBlocked);
                        let any_unreachable = self
                            .slots
                            .iter()
                            .any(|s| s.kind == SlotKind::SkippedUnreachable);
                        let all_skipped = !self.slots.is_empty()
                            && self.slots.iter().all(|s| {
                                matches!(
                                    s.kind,
                                    SlotKind::SkippedBlocked | SlotKind::SkippedUnreachable
                                )
                            });
                        if all_blocked {
                            CallError::NoRoute(ErrorCode::BlockedByDependency)
                        } else if all_skipped && any_unreachable {
                            CallError::NoRoute(ErrorCode::NotReachableFromHere)
                        } else {
                            CallError::Timeout
                        }
                    } else {
                        CallError::Timeout
                    };
                    let _ = tx.send(Err(err));
                }
            }
        }
        // 端点重试：只在需要时发起；不更优的端点不再周期重排。
        for index in 0..self.slots.len() {
            if self.slots[index].kind != SlotKind::Idle
                || !self.slots[index].next_attempt.is_some_and(|t| t <= now)
            {
                continue;
            }
            let (nr, blocked, _, _) = availability(self.cfg.env.as_ref(), &self.endpoints[index]);
            if nr || blocked {
                self.slots[index].next_attempt = None;
                continue;
            }
            if self.active.is_some() && !self.is_forced_index(index) {
                let better = self
                    .standby
                    .is_none_or(|sb| self.endpoints[index].priority < self.endpoints[sb].priority);
                if !better && Some(index) != self.active {
                    // 暂不需要：不周期重排，等 Standby 槽位变化时由 rebuild_standby 触发。
                    self.slots[index].next_attempt = None;
                    continue;
                }
            }
            let keep = if self.active.is_some() && !self.is_forced_index(index) {
                self.cfg.params.standby_keep_alive
            } else {
                self.cfg.params.keep_alive
            };
            self.start_connect(index, Duration::ZERO, keep);
        }
        // 升档探测：人工强制锁定时不探测；发出后不设 next_probe，由 on_probe_result 在完成时排下一次。
        if self.next_probe.is_some_and(|t| t <= now) {
            self.next_probe = None;
            if self.forced_endpoint.is_none()
                && let (Some(ai), Some(sb)) = (self.active, self.standby)
                && self.endpoints[sb].priority < self.endpoints[ai].priority
                && let (Some(client), Some(cid)) =
                    (self.slots[sb].client.clone(), self.slots[sb].conn_id)
            {
                spawn_probe(
                    client,
                    cid,
                    self.cfg.params.probe_interval,
                    self.internal.clone(),
                );
            }
        }
        self.refresh_state();
    }

    /// Disconnected 判定：无 Active 无 Standby，且所有端点被跳过或最近尝试失败。
    fn refresh_state(&mut self) {
        if self.active.is_none() {
            let any_alive = self
                .slots
                .iter()
                .any(|s| matches!(s.kind, SlotKind::Connected | SlotKind::Connecting));
            let all_dead = self.slots.iter().all(|s| {
                matches!(
                    s.kind,
                    SlotKind::SkippedUnreachable | SlotKind::SkippedBlocked
                ) || (s.kind == SlotKind::Idle && s.last_error.is_some())
            });
            let new_state = if any_alive {
                ChannelState::Connecting
            } else if all_dead {
                ChannelState::Disconnected
            } else {
                ChannelState::Connecting
            };
            if new_state != self.state {
                self.state = new_state;
                self.publish();
            }
        }
    }

    /// 计算最近截止时刻。
    fn nearest_deadline(&self) -> Option<Instant> {
        let mut nearest: Option<Instant> = None;
        let mut consider = |t: Instant| {
            nearest = Some(nearest.map_or(t, |x| x.min(t)));
        };
        if let Some(ai) = self.active
            && let Some(client) = self.slots.get(ai).and_then(|s| s.client.as_ref())
        {
            consider(client.last_rx().max(self.active_since) + self.cfg.params.liveness_timeout);
        }
        for infl in self.inflight.values() {
            consider(infl.deadline);
        }
        for slot in &self.slots {
            // 只有 Idle 的重试时刻有消费者；跳过态的 stale next_attempt 不参与。
            if slot.kind == SlotKind::Idle
                && let Some(t) = slot.next_attempt
            {
                consider(t);
            }
        }
        if let Some(t) = self.next_probe {
            consider(t);
        }
        nearest
    }
}

/// 启动信道管理器。
pub fn spawn_channel(cfg: ChannelConfig) -> (ChannelHandle, mpsc::Receiver<ChannelEvent>) {
    let cfg = Arc::new(cfg);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(32);
    let (internal_tx, mut internal_rx) = mpsc::channel::<Internal>(256);
    let (event_tx, event_rx) = mpsc::channel::<ChannelEvent>(256);
    let shared_session: SharedSessionRef = Arc::new(StdMutex::new(SharedSession {
        session: None,
        last_seq: 0,
        baseline: false,
        has_active: false,
    }));
    let hello_lock = Arc::new(TokioMutex::new(()));
    let initial_slots: Vec<Slot> = (0..cfg.endpoints.len())
        .map(|_| Slot::new(&cfg.params))
        .collect();
    let initial_status = make_status(
        cfg.env.as_ref(),
        &cfg.endpoints,
        &initial_slots,
        ChannelState::Connecting,
        None,
        None,
        None,
        None,
        0,
        None,
        0,
    );
    let (status_tx, status_rx) = watch::channel(initial_status);
    let (seq_tx, seq_rx) = mpsc::channel::<SeqMsg>(256);
    {
        let shared = shared_session.clone();
        tokio::spawn(sequencer(seq_rx, shared, event_tx));
    }
    let inflight_permits = Arc::new(Semaphore::new(32));
    let handle_permits = inflight_permits.clone();

    let task_cfg = cfg.clone();
    let task = tokio::spawn(async move {
        let initial_endpoints = task_cfg.endpoints.clone();
        let n = initial_endpoints.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|i| initial_endpoints[*i].priority);
        let mut actor = Actor {
            cfg: task_cfg,
            endpoints: initial_endpoints,
            slots: initial_slots,
            active: None,
            standby: None,
            forced_endpoint: None,
            inflight: HashMap::new(),
            switches: 0,
            last_switch: None,
            last_switch_at: Instant::now(),
            active_since: Instant::now(),
            state: ChannelState::Connecting,
            gate: PromotionGate::new(cfg.params.promote_k, cfg.params.promote_cooldown),
            next_probe: None,
            probe_streak: 0,
            next_conn_id: 1,
            active_tasks: HashMap::new(),
            order,
            internal: internal_tx.clone(),
            hello_lock,
            shared_session,
            seq_tx,
            status_tx,
        };
        // 初始：无 Active，全部可用端点错峰发起。
        let mut stagger = 0u32;
        let order_snapshot = actor.order.clone();
        for index in &order_snapshot {
            let (nr, blocked, _, _) =
                availability(actor.cfg.env.as_ref(), &actor.endpoints[*index]);
            if nr {
                actor.slots[*index].kind = SlotKind::SkippedUnreachable;
            } else if blocked {
                actor.slots[*index].kind = SlotKind::SkippedBlocked;
            } else {
                let delay = actor.cfg.params.connect_stagger * stagger;
                let keep = actor.cfg.params.keep_alive;
                actor.start_connect(*index, delay, keep);
                stagger += 1;
            }
        }
        actor.refresh_state();
        actor.publish();

        let timer =
            tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_secs(3600));
        tokio::pin!(timer);
        let mut env_changes = actor.cfg.env.changes();
        let mut env_open = true;
        let mut shutdown = false;

        while !shutdown {
            tracing::trace!(target: "ws_core::channel::loop", "actor wake");
            match actor.nearest_deadline() {
                Some(t) => {
                    let t2 = tokio::time::Instant::from_std(t);
                    timer.as_mut().reset(if t2 > tokio::time::Instant::now() {
                        t2
                    } else {
                        tokio::time::Instant::now()
                    });
                }
                None => timer
                    .as_mut()
                    .reset(tokio::time::Instant::now() + Duration::from_secs(3600)),
            }
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(Command::ClipboardRoute { reply }) => {
                        let _ = reply.send(actor.clipboard_route());
                    }
                    Some(Command::Call(job)) => actor.on_call(job, Instant::now()),
                    Some(Command::UpdateEndpoints { endpoints, ack }) => {
                        actor.on_update_endpoints(endpoints, Instant::now());
                        let _ = ack.send(());
                    }
                    Some(Command::ForceEndpoint { id, ack }) => {
                        let res = actor.on_force_endpoint(id, Instant::now());
                        let _ = ack.send(res);
                    }
                    Some(Command::Shutdown) | None => shutdown = true,
                },
                msg = internal_rx.recv() => match msg {
                    Some(Internal::Connected { conn_id, result, hello_guard }) => actor.on_connected(conn_id, result, hello_guard, Instant::now()),
                    Some(Internal::ConnClosed { conn_id }) => actor.on_conn_closed(conn_id, Instant::now()),
                    Some(Internal::ProbeResult { conn_id, ok }) => actor.on_probe_result(conn_id, ok, Instant::now()),
                    Some(Internal::CallDone { id, conn_id, result }) => actor.on_call_done(id, conn_id, result),
                    None => break,
                },
                changed = env_changes.changed(), if env_open => {
                    if changed.is_ok() {
                        actor.on_env_changed(Instant::now());
                    } else {
                        // 发送端全部析构后 changed() 立即就绪返回 Err，
                        // 不摘掉分支会让 select 忙转。
                        env_open = false;
                    }
                }
                _ = &mut timer => {
                    tracing::trace!(target: "ws_core::channel::timer", "timer fired");
                    actor.on_timer(Instant::now());
                }
            }
            if !shutdown {
                actor.refresh_state();
            }
        }
        // 先停 Active 周期任务（避免 lease_loop 在 disarm 后再发正 TTL）。
        for (_, tasks) in actor.active_tasks.drain() {
            for t in tasks {
                t.abort();
            }
        }
        // 尽力在 Active 连接上发送 LeaseDisarm（ttl_ms = 0），带短超时永不挂起。
        if let Some(ai) = actor.active
            && let Some(client) = actor.slots.get(ai).and_then(|s| s.client.clone())
        {
            let _ = tokio::time::timeout(Duration::from_millis(300), client.disarm_lease()).await;
        }
        for slot in &mut actor.slots {
            slot.abort_connect();
            if let Some(c) = slot.client.take() {
                c.close();
            }
        }
        for (_, mut infl) in actor.inflight.drain() {
            if let Some(task) = infl.task.take() {
                task.abort();
            }
        }
    });
    (
        ChannelHandle {
            tx: cmd_tx,
            status: status_rx,
            inflight_permits: handle_permits,
            task: Arc::new(tokio::sync::Mutex::new(Some(task))),
        },
        event_rx,
    )
}
