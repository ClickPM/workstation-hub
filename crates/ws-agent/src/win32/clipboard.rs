//! Win32 剪贴板平台层（规则 6 允许 unsafe 的位置）：捕获 / 应用 / 格式转换。
//!
//! 关键不变量：
//! 1. 绝不记录或持久化剪贴板正文、票据或完整 hash；`Debug` 不含正文。
//! 2. 读取路径在任何正文访问之前先检查 owner / own seq / 敏感格式 / 来源标记；
//!    文件剪贴板走独立 `CF_HDROP` 缝，隐私标志先于路径读取。
//! 3. 所有 GMEM 句柄 RAII 管理：`SetClipboardData` 成功后所有权移交 OS，绝不 double-free；
//!    借来的 `GetClipboardData` 句柄绝不 free。
//! 4. 纯转换函数（DIB ↔ PNG、UTF-16 文本、敏感名分类）不触碰 OS 剪贴板，可单测。
//! 5. 同表示回环抑制统一走 [`is_recent`] 助手；测试必须走同一调用缝。

use std::path::PathBuf;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use tokio::sync::watch;
use ws_core::clipboard::{ClipFingerprint, ClipPayload, RecentWrites};
use ws_proto::clipboard::{MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, ORIGIN_MARKER};
use ws_proto::wire::rpc::{ClipEntry, ClipboardKind};

/// 文件剪贴板本地提交相位；`Preparing -> Committing -> Applied` 为唯一成功路径。
/// 外层取消只能把 `Preparing` 原子地改为 `Aborted`，从而证明 OS 写入尚未开始。
pub(crate) mod file_apply_phase {
    pub const PREPARING: u8 = 0;
    pub const COMMITTING: u8 = 1;
    pub const APPLIED: u8 = 2;
    pub const ABORTED: u8 = 3;
}

/// 平台阻塞提交与异步外层共享的取消 / 截止 / 相位控制。
pub(crate) struct FileApplyControl<'a> {
    pub(crate) phase: &'a AtomicU8,
    pub(crate) cancel: &'a AtomicBool,
    pub(crate) deadline: Instant,
}

