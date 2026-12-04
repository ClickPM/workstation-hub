//! `draft-irtf-cfrg-cpace-18` CPaceRistretto255、无歧义配对码与单窗口状态机。
//!
//! R6 profile 使用 Initiator/Responder 模式的完整 64 字节 ISK，并显式绑定双方
//! SPKI 与 nonce。所有秘密值在 drop 时清零。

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

/// `draft-irtf-cfrg-cpace-18` 的 Ristretto255 DSI。
pub const CPACE_DSI: &[u8] = b"CPaceRistretto255";
/// `draft-irtf-cfrg-cpace-18` 的 Ristretto255 ISK DSI。
pub const CPACE_DSI_ISK: &[u8] = b"CPaceRistretto255_ISK";
/// 配对上下文前缀（仅用于显式确认 transcript）。
pub const PAIR_CONTEXT_PREFIX: &[u8] = b"wsh-pair-context-v1";
/// 配对 CI 前缀。
pub const PAIR_CI_PREFIX: &[u8] = b"wsh-pair-ci-v1";
/// Initiator（服务端）AD 前缀。
pub const PAIR_ADA_PREFIX: &[u8] = b"wsh-pair-ada-v1";
/// Responder（客户端）AD 前缀。
pub const PAIR_ADB_PREFIX: &[u8] = b"wsh-pair-adb-v1";
/// 配对 sid 前缀。
pub const PAIR_SID_PREFIX: &[u8] = b"wsh-pair-sid-v1";
/// 确认密钥派生上下文。
pub const PAIR_CONFIRM_KEY_CONTEXT: &str = "wsh-pair-confirm-key-v1";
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
/// 配对 ALPN 的独立并发连接上限。
pub const PAIR_MAX_CONCURRENT_CONNS: usize = PAIR_WINDOW_MAX_INFLIGHT;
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

/// 构造 CPace sid：`b"wsh-pair-sid-v1" || client_nonce || server_nonce`。
pub fn pair_sid(client_nonce: [u8; 16], server_nonce: [u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_SID_PREFIX.len() + 32);
    out.extend_from_slice(PAIR_SID_PREFIX);
    out.extend_from_slice(&client_nonce);
    out.extend_from_slice(&server_nonce);
    out
}

/// 构造 CPace CI：`lv_cat(prefix, server_spki, client_spki)`。
pub fn pair_ci(server_spki: &HostId, client_spki: &HostId) -> Vec<u8> {
    lv_cat(&[
        PAIR_CI_PREFIX,
        server_spki.as_bytes(),
        client_spki.as_bytes(),
    ])
}

/// Initiator（服务端）associated data。
pub fn pair_ad_a(server_spki: &HostId, server_nonce: [u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_ADA_PREFIX.len() + 32 + 16);
    out.extend_from_slice(PAIR_ADA_PREFIX);
    out.extend_from_slice(server_spki.as_bytes());
    out.extend_from_slice(&server_nonce);
    out
}

/// Responder（客户端）associated data。
pub fn pair_ad_b(client_spki: &HostId, client_nonce: [u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAIR_ADB_PREFIX.len() + 32 + 16);
    out.extend_from_slice(PAIR_ADB_PREFIX);
    out.extend_from_slice(client_spki.as_bytes());
    out.extend_from_slice(&client_nonce);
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
    /// Initiator（Party A）；R6 中由先发 `server_msg` 的服务端承担。
    Initiator,
    /// Responder（Party B）；R6 中由后发 `client_msg` 的客户端承担。
    Responder,
}

/// 单次 CPace 尝试。
pub struct CpaceAttempt {
    role: CpaceRole,
    scalar: Zeroizing<Scalar>,
    sid: Vec<u8>,
    ad_a: Vec<u8>,
    ad_b: Vec<u8>,
    server_msg: [u8; 32],
    client_msg: [u8; 32],
}

