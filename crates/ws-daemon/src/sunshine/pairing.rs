//! `sunshine.pair_begin`：按来源地址发现 pending pairing，提交 PIN，并保证失败路径不留孤儿会话。

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::sunshine::api::ApiError;

/// 恰好 4 个 ASCII 数字的 PIN；Debug 不泄露值。
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(String);

impl Pin {
    pub fn new(value: &str) -> Result<Self, &'static str> {
        if value.len() == 4 && value.bytes().all(|b| b.is_ascii_digit()) {
            Ok(Self(value.to_owned()))
        } else {
            Err("pin must be exactly 4 ASCII digits")
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin(****)")
    }
}

impl FromStr for Pin {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// 32 个十六进制字符的 pairing id；日志与错误只出现 sha256 前缀标签。
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PairingId(String);

impl PairingId {
    pub fn new(value: &str) -> Result<Self, &'static str> {
        if value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(Self(value.to_owned()))
        } else {
            Err("pairing_id must be 32 hex characters")
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// 非敏感的 sha256 8 字符标签。
    pub fn tag(&self) -> String {
        let digest = Sha256::digest(self.0.as_bytes());
        digest.iter().take(4).map(|b| format!("{b:02x}")).collect()
    }
}

impl fmt::Debug for PairingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PairingId(tag:{})", self.tag())
    }
}

impl FromStr for PairingId {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPairing {
    pub id: PairingId,
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone)]
pub struct PairRequest {
    pub pin: Pin,
    pub client_name: String,
    /// 对端可能使用的源 IP 集合（peer 全部连接地址 ∪ 当前连接地址，v4-mapped 归一）。
    pub peers: Vec<IpAddr>,
    pub timeout: Duration,
}

impl PairRequest {
    fn validate(&self) -> Result<(), &'static str> {
        if self.client_name.is_empty() || self.client_name.len() > 128 {
            return Err("client_name must be 1..=128 bytes");
        }
        if self.timeout.is_zero() || self.timeout > Duration::from_secs(30) {
            return Err("timeout must be > 0 and <= 30 seconds");
        }
        Ok(())
    }
}

#[allow(async_fn_in_trait)]
pub trait PinApi: Send + Sync {
    async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError>;
    async fn submit_pin(
        &self,
        id: &PairingId,
        pin: &Pin,
        name: &str,
        send_deadline: Instant,
    ) -> Result<bool, ApiError>;
    async fn cancel_pairing(&self, id: &PairingId) -> Result<bool, ApiError>;
}

impl<T: PinApi + ?Sized> PinApi for Arc<T> {
    async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
        T::pending_pairings(self.as_ref()).await
    }

    async fn submit_pin(
        &self,
        id: &PairingId,
        pin: &Pin,
        name: &str,
        send_deadline: Instant,
    ) -> Result<bool, ApiError> {
        T::submit_pin(self.as_ref(), id, pin, name, send_deadline).await
    }

    async fn cancel_pairing(&self, id: &PairingId) -> Result<bool, ApiError> {
        T::cancel_pairing(self.as_ref(), id).await
    }
}

impl PinApi for crate::sunshine::api::SunshineApi {
    async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
        crate::sunshine::api::SunshineApi::pending_pairings(self).await
    }

    async fn submit_pin(
        &self,
        id: &PairingId,
        pin: &Pin,
        name: &str,
        send_deadline: Instant,
    ) -> Result<bool, ApiError> {
        crate::sunshine::api::SunshineApi::submit_pin(self, id, pin, name, send_deadline).await
    }

    async fn cancel_pairing(&self, id: &PairingId) -> Result<bool, ApiError> {
        crate::sunshine::api::SunshineApi::cancel_pairing(self, id).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairSuccess {
    pub pairing_tag: String,
    pub elapsed: Duration,
}

#[derive(Debug)]
pub struct PairFailure {
    pub error: PairError,
    pub cleanup: Cleanup,
}

#[derive(Debug)]
pub enum Cleanup {
    NotNeeded,
    Deleted(usize),
    Failed(ApiError),
}

#[derive(Debug, Error)]
pub enum PairError {
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("another pairing is in flight")]
    Busy,
    #[error("no matching pairing session (other pending: {other_pending})")]
    NoMatchingSession { other_pending: usize },
    #[error("ambiguous matching sessions: {count}")]
    Ambiguous { count: usize },
    #[error("PIN rejected")]
    PinRejected,
    #[error("pairing timed out")]
    Timeout,
    #[error("pairing cancelled")]
    Cancelled,
    #[error(transparent)]
    Api(#[from] ApiError),
}

/// 在途 pairing：owner 是发起 host 的 host_id（取消范围 = 同一已认证 host）。
struct Inflight {
    owner: ws_core::HostId,
    cancel: watch::Sender<bool>,
}

struct InflightGuard<'a> {
    inflight: &'a Mutex<Option<Inflight>>,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        *self
            .inflight
            .lock()
            .expect("pairing inflight mutex poisoned") = None;
    }
}

