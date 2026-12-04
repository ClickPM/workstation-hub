//! RFC CPace-Ristretto255-SHA512、无歧义配对码与单窗口状态机。
//!
//! R6 profile 使用架构文档固定的 DSI / context / CI，并将 CPace 的 64 字节
//! SHA-512 输出截取前 32 字节作为 ISK。所有秘密值在 drop 时清零。

use crate::HostId;
use blake3::Hasher;
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use sha2::{Digest, Sha512};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// R6 CPace profile 的域分隔标识。
pub const CPACE_DSI: &[u8] = b"wsh-cpace-ristretto255-sha512-v1";
/// 配对上下文前缀。
pub const PAIR_CONTEXT_PREFIX: &[u8] = b"wsh-pair-context-v1";
/// 配对 CI 前缀。
pub const PAIR_CI_PREFIX: &[u8] = b"wsh-pair-ci-v1";
/// 配对 AD 前缀。
pub const PAIR_AD_PREFIX: &[u8] = b"wsh-pair-ad-v1";
/// 确认 transcript 前缀。
pub const PAIR_TRANSCRIPT_PREFIX: &[u8] = b"wsh-pair-transcript-v1";
/// 无歧义 base32 字母表（31 个符号）。
pub const PAIR_CODE_ALPHABET: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
/// 配对窗口 TTL 下限（秒）。
pub const PAIR_WINDOW_MIN_TTL_S: u32 = 10;
/// 配对窗口 TTL 上限（秒）。
pub const PAIR_WINDOW_MAX_TTL_S: u32 = 300;
/// 每个窗口最大失败次数。
pub const PAIR_WINDOW_MAX_ATTEMPTS: u8 = 3;
/// 每个窗口最多允许的在途配对连接数；与控制连接槽位完全独立。
pub const PAIR_WINDOW_MAX_INFLIGHT: usize = 4;
/// 配对连接硬截止上限（窗口 TTL 可能更长，但单次交互不得超过此时长）。
pub const PAIR_CONNECTION_TIMEOUT: Duration = Duration::from_secs(15);
/// 窗口关闭时等待首条配对流的短超时。
pub const PAIR_CLOSED_STREAM_TIMEOUT: Duration = Duration::from_secs(2);

/// 配对码或密码学输入错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PairCodeError {
    /// 规范化后长度不为 8。
    #[error("pair code must contain exactly 8 symbols")]
    InvalidLength,
    /// 含有字母表之外的字符。
    #[error("pair code contains an invalid symbol")]
    InvalidSymbol,
}

/// 8 字符配对码；`Debug` 永远打码。
#[derive(Clone, Eq, PartialEq)]
pub struct PairCode(Zeroizing<[u8; 8]>);

impl PairCode {
    /// 用 CSPRNG 生成 8 字符规范配对码。
    pub fn generate() -> Self {
        let mut out = [0u8; 8];
        for byte in &mut out {
            // 31 * 8 = 248；拒绝高 8 个值，避免 modulo 偏差。
            let index = loop {
                let candidate = rand::random::<u8>();
                if candidate < 248 {
                    break usize::from(candidate % 31);
                }
            };
            *byte = PAIR_CODE_ALPHABET[index];
        }
        Self(Zeroizing::new(out))
    }

    /// 规范化：仅忽略大小写与 `-`，其余非法字符一律拒绝。
    pub fn normalize(input: &str) -> Result<Self, PairCodeError> {
        let mut out = [0u8; 8];
        let mut len = 0usize;
        for byte in input.bytes() {
            if byte == b'-' {
                continue;
            }
            if len == out.len() {
                return Err(PairCodeError::InvalidLength);
            }
            let upper = byte.to_ascii_uppercase();
            let symbol = PAIR_CODE_ALPHABET
                .iter()
                .find(|candidate| **candidate == upper)
                .copied()
                .ok_or(PairCodeError::InvalidSymbol)?;
            out[len] = symbol;
            len += 1;
        }
        if len != out.len() {
            return Err(PairCodeError::InvalidLength);
        }
        Ok(Self(Zeroizing::new(out)))
    }