impl fmt::Debug for CpaceAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpaceAttempt")
            .field("role", &self.role)
            .field("sid_len", &self.sid.len())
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
        let sid = pair_sid(client_nonce, server_nonce);
        let ci = pair_ci(server_spki, client_spki);
        let generator = generator_from_parts(CPACE_DSI, code.as_bytes(), &ci, &sid);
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
            CpaceRole::Initiator => ([0u8; 32], public),
            CpaceRole::Responder => (public, [0u8; 32]),
        };
        Ok(Self {
            role,
            scalar: Zeroizing::new(scalar),
            sid,
            ad_a: pair_ad_a(server_spki, server_nonce),
            ad_b: pair_ad_b(client_spki, client_nonce),
            server_msg,
            client_msg,
        })
    }

    /// 客户端收到 challenge 后创建 Responder 状态。
    pub fn initiator(
        code: &PairCode,
        client_spki: &HostId,
        server_spki: &HostId,
        client_nonce: [u8; 16],
        server_nonce: [u8; 16],
        server_msg: [u8; 32],
    ) -> Result<Self, CpaceError> {
        let mut attempt = Self::new(
            CpaceRole::Responder,
            code,
            client_spki,
            server_spki,
            client_nonce,
            server_nonce,
        )?;
        attempt.server_msg = server_msg;
        Ok(attempt)
    }

    /// 服务端收到 start 后创建 Initiator 状态（先发 `server_msg`）。
    pub fn responder(
        code: &PairCode,
        client_spki: &HostId,
        server_spki: &HostId,
        client_nonce: [u8; 16],
        server_nonce: [u8; 16],
    ) -> Result<Self, CpaceError> {
        Self::new(
            CpaceRole::Initiator,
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
            CpaceRole::Initiator => self.server_msg,
            CpaceRole::Responder => self.client_msg,
        }
    }

    /// 服务端公共消息（initiator 收到 challenge 后已知）。
    pub fn server_message(&self) -> [u8; 32] {
        self.server_msg
    }

    /// 接收对端公共消息并派生完整 64 字节 ISK。
    pub fn finish(&self, peer_message: [u8; 32]) -> Result<Zeroizing<[u8; 64]>, CpaceError> {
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
        let (client_msg, server_msg) = match self.role {
            CpaceRole::Initiator => (peer_message, self.server_msg),
            CpaceRole::Responder => (self.client_msg, self.server_msg),
        };
        Ok(derive_isk(
            &self.sid,
            shared.compress().to_bytes(),
            &server_msg,
            &self.ad_a,
            &client_msg,
            &self.ad_b,
        ))
    }
}

fn transcript_ir(ya: &[u8; 32], ad_a: &[u8], yb: &[u8; 32], ad_b: &[u8]) -> Vec<u8> {
    let mut out = lv_cat(&[ya, ad_a]);
    out.extend_from_slice(&lv_cat(&[yb, ad_b]));
    out
}