/// 已登记的在途 pairing 槽位；drop 时自动释放。
pub(crate) struct PairSlot<'a> {
    _guard: InflightGuard<'a>,
    cancel_rx: watch::Receiver<bool>,
}

impl PairSlot<'_> {
    pub(crate) fn is_cancelled(&self) -> bool {
        *self.cancel_rx.borrow()
    }
}

/// 单实例 pairing 协调器。
pub struct PairingCoordinator {
    inflight: Mutex<Option<Inflight>>,
    poll_interval: Duration,
    post_grace: Duration,
}

impl PairingCoordinator {
    pub fn new(post_grace: Duration) -> Self {
        Self {
            inflight: Mutex::new(None),
            poll_interval: Duration::from_millis(250),
            post_grace,
        }
    }

    /// conf `ping_timeout`（毫秒，默认 10000，clamp 1..60 秒）+ 2 秒。
    pub fn post_grace_from_conf(conf: &crate::sunshine::conf::SunshineConf) -> Duration {
        let ms = conf
            .get("ping_timeout")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(10_000)
            .clamp(1_000, 60_000);
        Duration::from_millis(ms) + Duration::from_secs(2)
    }

    /// 请求取消当前 pairing；只有在途 owner 等于 caller 时才取消。
    pub fn pair_cancel(&self, owner: &ws_core::HostId) -> bool {
        let guard = self
            .inflight
            .lock()
            .expect("pairing inflight mutex poisoned");
        if let Some(inflight) = guard.as_ref()
            && &inflight.owner == owner
        {
            let _ = inflight.cancel.send(true);
            return true;
        }
        false
    }

    /// 在等待外部 API 初始化前先校验参数并登记在途槽位，防止初始化窗口内丢失 pair_cancel。
    pub(crate) fn reserve(
        &self,
        owner: ws_core::HostId,
        req: &PairRequest,
    ) -> Result<PairSlot<'_>, PairFailure> {
        if let Err(reason) = req.validate() {
            return Err(PairFailure {
                error: PairError::InvalidArgument(reason),
                cleanup: Cleanup::NotNeeded,
            });
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        {
            let mut guard = self
                .inflight
                .lock()
                .expect("pairing inflight mutex poisoned");
            if guard.is_some() {
                return Err(PairFailure {
                    error: PairError::Busy,
                    cleanup: Cleanup::NotNeeded,
                });
            }
            *guard = Some(Inflight {
                owner,
                cancel: cancel_tx,
            });
        }
        Ok(PairSlot {
            _guard: InflightGuard {
                inflight: &self.inflight,
            },
            cancel_rx,
        })
    }

    /// 使用已登记的在途槽位执行 pairing。
    pub(crate) async fn run_reserved<A: PinApi>(
        &self,
        slot: &mut PairSlot<'_>,
        api: &A,
        req: &PairRequest,
    ) -> Result<PairSuccess, PairFailure> {
        self.pair_inner(api, req, &mut slot.cancel_rx).await
    }

    /// 执行 pairing。错误路径的 DELETE 清理结果放入 `PairFailure.cleanup`。
    ///
    /// 调用方必须在独立任务中把返回 future 驱动到完成：DELETE 清理是异步操作，
    /// 无法在 future 被丢弃时同步执行。丢弃 future 会通过 RAII 释放在途槽位，
    /// 但不再保证 Sunshine 侧会话已被 DELETE。
    pub async fn pair_begin<A: PinApi>(
        &self,
        owner: ws_core::HostId,
        api: &A,
        req: PairRequest,
    ) -> Result<PairSuccess, PairFailure> {
        let mut slot = self.reserve(owner, &req)?;
        self.run_reserved(&mut slot, api, &req).await
    }

