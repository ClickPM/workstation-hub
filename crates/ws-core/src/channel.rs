//! 多端点热备控制信道。

use crate::HostId;
use crate::client::{CallError, ConnectOptions, ControlClient, connect_control};
use crate::identity::Identity;
use crate::logic::Backoff;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};
use ws_proto::config::hosts::LinkKind;
use ws_proto::error_code::ErrorCode;
use ws_proto::wire::Capability;
use ws_proto::wire::event::{ControlStateSnapshot, Event};
use ws_proto::wire::hello::Resume;
use ws_proto::wire::ids::{RequestId, SessionId};
use ws_proto::wire::message::ControlMessage;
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
}

struct CallJob {
    req: Request,
    tx: oneshot::Sender<Result<RpcResult, CallError>>,
}

enum Command {
    Call(CallJob),
    Shutdown,
}

#[allow(clippy::large_enum_variant)]
enum Internal {
    Connected {
        index: usize,
        result: Result<ControlClient, crate::client::ConnectError>,
    },
    Event {
        index: usize,
        event: ChannelEvent,
    },
    EventClosed {
        index: usize,
    },
    CallDone {
        id: RequestId,
        result: Result<RpcResult, CallError>,
    },
    ActivePingFailed {
        index: usize,
    },
}

struct Inflight {
    req: Request,
    tx: Option<oneshot::Sender<Result<RpcResult, CallError>>>,
}

/// 信道句柄。
#[derive(Clone)]
pub struct ChannelHandle {
    tx: mpsc::Sender<Command>,
    status: watch::Receiver<ChannelStatus>,
    task: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl ChannelHandle {
    /// 调用 Active；在途上限 32，背压等待。
    pub async fn call(&self, call: RpcCall, delivery: Delivery) -> Result<RpcResult, CallError> {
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
        rx.await.map_err(|_| CallError::Closed)?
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

fn endpoint_availability(cfg: &ChannelConfig, index: usize) -> (bool, bool, LinkKind) {
    let ep = &cfg.endpoints[index];
    let (not_reachable, kind) = match cfg.env.egress(ep.addr) {
        Egress::NotReachableFromHere => (true, LinkKind::Wired),
        Egress::Interface { kind, .. } => (false, kind),
    };
    let blocked = ep.via_host.as_ref().is_some_and(|h| !cfg.env.host_up(h));
    (not_reachable, blocked, kind)
}

fn make_status(
    cfg: &ChannelConfig,
    state: ChannelState,
    active: Option<usize>,
    standby: Option<usize>,
    errors: &[Option<ErrorCode>],
    last_switch: Option<SwitchRecord>,
    switches: u64,
) -> ChannelStatus {
    let endpoints = (0..cfg.endpoints.len())
        .map(|i| {
            let (nr, blocked, kind) = endpoint_availability(cfg, i);
            EndpointStatus {
                not_reachable_from_here: nr,
                blocked_by_dependency: blocked,
                last_error: errors[i],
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
    }
}

fn spawn_connect(
    cfg: &Arc<ChannelConfig>,
    index: usize,
    delay: Duration,
    session_rx: watch::Receiver<Option<(SessionId, u64)>>,
    internal: mpsc::Sender<Internal>,
) {
    let cfg = cfg.clone();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let ep = &cfg.endpoints[index];
        let mut opts = ConnectOptions::new(ep.addr, cfg.identity.clone(), cfg.peer);
        opts.bind = ep.bind;
        opts.capabilities = cfg.capabilities.clone();
        opts.resume = session_rx
            .borrow()
            .map(|(session_id, last_event_seq)| Resume {
                session_id,
                last_event_seq,
            });
        opts.keep_alive = Duration::from_millis(1000);
        opts.connect_timeout = cfg.params.connect_timeout;
        let result = connect_control(opts).await;
        let _ = internal.send(Internal::Connected { index, result }).await;
    });
}

fn spawn_event_reader(client: Arc<ControlClient>, index: usize, internal: mpsc::Sender<Internal>) {
    tokio::spawn(async move {
        let Ok(mut recv) = client.accept_stream1().await else {
            let _ = internal.send(Internal::EventClosed { index }).await;
            return;
        };
        loop {
            let mut head = [0u8; 4];
            if recv.read_exact(&mut head).await.is_err() {
                break;
            }
            let Ok(len) =
                ws_proto::frame::parse_frame_header(head, ws_proto::frame::MAX_CONTROL_FRAME_LEN)
            else {
                break;
            };
            let mut body = vec![0u8; len];
            if recv.read_exact(&mut body).await.is_err() {
                break;
            }
            let Ok(msg) = ws_proto::frame::decode_payload::<ControlMessage>(&body) else {
                break;
            };
            let event = match msg {
                ControlMessage::Event(e) => ChannelEvent::Event(e),
                ControlMessage::StateSnapshot(s) => ChannelEvent::Snapshot(s),
                _ => continue,
            };
            if internal
                .send(Internal::Event { index, event })
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = internal.send(Internal::EventClosed { index }).await;
    });
}

fn spawn_call(
    client: Arc<ControlClient>,
    req: Request,
    timeout: Duration,
    internal: mpsc::Sender<Internal>,
) {
    tokio::spawn(async move {
        let fut = async {
            let resp = client.send_request(req.clone()).await?;
            resp.outcome.map_err(CallError::Remote)
        };
        let result = match tokio::time::timeout(timeout, fut).await {
            Ok(result) => result,
            Err(_) => Err(CallError::Timeout),
        };
        let _ = internal
            .send(Internal::CallDone {
                id: req.request_id,
                result,
            })
            .await;
    });
}

fn spawn_active_watch(
    client: Arc<ControlClient>,
    index: usize,
    timeout: Duration,
    internal: mpsc::Sender<Internal>,
) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let result = tokio::time::timeout(
                timeout,
                client.call(
                    RpcCall::SessionPing(ws_proto::wire::rpc::SessionPingParams {}),
                    Delivery::AtMostOnce,
                ),
            )
            .await;
            if result.is_err() || result.is_ok_and(|r| r.is_err()) {
                let _ = internal.send(Internal::ActivePingFailed { index }).await;
                return;
            }
        }
    });
}