    /// 返回规范 8 字节 ASCII 口令。
    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    /// 返回 `XXXX-XXXX` 展示文本。
    pub fn formatted(&self) -> String {
        let mut out = String::with_capacity(9);
        for (index, byte) in self.0.iter().enumerate() {
            if index == 4 {
                out.push('-');
            }
            out.push(char::from(*byte));
        }
        out
    }
}

impl fmt::Debug for PairCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairCode(***)")
    }
}

impl fmt::Display for PairCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.formatted())
    }
}

fn prepend_len(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 5);
    let mut value = bytes.len() as u128;
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out.extend_from_slice(bytes);
    out
}

fn lv_cat(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(&prepend_len(part));
    }
    out
}

/// 构造严格绑定双方 SPKI 与双方 nonce 的 context。
pub fn pair_context(
    client_spki: &HostId,
    server_spki: &HostId,
    client_nonce: [u8; 16],
    server_nonce: [u8; 16],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_CONTEXT_PREFIX.len() + 32 + 32 + 16 + 16);
    out.extend_from_slice(PAIR_CONTEXT_PREFIX);
    out.extend_from_slice(client_spki.as_bytes());
    out.extend_from_slice(server_spki.as_bytes());
    out.extend_from_slice(&client_nonce);
    out.extend_from_slice(&server_nonce);
    out
}

/// 构造 CPace CI。
pub fn pair_ci(context: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_CI_PREFIX.len() + context.len());
    out.extend_from_slice(PAIR_CI_PREFIX);
    out.extend_from_slice(context);
    out
}

/// 构造 CPace associated data；R6 帧仅传输压缩群元素，AD 由 context 隐式确定。
pub fn pair_ad(context: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_AD_PREFIX.len() + context.len());
    out.extend_from_slice(PAIR_AD_PREFIX);
    out.extend_from_slice(context);
    out
}

fn generator_string(dsi: &[u8], password: &[u8], ci: &[u8], sid: &[u8]) -> Vec<u8> {
    const SHA512_BLOCK_BYTES: usize = 128;
    let dsi_len = prepend_len(dsi).len();
    let password_len = prepend_len(password).len();
    let zpad_len = SHA512_BLOCK_BYTES.saturating_sub(dsi_len + password_len + 1);
    let zpad = vec![0u8; zpad_len];
    lv_cat(&[dsi, password, &zpad, ci, sid])
}

fn is_identity(point: &RistrettoPoint) -> bool {
    point.compress().to_bytes() == [0u8; 32]
}

fn generator_from_parts(dsi: &[u8], password: &[u8], ci: &[u8], sid: &[u8]) -> RistrettoPoint {
    let digest = Sha512::digest(generator_string(dsi, password, ci, sid));
    let mut uniform = [0u8; 64];
    uniform.copy_from_slice(&digest);
    RistrettoPoint::from_uniform_bytes(&uniform)
}

/// CPace 协议错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CpaceError {
    /// 对端公共消息不是合法 Ristretto255 编码。
    #[error("invalid CPace peer message")]
    InvalidPeerMessage,
    /// 对端公共消息或共享结果为单位元。
    #[error("CPace identity element is not allowed")]
    IdentityElement,
    /// 本端派生结果意外为单位元。
    #[error("CPace generator is the identity element")]
    IdentityGenerator,
}

/// CPace 一方状态；秘密标量在 drop 时清零。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CpaceRole {
    /// 客户端 / initiator。
    Initiator,
    /// 服务端 / responder。
    Responder,
}

/// 单次 CPace 尝试。
pub struct CpaceAttempt {
    role: CpaceRole,
    scalar: Zeroizing<Scalar>,
    context: Vec<u8>,
    server_msg: [u8; 32],
    client_msg: [u8; 32],
}

impl fmt::Debug for CpaceAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpaceAttempt")
            .field("role", &self.role)
            .field("context_len", &self.context.len())
            .finish_non_exhaustive()
    }
}