    async fn pair_inner<A: PinApi>(
        &self,
        api: &A,
        req: &PairRequest,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<PairSuccess, PairFailure> {
        if *cancel_rx.borrow() {
            let cleanup = discovery_cleanup(api, req, "cancelled").await;
            return Err(failure(PairError::Cancelled, cleanup));
        }
        let start = Instant::now();
        let deadline = start + req.timeout;
        let mut last_pending_count = 0usize;
        let matched = loop {
            if Instant::now() >= deadline {
                // 只在 zero-match 轮询后到达这里；补做有界清理以删掉最后休眠窗口内新到的会话。
                let cleanup = discovery_cleanup(api, req, "no matching session at deadline").await;
                return Err(failure(
                    PairError::NoMatchingSession {
                        other_pending: last_pending_count,
                    },
                    cleanup,
                ));
            }
            let pending_result = tokio::select! {
                biased;
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        let cleanup = discovery_cleanup(api, req, "cancelled").await;
                        return Err(failure(PairError::Cancelled, cleanup));
                    }
                    continue;
                }
                result = tokio::time::timeout_at(deadline, api.pending_pairings()) => result,
            };
            let pending = match pending_result {
                Ok(Ok(p)) => {
                    last_pending_count = p.len();
                    p
                }
                Ok(Err(e)) => {
                    let cleanup = discovery_cleanup(api, req, "api error during discovery").await;
                    return Err(failure(PairError::Api(e), cleanup));
                }
                Err(_) => {
                    let cleanup = discovery_cleanup(api, req, "deadline during discovery").await;
                    return Err(failure(PairError::Timeout, cleanup));
                }
            };
            let matches: Vec<_> = pending
                .iter()
                .filter(|p| {
                    parse_session_ip(&p.address)
                        .is_some_and(|ip| req.peers.iter().any(|peer| normalize_ip(*peer) == ip))
                })
                .cloned()
                .collect();
            match matches.len() {
                1 => {
                    if *cancel_rx.borrow() {
                        let cleanup = delete_one(api, &matches[0].id).await;
                        return Err(failure(PairError::Cancelled, cleanup));
                    }
                    if Instant::now() >= deadline {
                        let cleanup = delete_one(api, &matches[0].id).await;
                        return Err(failure(PairError::Timeout, cleanup));
                    }
                    break matches[0].clone();
                }
                0 => {
                    let now = Instant::now();
                    if now >= deadline {
                        let cleanup =
                            discovery_cleanup(api, req, "no matching session at deadline").await;
                        return Err(failure(
                            PairError::NoMatchingSession {
                                other_pending: pending.len(),
                            },
                            cleanup,
                        ));
                    }
                    let wake = std::cmp::min(now + self.poll_interval, deadline);
                    tokio::select! {
                        _ = tokio::time::sleep_until(wake) => {}
                        changed = cancel_rx.changed() => {
                            if changed.is_ok() && *cancel_rx.borrow() {
                                let cleanup = discovery_cleanup(api, req, "cancelled").await;
                                return Err(failure(PairError::Cancelled, cleanup));
                            }
                        }
                    }
                }
                n => {
                    let cleanup =
                        delete_all(api, &matches, Instant::now() + CLEANUP_DISCOVERY_TIMEOUT).await;
                    return Err(failure(PairError::Ambiguous { count: n }, cleanup));
                }
            }
        };
        let tag = matched.id.tag();
        tracing::info!(pairing_tag = %tag, "submitting sunshine pairing PIN");
        let post_deadline = std::cmp::max(deadline, Instant::now() + self.post_grace);
        let mut submit =
            Box::pin(api.submit_pin(&matched.id, &req.pin, &req.client_name, deadline));
        let outcome = tokio::select! {
            result = &mut submit => SubmitOutcome::Done(result),
            _ = tokio::time::sleep_until(post_deadline) => SubmitOutcome::Deadline,
            _ = cancel_rx.changed() => SubmitOutcome::Cancelled,
        };
        drop(submit);
        match outcome {
            SubmitOutcome::Done(Ok(true)) => {
                let elapsed = start.elapsed();
                tracing::info!(pairing_tag = %tag, elapsed_ms = elapsed.as_millis(), "sunshine pairing succeeded");
                Ok(PairSuccess {
                    pairing_tag: tag,
                    elapsed,
                })
            }
            SubmitOutcome::Done(Ok(false)) => {
                let cleanup = delete_one(api, &matched.id).await;
                Err(failure(PairError::PinRejected, cleanup))
            }
            SubmitOutcome::Done(Err(ApiError::Timeout)) => {
                let cleanup = delete_one(api, &matched.id).await;
                Err(failure(PairError::Timeout, cleanup))
            }
            SubmitOutcome::Done(Err(e)) => {
                let cleanup = delete_one(api, &matched.id).await;
                Err(failure(PairError::Api(e), cleanup))
            }
            SubmitOutcome::Deadline => {
                let cleanup = delete_one(api, &matched.id).await;
                Err(failure(PairError::Timeout, cleanup))
            }
            SubmitOutcome::Cancelled => {
                let cleanup = delete_one(api, &matched.id).await;
                Err(failure(PairError::Cancelled, cleanup))
            }
        }
    }
}

enum SubmitOutcome {
    Done(Result<bool, ApiError>),
    Deadline,
    Cancelled,
}

fn failure(error: PairError, cleanup: Cleanup) -> PairFailure {
    PairFailure { error, cleanup }
}

const CLEANUP_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);

