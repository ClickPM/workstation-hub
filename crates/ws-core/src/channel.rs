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
use ws_proto::wire::ids::{RequestId, SessionId};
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

/// 端点状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointStatus {
    /// 是否本机不可达。
    pub not_reachable_from_here: bool,
    /// 是否被依赖主机阻断。
    pub blocked_by_dependency: bool,
    /// 最近错误。
    pub last_error: Option<ErrorCode>,
    /// 链路类型。
    pub kind: LinkKind,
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
    /// 端点状态。
    pub endpoints: Vec<EndpointStatus>,
    /// 最近切换。
    pub last_switch: Option<SwitchRecord>,
    /// 切换次数。
    pub switches: u64,
    /// 当前会话 id。
    pub session_id: Option<SessionId>,
}

enum Command {
    Call(CallJob),
    Shutdown,
}

struct CallJob {
    req: Request,
    tx: oneshot::Sender<Result<RpcResult, CallError>>,
}

enum Internal {
    Connected {
        index: usize,
        conn_id: u64,
        result: Result<ControlClient, ConnectError>,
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
    egress_name: Option<String>,
    backoff: Backoff,
    next_attempt: Option<Instant>,
    last_error: Option<ErrorCode>,
}

impl Slot {
    fn new(params: &ChannelParams) -> Self {
        Self {
            kind: SlotKind::Idle,
            conn_id: None,
            client: None,
            egress_name: None,
            backoff: Backoff::new(params.backoff_initial, params.backoff_max),
            next_attempt: None,
            last_error: None,
        }
    }
}

struct Inflight {
    req: Request,
    tx: Option<oneshot::Sender<Result<RpcResult, CallError>>>,
    attempt_conn_id: Option<u64>,
    deadline: Instant,
}

/// 会话共享状态：actor、连接尝试与排序器共用。
struct SharedSession {
    session: Option<SessionId>,
    last_seq: u64,
}

type SharedSessionRef = Arc<StdMutex<SharedSession>>;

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
            .send(Command::Call(CallJob { req, tx }))
            .await
            .map_err(|_| CallError::Closed)?;
        let out = rx.await.map_err(|_| CallError::Closed)?;
        drop(permit);
        out
    }
    /// 状态订阅。
    pub fn status(&self) -> watch::Receiver<ChannelStatus> {
        self.status.clone()
    }
    /// 关闭。
    pub async fn shutdown(self) {
        let _ = self.tx.send(Command::Shutdown).await;
        if let Some(task) = self.task.lock().await.take() {
            let _ = task.await;
        }
    }
}

fn availability(cfg: &ChannelConfig, index: usize) -> (bool, bool, LinkKind, Option<String>) {
    let ep = &cfg.endpoints[index];
    match cfg.env.egress(ep.addr) {
        Egress::NotReachableFromHere => (true, false, LinkKind::Wired, None),
        Egress::Interface { name, kind } => {
            let blocked = ep.via_host.as_ref().is_some_and(|h| !cfg.env.host_up(h));
            (false, blocked, kind, Some(name))
        }
    }
}

fn spawn_connect(
    cfg: Arc<ChannelConfig>,
    index: usize,
    conn_id: u64,
    delay: Duration,
    keep_alive: Duration,
    hello_lock: Arc<TokioMutex<()>>,
    shared_session: SharedSessionRef,
    internal: mpsc::Sender<Internal>,
) {
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let ep = &cfg.endpoints[index];
        let mut opts = ConnectOptions::new(ep.addr, cfg.identity.clone(), cfg.peer);
        opts.bind = ep.bind;
        opts.capabilities = cfg.capabilities.clone();
        opts.keep_alive = keep_alive;
        opts.connect_timeout = cfg.params.connect_timeout;
        let result = async {
            let quic = connect_quic(&opts, ALPN_CONTROL).await?;
            // Hello 串行化：首个成功者写会话，其余带 resume。
            let _guard = hello_lock.lock().await;
            let resume = {
                let state = shared_session.lock().expect("session");
                state.session.map(|session_id| Resume {
                    session_id,
                    last_event_seq: state.last_seq,
                })
            };
            let client = quic.hello(&opts, resume).await?;
            let hello_session = client.server_hello().session_id;
            let mut shared = shared_session.lock().expect("session");
            match shared.session {
                None => {
                    shared.session = Some(hello_session);
                    shared.last_seq = 0;
                }
                Some(current) if current != hello_session => {
                    client.close();
                    return Err(ConnectError::Protocol("session mismatch".into()));
                }
                _ => {}
            }
            drop(shared);
            Ok(client)
        }
        .await;
        let _ = internal
            .send(Internal::Connected {
                index,
                conn_id,
                result,
            })
            .await;
    });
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
) {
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
    });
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
            tokio::time::sleep(interval).await;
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
    msg: Stream1Message,
}