impl CpaceAttempt {
    fn new(
        role: CpaceRole,
        code: &PairCode,
        client_spki: &HostId,
        server_spki: &HostId,
        client_nonce: [u8; 16],
        server_nonce: [u8; 16],
    ) -> Result<Self, CpaceError> {
        let context = pair_context(client_spki, server_spki, client_nonce, server_nonce);
        let ci = pair_ci(&context);
        let generator = generator_from_parts(CPACE_DSI, code.as_bytes(), &ci, &context);
        if is_identity(&generator) {
            return Err(CpaceError::IdentityGenerator);
        }
        // 64 字节随机输入按模群阶归约，得到均匀非零标量；零值重采样。
        let scalar = loop {
            let candidate = Scalar::from_bytes_mod_order_wide(&rand::random::<[u8; 64]>());
            if candidate != Scalar::ZERO {
                break candidate;
            }
        };
        let public = (generator * scalar).compress().to_bytes();
        let (client_msg, server_msg) = match role {
            CpaceRole::Initiator => (public, [0u8; 32]),
            CpaceRole::Responder => ([0u8; 32], public),
        };
        Ok(Self {
            role,
            scalar: Zeroizing::new(scalar),
            context,
            server_msg,
            client_msg,
        })
    }

    /// 客户端收到 challenge 后创建 initiator 状态。
    pub fn initiator(
        code: &PairCode,
        client_spki: &HostId,
        server_spki: &HostId,
        client_nonce: [u8; 16],
        server_nonce: [u8; 16],
        server_msg: [u8; 32],
    ) -> Result<Self, CpaceError> {
        let mut attempt = Self::new(
            CpaceRole::Initiator,
            code,
            client_spki,
            server_spki,
            client_nonce,
            server_nonce,
        )?;
        attempt.server_msg = server_msg;
        Ok(attempt)
    }

    /// 服务端收到 start 后创建 responder 状态。
    pub fn responder(
        code: &PairCode,
        client_spki: &HostId,
        server_spki: &HostId,
        client_nonce: [u8; 16],
        server_nonce: [u8; 16],
    ) -> Result<Self, CpaceError> {
        Self::new(
            CpaceRole::Responder,
            code,
            client_spki,
            server_spki,
            client_nonce,
            server_nonce,
        )
    }

    /// 本端公共消息。
    pub fn public_message(&self) -> [u8; 32] {
        match self.role {
            CpaceRole::Initiator => self.client_msg,
            CpaceRole::Responder => self.server_msg,
        }
    }

    /// 服务端公共消息（initiator 收到 challenge 后已知）。
    pub fn server_message(&self) -> [u8; 32] {
        self.server_msg
    }

    /// 接收对端公共消息并派生 32 字节 ISK。
    pub fn finish(&self, peer_message: [u8; 32]) -> Result<Zeroizing<[u8; 32]>, CpaceError> {
        let peer = CompressedRistretto(peer_message)
            .decompress()
            .ok_or(CpaceError::InvalidPeerMessage)?;
        if is_identity(&peer) {
            return Err(CpaceError::IdentityElement);
        }
        let shared = peer * *self.scalar;
        if is_identity(&shared) {
            return Err(CpaceError::IdentityElement);
        }
        // initiator/responder 角色固定，transcript 顺序恒为 client_msg || server_msg。
        // responder 在收到对端消息前不知道 client_msg，因此此处用 peer_message 补齐。
        let (client_msg, server_msg) = match self.role {
            CpaceRole::Initiator => (self.client_msg, self.server_msg),
            CpaceRole::Responder => (peer_message, self.server_msg),
        };
        let mut transcript = Vec::with_capacity(64);
        transcript.extend_from_slice(&client_msg);
        transcript.extend_from_slice(&server_msg);
        let shared = shared.compress().to_bytes();
        let mut input = lv_cat(&[&[CPACE_DSI, b"_ISK"].concat(), &self.context, &shared]);
        input.extend_from_slice(&transcript);
        let digest = Sha512::digest(input);
        let mut isk = [0u8; 32];
        isk.copy_from_slice(&digest[..32]);
        Ok(Zeroizing::new(isk))
    }
}