/// discovery 阶段的清理：补查 pending 与所有 DELETE 共享同一个总截止时间（CLEANUP_DISCOVERY_TIMEOUT）。
async fn discovery_cleanup<A: PinApi>(api: &A, req: &PairRequest, branch: &str) -> Cleanup {
    let cleanup_deadline = Instant::now() + CLEANUP_DISCOVERY_TIMEOUT;
    let cleanup = match tokio::time::timeout_at(cleanup_deadline, api.pending_pairings()).await {
        Ok(Ok(list)) => {
            let matches: Vec<_> = list
                .iter()
                .filter(|p| {
                    parse_session_ip(&p.address)
                        .is_some_and(|ip| req.peers.iter().any(|peer| normalize_ip(*peer) == ip))
                })
                .cloned()
                .collect();
            if matches.is_empty() {
                Cleanup::NotNeeded
            } else {
                delete_all(api, &matches, cleanup_deadline).await
            }
        }
        Ok(Err(e)) => Cleanup::Failed(e),
        Err(_) => Cleanup::Failed(ApiError::Timeout),
    };
    match &cleanup {
        Cleanup::Failed(ApiError::Timeout) => {
            tracing::warn!(
                branch,
                "pairing discovery cleanup timed out; pending sessions may remain unconfirmed"
            );
        }
        Cleanup::Deleted(count) => {
            tracing::info!(branch, cleanup_count = *count, "pairing discovery cleanup");
        }
        Cleanup::NotNeeded => {
            tracing::info!(branch, cleanup_count = 0usize, "pairing discovery cleanup");
        }
        Cleanup::Failed(e) => {
            tracing::warn!(branch, error = %e, "pairing discovery cleanup failed");
        }
    }
    cleanup
}

async fn delete_one<A: PinApi>(api: &A, id: &PairingId) -> Cleanup {
    let tag = id.tag();
    match api.cancel_pairing(id).await {
        Ok(true) => Cleanup::Deleted(1),
        Ok(false) => {
            tracing::warn!(pairing_tag = %tag, "sunshine pairing cleanup DELETE returned false");
            Cleanup::Deleted(0)
        }
        Err(e) => {
            tracing::warn!(pairing_tag = %tag, error = %e, "sunshine pairing cleanup DELETE failed");
            Cleanup::Failed(e)
        }
    }
}

async fn delete_all<A: PinApi>(api: &A, matches: &[PendingPairing], deadline: Instant) -> Cleanup {
    delete_all_report(api, matches, deadline).await.0
}

