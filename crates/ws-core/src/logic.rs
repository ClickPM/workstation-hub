//! 可独立单测的信道 / 会话纯逻辑。

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// 指数退避。
#[derive(Clone, Debug)]
pub struct Backoff {
    initial: Duration,
    max: Duration,
    current: Duration,
}

impl Backoff {
    /// 创建退避器。
    pub fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max,
            current: initial,
        }
    }
    /// 取当前退避并翻倍到上限。
    pub fn next_delay(&mut self) -> Duration {
        let out = self.current;
        self.current = (self.current * 2).min(self.max);
        out
    }
    /// 成功Hello后复位。
    pub fn reset(&mut self) {
        self.current = self.initial;
    }
}

/// 升档门禁：K 次连续成功且冷却期满足。
#[derive(Clone, Debug)]
pub struct PromotionGate {
    k: u32,
    cooldown: Duration,
    successes: u32,
}

impl PromotionGate {
    /// 创建门禁。
    pub fn new(k: u32, cooldown: Duration) -> Self {
        Self {
            k,
            cooldown,
            successes: 0,
        }
    }
    /// 记录一次探测结果并判断是否允许升档。
    pub fn probe(&mut self, ok: bool, now: Instant, last_switch: Instant) -> bool {
        if ok {
            self.successes += 1;
        } else {
            self.successes = 0;
        }
        self.successes >= self.k && now.duration_since(last_switch) >= self.cooldown
    }
    /// 切换后清零。
    pub fn reset(&mut self) {
        self.successes = 0;
    }
}

/// 事件重放环。
#[derive(Clone, Debug)]
pub struct EventRing<T> {
    len: usize,
    age: Duration,
    events: VecDeque<(u64, Instant, T)>,
}

impl<T> EventRing<T> {
    /// 创建重放环。
    pub fn new(len: usize, age: Duration) -> Self {
        Self {
            len,
            age,
            events: VecDeque::new(),
        }
    }
    /// 追加事件。
    pub fn push(&mut self, seq: u64, at: Instant, value: T) {
        self.events.push_back((seq, at, value));
        while self.events.len() > self.len {
            self.events.pop_front();
        }
        while self
            .events
            .front()
            .is_some_and(|(_, t, _)| at.duration_since(*t) > self.age)
        {
            self.events.pop_front();
        }
    }
    /// 取 `(after, current]` 中仍在环内的事件；缺首部则返回 None。
    pub fn replay_after(&self, after: u64, current: u64, now: Instant) -> Option<Vec<&T>> {
        if after > current {
            return None;
        }
        if after == current {
            return Some(Vec::new());
        }
        let first = self
            .events
            .iter()
            .find(|(s, at, _)| *s > after && now.duration_since(*at) <= self.age)?;
        if first.0 != after + 1 {
            return None;
        }
        let mut out = Vec::new();
        for (seq, at, value) in &self.events {
            if *seq > after && *seq <= current && now.duration_since(*at) <= self.age {
                out.push(value);
            }
        }
        (out.len() as u64 == current - after).then_some(out)
    }
    /// 当前条数。
    pub fn len(&self) -> usize {
        self.events.len()
    }
    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// 去重缓存条目状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DedupState<T> {
    /// 仍在执行。
    Pending,
    /// 已完成。
    Done(T),
}

/// 按会话隔离的 RPC 去重缓存。
#[derive(Clone, Debug)]
pub struct DedupCache<K, V> {
    cap: usize,
    ttl: Duration,
    entries: HashMap<K, (Instant, DedupState<V>)>,
}

impl<K: Eq + std::hash::Hash + Copy, V: Clone> DedupCache<K, V> {
    /// 创建缓存。
    pub fn new(cap: usize, ttl: Duration) -> Self {
        Self {
            cap,
            ttl,
            entries: HashMap::new(),
        }
    }
    /// 查询未过期条目。
    pub fn get(&self, key: &K, now: Instant) -> Option<&DedupState<V>> {
        self.entries
            .get(key)
            .and_then(|(at, v)| (now.duration_since(*at) <= self.ttl).then_some(v))
    }
    /// 插入或刷新条目；满时淘汰最旧 Done，不淘汰 Pending。
    pub fn insert(&mut self, key: K, now: Instant, state: DedupState<V>) {
        self.entries.insert(key, (now, state));
        while self.entries.len() > self.cap {
            if let Some(old) = self
                .entries
                .iter()
                .filter(|(_, (_, s))| matches!(s, DedupState::Done(_)))
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| *k)
            {
                self.entries.remove(&old);
            } else {
                break;
            }
        }
    }
    /// 条数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