impl FileApplyControl<'_> {
    pub(crate) fn preparing(&self) -> bool {
        self.phase.load(Ordering::Acquire) == file_apply_phase::PREPARING
            && !self.cancel.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }

    pub(crate) fn abort(&self) {
        self.phase
            .store(file_apply_phase::ABORTED, Ordering::Release);
    }

    /// 与异步外层的取消竞争同一 CAS：成功者决定是否进入不可逆 OS 提交。
    pub(crate) fn begin_commit(&self) -> bool {
        if self.cancel.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            let _ = self.phase.compare_exchange(
                file_apply_phase::PREPARING,
                file_apply_phase::ABORTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            return false;
        }
        self.phase
            .compare_exchange(
                file_apply_phase::PREPARING,
                file_apply_phase::COMMITTING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub(crate) fn applied(&self) {
        self.phase
            .store(file_apply_phase::APPLIED, Ordering::Release);
    }
}

/// 解码后 DIB 像素内存预算（32 MiB）。
pub const MAX_DIB_BYTES: usize = 32 * 1024 * 1024;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

const MASK_R: u32 = 0x00FF_0000;
const MASK_G: u32 = 0x0000_FF00;
const MASK_B: u32 = 0x0000_00FF;
const MASK_A: u32 = 0xFF00_0000;

/// 剪贴板写入侧状态：own seq 防回环 + 同表示内容指纹环。
#[derive(Default)]
pub struct WinWriteState {
    /// 最近一次由本进程写入后的系统序列号。
    pub own_seq: Option<u32>,
    /// 3 秒窗口的同表示写入指纹（编码表示 hash，非像素 hash）。
    pub recent: RecentWrites,
}

/// Windows `CF_HDROP` 普通文件捕获结果；绝对路径只留在 agent 内存中，绝不入日志或线协议。
#[derive(Clone, Debug)]
pub struct CapturedFiles {
    /// 本地绝对路径。
    pub paths: Vec<PathBuf>,
    /// 与路径同序的净化元数据。
    pub entries: Vec<ClipEntry>,
    /// 文件总字节数。
    pub total_bytes: u64,
    /// 捕获时的稳定文件身份，供发送前逐片复核。
    pub identities: Vec<[u64; 2]>,
    /// 捕获完成时的系统剪贴板序号。
    pub sequence: u32,
}

/// 隐藏窗口剪贴板端口：序号 watch + 捕获 / 应用入口。
/// `hwnd_raw` 为 isize 以便跨线程传递；绝不 `Debug` 输出正文（本结构不含正文）。
#[derive(Clone)]
pub struct ClipboardPort {
    /// 传感器隐藏顶层窗口句柄（isize 位模式）。
    pub hwnd_raw: isize,
    changes: watch::Receiver<u32>,
    /// 写入侧共享状态。
    pub state: Arc<StdMutex<WinWriteState>>,
    #[cfg(test)]
    test_seq: Option<Arc<std::sync::atomic::AtomicU32>>,
    #[cfg(test)]
    test_apply_gate: Option<Arc<TestApplyGate>>,
    #[cfg(test)]
    test_prepare_gate: Option<Arc<TestPrepareGate>>,
    #[cfg(test)]
    pub(crate) test_apply_count: Arc<AtomicUsize>,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestApplyGate {
    pub(crate) started: StdMutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) release: StdMutex<Option<std::sync::mpsc::Receiver<()>>>,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestPrepareGate {
    pub(crate) started: StdMutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) release: StdMutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ClipboardPort {
    pub(crate) fn new(
        hwnd_raw: isize,
        changes: watch::Receiver<u32>,
        state: Arc<StdMutex<WinWriteState>>,
    ) -> Self {
        Self {
            hwnd_raw,
            changes,
            state,
            #[cfg(test)]
            test_seq: None,
            #[cfg(test)]
            test_apply_gate: None,
            #[cfg(test)]
            test_prepare_gate: None,
            #[cfg(test)]
            test_apply_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_mock(seq: Arc<std::sync::atomic::AtomicU32>) -> Self {
        let (_tx, changes) = watch::channel(seq.load(std::sync::atomic::Ordering::Relaxed));
        Self {
            hwnd_raw: 0,
            changes,
            state: Default::default(),
            test_seq: Some(seq),
            test_apply_gate: None,
            test_prepare_gate: None,
            test_apply_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_mock_with_apply_gate(
        seq: Arc<std::sync::atomic::AtomicU32>,
        gate: Arc<TestApplyGate>,
    ) -> Self {
        let (_tx, changes) = watch::channel(seq.load(std::sync::atomic::Ordering::Relaxed));
        Self {
            hwnd_raw: 0,
            changes,
            state: Default::default(),
            test_seq: Some(seq),
            test_apply_gate: Some(gate),
            test_prepare_gate: None,
            test_apply_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_mock_with_prepare_gate(
        seq: Arc<std::sync::atomic::AtomicU32>,
        gate: Arc<TestPrepareGate>,
    ) -> Self {
        let (_tx, changes) = watch::channel(seq.load(std::sync::atomic::Ordering::Relaxed));
        Self {
            hwnd_raw: 0,
            changes,
            state: Default::default(),
            test_seq: Some(seq),
            test_apply_gate: None,
            test_prepare_gate: Some(gate),
            test_apply_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// 剪贴板序号变化订阅（`WM_CLIPBOARDUPDATE` 驱动）。
    pub fn changes(&self) -> watch::Receiver<u32> {
        self.changes.clone()
    }

    /// 当前系统剪贴板序列号（不读取任何内容）。
    pub fn sequence(&self) -> u32 {
        #[cfg(test)]
        if let Some(ref seq) = self.test_seq {
            return seq.load(std::sync::atomic::Ordering::Relaxed);
        }
        imp::sequence_number()
    }

    /// 阻塞式捕获当前剪贴板内容；调用方必须在 `spawn_blocking` 中使用。
    ///
    /// 敏感 / 文件 / 自身写入 / 越界内容一律返回 `None`；绝不读取与类型不匹配的正文。
    /// `allowed` 按种类复查授权（registry / job lease 活性 + 该种类仍有合格主机）：
    /// 图像正文读取前检查 `allowed(Image)`、文本前检查 `allowed(Text)`，返回前按所选种类复核。
    pub fn capture(
        &self,
        seq: u32,
        allow_text: bool,
        allow_image: bool,
        allowed: impl Fn(ClipboardKind) -> bool,
    ) -> Option<(ClipPayload, u32)> {
        imp::capture(self, seq, allow_text, allow_image, allowed)
    }

    /// 阻塞式捕获 `CF_HDROP` 普通文件；敏感标记先于任何文件路径读取检查。
    pub fn capture_files(
        &self,
        seq: u32,
        allowed: impl Fn(ClipboardKind) -> bool,
    ) -> Option<CapturedFiles> {
        imp::capture_files(self, seq, allowed)
    }

    /// 阻塞式发布已完成落盘的 `CF_HDROP` 文件列表。
    ///
    /// `control` 把可取消的元数据准备与不可逆 OS 提交严格分开；外层在准备阶段
    /// 超时 / 取消时可原子赢得 CAS 并立即返回，无需等待卡住的阻塞任务。
    pub(crate) fn apply_files<G>(
        &self,
        expected: u32,
        paths: &[PathBuf],
        control: FileApplyControl<'_>,
        applied: &AtomicBool,
        on_applied: impl FnOnce(),
        allowed: impl FnOnce() -> Option<G>,
    ) -> bool {
        imp::apply_files(self, expected, paths, control, applied, on_applied, allowed)
    }

    /// 阻塞式原子应用远端载荷；调用方必须在 `spawn_blocking` 中使用。
    ///
    /// `allowed` 仅在打开剪贴板后、破坏性 `EmptyClipboard` 之前求值一次；
    /// 返回的守卫 `_permit` 一直持有到提交完成，把取消 / registry 变更与提交排序。
    pub fn apply<G>(
        &self,
        expected: u32,
        payload: &ClipPayload,
        allowed: impl FnOnce() -> Option<G>,
    ) -> bool {
        imp::apply(self, expected, payload, allowed)
    }
}

/// 统一的同表示回环抑制检查：加锁 + `RecentWrites::contains`。
/// 捕获路径对**所有格式**（canonical PNG 原始字节、UTF-8 canonical、DIB 原始表示）
/// 都必须经过本助手；锁失败按 `None` 处理，调用方 fail closed。
pub(crate) fn is_recent(port: &ClipboardPort, digest: ClipFingerprint) -> Option<bool> {
    let mut state = port.state.lock().ok()?;
    Some(state.recent.contains(digest, Instant::now()))
}

// ---- 纯函数：敏感格式名分类 ----

/// 已知的凭据管理器 / 敏感剪贴板格式名（大小写不敏感前缀或子串匹配）。
pub(crate) fn sensitive_format_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "keepass",
        "1password",
        "bitwarden",
        "password safe",
        "passwordsafe",
        "clipboard viewer ignore",
    ];
    NEEDLES.iter().any(|n| lower.contains(n))
}

/// 隐私控制格式名（固定名，注册格式）。
pub(crate) const FMT_EXCLUDE_MONITOR: &str = "ExcludeClipboardContentFromMonitorProcessing";
pub(crate) const FMT_CAN_HISTORY: &str = "CanIncludeInClipboardHistory";
pub(crate) const FMT_CAN_CLOUD: &str = "CanUploadToCloudClipboard";
pub(crate) const FMT_PNG: &str = "PNG";

// ---- 纯函数：DIB 解析与转换 ----

struct DibLayout {
    width: u32,
    height: u32,
    top_down: bool,
    bpp: u16,
    /// 32bpp 显式 alpha 掩码（0xFF00_0000）有效；否则 alpha 一律视为不透明。
    alpha: bool,
    pixel_offset: usize,
    stride: usize,
    logical_len: usize,
}

fn parse_dib_layout(bytes: &[u8], max_pixels: u64) -> Option<DibLayout> {
    if bytes.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    if header_size != 40 && header_size != 124 {
        return None;
    }
    if bytes.len() < header_size as usize {
        return None;
    }
    let width_i = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let height_i = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let planes = u16::from_le_bytes(bytes[12..14].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
    if planes != 1 || width_i <= 0 || height_i == 0 {
        return None;
    }
    if bpp != 24 && bpp != 32 {
        return None;
    }
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return None;
    }
    let top_down = height_i < 0;
    let height_abs = height_i.unsigned_abs();
    let width = width_i as u32;
    if !ws_proto::clipboard::valid_image_size(width, height_abs, max_pixels) {
        return None;
    }
    // 现代真彩 DIB 不接受调色板 / 内嵌 profile：避免偏移落入 profile 数据。
    let clr_used = u32::from_le_bytes(bytes[32..36].try_into().ok()?);
    if clr_used != 0 {
        return None;
    }
    if header_size == 124 {
        // BITMAPV5HEADER.bV5ProfileSize 位于偏移 116；非零即拒绝。
        let profile_size = u32::from_le_bytes(bytes[116..120].try_into().ok()?);
        if profile_size != 0 {
            return None;
        }
    }
    // 位域掩码：V5 头内嵌在偏移 40..56；40 字节头则跟在头后 12/16 字节。
    let mut mask_bytes_len = 0usize;
    let mut alpha = false;
    if compression == BI_BITFIELDS {
        // 40 字节头的掩码跟在头后：截断输入必须在任何切片读取前整体拒绝，
        // 绝无部分下标 panic 路径。
        if header_size == 40 && bytes.len() < 52 {
            return None;
        }
        let r = u32::from_le_bytes(bytes.get(40..44)?.try_into().ok()?);
        let g = u32::from_le_bytes(bytes.get(44..48)?.try_into().ok()?);
        let b = u32::from_le_bytes(bytes.get(48..52)?.try_into().ok()?);
        if (r, g, b) != (MASK_R, MASK_G, MASK_B) {
            return None;
        }
        if header_size == 124 {
            let a = u32::from_le_bytes(bytes.get(52..56)?.try_into().ok()?);
            match a {
                MASK_A => alpha = bpp == 32,
                0 => {}
                _ => return None,
            }
        } else {
            mask_bytes_len = 12;
        }
    }
    let stride = (width as usize)
        .checked_mul(bpp as usize)?
        .checked_add(31)?
        / 32
        * 4;
    let pixel_offset = (header_size as usize).checked_add(mask_bytes_len)?;
    let pixel_bytes = stride.checked_mul(height_abs as usize)?;
    let logical_len = pixel_offset.checked_add(pixel_bytes)?;
    if logical_len > bytes.len() || logical_len > MAX_DIB_BYTES {
        return None;
    }
    Some(DibLayout {
        width,
        height: height_abs,
        top_down,
        bpp,
        alpha,
        pixel_offset,
        stride,
        logical_len,
    })
}

/// 写 PNG 的有界 writer：超过 cap 前即报错，绝不分配超限缓冲。
struct CappedVec {
    buf: Vec<u8>,
    cap: usize,
    failed: bool,
}

impl CappedVec {
    fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            failed: false,
        }
    }
}

impl std::io::Write for CappedVec {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let Some(needed) = self.buf.len().checked_add(data.len()) else {
            self.failed = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "png output exceeds cap",
            ));
        };
        if self.failed || needed > self.cap {
            self.failed = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "png output exceeds cap",
            ));
        }
        // 按需扩容：倍增但不越过 cap，`try_reserve_exact` 失败即拒绝，
        // 绝不因 Vec 自发增长而超配超过 cap 的内存。
        if needed > self.buf.capacity() {
            let doubled = self.buf.capacity().saturating_mul(2).min(self.cap);
            let target = needed.max(doubled).min(self.cap);
            let extra = target.saturating_sub(self.buf.len());
            if self.buf.try_reserve_exact(extra).is_err() {
                self.failed = true;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "png output allocation failed",
                ));
            }
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// DIB（逻辑字节）→ PNG 转换结果。
pub(crate) struct DibImage {
    /// 编码后的 PNG（已经 `ClipPayload::new` 验证尺寸）。
    pub png: Vec<u8>,
    /// 源 DIB 逻辑字节指纹（编码表示 hash）。
    #[allow(dead_code)]
    pub fingerprint: ClipFingerprint,
}

/// 将 DIB 字节（BITMAPINFOHEADER 40 或 V5 124 起）行式转换为 PNG。
/// 在重新编码前调用方应以 `fingerprint` 检查 `RecentWrites` 实现抑制。
pub(crate) fn dib_to_png(bytes: &[u8], max_pixels: u64) -> Option<DibImage> {
    let layout = parse_dib_layout(bytes, max_pixels)?;
    let logical = &bytes[..layout.logical_len];
    let fingerprint = ClipFingerprint::of(ClipboardKind::Image, logical);
    let row_bytes = layout.width as usize * usize::from(layout.bpp / 8);
    let mut out = CappedVec::new(MAX_IMAGE_BYTES);
    {
        let mut encoder = png::Encoder::new(&mut out, layout.width, layout.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        let mut stream = writer.stream_writer().ok()?;
        use std::io::Write as _;
        let mut row = vec![0u8; layout.width as usize * 4];
        for display_row in 0..layout.height as usize {
            let src_row = if layout.top_down {
                display_row
            } else {
                layout.height as usize - 1 - display_row
            };
            let start = layout
                .pixel_offset
                .checked_add(src_row.checked_mul(layout.stride)?)?;
            let src = logical.get(start..start.checked_add(row_bytes)?)?;
            match layout.bpp {
                24 => {
                    for (px, dst) in src
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .zip(row.as_chunks_mut::<4>().0.iter_mut())
                    {
                        dst[0] = px[2];
                        dst[1] = px[1];
                        dst[2] = px[0];
                        dst[3] = 255;
                    }
                }
                _ => {
                    for (px, dst) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(row.as_chunks_mut::<4>().0.iter_mut())
                    {
                        dst[0] = px[2];
                        dst[1] = px[1];
                        dst[2] = px[0];
                        // 仅显式 alpha 掩码（V5 BITFIELDS 0xFF00_0000）保留 alpha；
                        // 其余（BI_RGB、零掩码）一律视为不透明。
                        dst[3] = if layout.alpha { px[3] } else { 255 };
                    }
                }
            }
            stream.write_all(&row).ok()?;
        }
        stream.finish().ok()?;
    }
    if out.failed {
        return None;
    }
    Some(DibImage {
        png: out.buf,
        fingerprint,
    })
}

/// 将 PNG 解码直接写入目标 DIBV5 缓冲（124 字节头 + bottom-up BGRA 像素）。
/// `dest.len()` 必须恰为 `124 + width*height*4`；任何不匹配 / 不支持输入返回 None。
///
/// - 输入长度在调用前已被 `MAX_IMAGE_BYTES` 约束；像素预算在分配前校验。
/// - 支持 EXPAND 后的 Gray / GrayAlpha / RGB / RGBA（strip 16）；alpha 如实保留。
/// - Adam7 交错输入明确不支持，直接拒绝（无全帧拷贝的实现代价）。
pub(crate) fn write_dibv5(png_bytes: &[u8], max_pixels: u64, dest: &mut [u8]) -> Option<()> {
    let cursor = std::io::Cursor::new(png_bytes);
    let mut decoder = png::Decoder::new(cursor);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if !ws_proto::clipboard::valid_image_size(width, height, max_pixels) {
        return None;
    }
    // 交错输入显式拒绝：`next_row` 对交错返回的是 pass 行而非显示行。
    if info.interlaced {
        return None;
    }
    let px_out = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if px_out > MAX_DIB_BYTES {
        return None;
    }
    let total = 124usize.checked_add(px_out)?;
    if total > MAX_DIB_BYTES || dest.len() != total {
        return None;
    }
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight {
        return None;
    }
    let samples = match color {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return None,
    };
    let line = reader.output_line_size(width)?;
    if line != width as usize * samples {
        return None;
    }
    // 先写头（全部静态字段），失败不触碰像素区语义。
    dest[0..4].copy_from_slice(&124u32.to_le_bytes());
    dest[4..8].copy_from_slice(&(width as i32).to_le_bytes());
    dest[8..12].copy_from_slice(&(height as i32).to_le_bytes()); // 正高度 = bottom-up
    dest[12..14].copy_from_slice(&1u16.to_le_bytes()); // planes
    dest[14..16].copy_from_slice(&32u16.to_le_bytes()); // bpp
    dest[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
    dest[20..24].copy_from_slice(&(px_out as u32).to_le_bytes()); // size image
    dest[40..44].copy_from_slice(&MASK_R.to_le_bytes());
    dest[44..48].copy_from_slice(&MASK_G.to_le_bytes());
    dest[48..52].copy_from_slice(&MASK_B.to_le_bytes());
    dest[52..56].copy_from_slice(&MASK_A.to_le_bytes());
    dest[56..60].copy_from_slice(&0x7353_4742u32.to_le_bytes()); // LCS_sRGB 'sRGB'
    // 行式解码直写目标：显示行 row（自顶向下）写入 bottom-up 位置。
    for row in 0..height as usize {
        let r = reader.next_row().ok()??;
        let data = r.data();
        if data.len() != line {
            return None;
        }
        let dst_row = height as usize - 1 - row;
        let base = 124usize.checked_add(dst_row.checked_mul(width as usize)?.checked_mul(4)?)?;
        let out_row = dest.get_mut(base..base.checked_add(width as usize * 4)?)?;
        match samples {
            1 => {
                for (i, dst) in out_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let g = data[i];
                    dst[0] = g;
                    dst[1] = g;
                    dst[2] = g;
                    dst[3] = 255;
                }
            }
            2 => {
                for (i, dst) in out_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let g = data[i * 2];
                    dst[0] = g;
                    dst[1] = g;
                    dst[2] = g;
                    dst[3] = data[i * 2 + 1];
                }
            }
            3 => {
                for (px, dst) in data
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(out_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    dst[0] = px[2];
                    dst[1] = px[1];
                    dst[2] = px[0];
                    dst[3] = 255;
                }
            }
            _ => {
                for (px, dst) in data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(out_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    dst[0] = px[2];
                    dst[1] = px[1];
                    dst[2] = px[0];
                    dst[3] = px[3];
                }
            }
        }
    }
    Some(())
}

/// 测试与简便入口：分配恰好的 Vec 并调用 [`write_dibv5`]。
#[cfg(test)]
pub(crate) fn png_to_dibv5(png_bytes: &[u8], max_pixels: u64) -> Option<Vec<u8>> {
    let cursor = std::io::Cursor::new(png_bytes);
    let decoder = png::Decoder::new(cursor);
    let reader = decoder.read_info().ok()?;
    let info = reader.info();
    let px = (info.width as usize)
        .checked_mul(info.height as usize)?
        .checked_mul(4)?;
    let total = 124usize.checked_add(px)?;
    if total > MAX_DIB_BYTES {
        return None;
    }
    let mut dest = vec![0u8; total];
    write_dibv5(png_bytes, max_pixels, &mut dest)?;
    Some(dest)
}

// ---- 纯函数：文本转换 ----

/// UTF-16LE 字节（必须含 NUL 终止符）→ UTF-8；缺终止符、非法 UTF-16（非替换）或越界返回 None。
pub(crate) fn utf16le_to_utf8(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    // 严格终止符：没有 NUL 的数据不信任边界，整体拒绝。
    let end = units.iter().position(|&u| u == 0)?;
    let text = String::from_utf16(&units[..end]).ok()?;
    let utf8 = text.into_bytes();
    if utf8.is_empty() || utf8.len() > ws_proto::clipboard::MAX_TEXT_BYTES {
        return None;
    }
    Some(utf8)
}

/// UTF-8 → NUL 终止 UTF-16LE 字节；Windows 文本剪贴板表示统一 CRLF。
pub(crate) fn utf8_to_utf16le_nul(text: &[u8]) -> Option<(Vec<u8>, ClipFingerprint)> {
    let mut normalized = std::borrow::Cow::Borrowed(std::str::from_utf8(text).ok()?);
    if normalized
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'\n' && (i == 0 || normalized.as_bytes()[i - 1] != b'\r'))
    {
        let mut out = String::with_capacity(normalized.len());
        for line in normalized.split_inclusive('\n') {
            if let Some(prefix) = line.strip_suffix('\n')
                && !prefix.ends_with('\r')
            {
                out.push_str(prefix);
                out.push_str("\r\n");
            } else {
                out.push_str(line);
            }
        }
        normalized = std::borrow::Cow::Owned(out);
    }
    let digest = ClipFingerprint::of(ClipboardKind::Text, normalized.as_bytes());
    let mut out = Vec::with_capacity((normalized.len() + 1) * 2);
    for unit in normalized.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    Some((out, digest))
}

// ---- 纯函数：PNG 结构截断 ----

const fn png_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static PNG_CRC_TABLE: [u32; 256] = png_crc_table();

fn png_chunk_crc(kind: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in kind.iter().chain(data) {
        crc = PNG_CRC_TABLE[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

/// 截掉首个完整合法 IEND 之后的尾部；结构、chunk 边界或 CRC 不合法即拒绝。
fn truncate_png(bytes: &mut Vec<u8>) -> Option<()> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    let mut seen_ihdr = false;
    let mut seen_idat = false;
    loop {
        let header_end = pos.checked_add(8)?;
        let header = bytes.get(pos..header_end)?;
        let len = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        let kind: &[u8; 4] = header[4..8].try_into().ok()?;
        if !kind.iter().all(u8::is_ascii_alphabetic) || !kind[2].is_ascii_uppercase() {
            return None;
        }
        let data_start = pos.checked_add(8)?;
        let data_end = data_start.checked_add(len)?;
        let chunk_end = data_end.checked_add(4)?;
        let data = bytes.get(data_start..data_end)?;
        let stored = u32::from_be_bytes(bytes.get(data_end..chunk_end)?.try_into().ok()?);
        if png_chunk_crc(kind, data) != stored {
            return None;
        }
        if !seen_ihdr {
            if kind != b"IHDR" || len != 13 {
                return None;
            }
            seen_ihdr = true;
        } else if kind == b"IHDR" {
            return None;
        }
        if kind == b"IDAT" {
            seen_idat = true;
        }
        if kind == b"IEND" {
            if len != 0 || !seen_idat {
                return None;
            }
            bytes.truncate(chunk_end);
            return Some(());
        }
        pos = chunk_end;
    }
}

#[cfg(windows)]
pub(crate) mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::thread::sleep;
    use std::time::Duration;
    use windows::Win32::Foundation::{
        ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
    };
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, CloseClipboard, EmptyClipboard, EnumClipboardFormats,
        GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
        OpenClipboard, RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };

    pub fn sequence_number() -> u32 {
        // SAFETY: 无前置不变量，仅读取系统序列号，不触碰内容。
        unsafe { GetClipboardSequenceNumber() }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// 注册自定义剪贴板格式；进程内重复注册返回同一 id。
    pub(crate) fn register_format(name: &str) -> Option<u32> {
        let wide = wide_null(name);
        // SAFETY: `wide` 在调用期间为有效 NUL 结尾 UTF-16 串。
        let id =
            unsafe { RegisterClipboardFormatW(windows::core::PCWSTR::from_raw(wide.as_ptr())) };
        (id != 0).then_some(id)
    }

    /// 为传感器窗口注册剪贴板监听；失败返回 false，调用方降级为无剪贴板支持。
    pub(crate) fn add_listener(hwnd_raw: isize) -> bool {
        let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
        // SAFETY: `hwnd` 为调用线程仍有效的顶层窗口；失败仅返回错误。
        unsafe { AddClipboardFormatListener(hwnd) }.is_ok()
    }

    /// 注销剪贴板监听；仅在窗口销毁前、且曾注册成功时调用。
    pub(crate) fn remove_listener(hwnd_raw: isize) {
        let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
        // SAFETY: `hwnd` 仍为有效窗口且此前 `AddClipboardFormatListener` 成功。
        let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
    }

    struct ClipboardOpenGuard;

    impl Drop for ClipboardOpenGuard {
        fn drop(&mut self) {
            // SAFETY: 与成功 `OpenClipboard` 配对，仅关闭一次。
            let _ = unsafe { CloseClipboard() };
        }
    }

    /// 有界重试打开剪贴板（10/20/30/40/50ms）；仅应在 blocking 线程调用。
    fn open_clipboard_bounded(hwnd: HWND) -> Option<ClipboardOpenGuard> {
        for (attempt, delay) in [0u64, 10, 20, 30, 40, 50].iter().enumerate() {
            if attempt > 0 {
                sleep(Duration::from_millis(*delay));
            }
            // SAFETY: `hwnd` 为有效隐藏顶层窗口；失败仅表示被其他进程占用。
            if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
                return Some(ClipboardOpenGuard);
            }
        }
        None
    }

    /// 借用的剪贴板数据视图；复制到有界 Vec 后句柄即失效概念上归还（绝不 free）。
    fn read_format_bytes(format: u32, cap: usize) -> Option<Vec<u8>> {
        // SAFETY: 剪贴板已打开；句柄由 OS 持有，绝不 free。
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        if handle.0.is_null() {
            return None;
        }
        let hg = HGLOBAL(handle.0);
        // SAFETY: `hg` 为有效 GMEM 句柄。
        let size = unsafe { GlobalSize(hg) };
        if size == 0 || size > cap {
            return None;
        }
        // SAFETY: `hg` 有效；锁定期仅在复制期间。
        let ptr = unsafe { GlobalLock(hg) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr`/`size` 来自同一存活句柄，复制完成后立即解锁。
        let copied = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
        // SAFETY: 与上述 GlobalLock 配对。
        let _ = unsafe { GlobalUnlock(hg) };
        Some(copied)
    }

    fn format_name(format: u32) -> Option<String> {
        let mut buf = [0u16; 256];
        // SAFETY: `buf` 为有效可写 UTF-16 缓冲；返回值为写入长度（不含 NUL）。
        let len = unsafe { GetClipboardFormatNameW(format, &mut buf) };
        if len <= 0 {
            return None;
        }
        String::from_utf16(&buf[..len as usize]).ok()
    }

    /// 枚举剪贴板格式及注册格式名；剪贴板须已打开。
    ///
    /// fail closed：枚举错误（`GetLastError != ERROR_SUCCESS`）、超过 512 个格式、
    /// 或注册格式名不可读（无法验证是否敏感）一律返回 None。
    fn enumerate_formats() -> Option<Vec<(u32, Option<String>)>> {
        let mut out = Vec::new();
        let mut format = 0u32;
        // SAFETY: 清除线程错误码以便区分枚举结束与枚举错误。
        unsafe { SetLastError(ERROR_SUCCESS) };
        loop {
            // SAFETY: 剪贴板已打开；返回 0 表示枚举结束或出错，用 GetLastError 区分。
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                // SAFETY: 无前置不变量，读取线程错误码。
                if unsafe { GetLastError() } != ERROR_SUCCESS {
                    return None;
                }
                break;
            }
            if out.len() >= 512 {
                return None;
            }
            let name = if format >= 0xC000 {
                // 注册格式名不可读 → 无法判断是否敏感 → fail closed。
                Some(format_name(format)?)
            } else {
                None
            };
            out.push((format, name));
        }
        Some(out)
    }

    /// 读取隐私标志格式（小端 DWORD）。格式已由枚举快照确认存在；
    /// 读不出 / malformed → fail closed（Some(false) 语义即拒绝）。
    /// 隐私标志 DWORD 判定（纯函数，可测）：仅精确 1 视为允许；
    /// 0 / 2+ / 截断一律 fail closed。
    pub(crate) fn dword_flag_allows(bytes: Option<&[u8]>) -> bool {
        match bytes {
            Some(bytes) if bytes.len() >= 4 => {
                let val = u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes"));
                val == 1
            }
            _ => false,
        }
    }

    /// 文件元数据指纹只含净化名、大小与 mtime，绝不预计算正文哈希。
    pub(crate) fn files_fingerprint(entries: &[ClipEntry]) -> ClipFingerprint {
        let mut metadata = Vec::new();
        for entry in entries {
            metadata.extend_from_slice(entry.name.as_bytes());
            metadata.push(0);
            metadata.extend_from_slice(&entry.size.to_le_bytes());
            metadata.extend_from_slice(&entry.mtime.to_le_bytes());
        }
        ClipFingerprint::of(ClipboardKind::File, &metadata)
    }

    /// 解析 `CF_HDROP` 的 `DROPFILES`；仅接受有界、完整、UTF-16/ANSI 双 NUL 结尾列表。
    pub(crate) fn parse_hdrop_paths(bytes: &[u8]) -> Option<Vec<PathBuf>> {
        if bytes.len() < 20 {
            return None;
        }
        let offset = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
        let wide = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
        if offset < 20 || offset >= bytes.len() || wide > 1 {
            return None;
        }
        let body = &bytes[offset..];
        let mut paths = Vec::new();
        let mut terminated = false;
        if wide == 1 {
            if !body.len().is_multiple_of(2) || !offset.is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let mut start = 0usize;
            for index in 0..units.len() {
                if units[index] != 0 {
                    continue;
                }
                if index == start {
                    if paths.is_empty() {
                        return None;
                    }
                    terminated = true;
                    break;
                }
                let text = String::from_utf16(&units[start..index]).ok()?;
                if text.is_empty() {
                    return None;
                }
                paths.push(PathBuf::from(text));
                if paths.len() > ws_proto::clipboard::MAX_FILE_ENTRIES {
                    return None;
                }
                start = index + 1;
            }
        } else {
            let mut start = 0usize;
            for index in 0..body.len() {
                if body[index] != 0 {
                    continue;
                }
                if index == start {
                    if paths.is_empty() {
                        return None;
                    }
                    terminated = true;
                    break;
                }
                let text = std::str::from_utf8(&body[start..index]).ok()?;
                if text.is_empty() {
                    return None;
                }
                paths.push(PathBuf::from(text));
                if paths.len() > ws_proto::clipboard::MAX_FILE_ENTRIES {
                    return None;
                }
                start = index + 1;
            }
        }
        if !terminated || paths.is_empty() || paths.len() > ws_proto::clipboard::MAX_FILE_ENTRIES {
            return None;
        }
        Some(paths)
    }

    fn scan_privacy_formats(
        formats: &[(u32, Option<String>)],
        seq: u32,
        read: impl Fn(u32, usize) -> Option<Vec<u8>>,
        sequence: impl Fn() -> u32,
    ) -> Option<()> {
        let mut marker_present = false;
        let mut exclude_present = false;
        let mut history_format = None;
        let mut cloud_format = None;
        for (format, name) in formats {
            let Some(name) = name.as_deref() else {
                continue;
            };
            if sensitive_format_name(name) {
                return None;
            }
            if name.eq_ignore_ascii_case(ORIGIN_MARKER) {
                marker_present = true;
            } else if name.eq_ignore_ascii_case(FMT_EXCLUDE_MONITOR) {
                exclude_present = true;
            } else if name.eq_ignore_ascii_case(FMT_CAN_HISTORY) {
                history_format = Some(*format);
            } else if name.eq_ignore_ascii_case(FMT_CAN_CLOUD) {
                cloud_format = Some(*format);
            }
        }
        if marker_present || exclude_present || sequence() != seq {
            return None;
        }
        for flag in [history_format, cloud_format].into_iter().flatten() {
            if !dword_flag_allows(read(flag, 16).as_deref()) {
                return None;
            }
        }
        Some(())
    }

    fn capture_files_locked(
        port: &ClipboardPort,
        seq: u32,
        formats: &[(u32, Option<String>)],
        allowed: impl Fn(ClipboardKind) -> bool,
        read: impl Fn(u32, usize) -> Option<Vec<u8>>,
        sequence: impl Fn() -> u32,
    ) -> Option<CapturedFiles> {
        if !formats.iter().any(|(format, _)| *format == CF_HDROP) {
            return None;
        }
        scan_privacy_formats(formats, seq, &read, &sequence)?;
        if !allowed(ClipboardKind::File) {
            return None;
        }
        // 只有隐私标志全部通过后，才第一次读取 CF_HDROP 路径。
        let bytes = read(CF_HDROP, 1024 * 1024)?;
        let paths = parse_hdrop_paths(&bytes)?;
        let mut entries = Vec::with_capacity(paths.len());
        let mut identities = Vec::with_capacity(paths.len());
        let mut total = 0u64;
        for path in &paths {
            if !path.is_absolute() {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().into_owned();
            ws_core::clipboard_files::sanitize_file_name(&name).ok()?;
            let (identity, size, modified) =
                ws_core::clipboard_files::regular_file_identity(path).ok()?;
            identities.push(identity);
            total = total.checked_add(size)?;
            if total > ws_proto::clipboard::MAX_FILE_TOTAL_BYTES {
                return None;
            }
            let mtime = modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis();
            entries.push(ClipEntry {
                name,
                size,
                mtime: i64::try_from(mtime).ok()?,
            });
        }
        ws_core::clipboard_files::validate_batch_names(
            entries.iter().map(|entry| entry.name.as_str()),
        )
        .ok()?;
        if is_recent(port, files_fingerprint(&entries))? {
            return None;
        }
        let sequence = sequence();
        if sequence == 0 || !allowed(ClipboardKind::File) {
            return None;
        }
        Some(CapturedFiles {
            paths,
            entries,
            identities,
            total_bytes: total,
            sequence,
        })
    }

    pub fn capture_files(
        port: &ClipboardPort,
        seq: u32,
        allowed: impl Fn(ClipboardKind) -> bool,
    ) -> Option<CapturedFiles> {
        if seq == 0 || sequence_number() != seq {
            return None;
        }
        {
            let state = port.state.lock().ok()?;
            if state.own_seq == Some(seq) {
                return None;
            }
        }
        let hwnd = HWND(port.hwnd_raw as *mut std::ffi::c_void);
        let _guard = open_clipboard_bounded(hwnd)?;
        if sequence_number() != seq {
            return None;
        }
        // SAFETY: 剪贴板已打开；仅查询 owner 句柄。
        if let Ok(owner) = unsafe { GetClipboardOwner() }
            && owner.0 == hwnd.0
        {
            return None;
        }
        let formats = enumerate_formats()?;
        capture_files_locked(
            port,
            seq,
            &formats,
            allowed,
            read_format_bytes,
            sequence_number,
        )
    }

    fn encode_hdrop(paths: &[PathBuf]) -> Option<Vec<u8>> {
        if paths.is_empty() || paths.len() > ws_proto::clipboard::MAX_FILE_ENTRIES {
            return None;
        }
        let mut wide = Vec::new();
        let mut names = Vec::with_capacity(paths.len());
        for path in paths {
            if !path.is_absolute() {
                return None;
            }
            let name = path.file_name()?.to_string_lossy();
            names.push(name);
            ws_core::clipboard_files::validate_regular_file(path).ok()?;
            for unit in path.as_os_str().encode_wide() {
                wide.extend_from_slice(&unit.to_le_bytes());
            }
            wide.extend_from_slice(&0u16.to_le_bytes());
        }
        ws_core::clipboard_files::validate_batch_names(names.iter().map(|name| name.as_ref()))
            .ok()?;
        wide.extend_from_slice(&0u16.to_le_bytes());
        let total = 20usize.checked_add(wide.len())?;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&20u32.to_le_bytes());
        out.extend_from_slice(&[0; 12]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&wide);
        Some(out)
    }

    pub fn apply_files<G>(
        port: &ClipboardPort,
        expected: u32,
        paths: &[PathBuf],
        control: FileApplyControl<'_>,
        applied: &AtomicBool,
        on_applied: impl FnOnce(),
        allowed: impl FnOnce() -> Option<G>,
    ) -> bool {
        #[cfg(test)]
        if port.test_seq.is_some() {
            if !control.preparing() {
                control.abort();
                return false;
            }
            if let Some(gate) = &port.test_prepare_gate {
                if let Some(tx) = gate.started.lock().ok().and_then(|mut tx| tx.take()) {
                    let _ = tx.send(());
                }
                if let Some(rx) = gate.release.lock().ok().and_then(|mut rx| rx.take()) {
                    let _ = rx.recv();
                }
            }
            if !control.preparing() {
                control.abort();
                return false;
            }
            let Some(permit) = allowed() else {
                control.abort();
                return false;
            };
            if !control.begin_commit() {
                return false;
            }
            port.test_apply_count.fetch_add(1, Ordering::Relaxed);
            applied.store(true, Ordering::Release);
            control.applied();
            on_applied();
            // 租约守卫只覆盖不可逆提交与状态落定；测试收尾门禁不得继续持锁。
            drop(permit);
            if let Some(gate) = &port.test_apply_gate {
                if let Some(tx) = gate.started.lock().ok().and_then(|mut tx| tx.take()) {
                    let _ = tx.send(());
                }
                if let Some(rx) = gate.release.lock().ok().and_then(|mut rx| rx.take()) {
                    let _ = rx.recv();
                }
            }
            return true;
        }

        if !control.preparing() {
            control.abort();
            return false;
        }
        let Some(body) = encode_hdrop(paths) else {
            control.abort();
            return false;
        };
        if !control.preparing() {
            control.abort();
            return false;
        }
        let Some(marker_format) = register_format(ORIGIN_MARKER) else {
            control.abort();
            return false;
        };
        let Some(cloud_format) = register_format(FMT_CAN_CLOUD) else {
            control.abort();
            return false;
        };
        let Some(marker) = OwnedGlobal::alloc_copy(b"wsh") else {
            control.abort();
            return false;
        };
        let Some(cloud_zero) = OwnedGlobal::alloc_copy(&0u32.to_le_bytes()) else {
            control.abort();
            return false;
        };
        let Some(drop_data) = OwnedGlobal::alloc_copy(&body) else {
            control.abort();
            return false;
        };
        let hwnd = HWND(port.hwnd_raw as *mut std::ffi::c_void);
        let Some(_guard) = open_clipboard_bounded(hwnd) else {
            control.abort();
            return false;
        };
        let Some(permit) = allowed() else {
            control.abort();
            return false;
        };
        if sequence_number() != expected {
            control.abort();
            return false;
        }
        if !control.begin_commit() {
            return false;
        }
        // SAFETY: 剪贴板已打开且为本进程排他持有；提交相位已原子进入 Committing。
        if unsafe { EmptyClipboard() }.is_err() {
            control.abort();
            return false;
        }
        if set_data(marker_format, marker).is_err()
            || set_data(cloud_format, cloud_zero).is_err()
            || set_data(CF_HDROP, drop_data).is_err()
        {
            control.abort();
            return false;
        }
        // OS 已实际接收 CF_HDROP；后续元数据 / 防回环收尾不得撤销这一提交事实。
        applied.store(true, Ordering::Release);
        control.applied();
        on_applied();
        // 两个租约守卫的职责到状态落定为止；绝不允许跨越后续 metadata 收尾。
        drop(permit);
        let seq = sequence_number();
        drop(_guard);
        let entries: Vec<ClipEntry> = paths
            .iter()
            .filter_map(|path| {
                let metadata = std::fs::metadata(path).ok()?;
                let modified = metadata
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                Some(ClipEntry {
                    name: path.file_name()?.to_string_lossy().into_owned(),
                    size: metadata.len(),
                    mtime: i64::try_from(modified.as_millis()).ok()?,
                })
            })
            .collect();
        if let Ok(mut state) = port.state.lock() {
            state.own_seq = Some(seq);
            state
                .recent
                .record(files_fingerprint(&entries), Instant::now());
        }
        true
    }

    fn finish_capture(
        payload: ClipPayload,
        allowed: impl Fn(ClipboardKind) -> bool,
        sequence: impl Fn() -> u32,
    ) -> Option<(ClipPayload, u32)> {
        if !allowed(payload.kind()) {
            return None;
        }
        let effective_seq = sequence();
        if effective_seq == 0 {
            return None;
        }
        Some((payload, effective_seq))
    }

    /// 打开剪贴板后的正文判定缝：测试注入格式读取与序号，绝不触碰真实系统剪贴板。
    /// 只在首次 `GetClipboardData`（含隐私标志）前比对原始序号；延迟渲染在排他
    /// 打开期间可合法推进序号，之后的有效序号统一在 finish 时采样。
    pub(super) fn capture_locked(
        port: &ClipboardPort,
        seq: u32,
        formats: &[(u32, Option<String>)],
        types: (bool, bool),
        allowed: impl Fn(ClipboardKind) -> bool,
        read: impl Fn(u32, usize) -> Option<Vec<u8>>,
        sequence: impl Fn() -> u32,
    ) -> Option<(ClipPayload, u32)> {
        let (allow_text, allow_image) = types;
        // 文件剪贴板（CF_HDROP）整体跳过。
        if formats.iter().any(|(f, _)| *f == CF_HDROP) {
            return None;
        }
        let mut png_format = None;
        let mut marker_present = false;
        let mut exclude_present = false;
        let mut history_format = None;
        let mut cloud_format = None;
        for (format, name) in formats {
            let Some(name) = name else { continue };
            if sensitive_format_name(name) {
                return None;
            }
            // 特殊名一律 ASCII 大小写不敏感匹配。
            if name.eq_ignore_ascii_case(ORIGIN_MARKER) {
                marker_present = true;
            } else if name.eq_ignore_ascii_case(FMT_EXCLUDE_MONITOR) {
                exclude_present = true;
            } else if name.eq_ignore_ascii_case(FMT_CAN_HISTORY) {
                history_format = Some(*format);
            } else if name.eq_ignore_ascii_case(FMT_CAN_CLOUD) {
                cloud_format = Some(*format);
            } else if name.eq_ignore_ascii_case(FMT_PNG) {
                png_format = Some(*format);
            }
        }
        if marker_present || exclude_present {
            return None;
        }
        // 任何正文 / 隐私标志读取前的唯一原始序号检查。
        if sequence() != seq {
            return None;
        }
        // 隐私标志：枚举快照已确认存在；值非 1 / 读不出 / malformed → fail closed。
        for flag in [history_format, cloud_format].into_iter().flatten() {
            if !dword_flag_allows(read(flag, 16).as_deref()) {
                return None;
            }
        }
        // 早期授权门：至少一个种类仍有合格授权才继续；逐种类在正文读取前再查。
        let image_ok = allow_image && allowed(ClipboardKind::Image);
        let text_ok = allow_text && allowed(ClipboardKind::Text);
        if !(image_ok || text_ok) {
            return None;
        }
        // 图像优先：PNG 注册格式 → CF_DIBV5 → CF_DIB；无可用图像再回退文本。
        // 可用性一律以枚举快照为准；已知存在的格式读不出正文即拒绝，不降级尝试其他表示。
        if allow_image {
            if let Some(fmt) = png_format {
                if !allowed(ClipboardKind::Image) {
                    return None;
                }
                let mut bytes = read(fmt, MAX_IMAGE_BYTES)?;
                truncate_png(&mut bytes)?;
                // canonical PNG 原始字节指纹：读取后立即检查同表示回环。
                let digest = ClipFingerprint::of(ClipboardKind::Image, &bytes);
                if is_recent(port, digest)? {
                    return None;
                }
                if let Ok(payload) = ClipPayload::new(ClipboardKind::Image, bytes, MAX_IMAGE_PIXELS)
                {
                    return finish_capture(payload, &allowed, &sequence);
                }
                return None;
            }
            for fmt in [CF_DIBV5, CF_DIB] {
                if !formats.iter().any(|(f, _)| *f == fmt) {
                    continue;
                }
                if !allowed(ClipboardKind::Image) {
                    return None;
                }
                let bytes = read(fmt, MAX_DIB_BYTES + 4096)?;
                // DIB 原始表示指纹：重编码前先抑制（剥离标记后只剩 DIB 的 echo）。
                let logical_digest = match parse_dib_layout(&bytes, MAX_IMAGE_PIXELS) {
                    Some(layout) if layout.logical_len <= bytes.len() => {
                        ClipFingerprint::of(ClipboardKind::Image, &bytes[..layout.logical_len])
                    }
                    _ => ClipFingerprint::of(ClipboardKind::Image, &bytes),
                };
                if is_recent(port, logical_digest)? {
                    return None;
                }
                let converted = dib_to_png(&bytes, MAX_IMAGE_PIXELS)?;
                if let Ok(payload) =
                    ClipPayload::new(ClipboardKind::Image, converted.png, MAX_IMAGE_PIXELS)
                {
                    return finish_capture(payload, &allowed, &sequence);
                }
                return None;
            }
        }
        if allow_text && formats.iter().any(|(f, _)| *f == CF_UNICODETEXT) {
            if !allowed(ClipboardKind::Text) {
                return None;
            }
            let bytes = read(CF_UNICODETEXT, ws_proto::clipboard::MAX_TEXT_BYTES * 2 + 8)?;
            let utf8 = utf16le_to_utf8(&bytes)?;
            // UTF-8 canonical 指纹：转换完成后立即检查同表示回环。
            let digest = ClipFingerprint::of(ClipboardKind::Text, &utf8);
            if is_recent(port, digest)? {
                return None;
            }
            if let Ok(payload) = ClipPayload::new(ClipboardKind::Text, utf8, MAX_IMAGE_PIXELS) {
                return finish_capture(payload, &allowed, &sequence);
            }
        }
        None
    }

    pub fn capture(
        port: &ClipboardPort,
        seq: u32,
        allow_text: bool,
        allow_image: bool,
        allowed: impl Fn(ClipboardKind) -> bool,
    ) -> Option<(ClipPayload, u32)> {
        if seq == 0 || sequence_number() != seq {
            return None;
        }
        {
            let state = port.state.lock().ok()?;
            if state.own_seq == Some(seq) {
                return None;
            }
        }
        let hwnd = HWND(port.hwnd_raw as *mut std::ffi::c_void);
        let _guard = open_clipboard_bounded(hwnd)?;
        if sequence_number() != seq {
            return None;
        }
        // owner 防御：本进程为 owner 说明是自身写入。
        // SAFETY: 剪贴板已打开；仅查询 owner 句柄。
        if let Ok(owner) = unsafe { GetClipboardOwner() }
            && owner.0 == hwnd.0
        {
            return None;
        }
        {
            let state = port.state.lock().ok()?;
            if state.own_seq == Some(seq) {
                return None;
            }
        }
        let formats = enumerate_formats()?;
        capture_locked(
            port,
            seq,
            &formats,
            (allow_text, allow_image),
            allowed,
            read_format_bytes,
            sequence_number,
        )
    }

    /// 自有 GMEM 句柄 RAII：未移交时 Drop 释放；`SetClipboardData` 成功后 `transfer` 移交 OS。
    struct OwnedGlobal(Option<HGLOBAL>);

    impl OwnedGlobal {
        fn alloc_copy(bytes: &[u8]) -> Option<Self> {
            Self::alloc_init(bytes.len().max(1), |dest| {
                dest[..bytes.len()].copy_from_slice(bytes);
                Some(())
            })
            .map(|(g, ())| g)
        }

        /// 分配 `len` 字节并用闭包原位初始化；锁无论成败都解开，
        /// 闭包失败立即释放句柄，不产生额外 Vec 拷贝。
        fn alloc_init<T>(len: usize, f: impl FnOnce(&mut [u8]) -> Option<T>) -> Option<(Self, T)> {
            // SAFETY: 申请可移动清零 GMEM；失败返回错误。
            let hg = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len.max(1)) }.ok()?;
            // SAFETY: `hg` 为本进程新分配句柄。
            let ptr = unsafe { GlobalLock(hg) };
            if ptr.is_null() {
                // SAFETY: 未锁定成功，直接释放。
                let _ = unsafe { GlobalFree(Some(hg)) };
                return None;
            }
            // SAFETY: `ptr` 指向至少 `len` 字节的可写分配（GMEM_ZEROINIT 保证初始为零）。
            let dest = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), len) };
            let result = f(dest);
            // SAFETY: 与上述 GlobalLock 无条件配对（无论闭包成败）。
            let _ = unsafe { GlobalUnlock(hg) };
            match result {
                Some(t) => Some((Self(Some(hg)), t)),
                None => {
                    // SAFETY: 初始化失败，句柄未移交，仅在此释放一次。
                    let _ = unsafe { GlobalFree(Some(hg)) };
                    None
                }
            }
        }

        /// 移交给 OS（`SetClipboardData` 成功后），此后由系统释放。
        fn transfer(mut self) -> HANDLE {
            let hg = self.0.take().expect("transfer once");
            HANDLE(hg.0)
        }
    }

    impl Drop for OwnedGlobal {
        fn drop(&mut self) {
            if let Some(hg) = self.0.take() {
                // SAFETY: 句柄未移交 OS，仅在此释放一次。
                let _ = unsafe { GlobalFree(Some(hg)) };
            }
        }
    }

    /// `SetClipboardData` 成功后句柄所有权移交 OS；失败时 RAII 仍负责释放。
    fn set_data(format: u32, owned: OwnedGlobal) -> Result<(), OwnedGlobal> {
        let hg = owned.0.expect("present");
        // SAFETY: `hg` 为本进程分配且填充完成的 GMEM 句柄；调用成功则所有权移交系统。
        match unsafe { SetClipboardData(format, Some(HANDLE(hg.0))) } {
            Ok(_) => {
                owned.transfer();
                Ok(())
            }
            Err(_) => Err(owned),
        }
    }

    pub fn apply<G>(
        port: &ClipboardPort,
        expected: u32,
        payload: &ClipPayload,
        allowed: impl FnOnce() -> Option<G>,
    ) -> bool {
        // 1. 在打开剪贴板之前完成全部重活与分配：任一步失败都不触碰系统剪贴板。
        let Some(marker_format) = register_format(ORIGIN_MARKER) else {
            return false;
        };
        let Some(cloud_format) = register_format(FMT_CAN_CLOUD) else {
            return false;
        };
        let Some(marker) = OwnedGlobal::alloc_copy(b"wsh") else {
            return false;
        };
        let Some(cloud_zero) = OwnedGlobal::alloc_copy(&0u32.to_le_bytes()) else {
            return false;
        };
        struct ImageBody {
            png: OwnedGlobal,
            png_format: u32,
            dib: OwnedGlobal,
            /// DIB 逻辑字节指纹（仅栈上值，不保留字节本体）。
            dib_digest: ClipFingerprint,
        }
        enum Body {
            Text(OwnedGlobal, ClipFingerprint),
            Image(ImageBody),
        }
        let body = match payload.kind() {
            ClipboardKind::Text => {
                let Some((utf16, text_digest)) = utf8_to_utf16le_nul(payload.bytes()) else {
                    return false;
                };
                match OwnedGlobal::alloc_copy(&utf16) {
                    Some(g) => Body::Text(g, text_digest),
                    None => return false,
                }
            }
            ClipboardKind::Image => {
                // 精确尺寸在分配前校验：124 + w*h*4 全部 checked，超 32 MiB 直接拒绝。
                let Some(info) = payload.image() else {
                    return false;
                };
                let Some(px_out) = (info.w as usize)
                    .checked_mul(info.h as usize)
                    .and_then(|n| n.checked_mul(4))
                else {
                    return false;
                };
                let Some(total) = 124usize.checked_add(px_out) else {
                    return false;
                };
                if total > MAX_DIB_BYTES {
                    return false;
                }
                let Some(png_format) = register_format(FMT_PNG) else {
                    return false;
                };
                // PNG HGLOBAL 直接复制 canonical 字节，无额外 Vec 克隆。
                let Some(png) = OwnedGlobal::alloc_copy(payload.bytes()) else {
                    return false;
                };
                // DIB 原位写入 HGLOBAL：PNG 行式解码直写目标缓冲，无中间全帧拷贝；
                // 指纹在闭包内对写好的逻辑字节计算，仅保留栈上 digest。
                let bytes = payload.bytes();
                let Some((dib, dib_digest)) = OwnedGlobal::alloc_init(total, |dest| {
                    write_dibv5(bytes, MAX_IMAGE_PIXELS, dest)
                        .map(|()| ClipFingerprint::of(ClipboardKind::Image, dest))
                }) else {
                    return false;
                };
                Body::Image(ImageBody {
                    png,
                    png_format,
                    dib,
                    dib_digest,
                })
            }
            _ => return false,
        };
        let hwnd = HWND(port.hwnd_raw as *mut std::ffi::c_void);
        let Some(_guard) = open_clipboard_bounded(hwnd) else {
            return false;
        };
        // 打开期间排他：最终权限判定仅在 EmptyClipboard 之前求值一次，
        // 返回的守卫持有到提交完成，把取消 / registry 变更与提交排序。
        let Some(_permit) = allowed() else {
            return false;
        };
        if sequence_number() != expected {
            return false;
        }
        // SAFETY: 剪贴板已打开且为本进程排他持有。
        if unsafe { EmptyClipboard() }.is_err() {
            return false;
        }
        // 先写私有标记与 cloud=0 标志，再写正文：标记失败绝不泄露未保护正文。
        if set_data(marker_format, marker).is_err() {
            return false;
        }
        if set_data(cloud_format, cloud_zero).is_err() {
            return false;
        }
        let mut alternate_digest_record: Option<ClipFingerprint> = None;
        let ok = match body {
            Body::Text(text, text_digest) => {
                let ok = set_data(CF_UNICODETEXT, text).is_ok();
                if ok {
                    alternate_digest_record = Some(text_digest);
                }
                ok
            }
            Body::Image(image) => {
                let ok = set_data(image.png_format, image.png).is_ok()
                    && set_data(CF_DIBV5, image.dib).is_ok();
                if ok {
                    alternate_digest_record = Some(image.dib_digest);
                }
                ok
            }
        };
        if !ok {
            return false;
        }
        // own seq 必须在离开 open guard 之前观测：CloseClipboard 后序号可能已被
        // 其他进程的新复制推进，不能把无关序号记成自己的。
        let seq = sequence_number();
        drop(_guard);
        // 成功后记录 own seq 与编码表示指纹（canonical PNG + DIB 逻辑字节），供双向抑制。
        let now = Instant::now();
        if let Ok(mut state) = port.state.lock() {
            state.own_seq = Some(seq);
            state.recent.record(payload.fingerprint(), now);
            if let Some(digest) = alternate_digest_record
                && digest != payload.fingerprint()
            {
                state.recent.record(digest, now);
            }
        }
        true
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn sequence_number() -> u32 {
        0
    }

    pub fn capture(
        _port: &ClipboardPort,
        _seq: u32,
        _allow_text: bool,
        _allow_image: bool,
        _allowed: impl Fn(ClipboardKind) -> bool,
    ) -> Option<(ClipPayload, u32)> {
        None
    }

    pub fn apply<G>(
        _port: &ClipboardPort,
        _expected: u32,
        _payload: &ClipPayload,
        _allowed: impl FnOnce() -> Option<G>,
    ) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