async fn delete_all_report<A: PinApi>(
    api: &A,
    matches: &[PendingPairing],
    deadline: Instant,
) -> (Cleanup, usize) {
    let mut deleted = 0usize;
    let mut first_error = None;
    for item in matches {
        if Instant::now() >= deadline {
            let unconfirmed = matches.len().saturating_sub(deleted);
            tracing::warn!(
                deleted,
                unconfirmed,
                "sunshine pairing cleanup deadline exceeded; sessions left unconfirmed"
            );
            return (Cleanup::Failed(ApiError::Timeout), unconfirmed);
        }
        match tokio::time::timeout_at(deadline, api.cancel_pairing(&item.id)).await {
            Ok(Ok(true)) => deleted += 1,
            Ok(Ok(false)) => {
                tracing::warn!(pairing_tag = %item.id.tag(), "sunshine ambiguous cleanup DELETE returned false")
            }
            Ok(Err(e)) => {
                tracing::warn!(pairing_tag = %item.id.tag(), error = %e, "sunshine ambiguous cleanup DELETE failed");
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
            Err(_) => {
                let unconfirmed = matches.len().saturating_sub(deleted);
                tracing::warn!(
                    pairing_tag = %item.id.tag(),
                    deleted,
                    unconfirmed,
                    "sunshine pairing cleanup DELETE timed out; sessions left unconfirmed"
                );
                return (Cleanup::Failed(ApiError::Timeout), unconfirmed);
            }
        }
    }
    let cleanup = match first_error {
        Some(e) => Cleanup::Failed(e),
        None => Cleanup::Deleted(deleted),
    };
    (cleanup, matches.len().saturating_sub(deleted))
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

fn parse_session_ip(value: &str) -> Option<IpAddr> {
    value.parse::<IpAddr>().ok().map(normalize_ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex as StdMutex};

    #[derive(Default)]
    struct MockPinApi {
        pending: StdMutex<Vec<PendingPairing>>,
        pending_errors: StdMutex<VecDeque<ApiError>>,
        calls: StdMutex<Vec<&'static str>>,
        submit_result: StdMutex<VecDeque<Result<bool, ApiError>>>,
        submit_delay: StdMutex<Option<Duration>>,
        pending_delay: StdMutex<Option<Duration>>,
        delete_delay: StdMutex<Option<Duration>>,
        delete_fails: StdMutex<bool>,
        delete_script: StdMutex<VecDeque<(Duration, Result<bool, ApiError>)>>,
    }

    impl MockPinApi {
        fn add(&self, id: &str, address: &str) {
            self.pending.lock().unwrap().push(PendingPairing {
                id: id.parse().unwrap(),
                name: "roth".to_owned(),
                address: address.to_owned(),
            });
        }
    }

    impl PinApi for MockPinApi {
        async fn pending_pairings(&self) -> Result<Vec<PendingPairing>, ApiError> {
            self.calls.lock().unwrap().push("pending");
            let delay = *self.pending_delay.lock().unwrap();
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            if let Some(err) = self.pending_errors.lock().unwrap().pop_front() {
                return Err(err);
            }
            Ok(self.pending.lock().unwrap().clone())
        }

        async fn submit_pin(
            &self,
            _id: &PairingId,
            _pin: &Pin,
            _name: &str,
            _send_deadline: Instant,
        ) -> Result<bool, ApiError> {
            self.calls.lock().unwrap().push("submit");
            let delay = *self.submit_delay.lock().unwrap();
            tokio::time::sleep(delay.unwrap_or(Duration::from_secs(10))).await;
            self.submit_result
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(true))
        }

        async fn cancel_pairing(&self, id: &PairingId) -> Result<bool, ApiError> {
            self.calls.lock().unwrap().push("delete");
            let scripted = self.delete_script.lock().unwrap().pop_front();
            if let Some((delay, res)) = scripted {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                if matches!(res, Ok(true)) {
                    self.pending.lock().unwrap().retain(|p| &p.id != id);
                }
                return res;
            }
            let delay = *self.delete_delay.lock().unwrap();
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            if *self.delete_fails.lock().unwrap() {
                return Err(ApiError::Status(500));
            }
            let mut pending = self.pending.lock().unwrap();
            let before = pending.len();
            pending.retain(|p| &p.id != id);
            Ok(pending.len() != before)
        }
    }

    fn id(n: u8) -> String {
        format!("{:032x}", n)
    }

    fn req() -> PairRequest {
        PairRequest {
            pin: Pin::new("1234").unwrap(),
            client_name: "client".to_owned(),
            peers: vec!["192.0.2.10".parse().unwrap()],
            timeout: Duration::from_secs(2),
        }
    }

    fn coordinator() -> PairingCoordinator {
        PairingCoordinator::new(Duration::from_secs(12))
    }

    fn owner_a() -> ws_core::HostId {
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .parse()
            .unwrap()
    }

    fn owner_b() -> ws_core::HostId {
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            .parse()
            .unwrap()
    }

    fn peer_left(api: &MockPinApi) -> bool {
        api.pending
            .lock()
            .unwrap()
            .iter()
            .any(|p| parse_session_ip(&p.address) == Some("192.0.2.10".parse().unwrap()))
    }

    #[tokio::test(start_paused = true)]
    async fn normal_pairing_success_without_delete() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_result.lock().unwrap() = VecDeque::from([Ok(true)]);
        let c = coordinator();
        let r = c.pair_begin(owner_a(), &api, req()).await.unwrap();
        assert_eq!(r.pairing_tag, id(1).parse::<PairingId>().unwrap().tag());
        assert!(!api.calls.lock().unwrap().contains(&"delete"));
        assert!(peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn session_appearing_after_polls_succeeds() {
        let api = Arc::new(MockPinApi::default());
        let api2 = Arc::clone(&api);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            api2.add(&id(1), "192.0.2.10");
        });
        let result = coordinator().pair_begin(owner_a(), &api, req()).await;
        assert!(result.is_ok());
        assert!(
            api.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| **call == "pending")
                .count()
                >= 3
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pin_rejected_deletes_once() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_result.lock().unwrap() = VecDeque::from([Ok(false)]);
        let start = Instant::now();
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert_eq!(start.elapsed(), Duration::from_secs(10));
        assert!(matches!(err.error, PairError::PinRejected));
        assert!(matches!(err.cleanup, Cleanup::Deleted(1)));
        assert!(!peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn no_session_times_out_without_post_or_delete() {
        let api = MockPinApi::default();
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(
            err.error,
            PairError::NoMatchingSession { other_pending: 0 }
        ));
        let calls = api.calls.lock().unwrap();
        assert!(!calls.contains(&"submit"));
        assert!(!calls.contains(&"delete"));
    }

    #[tokio::test(start_paused = true)]
    async fn hanging_post_times_out_at_post_deadline_and_deletes() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_secs(60));
        let start = Instant::now();
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(err.error, PairError::Timeout));
        assert!(matches!(err.cleanup, Cleanup::Deleted(1)));
        assert_eq!(start.elapsed(), Duration::from_secs(12));
        assert!(!peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn ambiguous_sessions_are_deleted_without_post() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        api.add(&id(2), "::ffff:192.0.2.10");
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(err.error, PairError::Ambiguous { count: 2 }));
        assert!(matches!(err.cleanup, Cleanup::Deleted(2)));
        let calls = api.calls.lock().unwrap();
        assert!(!calls.contains(&"submit"));
        assert!(!peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn other_address_is_untouched() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.99");
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(
            err.error,
            PairError::NoMatchingSession { other_pending: 1 }
        ));
        assert_eq!(api.pending.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_while_polling_deletes_nothing() {
        let api = MockPinApi::default();
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let task = tokio::spawn(async move { c2.pair_begin(owner_a(), &api, req()).await });
        tokio::task::yield_now().await;
        assert!(c.pair_cancel(&owner_a()));
        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(err.error, PairError::Cancelled));
        assert!(matches!(err.cleanup, Cleanup::NotNeeded));
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_during_post_deletes_session() {
        let api = Arc::new(MockPinApi::default());
        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_secs(30));
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let api2 = Arc::clone(&api);
        let task = tokio::spawn(async move { c2.pair_begin(owner_a(), &api2, req()).await });
        while !api.calls.lock().unwrap().contains(&"submit") {
            tokio::task::yield_now().await;
        }
        assert!(c.pair_cancel(&owner_a()));
        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(err.error, PairError::Cancelled));
        assert!(matches!(err.cleanup, Cleanup::Deleted(1)));
        assert!(!peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn v4_mapped_peer_matches_plain_v4() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        let mut r = req();
        r.peers = vec!["::ffff:192.0.2.10".parse().unwrap()];
        assert!(coordinator().pair_begin(owner_a(), &api, r).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn validation_and_busy() {
        let api = Arc::new(MockPinApi::default());
        let mut r = req();
        r.client_name = String::new();
        assert!(matches!(
            coordinator()
                .pair_begin(owner_a(), &api, r)
                .await
                .unwrap_err()
                .error,
            PairError::InvalidArgument(_)
        ));
        let mut r = req();
        r.timeout = Duration::from_secs(31);
        assert!(matches!(
            coordinator()
                .pair_begin(owner_a(), &api, r)
                .await
                .unwrap_err()
                .error,
            PairError::InvalidArgument(_)
        ));

        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_secs(30));
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let api2 = Arc::clone(&api);
        let first = tokio::spawn(async move { c2.pair_begin(owner_a(), &api2, req()).await });
        while !api.calls.lock().unwrap().contains(&"submit") {
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            c.pair_begin(owner_a(), &api, req())
                .await
                .unwrap_err()
                .error,
            PairError::Busy
        ));
        assert!(c.pair_cancel(&owner_a()));
        let _ = first.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn submit_api_error_still_deletes_matched_session() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_result.lock().unwrap() = VecDeque::from([Err(ApiError::Status(500))]);
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(err.error, PairError::Api(ApiError::Status(500))));
        assert!(matches!(err.cleanup, Cleanup::Deleted(1)));
        assert!(!peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn delete_failure_reports_cleanup_failed() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_result.lock().unwrap() = VecDeque::from([Ok(false)]);
        *api.delete_fails.lock().unwrap() = true;
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(err.error, PairError::PinRejected));
        assert!(matches!(err.cleanup, Cleanup::Failed(_)));
        assert!(peer_left(&api));
    }

    #[tokio::test(start_paused = true)]
    async fn dropped_pair_begin_releases_inflight_slot() {
        let api = MockPinApi::default();
        let c = coordinator();
        {
            let mut first = Box::pin(c.pair_begin(owner_a(), &api, req()));
            tokio::select! {
                result = &mut first => panic!("first pairing unexpectedly completed: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
            drop(first);
        }
        let err = c.pair_begin(owner_a(), &api, req()).await.unwrap_err();
        assert!(!matches!(err.error, PairError::Busy));
    }

    #[tokio::test]
    async fn cancel_during_slow_pending_list_returns_promptly() {
        let api = Arc::new(MockPinApi::default());
        *api.pending_delay.lock().unwrap() = Some(Duration::from_millis(200));
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let api2 = Arc::clone(&api);
        let task = tokio::spawn(async move { c2.pair_begin(owner_a(), &api2, req()).await });
        while !api.calls.lock().unwrap().contains(&"pending") {
            tokio::task::yield_now().await;
        }
        let start = std::time::Instant::now();
        assert!(c.pair_cancel(&owner_a()));
        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(err.error, PairError::Cancelled));
        assert!(matches!(err.cleanup, Cleanup::NotNeeded));
        // 取消的开销只是一次受约束的补列（延迟 200ms + 余量），而不是等到 pairing 超时。
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(400),
            "cancel blocked beyond one bounded re-list: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "cancel waited for the pairing timeout"
        );
    }

    #[test]
    fn pin_and_id_validation_debug() {
        assert!(Pin::new("1234").is_ok());
        assert!(Pin::new("123").is_err());
        assert!(Pin::new("12x4").is_err());
        assert_eq!(format!("{:?}", Pin::new("1234").unwrap()), "Pin(****)");
        let pid = PairingId::new(&id(1)).unwrap();
        assert_eq!(pid.tag().len(), 8);
        assert!(!format!("{pid:?}").contains(&id(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_from_other_owner_returns_false_and_inflight_continues() {
        let api = Arc::new(MockPinApi::default());
        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_secs(30));
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let api2 = Arc::clone(&api);
        let task = tokio::spawn(async move { c2.pair_begin(owner_a(), &api2, req()).await });
        while !api.calls.lock().unwrap().contains(&"submit") {
            tokio::task::yield_now().await;
        }
        assert!(!c.pair_cancel(&owner_b()));
        // A 仍在途：另一个 owner 的 begin 撞 Busy。
        assert!(matches!(
            c.pair_begin(owner_b(), &api, req())
                .await
                .unwrap_err()
                .error,
            PairError::Busy
        ));
        // 正确的 owner 取消后 A 以 Cancelled 结束。
        assert!(c.pair_cancel(&owner_a()));
        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(err.error, PairError::Cancelled));
    }

    #[tokio::test(start_paused = true)]
    async fn second_begin_busy_from_same_or_other_host() {
        let api = Arc::new(MockPinApi::default());
        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_secs(30));
        let c = Arc::new(coordinator());
        let c2 = Arc::clone(&c);
        let api2 = Arc::clone(&api);
        let first = tokio::spawn(async move { c2.pair_begin(owner_a(), &api2, req()).await });
        while !api.calls.lock().unwrap().contains(&"submit") {
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            c.pair_begin(owner_a(), &api, req())
                .await
                .unwrap_err()
                .error,
            PairError::Busy
        ));
        assert!(matches!(
            c.pair_begin(owner_b(), &api, req())
                .await
                .unwrap_err()
                .error,
            PairError::Busy
        ));
        assert!(c.pair_cancel(&owner_a()));
        let _ = first.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn multi_peer_matching() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.99");
        *api.submit_result.lock().unwrap() = VecDeque::from([Ok(true)]);
        let c = coordinator();
        let mut r = req();
        r.peers = vec!["192.0.2.10".parse().unwrap(), "192.0.2.99".parse().unwrap()];
        let result = c.pair_begin(owner_a(), &api, r).await;
        assert!(result.is_ok());
    }

    // (#10) discovery 阶段的 GET 必须在整体 deadline 内截止；
    // 超时后做 discovery 清理（删除匹配会话），不得再 POST。
    #[tokio::test(start_paused = true)]
    async fn discovery_get_past_deadline_times_out_and_cleans_up() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.pending_delay.lock().unwrap() = Some(Duration::from_millis(1500));
        let mut r = req();
        r.timeout = Duration::from_secs(1);
        let err = coordinator()
            .pair_begin(owner_a(), &api, r)
            .await
            .unwrap_err();
        assert!(
            matches!(err.error, PairError::Timeout),
            "discovery GET past deadline must be Timeout, got {:?}",
            err.error
        );
        let calls = api.calls.lock().unwrap();
        assert!(
            !calls.contains(&"submit"),
            "no POST after discovery timeout"
        );
        assert!(calls.contains(&"delete"), "discovery cleanup must delete");
        assert!(!peer_left(&api));
    }

    // (#11) discovery 阶段取消：已发现的匹配会话要被清理。
    #[tokio::test(start_paused = true)]
    async fn discovery_cancel_cleans_up_matching_session() {
        let api = Arc::new(MockPinApi::default());
        api.add(&id(1), "192.0.2.10");
        *api.pending_delay.lock().unwrap() = Some(Duration::from_secs(1));
        let c = Arc::new(coordinator());
        let c2 = c.clone();
        let api2 = api.clone();
        let task = tokio::spawn(async move { c2.pair_begin(owner_a(), &*api2, req()).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(c.pair_cancel(&owner_a()));
        let err = task.await.unwrap().unwrap_err();
        assert!(
            matches!(err.error, PairError::Cancelled),
            "got {:?}",
            err.error
        );
        assert!(
            matches!(err.cleanup, Cleanup::Deleted(1)),
            "cancel during discovery must delete the matching session, got {:?}",
            err.cleanup
        );
        assert!(api.calls.lock().unwrap().contains(&"delete"));
    }

    // (review-2 #3) 零匹配正常到期：最后一段轮询休眠期间到达的匹配会话必须被清理，错误码仍为 NoMatchingSession。
    #[tokio::test(start_paused = true)]
    async fn zero_match_deadline_cleans_up_session_arriving_during_final_sleep() {
        let api = Arc::new(MockPinApi::default());
        let api_bg = Arc::clone(&api);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            api_bg.add(&id(1), "192.0.2.10");
        });
        let mut r = req();
        r.timeout = Duration::from_millis(400);
        let err = coordinator()
            .pair_begin(owner_a(), &api, r)
            .await
            .unwrap_err();
        assert!(
            matches!(err.error, PairError::NoMatchingSession { .. }),
            "expected NoMatchingSession, got {:?}",
            err.error
        );
        assert!(
            matches!(err.cleanup, Cleanup::Deleted(1)),
            "zero-match deadline must clean up late-arriving session, got {:?}",
            err.cleanup
        );
        assert!(!peer_left(&api), "orphan pending session must be deleted");
        assert!(
            !api.calls.lock().unwrap().contains(&"submit"),
            "no POST after discovery deadline"
        );
    }

    // (review-2 #4) submit_pin 在发送前因跨过发现截止返回 ApiError::Timeout ⇒ 映射为 PairError::Timeout 并清理。
    #[tokio::test(start_paused = true)]
    async fn submit_pin_send_deadline_timeout_maps_to_pair_timeout_and_deletes() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        *api.submit_delay.lock().unwrap() = Some(Duration::from_millis(10));
        *api.submit_result.lock().unwrap() = VecDeque::from([Err(ApiError::Timeout)]);
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(
            matches!(err.error, PairError::Timeout),
            "expected PairError::Timeout, got {:?}",
            err.error
        );
        assert!(matches!(err.cleanup, Cleanup::Deleted(1)));
        assert!(!peer_left(&api));
    }

    // (自查 Cat-1) 发现阶段 GET /api/pin 遇到瞬时错误退出时，也必须尝试有界清理已出现的会话。
    #[tokio::test(start_paused = true)]
    async fn discovery_api_error_runs_cleanup() {
        let api = MockPinApi::default();
        api.add(&id(1), "192.0.2.10");
        api.pending_errors
            .lock()
            .unwrap()
            .push_back(ApiError::Status(500));
        let err = coordinator()
            .pair_begin(owner_a(), &api, req())
            .await
            .unwrap_err();
        assert!(matches!(err.error, PairError::Api(ApiError::Status(500))));
        assert!(
            matches!(err.cleanup, Cleanup::Deleted(1)),
            "discovery API error must clean up existing matching session, got {:?}",
            err.cleanup
        );
        assert!(!peer_left(&api));
    }

    // (review-3 #6) 发现阶段清理：补查 GET 与全部 DELETE 必须共享同一个总截止时间（3 s），
    // 预算耗尽时立即结束并报告超时/未确认清理，不得逐个串行等满。
    #[tokio::test(start_paused = true)]
    async fn discovery_cleanup_shares_single_deadline_across_get_and_deletes() {
        let api = MockPinApi::default();
        for n in 1..=4 {
            api.add(&id(n), "192.0.2.10");
        }
        *api.pending_delay.lock().unwrap() = Some(Duration::from_secs(1));
        *api.delete_delay.lock().unwrap() = Some(Duration::from_millis(1_500));

        let start = Instant::now();
        let cleanup = discovery_cleanup(&api, &req(), "test").await;
        let elapsed = start.elapsed();

        assert!(
            elapsed <= CLEANUP_DISCOVERY_TIMEOUT + Duration::from_millis(50),
            "discovery_cleanup must respect shared 3s budget, took {elapsed:?}"
        );
        assert!(
            matches!(cleanup, Cleanup::Failed(ApiError::Timeout)),
            "exhausted cleanup budget must report Timeout (unconfirmed sessions), got {cleanup:?}"
        );
        // 1s GET + 1.5s 第 1 次 DELETE = 2.5s，第 2 次 DELETE 会在 3.0s 截止处被截断，至少 3 条未删。
        assert!(
            api.pending.lock().unwrap().len() >= 3,
            "remaining sessions should stay unconfirmed after deadline"
        );
    }

    // (review-4 #6) 两个截止分支的 unconfirmed 计数必须等于「匹配总数 - 已确认删除数」，
    // 不得漏计前面已失败或返回 false 的条目。
    #[tokio::test(start_paused = true)]
    async fn delete_all_timeout_unconfirmed_counts_prior_failures() {
        let matches: Vec<PendingPairing> = (1..=3)
            .map(|n| PendingPairing {
                id: id(n).parse().unwrap(),
                name: "roth".to_owned(),
                address: "192.0.2.10".to_owned(),
            })
            .collect();

        // 分支 A（timeout_at 超时）：第 1 条 HTTP 500 失败，第 2 条超时 → 3 条全部未确认删除。
        let api_a = MockPinApi::default();
        *api_a.delete_script.lock().unwrap() = VecDeque::from([
            (Duration::from_millis(100), Err(ApiError::Status(500))),
            (Duration::from_secs(5), Ok(true)),
        ]);
        let (cleanup_a, unconfirmed_a) =
            delete_all_report(&api_a, &matches, Instant::now() + Duration::from_secs(1)).await;
        assert!(matches!(cleanup_a, Cleanup::Failed(ApiError::Timeout)));
        assert_eq!(
            unconfirmed_a, 3,
            "timeout branch must include prior failed DELETE in unconfirmed count"
        );

        // 分支 B（循环开头已达截止）：第 1 条成功、第 2 条返回 500 且耗时耗尽截止，
        // 轮到第 3 条入口命中 Instant::now() >= deadline → 仅 1 条确认删除，unconfirmed 应为 2。
        let api_b = MockPinApi::default();
        *api_b.delete_script.lock().unwrap() = VecDeque::from([
            (Duration::from_millis(200), Ok(true)),
            (Duration::from_millis(800), Err(ApiError::Status(500))),
        ]);
        let (cleanup_b, unconfirmed_b) =
            delete_all_report(&api_b, &matches, Instant::now() + Duration::from_secs(1)).await;
        assert!(matches!(cleanup_b, Cleanup::Failed(ApiError::Timeout)));
        assert_eq!(
            unconfirmed_b, 2,
            "pre-loop deadline branch must equal total - deleted"
        );
    }
}