fn derive_isk(
    sid: &[u8],
    shared: [u8; 32],
    ya: &[u8; 32],
    ad_a: &[u8],
    yb: &[u8; 32],
    ad_b: &[u8],
) -> Zeroizing<[u8; 64]> {
    let mut input = lv_cat(&[CPACE_DSI_ISK, sid, &shared]);
    input.extend_from_slice(&transcript_ir(ya, ad_a, yb, ad_b));
    Zeroizing::new(Sha512::digest(input).into())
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

fn confirmation_mac(key: &[u8; 32], domain: &[u8], transcript: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new_keyed(key);
    hasher.update(domain);
    hasher.update(transcript);
    *hasher.finalize().as_bytes()
}

/// 计算 `client_mac`。
pub fn client_mac(
    isk: &[u8; 64],
    context: &[u8],
    server_msg: &[u8; 32],
    client_msg: &[u8; 32],
    client_label: &[u8],
) -> [u8; 32] {
    let key = Zeroizing::new(blake3::derive_key(PAIR_CONFIRM_KEY_CONTEXT, isk));
    confirmation_mac(
        &key,
        b"wsh-pair-client-confirm",
        &confirmation_transcript(context, server_msg, client_msg, client_label),
    )
}

/// 计算 `server_mac`。
pub fn server_mac(
    isk: &[u8; 64],
    context: &[u8],
    server_msg: &[u8; 32],
    client_msg: &[u8; 32],
    client_label: &[u8],
) -> [u8; 32] {
    let key = Zeroizing::new(blake3::derive_key(PAIR_CONFIRM_KEY_CONTEXT, isk));
    confirmation_mac(
        &key,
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

    fn hex<const N: usize>(value: &str) -> [u8; N] {
        assert_eq!(value.len(), N * 2);
        let mut out = [0u8; N];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn cpace_draft18_appendix_b3_full_vector() {
        let dsi = b"CPaceRistretto255";
        let password = b"Password";
        let ci = hex::<26>("6f630b425f726573706f6e6465720b415f696e69746961746f72");
        let sid = hex::<16>("7e4b4791d6a8ef019b936c79fb7f2c57");
        let mut expected_generator = Vec::new();
        expected_generator.extend_from_slice(&hex::<28>(
            "11435061636552697374726574746f3235350850617373776f726464",
        ));
        expected_generator.extend_from_slice(&[0u8; 100]);
        expected_generator.extend_from_slice(
            &hex::<44>("1a6f630b425f726573706f6e6465720b415f696e69746961746f72107e4b4791d6a8ef019b936c79fb7f2c57"),
        );
        assert_eq!(expected_generator.len(), 172);
        assert_eq!(
            generator_string(dsi, password, &ci, &sid),
            expected_generator
        );
        assert_eq!(
            Sha512::digest(generator_string(dsi, password, &ci, &sid)).as_slice(),
            &hex::<64>(
                "c63a5750e2439c17ccd8213be14fde2f87e1bc637001a97f5929c77b30ea0e08afbc75ace5d3d73b2842a79d01488c5fd7ea30d475ee609545af1bfd1ff77c8e"
            ),
        );
        let generator = generator_from_parts(dsi, password, &ci, &sid);
        assert_eq!(
            generator.compress().to_bytes(),
            hex::<32>("a6fc82c3b8968fbb2e06fee81ca858586dea50d248f0c7ca6a18b0902a30b36b"),
        );

        let ya = Scalar::from_bytes_mod_order(hex::<32>(
            "da3d23700a9e5699258aef94dc060dfda5ebb61f02a5ea77fad53f4ff0976d08",
        ));
        let yb = Scalar::from_bytes_mod_order(hex::<32>(
            "d2316b454718c35362d83d69df6320f38578ed5984651435e2949762d900b80d",
        ));
        let point_a = (generator * ya).compress().to_bytes();
        let point_b = (generator * yb).compress().to_bytes();
        assert_eq!(
            point_a,
            hex::<32>("d40fb265a7abeaee7939d91a585fe59f7053f982c296ec413c624c669308f87a"),
        );
        assert_eq!(
            point_b,
            hex::<32>("08bcf6e9777a9c313a3db6daa510f2d398403319c2341bd506a92e672eb7e307"),
        );
        let shared = (generator * ya * yb).compress().to_bytes();
        assert_eq!(
            shared,
            hex::<32>("e22b1ef7788f661478f3cddd4c600774fc0f41e6b711569190ff88fa0e607e09"),
        );
        let isk = derive_isk(&sid, shared, &point_a, b"ADa", &point_b, b"ADb");
        assert_eq!(
            &*isk,
            &hex::<64>(
                "4c5469a16b2364c4b944ebc1a79e51d1674ad47db26e8718154f59faebfaa52d8346f30aa58377117eb20d527f2cbc5c76381f7fd372e89df8239f87f2e02ed1"
            ),
        );
    }

    #[test]
    fn cpace_rejects_tampered_ad_ci_or_sid() {
        let sid = [7u8; 16];
        let shared = hex::<32>("e22b1ef7788f661478f3cddd4c600774fc0f41e6b711569190ff88fa0e607e09");
        let ya = [1u8; 32];
        let yb = [2u8; 32];
        let context = b"wsh-pair-context-v1";
        let base = derive_isk(&sid, shared, &ya, b"ADa", &yb, b"ADb");
        let expected = client_mac(&base, context, &ya, &yb, b"Windows");
        for changed in [
            derive_isk(&sid, shared, &ya, b"ADx", &yb, b"ADb"),
            derive_isk(&sid, shared, &ya, b"ADa", &yb, b"ADx"),
            derive_isk(&[8u8; 16], shared, &ya, b"ADa", &yb, b"ADb"),
        ] {
            assert_ne!(&*base, &*changed);
            assert!(!verify_mac(
                &expected,
                &client_mac(&changed, context, &ya, &yb, b"Windows"),
            ));
        }
        let changed_ci_generator =
            generator_from_parts(CPACE_DSI, b"Password", b"different CI", &sid);
        assert_ne!(
            changed_ci_generator.compress().to_bytes(),
            generator_from_parts(CPACE_DSI, b"Password", b"ADa", &sid)
                .compress()
                .to_bytes(),
        );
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
    fn confirmation_fixed_vector_matches_independent_transcript_formula() {
        let client = HostId::from_bytes([0x11; 32]);
        let server = HostId::from_bytes([0x22; 32]);
        let client_nonce = [0x33; 16];
        let server_nonce = [0x44; 16];
        let server_msg = [0x55; 32];
        let client_msg = [0x66; 32];
        let client_label = b"Windows";
        let isk = [0x77; 64];

        // 独立按规范公式手拼，不调用 pair_context / confirmation_transcript。
        let mut transcript = Vec::new();
        transcript.extend_from_slice(b"wsh-pair-transcript-v1");
        transcript.extend_from_slice(b"wsh-pair-context-v1");
        transcript.extend_from_slice(client.as_bytes());
        transcript.extend_from_slice(server.as_bytes());
        transcript.extend_from_slice(&client_nonce);
        transcript.extend_from_slice(&server_nonce);
        transcript.extend_from_slice(&server_msg);
        transcript.extend_from_slice(&client_msg);
        transcript.extend_from_slice(&(client_label.len() as u32).to_be_bytes());
        transcript.extend_from_slice(client_label);

        let key = blake3::derive_key("wsh-pair-confirm-key-v1", &isk);
        let mut client_hasher = blake3::Hasher::new_keyed(&key);
        client_hasher.update(b"wsh-pair-client-confirm");
        client_hasher.update(&transcript);
        let expected_client = *client_hasher.finalize().as_bytes();
        let mut server_hasher = blake3::Hasher::new_keyed(&key);
        server_hasher.update(b"wsh-pair-server-confirm");
        server_hasher.update(&transcript);
        let expected_server = *server_hasher.finalize().as_bytes();

        let context = pair_context(&client, &server, client_nonce, server_nonce);
        assert_eq!(
            client_mac(&isk, &context, &server_msg, &client_msg, client_label,),
            expected_client
        );
        assert_eq!(
            server_mac(&isk, &context, &server_msg, &client_msg, client_label,),
            expected_server
        );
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