fn confirmation_transcript(
    context: &[u8],
    server_msg: &[u8; 32],
    client_msg: &[u8; 32],
    client_label: &[u8],
) -> Vec<u8> {
    let label_len = u32::try_from(client_label.len()).expect("client label length fits u32");
    let mut out = Vec::with_capacity(
        PAIR_TRANSCRIPT_PREFIX.len() + context.len() + 64 + 4 + client_label.len(),
    );
    out.extend_from_slice(PAIR_TRANSCRIPT_PREFIX);
    out.extend_from_slice(context);
    out.extend_from_slice(server_msg);
    out.extend_from_slice(client_msg);
    out.extend_from_slice(&label_len.to_be_bytes());
    out.extend_from_slice(client_label);
    out
}

fn confirmation_mac(isk: &[u8; 32], domain: &[u8], transcript: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new_keyed(isk);
    hasher.update(domain);
    hasher.update(transcript);
    *hasher.finalize().as_bytes()
}

/// 计算 `client_mac`。
pub fn client_mac(
    isk: &[u8; 32],
    context: &[u8],
    server_msg: &[u8; 32],
    client_msg: &[u8; 32],
    client_label: &[u8],
) -> [u8; 32] {
    confirmation_mac(
        isk,
        b"wsh-pair-client-confirm",
        &confirmation_transcript(context, server_msg, client_msg, client_label),
    )
}

/// 计算 `server_mac`。
pub fn server_mac(
    isk: &[u8; 32],
    context: &[u8],
    server_msg: &[u8; 32],
    client_msg: &[u8; 32],
    client_label: &[u8],
) -> [u8; 32] {
    confirmation_mac(
        isk,
        b"wsh-pair-server-confirm",
        &confirmation_transcript(context, server_msg, client_msg, client_label),
    )
}

/// 常量时间验证 32 字节 MAC。
pub fn verify_mac(expected: &[u8; 32], actual: &[u8; 32]) -> bool {
    expected.ct_eq(actual).into()
}

/// 配对窗口错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PairWindowError {
    /// TTL 不在 10..=300 秒。
    #[error("pair window ttl must be in 10..=300 seconds")]
    InvalidTtl,
    /// 已有未过期窗口。
    #[error("pair window is already open")]
    Busy,
    /// 窗口不存在、已过期、已成功或已手动关闭。
    #[error("pair window is closed")]
    Closed,
}

/// 新打开的配对窗口；code 只供本机显示。
#[derive(Clone, Debug)]
pub struct OpenedPairWindow {
    /// 规范配对码。
    pub code: PairCode,
    /// TTL 秒数。
    pub ttl_s: u32,
    /// 单调时钟过期时刻。
    pub expires_at: Instant,
}

/// 已认证尝试的窗口凭证；旧窗口的凭证在成功 / 关闭后立即失效。
#[derive(Clone, Debug)]
pub struct PairAttempt {
    /// 当前窗口代号。
    pub window_id: u64,
    /// 本次尝试代号。
    pub attempt_id: u64,
    /// 规范配对码。
    pub code: PairCode,
    /// 当前剩余尝试次数。
    pub remaining_attempts: u8,
    /// 窗口过期时刻。
    pub expires_at: Instant,
}

#[derive(Clone, Debug)]
struct Window {
    id: u64,
    code: PairCode,
    expires_at: Instant,
    remaining_attempts: u8,
    inflight: usize,
}

/// 在途配对连接配额守卫；所有退出路径都会释放当前窗口的独立配额。
pub struct PairSlot {
    manager: Arc<PairWindowManager>,
    window_id: u64,
}