fn spawn_stream1_forwarder(
    client: Arc<ControlClient>,
    session_id: SessionId,
    tx: mpsc::Sender<SeqMsg>,
) {
    tokio::spawn(async move {
        let Some(mut rx) = client.take_stream1().await else {
            return;
        };
        while let Some(msg) = rx.recv().await {
            if tx.send(SeqMsg { session_id, msg }).await.is_err() {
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
                    if e.seq == state.last_seq + 1 {
                        state.last_seq = e.seq;
                        Some(ChannelEvent::Event(e))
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
    cfg: &ChannelConfig,
    slots: &[Slot],
    state: ChannelState,
    active: Option<usize>,
    standby: Option<usize>,
    last_switch: Option<SwitchRecord>,
    switches: u64,
    session_id: Option<SessionId>,
) -> ChannelStatus {
    let endpoints = (0..cfg.endpoints.len())
        .map(|i| {
            let (nr, blocked, kind, _) = availability(cfg, i);
            EndpointStatus {
                not_reachable_from_here: nr || slots[i].kind == SlotKind::SkippedUnreachable,
                blocked_by_dependency: blocked || slots[i].kind == SlotKind::SkippedBlocked,
                last_error: slots[i].last_error,
                kind,
            }
        })
        .collect();
    ChannelStatus {
        state,
        active,
        standby,
        endpoints,
        last_switch,
        switches,
        session_id,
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
    }));
    let hello_lock = Arc::new(TokioMutex::new(()));
    let initial_slots: Vec<Slot> = (0..cfg.endpoints.len())
        .map(|_| Slot::new(&cfg.params))
        .collect();
    let initial_status = make_status(
        &cfg,
        &initial_slots,
        ChannelState::Connecting,
        None,
        None,
        None,
        0,
        None,
    );
    let (status_tx, status_rx) = watch::channel(initial_status);
    // 排序器。
    let (seq_tx, seq_rx) = mpsc::channel::<SeqMsg>(256);
    {
        let shared = shared_session.clone();
        tokio::spawn(sequencer(seq_rx, shared, event_tx));
    }
    let inflight_permits = Arc::new(Semaphore::new(32));
    let handle_permits = inflight_permits.clone();

    let task_cfg = cfg.clone();
    let task = tokio::spawn(async move {
        let cfg = task_cfg;
        let n = cfg.endpoints.len();
        let mut slots: Vec<Slot> = initial_slots;
        let mut active: Option<usize> = None;
        let mut standby: Option<usize> = None;
        let mut inflight: HashMap<RequestId, Inflight> = HashMap::new();
        let mut switches = 0u64;
        let mut last_switch: Option<SwitchRecord> = None;
        let mut next_conn_id = 1u64;
        let mut state = ChannelState::Connecting;
        let mut last_switch_at = Instant::now();
        let mut gate = PromotionGate::new(cfg.params.promote_k, cfg.params.promote_cooldown);
        let mut next_probe: Option<Instant> = None;
        let mut active_tasks: HashMap<usize, Vec<tokio::task::JoinHandle<()>>> = HashMap::new();
        let mut env_changes = cfg.env.changes();
        let mut shutdown = false;

        fn conn_index(slots: &[Slot], conn_id: u64) -> Option<usize> {
            slots
                .iter()
                .position(|s| s.conn_id == Some(conn_id) && s.kind == SlotKind::Connected)
        }

        // 初始：无 Active，全部可用端点错峰发起。
        let order: Vec<usize> = {
            let mut v: Vec<_> = (0..n).collect();
            v.sort_by_key(|i| cfg.endpoints[*i].priority);
            v
        };
        let mut stagger_count = 0u32;
        for index in &order {
            let (nr, blocked, _, _) = availability(&cfg, *index);
            if nr {
                slots[*index].kind = SlotKind::SkippedUnreachable;
            } else if blocked {
                slots[*index].kind = SlotKind::SkippedBlocked;
            } else {
                let conn_id = next_conn_id;
                next_conn_id += 1;
                slots[*index].kind = SlotKind::Connecting;
                slots[*index].conn_id = Some(conn_id);
                spawn_connect(
                    cfg.clone(),
                    *index,
                    conn_id,
                    cfg.params.connect_stagger * stagger_count,
                    cfg.params.keep_alive,
                    hello_lock.clone(),
                    shared_session.clone(),
                    internal_tx.clone(),
                );
                stagger_count += 1;
            }
        }

        macro_rules! publish {
            () => {{
                let session_id = shared_session.lock().expect("session").session;
                let _ = status_tx.send(make_status(
                    &cfg,
                    &slots,
                    state,
                    active,
                    standby,
                    last_switch.clone(),
                    switches,
                    session_id,
                ));
            }};
        }
        publish!();

        // 单一定时器：最近截止时刻驱动。
        let timer =
            tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_secs(3600));
        tokio::pin!(timer);

        while !shutdown {
            // 计算最近截止时刻。
            let mut nearest: Option<Instant> = None;
            let mut consider = |t: Instant| {
                nearest = Some(nearest.map_or(t, |x| x.min(t)));
            };
            if let Some(ai) = active
                && let Some(client) = slots.get(ai).and_then(|s| s.client.as_ref())
            {
                consider(client.last_rx() + cfg.params.liveness_timeout);
            }
            for infl in inflight.values() {
                consider(infl.deadline);
            }
            for slot in &slots {
                if let Some(t) = slot.next_attempt {
                    consider(t);
                }
            }
            if let Some(t) = next_probe {
                consider(t);
            }
            if let Some(t) = nearest {
                let t2 = tokio::time::Instant::from_std(t);
                if t2 > tokio::time::Instant::now() {
                    timer.as_mut().reset(t2);
                } else {
                    timer.as_mut().reset(tokio::time::Instant::now());
                }
            } else {
                timer
                    .as_mut()
                    .reset(tokio::time::Instant::now() + Duration::from_secs(3600));
            }

            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(Command::Call(job)) => {
                        let id = job.req.request_id;
                        let deadline = Instant::now() + cfg.params.rpc_timeout;
                        inflight.insert(id, Inflight { req: job.req.clone(), tx: Some(job.tx), attempt_conn_id: None, deadline });
                        if let Some(ai) = active
                            && let Some(client) = slots[ai].client.clone() {
                                let conn_id = slots[ai].conn_id.unwrap_or(0);
                                if let Some(infl) = inflight.get_mut(&id) {
                                    infl.attempt_conn_id = Some(conn_id);
                                }
                                spawn_call(client, job.req, conn_id, internal_tx.clone());
                            }
                    }
                    Some(Command::Shutdown) | None => shutdown = true,
                },
                msg = internal_rx.recv() => match msg {
                    Some(Internal::Connected { index, conn_id, result }) => {
                        if slots[index].conn_id != Some(conn_id) || slots[index].kind != SlotKind::Connecting {
                            continue;
                        }
                        match result {
                            Ok(client) => {
                                slots[index].backoff.reset();
                                slots[index].last_error = None;
                                let (_, _, _, egress_name) = availability(&cfg, index);
                                slots[index].egress_name = egress_name;
                                let client = Arc::new(client);
                                spawn_conn_closed_watcher(client.clone(), conn_id, internal_tx.clone());
                                if let Some(session_id) = shared_session.lock().expect("session").session
                                    && session_id == client.server_hello().session_id {
                                        spawn_stream1_forwarder(client.clone(), session_id, seq_tx.clone());
                                    }
                                slots[index].kind = SlotKind::Connected;
                                slots[index].client = Some(client.clone());
                                slots[index].conn_id = Some(conn_id);

                                if active.is_none() {
                                    active = Some(index);
                                    state = ChannelState::Active;
                                    switches += 1;
                                    last_switch_at = Instant::now();
                                    last_switch = Some(SwitchRecord { from: None, to: index, reason: SwitchReason::Initial, at: last_switch_at });
                                    let mut tasks = Vec::new();
                                    tasks.push(spawn_active_ping(client.clone(), cfg.params.keep_alive));
                                    tasks.push(spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew));
                                    active_tasks.insert(index, tasks);
                                    // 补建 Standby。
                                    for other in &order {
                                        if Some(*other) != active && slots[*other].kind == SlotKind::Idle {
                                            let cid = next_conn_id;
                                            next_conn_id += 1;
                                            slots[*other].kind = SlotKind::Connecting;
                                            slots[*other].conn_id = Some(cid);
                                            spawn_connect(cfg.clone(), *other, cid, Duration::ZERO, cfg.params.standby_keep_alive, hello_lock.clone(), shared_session.clone(), internal_tx.clone());
                                        }
                                    }
                                    // 重发等待中的 at_least_once。
                                    let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                    for id in ids {
                                        if let Some(infl) = inflight.get_mut(&id)
                                            && infl.attempt_conn_id.is_none() {
                                                infl.attempt_conn_id = Some(conn_id);
                                                spawn_call(client.clone(), infl.req.clone(), conn_id, internal_tx.clone());
                                            }
                                    }
                                } else if Some(index) != active {
                                    let better = standby.is_none_or(|sb| cfg.endpoints[index].priority < cfg.endpoints[sb].priority);
                                    if better {
                                        if let Some(old) = standby {
                                            if let Some(c) = slots[old].client.take() {
                                                c.close();
                                            }
                                            slots[old].kind = SlotKind::Idle;
                                            slots[old].conn_id = None;
                                        }
                                        standby = Some(index);
                                        gate.reset();
                                        next_probe = Some(Instant::now() + cfg.params.probe_interval);
                                    } else {
                                        client.close();
                                        slots[index].kind = SlotKind::Idle;
                                        slots[index].client = None;
                                        slots[index].conn_id = None;
                                    }
                                }
                                publish!();
                            }
                            Err(err) => {
                                slots[index].last_error = Some(err.code());
                                slots[index].kind = SlotKind::Idle;
                                slots[index].conn_id = None;
                                let delay = slots[index].backoff.next_delay();
                                slots[index].next_attempt = Some(Instant::now() + delay);
                                publish!();
                            }
                        }
                    }
                    Some(Internal::ConnClosed { conn_id }) => {
                        if let Some(index) = conn_index(&slots, conn_id) {
                            slots[index].client = None;
                            slots[index].kind = SlotKind::Idle;
                            slots[index].conn_id = None;
                            slots[index].next_attempt = Some(Instant::now());
                            if Some(index) == active {
                                // 连接失效切换。
                                let from = active;
                                if let Some(tasks) = active_tasks.remove(&index) {
                                    for t in tasks { t.abort(); }
                                }
                                if let Some(sb) = standby.filter(|s| slots[*s].client.is_some()) {
                                    active = Some(sb);
                                    standby = None;
                                    switches += 1;
                                    last_switch_at = Instant::now();
                                    last_switch = Some(SwitchRecord { from, to: sb, reason: SwitchReason::ConnectionLost, at: last_switch_at });
                                    gate.reset();
                                    if let Some(client) = slots[sb].client.clone() {
                                        let cid = slots[sb].conn_id.unwrap_or(0);
                                        let mut tasks = Vec::new();
                                        tasks.push(spawn_active_ping(client.clone(), cfg.params.keep_alive));
                                        tasks.push(spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew));
                                        active_tasks.insert(sb, tasks);
                                        let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                        for id in ids {
                                            if let Some(infl) = inflight.get_mut(&id) {
                                                match infl.req.delivery {
                                                    Delivery::AtMostOnce => {
                                                        if let Some(mut done) = inflight.remove(&id)
                                                            && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                                    }
                                                    _ => {
                                                        infl.attempt_conn_id = Some(cid);
                                                        spawn_call(client.clone(), infl.req.clone(), cid, internal_tx.clone());
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    // 补建 Standby。
                                    for other in &order {
                                        if Some(*other) != active && slots[*other].kind == SlotKind::Idle {
                                            slots[*other].next_attempt = Some(Instant::now());
                                        }
                                    }
                                } else {
                                    active = None;
                                    standby = None;
                                    state = ChannelState::Connecting;
                                    let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                    for id in ids {
                                        if let Some(infl) = inflight.get_mut(&id) {
                                            if infl.req.delivery == Delivery::AtMostOnce {
                                                if let Some(mut done) = inflight.remove(&id)
                                                    && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                            } else {
                                                infl.attempt_conn_id = None;
                                            }
                                        }
                                    }
                                }
                                publish!();
                            } else if Some(index) == standby {
                                standby = None;
                                publish!();
                            }
                        }
                    }
                    Some(Internal::ProbeResult { conn_id, ok }) => {
                        if let Some(sb) = standby
                            && slots[sb].conn_id == Some(conn_id) {
                                if gate.probe(ok, Instant::now(), last_switch_at) {
                                    // 升档：Standby 更优，原 Active 转 Standby。
                                    if let Some(ai) = active
                                        && cfg.endpoints[sb].priority < cfg.endpoints[ai].priority {
                                            let from = active;
                                            if let Some(tasks) = active_tasks.remove(&ai) {
                                                for t in tasks { t.abort(); }
                                            }
                                            active = Some(sb);
                                            standby = Some(ai);
                                            switches += 1;
                                            last_switch_at = Instant::now();
                                            last_switch = Some(SwitchRecord { from, to: sb, reason: SwitchReason::Promote, at: last_switch_at });
                                            gate.reset();
                                            next_probe = None;
                                            if let Some(client) = slots[sb].client.clone() {
                                                let mut tasks = Vec::new();
                                                tasks.push(spawn_active_ping(client.clone(), cfg.params.keep_alive));
                                                tasks.push(spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew));
                                                active_tasks.insert(sb, tasks);
                                            }
                                            publish!();
                                        }
                                } else {
                                    next_probe = Some(Instant::now() + cfg.params.probe_interval);
                                }
                            }
                    }
                    Some(Internal::CallDone { id, conn_id, result }) => {
                        let accept = match inflight.get(&id) {
                            Some(infl) => {
                                if !result.as_ref().err().is_some_and(|e: &CallError| e.is_local_failure()) {
                                    true
                                } else {
                                    infl.attempt_conn_id == Some(conn_id)
                                }
                            }
                            None => false,
                        };
                        if accept
                            && let Some(mut infl) = inflight.remove(&id)
                                && let Some(tx) = infl.tx.take() {
                                    let _ = tx.send(result);
                                }
                    }
                    None => break,
                },
                changed = env_changes.changed() => {
                    if changed.is_err() {
                        continue;
                    }
                    let mut active_down: Option<SwitchReason> = None;
                    for index in 0..n {
                        let (nr, blocked, _, egress_name) = availability(&cfg, index);
                        let down = nr || blocked || (slots[index].kind == SlotKind::Connected && egress_name != slots[index].egress_name);
                        match slots[index].kind {
                            SlotKind::SkippedUnreachable | SlotKind::SkippedBlocked if !nr && !blocked => {
                                slots[index].kind = SlotKind::Idle;
                                slots[index].backoff.reset();
                                slots[index].next_attempt = Some(Instant::now());
                            }
                            SlotKind::Idle | SlotKind::Connecting | SlotKind::Connected => {
                                if nr {
                                    if Some(index) == active {
                                        active_down = Some(SwitchReason::EgressDown);
                                    } else {
                                        if slots[index].kind == SlotKind::Connected
                                            && let Some(c) = slots[index].client.take() { c.close(); }
                                        if Some(index) == standby { standby = None; }
                                        slots[index].kind = SlotKind::SkippedUnreachable;
                                        slots[index].conn_id = None;
                                    }
                                } else if blocked {
                                    if Some(index) == active {
                                        active_down = Some(SwitchReason::BlockedByDependency);
                                    } else {
                                        if slots[index].kind == SlotKind::Connected
                                            && let Some(c) = slots[index].client.take() { c.close(); }
                                        if Some(index) == standby { standby = None; }
                                        slots[index].kind = SlotKind::SkippedBlocked;
                                        slots[index].conn_id = None;
                                    }
                                } else if down && slots[index].kind == SlotKind::Connected {
                                    // 出口网卡变化。
                                    if Some(index) == active {
                                        active_down = Some(SwitchReason::EgressDown);
                                    } else {
                                        if let Some(c) = slots[index].client.take() { c.close(); }
                                        if Some(index) == standby { standby = None; }
                                        slots[index].kind = SlotKind::Idle;
                                        slots[index].conn_id = None;
                                        slots[index].next_attempt = Some(Instant::now());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(reason) = active_down {
                        // 与 ConnClosed 同一切换逻辑（简化内联）。
                        let ai = active.unwrap();
                        if let Some(tasks) = active_tasks.remove(&ai) {
                            for t in tasks { t.abort(); }
                        }
                        if let Some(c) = slots[ai].client.take() { c.close(); }
                        slots[ai].kind = if reason == SwitchReason::EgressDown { SlotKind::SkippedUnreachable } else { SlotKind::SkippedBlocked };
                        slots[ai].conn_id = None;
                        let from = active;
                        if let Some(sb) = standby.filter(|s| slots[*s].client.is_some()) {
                            active = Some(sb);
                            standby = None;
                            switches += 1;
                            last_switch_at = Instant::now();
                            last_switch = Some(SwitchRecord { from, to: sb, reason, at: last_switch_at });
                            gate.reset();
                            if let Some(client) = slots[sb].client.clone() {
                                let cid = slots[sb].conn_id.unwrap_or(0);
                                let mut tasks = Vec::new();
                                tasks.push(spawn_active_ping(client.clone(), cfg.params.keep_alive));
                                tasks.push(spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew));
                                active_tasks.insert(sb, tasks);
                                let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                for id in ids {
                                    if let Some(infl) = inflight.get_mut(&id) {
                                        match infl.req.delivery {
                                            Delivery::AtMostOnce => {
                                                if let Some(mut done) = inflight.remove(&id)
                                                    && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                            }
                                            _ => {
                                                infl.attempt_conn_id = Some(cid);
                                                spawn_call(client.clone(), infl.req.clone(), cid, internal_tx.clone());
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            active = None;
                            state = ChannelState::Connecting;
                            let ids: Vec<RequestId> = inflight.keys().copied().collect();
                            for id in ids {
                                if let Some(infl) = inflight.get_mut(&id) {
                                    if infl.req.delivery == Delivery::AtMostOnce {
                                        if let Some(mut done) = inflight.remove(&id)
                                            && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                    } else {
                                        infl.attempt_conn_id = None;
                                    }
                                }
                            }
                        }
                    }
                    publish!();
                }
                _ = &mut timer => {
                    let now = Instant::now();
                    // Active 存活判定。
                    if let Some(ai) = active {
                        let expired = slots[ai].client.as_ref().is_some_and(|c| now.duration_since(c.last_rx()) >= cfg.params.liveness_timeout);
                        if expired {
                            if let Some(tasks) = active_tasks.remove(&ai) {
                                for t in tasks { t.abort(); }
                            }
                            if let Some(c) = slots[ai].client.take() { c.close(); }
                            slots[ai].kind = SlotKind::Idle;
                            slots[ai].conn_id = None;
                            slots[ai].next_attempt = Some(now);
                            let from = active;
                            if let Some(sb) = standby.filter(|s| slots[*s].client.is_some()) {
                                active = Some(sb);
                                standby = None;
                                switches += 1;
                                last_switch_at = Instant::now();
                                last_switch = Some(SwitchRecord { from, to: sb, reason: SwitchReason::Liveness, at: last_switch_at });
                                gate.reset();
                                if let Some(client) = slots[sb].client.clone() {
                                    let cid = slots[sb].conn_id.unwrap_or(0);
                                    let mut tasks = Vec::new();
                                    tasks.push(spawn_active_ping(client.clone(), cfg.params.keep_alive));
                                    tasks.push(spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew));
                                    active_tasks.insert(sb, tasks);
                                    let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                    for id in ids {
                                        if let Some(infl) = inflight.get_mut(&id) {
                                            match infl.req.delivery {
                                                Delivery::AtMostOnce => {
                                                    if let Some(mut done) = inflight.remove(&id)
                                                        && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                                }
                                                _ => {
                                                    infl.attempt_conn_id = Some(cid);
                                                    spawn_call(client.clone(), infl.req.clone(), cid, internal_tx.clone());
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                active = None;
                                standby = None;
                                state = ChannelState::Connecting;
                                let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                for id in ids {
                                    if let Some(infl) = inflight.get_mut(&id) {
                                        if infl.req.delivery == Delivery::AtMostOnce {
                                            if let Some(mut done) = inflight.remove(&id)
                                                && let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                        } else {
                                            infl.attempt_conn_id = None;
                                        }
                                    }
                                }
                            }
                            publish!();
                        }
                    }
                    // 在途超时。
                    let now2 = Instant::now();
                    let expired_ids: Vec<RequestId> = inflight.iter().filter(|(_, i)| i.deadline <= now2).map(|(id, _)| *id).collect();
                    for id in expired_ids {
                        if let Some(mut infl) = inflight.remove(&id)
                            && let Some(tx) = infl.tx.take() {
                                let err = if infl.attempt_conn_id.is_none() {
                                    if state == ChannelState::Disconnected {
                                        let any_unreachable = (0..n).any(|i| slots[i].kind == SlotKind::SkippedUnreachable);
                                        let any_blocked = (0..n).any(|i| slots[i].kind == SlotKind::SkippedBlocked);
                                        if any_blocked && !any_unreachable {
                                            CallError::NoRoute(ErrorCode::Internal)
                                        } else {
                                            CallError::NoRoute(ErrorCode::Internal)
                                        }
                                    } else {
                                        CallError::Timeout
                                    }
                                } else if infl.req.delivery == Delivery::AtMostOnce {
                                    CallError::UnknownOutcome
                                } else {
                                    CallError::Timeout
                                };
                                let _ = tx.send(Err(err));
                            }
                    }
                    // 端点重试。
                    for index in 0..n {
                        if slots[index].kind == SlotKind::Idle
                            && slots[index].next_attempt.is_some_and(|t| t <= now)
                            && slots[index].conn_id.is_none()
                        {
                            let (nr, blocked, _, _) = availability(&cfg, index);
                            if nr || blocked {
                                continue;
                            }
                            // 有 Active 时只补建比当前 Standby 更优或无 Standby 的端点。
                            if active.is_some() {
                                let better = standby.is_none_or(|sb| cfg.endpoints[index].priority < cfg.endpoints[sb].priority);
                                if !better && Some(index) != active {
                                    slots[index].next_attempt = Some(now + Duration::from_secs(5));
                                    continue;
                                }
                            }
                            slots[index].next_attempt = None;
                            let cid = next_conn_id;
                            next_conn_id += 1;
                            slots[index].kind = SlotKind::Connecting;
                            slots[index].conn_id = Some(cid);
                            let keep = if active.is_some() { cfg.params.standby_keep_alive } else { cfg.params.keep_alive };
                            spawn_connect(cfg.clone(), index, cid, Duration::ZERO, keep, hello_lock.clone(), shared_session.clone(), internal_tx.clone());
                        }
                    }
                    // 升档探测。
                    if next_probe.is_some_and(|t| t <= now) {
                        next_probe = None;
                        if let (Some(ai), Some(sb)) = (active, standby)
                            && cfg.endpoints[sb].priority < cfg.endpoints[ai].priority
                                && let (Some(client), Some(cid)) = (slots[sb].client.clone(), slots[sb].conn_id) {
                                    spawn_probe(client, cid, cfg.params.probe_interval, internal_tx.clone());
                                    next_probe = Some(now + cfg.params.probe_interval);
                                }
                    }
                    // Disconnected 判定。
                    if active.is_none() {
                        let any_alive = slots.iter().any(|s| matches!(s.kind, SlotKind::Connected | SlotKind::Connecting));
                        if !any_alive {
                            let all_dead = slots.iter().all(|s| matches!(s.kind, SlotKind::SkippedUnreachable | SlotKind::SkippedBlocked) || (s.kind == SlotKind::Idle && s.last_error.is_some()));
                            let new_state = if all_dead { ChannelState::Disconnected } else { ChannelState::Connecting };
                            if new_state != state {
                                state = new_state;
                                publish!();
                            }
                        } else if state == ChannelState::Disconnected {
                            state = ChannelState::Connecting;
                            publish!();
                        }
                    }
                }
            }
        }
        for slot in &mut slots {
            if let Some(c) = slot.client.take() {
                c.close();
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