fn spawn_lease_loop(client: Arc<ControlClient>, ttl: Duration, renew: Duration) {
    tokio::spawn(async move {
        loop {
            if client.send_lease(ttl).await.is_err() {
                return;
            }
            tokio::time::sleep(renew).await;
        }
    });
}

/// 启动信道管理器。
pub fn spawn_channel(cfg: ChannelConfig) -> (ChannelHandle, mpsc::Receiver<ChannelEvent>) {
    let cfg = Arc::new(cfg);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(32);
    let (internal_tx, mut internal_rx) = mpsc::channel::<Internal>(256);
    let (event_tx, event_rx) = mpsc::channel::<ChannelEvent>(256);
    let initial_status = make_status(
        &cfg,
        ChannelState::Connecting,
        None,
        None,
        &vec![None; cfg.endpoints.len()],
        None,
        0,
    );
    let (status_tx, status_rx) = watch::channel(initial_status);
    let (session_tx, session_rx) = watch::channel::<Option<(SessionId, u64)>>(None);
    let task_cfg = cfg.clone();
    #[allow(clippy::collapsible_if)]
    let task = tokio::spawn(async move {
        let mut clients: HashMap<usize, Arc<ControlClient>> = HashMap::new();
        let mut connecting: HashMap<usize, ()> = HashMap::new();
        let mut inflight: HashMap<RequestId, Inflight> = HashMap::new();
        let mut active: Option<usize> = None;
        let mut standby: Option<usize> = None;
        let mut state = ChannelState::Connecting;
        let mut errors = vec![None; cfg.endpoints.len()];
        let mut switches = 0u64;
        let mut last_switch: Option<SwitchRecord> = None;
        let mut backoff = Backoff::new(cfg.params.backoff_initial, cfg.params.backoff_max);
        let mut last_event_seq = 0u64;
        let mut reconnect = false;
        let mut shutdown = false;
        let mut desired_session: Option<SessionId> = None;
        let mut env_changes = cfg.env.changes();

        let order: Vec<usize> = {
            let mut v: Vec<_> = (0..cfg.endpoints.len()).collect();
            v.sort_by_key(|i| cfg.endpoints[*i].priority);
            v
        };
        for (n, index) in order.iter().enumerate() {
            let (nr, blocked, _) = endpoint_availability(&cfg, *index);
            if !nr && !blocked {
                connecting.insert(*index, ());
                spawn_connect(
                    &task_cfg,
                    *index,
                    cfg.params.connect_stagger * n as u32,
                    session_rx.clone(),
                    internal_tx.clone(),
                );
            }
        }

        #[allow(clippy::too_many_arguments)]
        async fn publish_status(
            cfg: &Arc<ChannelConfig>,
            tx: &watch::Sender<ChannelStatus>,
            state: ChannelState,
            active: Option<usize>,
            standby: Option<usize>,
            errors: &[Option<ErrorCode>],
            last_switch: Option<SwitchRecord>,
            switches: u64,
        ) {
            let _ = tx.send(make_status(
                cfg,
                state,
                active,
                standby,
                errors,
                last_switch,
                switches,
            ));
        }

        while !shutdown {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(Command::Call(job)) => {
                        let id = job.req.request_id;
                        inflight.insert(id, Inflight { req: job.req.clone(), tx: Some(job.tx) });
                        if let Some(ai) = active.and_then(|i| clients.get(&i).cloned()) {
                            spawn_call(ai, job.req, cfg.params.rpc_timeout, internal_tx.clone());
                        } else if let Some(mut infl) = inflight.remove(&id) {
                            if let Some(tx) = infl.tx.take() { let _ = tx.send(Err(CallError::Closed)); }
                        }
                    }
                    Some(Command::Shutdown) | None => shutdown = true,
                },
                msg = internal_rx.recv() => match msg {
                    Some(Internal::Connected { index, result }) => {
                        connecting.remove(&index);
                        match result {
                            Ok(client) => {
                                backoff.reset();
                                errors[index] = None;
                                let client = Arc::new(client);
                                spawn_event_reader(client.clone(), index, internal_tx.clone());
                                clients.insert(index, client.clone());
                                if active.is_none() {
                                    active = Some(index);
                                    state = ChannelState::Active;
                                    switches += 1;
                                    last_switch = Some(SwitchRecord { from: None, to: index, reason: SwitchReason::Initial, at: Instant::now() });
                                    spawn_active_watch(client.clone(), index, cfg.params.liveness_timeout / 2, internal_tx.clone());
                                    spawn_lease_loop(client.clone(), cfg.params.lease_ttl, cfg.params.lease_renew);
                                    desired_session = Some(client.server_hello().session_id);
                                    let _ = session_tx.send(Some((client.server_hello().session_id, last_event_seq)));
                                } else if active != Some(index) {
                                    let current_standby_pri = standby.map(|s| cfg.endpoints[s].priority).unwrap_or(u32::MAX);
                                    if cfg.endpoints[index].priority < current_standby_pri {
                                        standby = Some(index);
                                    }
                                }
                                publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                            }
                            Err(err) => {
                                errors[index] = Some(err.code());
                                publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                            }
                        }
                    }
                    Some(Internal::Event { index, event }) => {
                        let _ = index;
                        let deliver = match &event {
                            ChannelEvent::Event(e) if e.seq == last_event_seq + 1 => { last_event_seq = e.seq; true }
                            ChannelEvent::Snapshot(s) if s.seq >= last_event_seq => { last_event_seq = s.seq; true }
                            _ => false,
                        };
                        if deliver {
                            if let Some(session) = desired_session {
                                let _ = session_tx.send(Some((session, last_event_seq)));
                            }
                            let _ = event_tx.try_send(event);
                        }
                    }
                    Some(Internal::EventClosed { index }) => {
                        if Some(index) == active {
                            let from = active;
                            if let Some(sb) = standby.filter(|s| clients.contains_key(s)) {
                                active = Some(sb);
                                standby = clients.keys().copied().filter(|i| Some(*i) != active).min_by_key(|i| cfg.endpoints[*i].priority);
                                switches += 1;
                                last_switch = Some(SwitchRecord { from, to: sb, reason: SwitchReason::ConnectionLost, at: Instant::now() });
                                let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                if let Some(client) = clients.get(&sb).cloned() {
                                    for id in ids {
                                        if let Some(infl) = inflight.get(&id) {
                                            if infl.req.delivery == Delivery::AtLeastOnce { spawn_call(client.clone(), infl.req.clone(), cfg.params.rpc_timeout, internal_tx.clone()); }
                                        }
                                    }
                                }
                            } else {
                                active = None;
                                state = ChannelState::Connecting;
                                reconnect = true;
                            }
                            publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                        }
                        clients.remove(&index);
                    }
                    Some(Internal::CallDone { id, result }) => {
                        if let Some(mut infl) = inflight.remove(&id) {
                            if let Some(tx) = infl.tx.take() { let _ = tx.send(result); }
                        }
                    }
                    Some(Internal::ActivePingFailed { index }) => {
                        if active == Some(index) {
                            let ai = index;
                            let from = active;
                            if let Some(sb) = standby.filter(|s| clients.contains_key(s)) {
                                active = Some(sb);
                                standby = clients.keys().copied().filter(|i| Some(*i) != active && *i != ai).min_by_key(|i| cfg.endpoints[*i].priority);
                                switches += 1;
                                last_switch = Some(SwitchRecord { from, to: sb, reason: SwitchReason::Liveness, at: Instant::now() });
                                if let Some(client) = clients.get(&sb).cloned() {
                                    let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                    for id in ids {
                                        if let Some(infl) = inflight.get(&id) {
                                            match infl.req.delivery {
                                                Delivery::Unknown | Delivery::AtLeastOnce => spawn_call(client.clone(), infl.req.clone(), cfg.params.rpc_timeout, internal_tx.clone()),
                                                Delivery::AtMostOnce => {
                                                    if let Some(mut done) = inflight.remove(&id) {
                                                        if let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    spawn_active_watch(client.clone(), index, cfg.params.liveness_timeout / 2, internal_tx.clone());
                                    spawn_lease_loop(client, cfg.params.lease_ttl, cfg.params.lease_renew);
                                }
                                publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                            } else {
                                active = None;
                                state = ChannelState::Connecting;
                                reconnect = true;
                                publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                            }
                        }
                    }
                    None => break,
                },
                changed = env_changes.changed() => {
                    if changed.is_err() {
                        continue;
                    }
                    if let Some(ai) = active {
                        let (nr, blocked, _) = endpoint_availability(&cfg, ai);
                        if nr || blocked {
                            let reason = if nr { SwitchReason::EgressDown } else { SwitchReason::BlockedByDependency };
                            let from = active;
                            if let Some(old) = clients.remove(&ai) {
                                old.close();
                            }
                            if let Some(sb) = standby.filter(|s| clients.contains_key(s)) {
                                active = Some(sb);
                                standby = clients.keys().copied().filter(|i| Some(*i) != active).min_by_key(|i| cfg.endpoints[*i].priority);
                                switches += 1;
                                last_switch = Some(SwitchRecord { from, to: sb, reason, at: Instant::now() });
                                if let Some(client) = clients.get(&sb).cloned() {
                                    let ids: Vec<RequestId> = inflight.keys().copied().collect();
                                    for id in ids {
                                        if let Some(infl) = inflight.get(&id) {
                                            match infl.req.delivery {
                                                Delivery::Unknown | Delivery::AtLeastOnce => spawn_call(client.clone(), infl.req.clone(), cfg.params.rpc_timeout, internal_tx.clone()),
                                                Delivery::AtMostOnce => {
                                                    if let Some(mut done) = inflight.remove(&id) {
                                                        if let Some(tx) = done.tx.take() { let _ = tx.send(Err(CallError::UnknownOutcome)); }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    spawn_active_watch(client.clone(), sb, cfg.params.liveness_timeout / 2, internal_tx.clone());
                                    spawn_lease_loop(client, cfg.params.lease_ttl, cfg.params.lease_renew);
                                }
                            } else {
                                active = None;
                                state = ChannelState::Connecting;
                            }
                            reconnect = true;
                        }
                    }
                    publish_status(&cfg, &status_tx, state, active, standby, &errors, last_switch.clone(), switches).await;
                },
                _ = tokio::time::sleep(Duration::from_millis(100)), if reconnect => {
                    reconnect = false;
                    for index in &order {
                        let (nr, blocked, _) = endpoint_availability(&cfg, *index);
                        if !nr && !blocked && !clients.contains_key(index) && !connecting.contains_key(index) {
                            connecting.insert(*index, ());
                            spawn_connect(&task_cfg, *index, Duration::ZERO, session_rx.clone(), internal_tx.clone());
                        }
                    }
                }
            }
        }
        for client in clients.values() {
            client.close();
        }
    });
    (
        ChannelHandle {
            tx: cmd_tx,
            status: status_rx,
            task: Arc::new(tokio::sync::Mutex::new(Some(task))),
        },
        event_rx,
    )
}