impl Drop for PairSlot {
    fn drop(&mut self) {
        let mut state = self.manager.inner.lock().expect("pair window lock");
        PairWindowManager::prune_expired(&mut state, Instant::now());
        if let Some(window) = state.current.as_mut()
            && window.id == self.window_id
        {
            window.inflight = window.inflight.saturating_sub(1);
        }
    }
}

#[derive(Debug, Default)]
struct WindowState {
    current: Option<Window>,
    next_window_id: u64,
    next_attempt_id: u64,
}

/// 单窗口互斥、TTL 与 3 次失败锁死的配对窗口管理器。
#[derive(Debug)]
pub struct PairWindowManager {
    inner: Mutex<WindowState>,
}

impl Default for PairWindowManager {
    fn default() -> Self {
        Self {
            inner: Mutex::new(WindowState::default()),
        }
    }
}

impl PairWindowManager {
    fn prune_expired(state: &mut WindowState, now: Instant) {
        if state
            .current
            .as_ref()
            .is_some_and(|window| now >= window.expires_at)
        {
            state.current = None;
        }
    }

    /// 打开新窗口；已有未过期窗口返回 `Busy`。
    pub fn open(&self, ttl_s: u32, now: Instant) -> Result<OpenedPairWindow, PairWindowError> {
        if !(PAIR_WINDOW_MIN_TTL_S..=PAIR_WINDOW_MAX_TTL_S).contains(&ttl_s) {
            return Err(PairWindowError::InvalidTtl);
        }
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        if state.current.is_some() {
            return Err(PairWindowError::Busy);
        }
        state.next_window_id = state.next_window_id.wrapping_add(1);
        let id = state.next_window_id;
        let code = PairCode::generate();
        let expires_at = now + Duration::from_secs(u64::from(ttl_s));
        state.current = Some(Window {
            id,
            code: code.clone(),
            expires_at,
            remaining_attempts: PAIR_WINDOW_MAX_ATTEMPTS,
            inflight: 0,
        });
        Ok(OpenedPairWindow {
            code,
            ttl_s,
            expires_at,
        })
    }

    /// 开始一次尝试；窗口关闭 / 过期时返回 `Closed`。
    pub fn begin_attempt(&self, now: Instant) -> Result<PairAttempt, PairWindowError> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        let (window_id, code, remaining_attempts, expires_at) = {
            let window = state.current.as_ref().ok_or(PairWindowError::Closed)?;
            (
                window.id,
                window.code.clone(),
                window.remaining_attempts,
                window.expires_at,
            )
        };
        state.next_attempt_id = state.next_attempt_id.wrapping_add(1);
        Ok(PairAttempt {
            window_id,
            attempt_id: state.next_attempt_id,
            code,
            remaining_attempts,
            expires_at,
        })
    }

    /// 开始一次尝试并取得独立在途配额；窗口关闭 / 过期 / 配额耗尽时返回相应错误。
    pub fn try_begin_attempt(
        self: &Arc<Self>,
        now: Instant,
    ) -> Result<(PairAttempt, PairSlot), PairWindowError> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        let window_id = {
            let window = state.current.as_mut().ok_or(PairWindowError::Closed)?;
            if window.inflight >= PAIR_WINDOW_MAX_INFLIGHT {
                return Err(PairWindowError::Busy);
            }
            window.inflight += 1;
            window.id
        };
        state.next_attempt_id = state.next_attempt_id.wrapping_add(1);
        let window = state.current.as_ref().expect("window checked above");
        let attempt = PairAttempt {
            window_id,
            attempt_id: state.next_attempt_id,
            code: window.code.clone(),
            remaining_attempts: window.remaining_attempts,
            expires_at: window.expires_at,
        };
        Ok((
            attempt,
            PairSlot {
                manager: self.clone(),
                window_id,
            },
        ))
    }

    /// 校验某次尝试仍属于当前未关闭窗口；用于持久化前拒绝旧窗口 / 已成功窗口的迟到尝试。
    pub fn attempt_is_current(&self, window_id: u64, attempt_id: u64, now: Instant) -> bool {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        state.current.as_ref().is_some_and(|window| {
            window.id == window_id && attempt_id != 0 && window.remaining_attempts > 0
        })
    }

    /// 记录一次失败；返回剩余次数。第 3 次失败立即关闭窗口。
    pub fn fail_attempt(
        &self,
        window_id: u64,
        attempt_id: u64,
        now: Instant,
    ) -> Result<u8, PairWindowError> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        let window = state.current.as_mut().ok_or(PairWindowError::Closed)?;
        if window.id != window_id || attempt_id == 0 {
            return Err(PairWindowError::Closed);
        }
        window.remaining_attempts = window.remaining_attempts.saturating_sub(1);
        let remaining = window.remaining_attempts;
        if remaining == 0 {
            state.current = None;
        }
        Ok(remaining)
    }

    /// 标记成功并立即关闭窗口，使全部在途尝试失效。
    pub fn complete_attempt(
        &self,
        window_id: u64,
        _attempt_id: u64,
        now: Instant,
    ) -> Result<(), PairWindowError> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        let window = state.current.as_ref().ok_or(PairWindowError::Closed)?;
        if window.id != window_id {
            return Err(PairWindowError::Closed);
        }
        state.current = None;
        Ok(())
    }

    /// 当前未过期窗口的单调 id；无窗口返回 None。
    pub fn current_window_id(&self) -> Option<u64> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, Instant::now());
        state.current.as_ref().map(|window| window.id)
    }

    /// 当前是否存在未过期且未关闭的配对窗口。
    pub fn is_open(&self) -> bool {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, Instant::now());
        state.current.is_some()
    }

    /// 手动关闭窗口；无窗口时返回 false。
    pub fn close(&self) -> bool {
        let mut state = self.inner.lock().expect("pair window lock");
        state.current.take().is_some()
    }

    /// 返回窗口剩余时长；无窗口时返回 None。
    pub fn remaining_duration(&self) -> Option<Duration> {
        let mut state = self.inner.lock().expect("pair window lock");
        let now = Instant::now();
        Self::prune_expired(&mut state, now);
        state
            .current
            .as_ref()
            .map(|window| window.expires_at.saturating_duration_since(now))
    }

    /// 返回窗口剩余整秒，向上取整。
    pub fn remaining_seconds(&self, now: Instant) -> Option<u32> {
        let mut state = self.inner.lock().expect("pair window lock");
        Self::prune_expired(&mut state, now);
        let window = state.current.as_ref()?;
        let remaining = window.expires_at.saturating_duration_since(now);
        let secs = remaining
            .as_secs()
            .saturating_add(u64::from(remaining.subsec_nanos() != 0));
        Some(u32::try_from(secs).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> (HostId, HostId) {
        (HostId::from_bytes([1; 32]), HostId::from_bytes([2; 32]))
    }

    #[test]
    fn pair_code_normalization_is_strict_and_unambiguous() {
        let code = PairCode::normalize("abcd-efgh").unwrap();
        assert_eq!(code.as_bytes(), b"ABCDEFGH");
        assert_eq!(code.formatted(), "ABCD-EFGH");
        for invalid in [
            "ABCDEFG0", "ABCDEFGI", "ABCDEFGL", "ABCDEFGO", "ABCDEFG!", "ABCDEFG",
        ] {
            assert!(PairCode::normalize(invalid).is_err(), "accepted {invalid}");
        }
        assert!(!format!("{code:?}").contains("ABCD"));
    }

    #[test]
    fn cpace_generator_matches_ristretto255_sha512_vector() {
        let dsi = b"CPaceRistretto255";
        let password = b"Password";
        let ci = b"\nAinitiator\nBresponder";
        let sid = [
            0x7e, 0x4b, 0x47, 0x91, 0xd6, 0xa8, 0xef, 0x01, 0x9b, 0x93, 0x6c, 0x79, 0xfb, 0x7f,
            0x2c, 0x57,
        ];
        let digest = Sha512::digest(generator_string(dsi, password, ci, &sid));
        assert_eq!(
            &digest[..],
            &[
                0xa5, 0xce, 0x44, 0x6f, 0x63, 0xa1, 0xae, 0x6d, 0x1f, 0xee, 0x80, 0xfa, 0x67, 0xd0,
                0xb4, 0x00, 0x4a, 0x4b, 0x12, 0x83, 0xec, 0x55, 0x49, 0xa4, 0x62, 0xbf, 0x33, 0xa6,
                0xc1, 0xae, 0x06, 0xa0, 0x87, 0x1f, 0x9b, 0xf4, 0x85, 0x45, 0xf4, 0x9b, 0x2a, 0x79,
                0x2e, 0xed, 0x25, 0x5a, 0xc0, 0x4f, 0x52, 0x75, 0x8c, 0x9c, 0x60, 0x44, 0x83, 0x06,
                0x81, 0x0b, 0x44, 0xe9, 0x86, 0xe3, 0xdc, 0xbb,
            ]
        );
        let generator = generator_from_parts(dsi, password, ci, &sid);
        // draft-irtf-cfrg-cpace-09 修正了 08 的 Ristretto 测试向量。
        let expected = [
            0x5e, 0x25, 0x41, 0x1c, 0xa1, 0xad, 0x7c, 0x9d, 0xeb, 0xfd, 0x0b, 0x33, 0xad, 0x98,
            0x7a, 0x95, 0xce, 0xfe, 0xf2, 0xd3, 0xf1, 0x5d, 0xcc, 0x8b, 0xd2, 0x64, 0x15, 0xa5,
            0xdf, 0xe2, 0xe1, 0x5a,
        ];
        assert_eq!(generator.compress().to_bytes(), expected);
    }

    #[test]
    fn cpace_correct_code_produces_equal_isk_and_confirmation() {
        let code = PairCode::normalize("ABCDEFGH").unwrap();
        let (client, server) = ids();
        let client_nonce = [3; 16];
        let server_nonce = [4; 16];
        let responder =
            CpaceAttempt::responder(&code, &client, &server, client_nonce, server_nonce).unwrap();
        let initiator = CpaceAttempt::initiator(
            &code,
            &client,
            &server,
            client_nonce,
            server_nonce,
            responder.public_message(),
        )
        .unwrap();
        let client_isk = initiator.finish(responder.public_message()).unwrap();
        let server_isk = responder.finish(initiator.public_message()).unwrap();
        assert_eq!(&*client_isk, &*server_isk);
        let context = pair_context(&client, &server, client_nonce, server_nonce);
        let cmac = client_mac(
            &client_isk,
            &context,
            &responder.public_message(),
            &initiator.public_message(),
            b"Windows",
        );
        let smac = server_mac(
            &server_isk,
            &context,
            &responder.public_message(),
            &initiator.public_message(),
            b"Windows",
        );
        assert_ne!(cmac, smac);
        assert!(verify_mac(&cmac, &cmac));
        assert!(!verify_mac(&cmac, &smac));
    }

    #[test]
    fn cpace_wrong_code_or_tampered_spki_does_not_match() {
        let good = PairCode::normalize("ABCDEFGH").unwrap();
        let bad = PairCode::normalize("22222222").unwrap();
        let (client, server) = ids();
        let client_nonce = [3; 16];
        let server_nonce = [4; 16];
        let responder =
            CpaceAttempt::responder(&good, &client, &server, client_nonce, server_nonce).unwrap();
        let wrong = CpaceAttempt::initiator(
            &bad,
            &client,
            &server,
            client_nonce,
            server_nonce,
            responder.public_message(),
        )
        .unwrap();
        assert_ne!(
            &*wrong.finish(responder.public_message()).unwrap(),
            &*responder.finish(wrong.public_message()).unwrap()
        );
        let tampered = HostId::from_bytes([9; 32]);
        let wrong_id = CpaceAttempt::initiator(
            &good,
            &tampered,
            &server,
            client_nonce,
            server_nonce,
            responder.public_message(),
        )
        .unwrap();
        assert_ne!(
            &*wrong_id.finish(responder.public_message()).unwrap(),
            &*responder.finish(wrong_id.public_message()).unwrap()
        );
    }

    #[test]
    fn cpace_rejects_identity_and_invalid_peer_messages() {
        let code = PairCode::normalize("ABCDEFGH").unwrap();
        let (client, server) = ids();
        let attempt = CpaceAttempt::responder(&code, &client, &server, [1; 16], [2; 16]).unwrap();
        assert_eq!(attempt.finish([0u8; 32]), Err(CpaceError::IdentityElement));
        assert_eq!(
            attempt.finish([0xff; 32]),
            Err(CpaceError::InvalidPeerMessage)
        );
        assert!(
            PairCode::generate()
                .as_bytes()
                .iter()
                .all(|byte| { PAIR_CODE_ALPHABET.contains(byte) })
        );
    }

    #[test]
    fn pair_window_locks_after_three_failures_and_reopens() {
        let manager = PairWindowManager::default();
        let now = Instant::now();
        let opened = manager.open(10, now).unwrap();
        assert!(matches!(manager.open(10, now), Err(PairWindowError::Busy)));
        for expected in [2, 1, 0] {
            let attempt = manager.begin_attempt(now).unwrap();
            assert_eq!(attempt.code, opened.code);
            assert_eq!(
                manager
                    .fail_attempt(attempt.window_id, attempt.attempt_id, now)
                    .unwrap(),
                expected
            );
        }
        assert!(matches!(
            manager.begin_attempt(now),
            Err(PairWindowError::Closed)
        ));
        let reopened = manager.open(10, now).unwrap();
        assert_ne!(reopened.code, opened.code);
        assert_eq!(manager.begin_attempt(now).unwrap().remaining_attempts, 3);
    }

    #[test]
    fn pair_window_success_and_close_invalidate_inflight_attempts() {
        let manager = PairWindowManager::default();
        let now = Instant::now();
        manager.open(10, now).unwrap();
        let first = manager.begin_attempt(now).unwrap();
        let second = manager.begin_attempt(now).unwrap();
        manager
            .complete_attempt(first.window_id, first.attempt_id, now)
            .unwrap();
        assert!(matches!(
            manager.fail_attempt(second.window_id, second.attempt_id, now),
            Err(PairWindowError::Closed)
        ));
        manager.open(10, now).unwrap();
        assert!(manager.close());
        assert!(!manager.close());
        assert!(matches!(
            manager.begin_attempt(now),
            Err(PairWindowError::Closed)
        ));
    }

    #[test]
    fn pair_inflight_quota_is_independent_bounded_and_released_on_drop() {
        let manager = Arc::new(PairWindowManager::default());
        let now = Instant::now();
        manager.open(10, now).unwrap();
        let mut slots = Vec::new();
        for _ in 0..PAIR_WINDOW_MAX_INFLIGHT {
            slots.push(manager.try_begin_attempt(now).unwrap().1);
        }
        assert!(matches!(
            manager.try_begin_attempt(now),
            Err(PairWindowError::Busy)
        ));
        slots.pop();
        assert!(manager.try_begin_attempt(now).is_ok());
    }

    #[test]
    fn pair_window_ttl_expires_and_remaining_seconds_rounds_up() {
        let manager = PairWindowManager::default();
        let now = Instant::now();
        assert!(matches!(
            manager.open(9, now),
            Err(PairWindowError::InvalidTtl)
        ));
        assert!(matches!(
            manager.open(301, now),
            Err(PairWindowError::InvalidTtl)
        ));
        manager.open(10, now).unwrap();
        assert_eq!(
            manager.remaining_seconds(now + Duration::from_millis(1)),
            Some(10)
        );
        assert!(matches!(
            manager.begin_attempt(now + Duration::from_secs(10)),
            Err(PairWindowError::Closed)
        ));
        // 过期窗口不阻止本机打开新窗口。
        assert!(manager.open(10, now + Duration::from_secs(10)).is_ok());
    }
}
