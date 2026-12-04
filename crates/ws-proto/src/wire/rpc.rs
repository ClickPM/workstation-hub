//! 控制连接 RPC 信封、方法参数与结果类型。

use crate::clipboard::ClipboardTicket;
use crate::codec::{RawCbor, decode_single};
use crate::error_code::ErrorCode;
use crate::wire::ids::{EdidHash, OfferId, RequestId};
use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

wire_enum! {
    /// RPC 投递语义。
    pub enum Delivery {
        /// 至少一次；方法必须幂等。
        AtLeastOnce = "at_least_once",
        /// 至多一次；执行前先落账，响应丢失时不得自动重试。
        AtMostOnce = "at_most_once",
    }
}

#[allow(clippy::derivable_impls)]
impl Default for Delivery {
    fn default() -> Self {
        Self::AtLeastOnce
    }
}

wire_enum! {
    /// 控制连接 RPC 方法目录。
    pub enum RpcMethod {
        /// 查询远端基础信息。
        HostInfo = "host.info",
        /// 查询远端隐私与权限状态。
        HostPrivacyStatus = "host.privacy_status",
        /// 查询远端网络接口。
        HostNetworkInterfaces = "host.network_interfaces",
        /// 列出远端显示器。
        DisplayList = "display.list",
        /// 读取显示器 VCP 值。
        DisplayReadVcp = "display.read_vcp",
        /// 设置显示器 VCP 值。
        DisplaySetVcp = "display.set_vcp",
        /// 确保 Sunshine 采集目标。
        DisplayEnsureCaptureTarget = "display.ensure_capture_target",
        /// 上报主控端电源状态。
        PolicyReportMasterState = "policy.report_master_state",
        /// 执行策略动作。
        PolicyExecAction = "policy.exec_action",
        /// 查询 Sunshine 状态。
        SunshineStatus = "sunshine.status",
        /// 开始 Sunshine PIN 配对。
        SunshinePairBegin = "sunshine.pair_begin",
        /// 取消 Sunshine PIN 配对。
        SunshinePairCancel = "sunshine.pair_cancel",
        /// 显式结束串流会话。
        SunshineEndSession = "sunshine.end_session",
        /// 会话保活与升档探测；由 ws-core 框架直接应答。
        SessionPing = "session.ping",
        /// 提交剪贴板元数据 offer。
        ClipboardOffer = "clipboard.offer",
        /// 申请拉取剪贴板内容的一次性 ticket。
        ClipboardPull = "clipboard.pull",
    }
}

wire_struct! {
    /// RPC 错误对象。
    pub struct WireError {
        req {
            /// 机器可读错误码。
            code: ErrorCode = "code",
            /// 面向用户的错误说明。
            message: String = "message",
        }
        opt {}
    }
}

/// Sunshine 配对 PIN；`Debug` 永远打码，避免进入日志。
#[derive(Clone, PartialEq, Eq)]
pub struct PairPin(String);

impl PairPin {
    /// 从字符串构造 PIN。
    pub fn new(pin: impl Into<String>) -> Self {
        Self(pin.into())
    }

    /// 读取 PIN 明文；调用方不得写入日志。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for PairPin {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PairPin(***)")
    }
}

impl<C> Encode<C> for PairPin {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.str(&self.0)?;
        Ok(())
    }
}

impl<'b, C> Decode<'b, C> for PairPin {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut C) -> Result<Self, decode::Error> {
        Ok(Self(d.str()?.to_owned()))
    }
}

wire_struct! {
    /// `host.info` 的空参数对象。
    pub struct HostInfoParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `host.info` 的返回结果。
    pub struct HostInfoResult {
        req {
            /// 远端操作系统。
            os: String = "os",
            /// 远端操作系统版本描述。
            os_version: String = "os_version",
            /// CPU 架构。
            arch: String = "arch",
            /// 主机名。
            hostname: String = "hostname",
        }
        opt {
            /// 可获取时的 Sunshine 状态摘要。
            sunshine: Option<SunshineStatus> = "sunshine",
        }
    }
}

wire_struct! {
    /// `host.privacy_status` 的空参数对象。
    pub struct HostPrivacyStatusParams {
        req {}
        opt {}
    }
}

wire_enum! {
    /// Sunshine `/api/permissions` 的权限状态。
    pub enum PermissionStatus {
        /// 已授权。
        Granted = "granted",
        /// 已拒绝。
        Denied = "denied",
        /// 未决定。
        NotDetermined = "not_determined",
        /// 首次使用时才由系统询问。
        OnUse = "on_use",
    }
}

wire_struct! {
    /// macOS 权限与隐私状态；`None` 表示查不到。
    pub struct MacPrivacyStatus {
        req {}
        opt {
            /// Sunshine 屏幕录制权限。
            sunshine_screen_recording: Option<PermissionStatus> = "sunshine_screen_recording",
            /// Sunshine 辅助功能权限。
            sunshine_accessibility: Option<PermissionStatus> = "sunshine_accessibility",
            /// Sunshine 系统录音权限。
            sunshine_system_audio: Option<PermissionStatus> = "sunshine_system_audio",
            /// `NSPasteboard.accessBehavior` 状态文本。
            clipboard_access_policy: Option<String> = "clipboard_access_policy",
        }
    }
}

wire_struct! {
    /// Linux 权限与电源状态；`None` 表示查不到。
    pub struct LinuxPrivacyStatus {
        req {}
        opt {
            /// 是否具备 i2c 设备访问权限。
            i2c_permission: Option<bool> = "i2c_permission",
            /// `gsd-power` 用户会话挂起设置状态。
            gsd_power_suspend_user: Option<bool> = "gsd_power_suspend_user",
            /// `gsd-power` GDM 登录界面挂起设置状态。
            gsd_power_suspend_gdm: Option<bool> = "gsd_power_suspend_gdm",
            /// GDM 自动登录状态。
            gdm_autologin_enabled: Option<bool> = "gdm_autologin_enabled",
            /// Sunshine 是否具备所需 setcap。
            sunshine_setcap: Option<bool> = "sunshine_setcap",
        }
    }
}

wire_struct! {
    /// `host.privacy_status` 的返回结果。
    pub struct HostPrivacyStatusResult {
        req {}
        opt {
            /// macOS 专项检查。
            mac: Option<MacPrivacyStatus> = "mac",
            /// Linux 专项检查。
            linux: Option<LinuxPrivacyStatus> = "linux",
            /// daemon 当前加载的 `[power].allow_remote_display_sleep`；缺失或超时不得视为已授权。
            allow_remote_display_sleep: Option<bool> = "allow_remote_display_sleep",
        }
    }
}

wire_struct! {
    /// `host.network_interfaces` 的空参数对象。
    pub struct HostNetworkInterfacesParams {
        req {}
        opt {}
    }
}

wire_enum! {
    /// 网络接口类型。
    pub enum InterfaceKind {
        /// 网桥。
        Bridge = "bridge",
        /// 有线。
        Wired = "wired",
        /// 无线。
        Wifi = "wifi",
        /// USB 以太网。
        UsbEthernet = "usb_ethernet",
        /// 雷电。
        Thunderbolt = "thunderbolt",
        /// 虚拟。
        Virtual = "virtual",
        /// 其他。
        Other = "other",
    }
}

wire_struct! {
    /// 一个远端网络接口的提示信息。
    pub struct NetworkInterfaceInfo {
        req {
            /// 接口名。
            name: String = "name",
            /// 接口类型提示。
            kind: InterfaceKind = "kind",
            /// 接口地址（CIDR 文本）。
            addrs: Vec<String> = "addrs",
            /// 网桥成员接口名；非网桥为空数组。
            bridge_members: Vec<String> = "bridge_members",
        }
        opt {
            /// 该接口上是否有本服务监听。
            listening: Option<bool> = "listening",
        }
    }
}

wire_struct! {
    /// `host.network_interfaces` 的返回结果。
    pub struct HostNetworkInterfacesResult {
        req {
            /// 远端接口列表。
            interfaces: Vec<NetworkInterfaceInfo> = "interfaces",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.list` 的空参数对象。
    pub struct DisplayListParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// 远端显示器描述。
    pub struct DisplayInfo {
        req {
            /// 当前是否检测到 HPD。
            hpd: bool = "hpd",
            /// 是否具备 DDC/CI 控制能力。
            ddc_capable: bool = "ddc_capable",
            /// 是否为本项目创建的虚拟屏；其他虚拟屏不列出。
            is_virtual: bool = "is_virtual",
        }
        opt {
            /// EDID 标识；没有 EDID 的显示器省略。
            edid_hash: Option<EdidHash> = "edid_hash",
            /// 平台显示器 UUID 文本。
            uuid: Option<String> = "uuid",
            /// 物理连接器名。
            connector: Option<String> = "connector",
        }
    }
}

wire_struct! {
    /// `display.list` 的返回结果。
    pub struct DisplayListResult {
        req {
            /// 显示器列表。
            displays: Vec<DisplayInfo> = "displays",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.read_vcp` 参数。
    pub struct ReadVcpParams {
        req {
            /// 目标显示器 EDID 标识。
            edid_hash: EdidHash = "edid_hash",
            /// VCP feature code。
            code: u8 = "code",
        }
        opt {}
    }
}

wire_struct! {
    /// VCP 当前值与最大值。
    pub struct VcpValue {
        req {
            /// 当前值。
            value: u16 = "value",
            /// 最大值。
            max: u16 = "max",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.set_vcp` 参数。
    pub struct SetVcpParams {
        req {
            /// 目标显示器 EDID 标识。
            edid_hash: EdidHash = "edid_hash",
            /// VCP feature code。
            code: u8 = "code",
            /// 要写入的值。
            value: u16 = "value",
            /// 客户端推导出的当前视频源主机的 host_id（64 位小写十六进制）；服务端只在它等于本机 host_id 时写入。
            expected_owner: String = "expected_owner",
        }
        opt {
            /// 切换冷却秒数；缺省 4。
            switch_cooldown_s: Option<u32> = "switch_cooldown_s",
        }
    }
}

/// `switch_cooldown_s` 缺省值。
pub const DEFAULT_SWITCH_COOLDOWN_S: u32 = 4;

impl SetVcpParams {
    /// 生效的切换冷却秒数：参数值或缺省 4。
    pub fn effective_switch_cooldown_s(&self) -> u32 {
        self.switch_cooldown_s.unwrap_or(DEFAULT_SWITCH_COOLDOWN_S)
    }
}

wire_struct! {
    /// `display.set_vcp` 的空结果。
    pub struct SetVcpResult {
        req {}
        opt {}
    }
}

wire_enum! {
    /// Sunshine 采集目标。
    pub enum CaptureTarget {
        /// 默认物理屏。
        Physical = "physical",
        /// 本项目创建的虚拟屏。
        Virtual = "virtual",
    }
}

wire_struct! {
    /// `display.ensure_capture_target` 参数。
    pub struct EnsureCaptureTargetParams {
        req {
            /// 目标采集类型。
            target: CaptureTarget = "target",
        }
        opt {}
    }
}

wire_struct! {
    /// `display.ensure_capture_target` 结果。
    pub struct EnsureCaptureTargetResult {
        req {
            /// 实际启用的采集目标。
            target: CaptureTarget = "target",
            /// 平台显示器编号文本。
            display_id: String = "display_id",
        }
        opt {}
    }
}

wire_enum! {
    /// 主控端电源状态。
    pub enum MasterState {
        /// 主控清醒。
        Awake = "awake",
        /// 主控空闲。
        Idle = "idle",
        /// 主控睡眠。
        Sleeping = "sleeping",
        /// 主控合盖。
        LidClosed = "lid_closed",
    }
}

wire_struct! {
    /// `policy.report_master_state` 参数。
    pub struct ReportMasterStateParams {
        req {
            /// 当前主控状态。
            state: MasterState = "state",
        }
        opt {}
    }
}

wire_struct! {
    /// `policy.report_master_state` 的空结果。
    pub struct ReportMasterStateResult {
        req {}
        opt {}
    }
}

wire_enum! {
    /// 策略执行动作。
    pub enum PowerAction {
        /// 唤醒显示器。
        DisplayWake = "display_wake",
        /// 熄灭显示器。
        DisplaySleep = "display_sleep",
        /// 执行用户自定义 hook。
        CustomHook = "custom_hook",
    }
}

wire_struct! {
    /// `policy.exec_action` 参数。
    pub struct ExecActionParams {
        req {
            /// 要执行的动作。
            action: PowerAction = "action",
        }
        opt {
            /// `custom_hook` 的 hook 名。
            hook_name: Option<String> = "hook_name",
        }
    }
}

wire_struct! {
    /// `policy.exec_action` 的空结果。
    pub struct ExecActionResult {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `sunshine.status` 的空参数对象。
    pub struct SunshineStatusParams {
        req {}
        opt {}
    }
}

wire_enum! {
    /// Sunshine 采集后端。
    pub enum CaptureBackend {
        /// macOS AVFoundation。
        AvFoundation = "avfoundation",
        /// macOS ScreenCaptureKit。
        Sck = "sck",
        /// Linux KMS。
        Kms = "kms",
        /// Linux NvFBC。
        NvFbc = "nvfbc",
        /// Linux wlroots。
        Wlr = "wlr",
        /// Linux X11。
        X11 = "x11",
    }
}

wire_struct! {
    /// Sunshine 状态摘要。
    pub struct SunshineStatus {
        req {
            /// 管理 API 是否可达。
            running: bool = "running",
            /// 当前串流会话数。
            sessions: u32 = "sessions",
        }
        opt {
            /// Sunshine 版本文本。
            version: Option<String> = "version",
            /// 当前一次启动日志探测到的编码器，多个以 ", " 连接。
            encoder: Option<String> = "encoder",
            /// 采集后端。
            capture_backend: Option<CaptureBackend> = "capture_backend",
        }
    }
}

wire_struct! {
    /// `sunshine.pair_begin` 参数。
    pub struct PairBeginParams {
        req {
            /// 4 位配对 PIN。
            pin: PairPin = "pin",
            /// 配对时显示给服务端的客户端名称。
            client_name: String = "client_name",
            /// 等待配对会话出现的超时秒数，最大 30。
            timeout_s: u32 = "timeout_s",
        }
        opt {}
    }
}

impl PairBeginParams {
    /// 校验参数语义。
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.timeout_s > 30 {
            return Err("timeout_s must be <= 30");
        }
        Ok(())
    }
}

wire_struct! {
    /// `sunshine.pair_begin` 的空结果。
    pub struct PairBeginResult {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `sunshine.pair_cancel` 参数：取消发起方主控端当前在途的 pair_begin。
    pub struct PairCancelParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `sunshine.pair_cancel` 的空结果。
    pub struct PairCancelResult {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `sunshine.end_session` 的空参数对象。
    pub struct EndSessionParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `sunshine.end_session` 的空结果。
    pub struct EndSessionResult {
        req {}
        opt {}
    }
}

wire_enum! {
    /// 剪贴板 offer 来源平台。
    pub enum ClipboardOrigin {
        /// Windows 主控端。
        Windows = "windows",
        /// macOS 服务端。
        Macos = "macos",
    }
}

wire_enum! {
    /// 剪贴板内容类别。
    pub enum ClipboardKind {
        /// 文本。
        Text = "text",
        /// 图片。
        Image = "image",
        /// 普通文件列表。
        File = "file",
    }
}

wire_struct! {
    /// `session.ping` 的空参数对象。
    pub struct SessionPingParams {
        req {}
        opt {}
    }
}

wire_struct! {
    /// `session.ping` 的空结果。
    pub struct SessionPingResult {
        req {}
        opt {}
    }
}

wire_struct! {
    /// 文件剪贴板条目元数据。
    pub struct ClipEntry {
        req {
            /// 文件名。
            name: String = "name",
            /// 文件大小（字节）。
            size: u64 = "size",
            /// 修改时间（Unix 毫秒）。
            mtime: i64 = "mtime",
        }
        opt {}
    }
}

wire_struct! {
    /// 图片尺寸元数据。
    pub struct ClipImageInfo {
        req {
            /// 宽度像素。
            w: u32 = "w",
            /// 高度像素。
            h: u32 = "h",
        }
        opt {}
    }
}

wire_struct! {
    /// 剪贴板元数据 offer；不包含内容本体。
    pub struct ClipOffer {
        req {
            /// offer 标识。
            offer_id: OfferId = "offer_id",
            /// 来源平台。
            origin: ClipboardOrigin = "origin",
            /// 来源端剪贴板序列号。
            seq: u64 = "seq",
            /// 内容类别。
            kind: ClipboardKind = "kind",
            /// 可用 MIME 类型。
            mimes: Vec<String> = "mimes",
            /// 内容总字节数。
            total_bytes: u64 = "total_bytes",
            /// 文件条目元数据。
            entries: Vec<ClipEntry> = "entries",
        }
        opt {
            /// 图片尺寸。
            image: Option<ClipImageInfo> = "image",
        }
    }
}

wire_struct! {
    /// `clipboard.offer` 结果；通过校验的 R5 Win→Mac offer 两字段齐备。
    pub struct ClipboardOfferResult {
        req {}
        opt {
            /// 一次性数据连接 ticket。
            ticket: Option<ClipboardTicket> = "ticket",
            /// ticket 存活秒数。
            expires_in_s: Option<u32> = "expires_in_s",
            /// 已有已校验 `.part` 前缀时指示续传偏移；否则省略或为 0。
            offset: Option<u64> = "offset",
        }
    }
}

wire_struct! {
    /// `clipboard.pull` 参数。
    pub struct ClipboardPullParams {
        req {
            /// 要拉取的 offer。
            offer_id: OfferId = "offer_id",
        }
        opt {
            /// 文件全局字节流续传偏移；仅文件 offer 允许。
            offset: Option<u64> = "offset",
        }
    }
}

impl ClipboardPullParams {
    /// 校验拉取偏移；文本 / 图片不得携带 offset，文件偏移不得超过总长度。
    pub fn validate_for_offer(&self, offer: &ClipOffer) -> Result<(), &'static str> {
        match (offer.kind, self.offset) {
            (ClipboardKind::File, Some(offset)) if offset <= offer.total_bytes => Ok(()),
            (ClipboardKind::File, None) => Ok(()),
            (ClipboardKind::File, Some(_)) => Err("offset exceeds total_bytes"),
            (ClipboardKind::Text | ClipboardKind::Image, Some(_)) => {
                Err("offset is only valid for file offers")
            }
            (ClipboardKind::Text | ClipboardKind::Image, None) => Ok(()),
            (ClipboardKind::Unknown, _) => Err("unknown clipboard kind"),
        }
    }
}

wire_struct! {
    /// `clipboard.pull` 结果。
    pub struct ClipboardPullResult {
        req {
            /// 一次性数据连接 ticket。
            ticket: ClipboardTicket = "ticket",
            /// ticket 存活秒数。
            expires_in_s: u32 = "expires_in_s",
        }
        opt {}
    }
}

/// RPC 调用体；`request_id` 与 `delivery` 属于外层信封，不在 params 中重复。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpcCall {
    /// `host.info`。
    HostInfo(HostInfoParams),
    /// `host.privacy_status`。
    HostPrivacyStatus(HostPrivacyStatusParams),
    /// `host.network_interfaces`。
    HostNetworkInterfaces(HostNetworkInterfacesParams),
    /// `display.list`。
    DisplayList(DisplayListParams),
    /// `display.read_vcp`。
    DisplayReadVcp(ReadVcpParams),
    /// `display.set_vcp`。
    DisplaySetVcp(SetVcpParams),
    /// `display.ensure_capture_target`。
    DisplayEnsureCaptureTarget(EnsureCaptureTargetParams),
    /// `policy.report_master_state`。
    PolicyReportMasterState(ReportMasterStateParams),
    /// `policy.exec_action`。
    PolicyExecAction(ExecActionParams),
    /// `sunshine.status`。
    SunshineStatus(SunshineStatusParams),
    /// `sunshine.pair_begin`。
    SunshinePairBegin(PairBeginParams),
    /// `sunshine.pair_cancel`。
    SunshinePairCancel(PairCancelParams),
    /// `sunshine.end_session`。
    SunshineEndSession(EndSessionParams),
    /// `session.ping`。
    SessionPing(SessionPingParams),
    /// `clipboard.offer`。
    ClipboardOffer(ClipOffer),
    /// `clipboard.pull`。
    ClipboardPull(ClipboardPullParams),
    /// 未识别的方法及其原始 params。
    Unknown {
        /// 原始方法名。
        method: String,
        /// 原始 params CBOR；方法未携带 params 时为 `None`。
        params: Option<RawCbor>,
    },
}

impl RpcCall {
    /// 返回方法枚举；未知方法返回 `RpcMethod::Unknown`。
    pub fn method(&self) -> RpcMethod {
        match self {
            Self::HostInfo(_) => RpcMethod::HostInfo,
            Self::HostPrivacyStatus(_) => RpcMethod::HostPrivacyStatus,
            Self::HostNetworkInterfaces(_) => RpcMethod::HostNetworkInterfaces,
            Self::DisplayList(_) => RpcMethod::DisplayList,
            Self::DisplayReadVcp(_) => RpcMethod::DisplayReadVcp,
            Self::DisplaySetVcp(_) => RpcMethod::DisplaySetVcp,
            Self::DisplayEnsureCaptureTarget(_) => RpcMethod::DisplayEnsureCaptureTarget,
            Self::PolicyReportMasterState(_) => RpcMethod::PolicyReportMasterState,
            Self::PolicyExecAction(_) => RpcMethod::PolicyExecAction,
            Self::SunshineStatus(_) => RpcMethod::SunshineStatus,
            Self::SunshinePairBegin(_) => RpcMethod::SunshinePairBegin,
            Self::SunshinePairCancel(_) => RpcMethod::SunshinePairCancel,
            Self::SunshineEndSession(_) => RpcMethod::SunshineEndSession,
            Self::SessionPing(_) => RpcMethod::SessionPing,
            Self::ClipboardOffer(_) => RpcMethod::ClipboardOffer,
            Self::ClipboardPull(_) => RpcMethod::ClipboardPull,
            Self::Unknown { .. } => RpcMethod::Unknown,
        }
    }

    fn method_text(&self) -> &str {
        match self {
            Self::Unknown { method, .. } => method,
            _ => self.method().as_str(),
        }
    }

    fn encode_params<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::HostInfo(v) => v.encode(e, ctx),
            Self::HostPrivacyStatus(v) => v.encode(e, ctx),
            Self::HostNetworkInterfaces(v) => v.encode(e, ctx),
            Self::DisplayList(v) => v.encode(e, ctx),
            Self::DisplayReadVcp(v) => v.encode(e, ctx),
            Self::DisplaySetVcp(v) => v.encode(e, ctx),
            Self::DisplayEnsureCaptureTarget(v) => v.encode(e, ctx),
            Self::PolicyReportMasterState(v) => v.encode(e, ctx),
            Self::PolicyExecAction(v) => v.encode(e, ctx),
            Self::SunshineStatus(v) => v.encode(e, ctx),
            Self::SunshinePairBegin(v) => v.encode(e, ctx),
            Self::SunshinePairCancel(v) => v.encode(e, ctx),
            Self::SunshineEndSession(v) => v.encode(e, ctx),
            Self::SessionPing(v) => v.encode(e, ctx),
            Self::ClipboardOffer(v) => v.encode(e, ctx),
            Self::ClipboardPull(v) => v.encode(e, ctx),
            Self::Unknown { params, .. } => match params {
                Some(raw) => raw.encode(e, ctx),
                None => {
                    e.null()?;
                    Ok(())
                }
            },
        }
    }

    fn decode_parts(method: &str, params: Option<RawCbor>) -> Result<Self, decode::Error> {
        fn required<T: for<'b> Decode<'b, ()>>(
            params: Option<RawCbor>,
            method: &str,
        ) -> Result<T, decode::Error> {
            let raw = params
                .ok_or_else(|| decode::Error::message(format!("missing params for {method}")))?;
            decode_single(raw.as_bytes())
        }

        Ok(match method {
            "host.info" => Self::HostInfo(required(params, method)?),
            "host.privacy_status" => Self::HostPrivacyStatus(required(params, method)?),
            "host.network_interfaces" => Self::HostNetworkInterfaces(required(params, method)?),
            "display.list" => Self::DisplayList(required(params, method)?),
            "display.read_vcp" => Self::DisplayReadVcp(required(params, method)?),
            "display.set_vcp" => Self::DisplaySetVcp(required(params, method)?),
            "display.ensure_capture_target" => {
                Self::DisplayEnsureCaptureTarget(required(params, method)?)
            }
            "policy.report_master_state" => {
                Self::PolicyReportMasterState(required(params, method)?)
            }
            "policy.exec_action" => Self::PolicyExecAction(required(params, method)?),
            "sunshine.status" => Self::SunshineStatus(required(params, method)?),
            "sunshine.pair_begin" => Self::SunshinePairBegin(required(params, method)?),
            "sunshine.pair_cancel" => Self::SunshinePairCancel(required(params, method)?),
            "sunshine.end_session" => Self::SunshineEndSession(required(params, method)?),
            "session.ping" => Self::SessionPing(required(params, method)?),
            "clipboard.offer" => Self::ClipboardOffer(required(params, method)?),
            "clipboard.pull" => Self::ClipboardPull(required(params, method)?),
            _ => Self::Unknown {
                method: method.to_owned(),
                params,
            },
        })
    }
}

/// RPC 请求信封。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// 128 位幂等请求标识。
    pub request_id: RequestId,
    /// 投递语义；缺省为 `at_least_once`。
    pub delivery: Delivery,
    /// 调用体。
    pub call: RpcCall,
}

impl Request {
    /// 类型化解码失败时，从完整 Stream 0 payload 取出 `type = "request"` 信封的
    /// request_id 与已知 method；信封不合法或方法未知返回 None（02 § 1.5）。
    pub fn peek_head(payload: &[u8]) -> Option<(RequestId, RpcMethod)> {
        // decode_payload 先做良好性 / 深度 / 顶层表校验，之后 decode 才运行：
        // scan_type 与信封解析因此永远作用在已校验字节上。
        struct EnvelopeHead(RequestId, RpcMethod);
        impl<'b, C> Decode<'b, C> for EnvelopeHead {
            fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
                // 与类型化解码共用同一信封校验：不合法的信封（重复键、坏 delivery）一律 None。
                if crate::wire::message::scan_type(d.input())? != "request" {
                    return Err(decode::Error::message("not a request"));
                }
                let (request_id, _delivery, method, _params) = decode_request_envelope(d, ctx)?;
                let mut buf = Vec::new();
                let mut e = Encoder::new(&mut buf);
                e.str(&method)
                    .map_err(|_| decode::Error::message("method encode"))?;
                let mut dec = Decoder::new(&buf);
                let method = RpcMethod::decode(&mut dec, ctx)?;
                Ok(Self(request_id, method))
            }
        }
        let head = crate::frame::decode_payload::<EnvelopeHead>(payload).ok()?;
        if head.1 == RpcMethod::Unknown {
            return None;
        }
        Some((head.0, head.1))
    }

    /// 校验与方法相关的投递约束。
    pub fn validate(&self) -> Result<(), &'static str> {
        if let RpcCall::PolicyExecAction(params) = &self.call
            && params.action == PowerAction::CustomHook
            && self.delivery != Delivery::AtMostOnce
        {
            return Err("custom_hook requires at_most_once delivery");
        }
        if let RpcCall::SunshinePairBegin(params) = &self.call {
            params.validate()?;
        }
        Ok(())
    }

    pub(crate) fn wire_field_count(&self) -> u64 {
        4
    }

    pub(crate) fn encode_wire_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.str("request_id")?;
        self.request_id.encode(e, ctx)?;
        e.str("delivery")?;
        self.delivery.encode(e, ctx)?;
        e.str("method")?;
        e.str(self.call.method_text())?;
        e.str("params")?;
        self.call.encode_params(e, ctx)
    }
}

impl<C> Encode<C> for Request {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.map(self.wire_field_count())?;
        self.encode_wire_fields(e, ctx)
    }
}

/// `request` 信封顶层键数量上限（含 `type` 与所有已知 / 未知键；02 § 1.5）。
pub const MAX_REQUEST_ENVELOPE_KEYS: u64 = 32;

/// 请求信封解码：顶层键数超限或重复键报错，request_id / method 必填，delivery 缺省 at_least_once。
/// `type` 键由上游 scan_type 校验，这里跳过。
fn decode_request_envelope<'b, C>(
    d: &mut Decoder<'b>,
    ctx: &mut C,
) -> Result<(RequestId, Delivery, String, Option<RawCbor>), decode::Error> {
    let len = d
        .map()?
        .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
    if len > MAX_REQUEST_ENVELOPE_KEYS {
        return Err(decode::Error::message(format!(
            "request envelope has {len} top-level keys, exceeding limit {MAX_REQUEST_ENVELOPE_KEYS}"
        )));
    }
    let mut request_id = None;
    let mut delivery = None;
    let mut method = None;
    let mut params = None;
    // 不用对端声明的 len 预分配（02 禁止按声明长度预分配）；
    // len 已受 MAX_REQUEST_ENVELOPE_KEYS 限制，此处最坏仅插入 32 个键。
    let mut seen = std::collections::HashSet::new();
    for _ in 0..len {
        let key = d.str()?;
        if !seen.insert(key) {
            return Err(decode::Error::message(format!("duplicate key {key}")));
        }
        match key {
            "request_id" => {
                request_id = Some(RequestId::decode(d, ctx)?);
            }
            "delivery" => {
                delivery = Some(Delivery::decode(d, ctx)?);
            }
            "method" => {
                method = Some(d.str()?.to_owned());
            }
            "params" => {
                params = Some(RawCbor::decode(d, ctx)?);
            }
            _ => d.skip()?,
        }
    }
    let request_id =
        request_id.ok_or_else(|| decode::Error::message("missing required key request_id"))?;
    let method = method.ok_or_else(|| decode::Error::message("missing required key method"))?;
    Ok((request_id, delivery.unwrap_or_default(), method, params))
}

impl<'b, C> Decode<'b, C> for Request {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let (request_id, delivery, method, params) = decode_request_envelope(d, ctx)?;
        let call = RpcCall::decode_parts(&method, params)?;
        Ok(Self {
            request_id,
            delivery,
            call,
        })
    }
}

/// 与 RPC 方法一一对应的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpcResult {
    /// `host.info` 结果。
    HostInfo(HostInfoResult),
    /// `host.privacy_status` 结果。
    HostPrivacyStatus(HostPrivacyStatusResult),
    /// `host.network_interfaces` 结果。
    HostNetworkInterfaces(HostNetworkInterfacesResult),
    /// `display.list` 结果。
    DisplayList(DisplayListResult),
    /// `display.read_vcp` 结果。
    DisplayReadVcp(VcpValue),
    /// `display.set_vcp` 结果。
    DisplaySetVcp(SetVcpResult),
    /// `display.ensure_capture_target` 结果。
    DisplayEnsureCaptureTarget(EnsureCaptureTargetResult),
    /// `policy.report_master_state` 结果。
    PolicyReportMasterState(ReportMasterStateResult),
    /// `policy.exec_action` 结果。
    PolicyExecAction(ExecActionResult),
    /// `sunshine.status` 结果。
    SunshineStatus(SunshineStatus),
    /// `sunshine.pair_begin` 结果。
    SunshinePairBegin(PairBeginResult),
    /// `sunshine.pair_cancel` 结果。
    SunshinePairCancel(PairCancelResult),
    /// `sunshine.end_session` 结果。
    SunshineEndSession(EndSessionResult),
    /// `session.ping` 结果。
    SessionPing(SessionPingResult),
    /// `clipboard.offer` 结果。
    ClipboardOffer(ClipboardOfferResult),
    /// `clipboard.pull` 结果。
    ClipboardPull(ClipboardPullResult),
    /// 未知方法的原始结果。
    Unknown {
        /// 原始 result CBOR；未携带时为 `None`。
        result: Option<RawCbor>,
    },
}

impl RpcResult {
    /// 该成功结果变体所属的方法。
    fn method(&self) -> RpcMethod {
        match self {
            Self::HostInfo(_) => RpcMethod::HostInfo,
            Self::HostPrivacyStatus(_) => RpcMethod::HostPrivacyStatus,
            Self::HostNetworkInterfaces(_) => RpcMethod::HostNetworkInterfaces,
            Self::DisplayList(_) => RpcMethod::DisplayList,
            Self::DisplayReadVcp(_) => RpcMethod::DisplayReadVcp,
            Self::DisplaySetVcp(_) => RpcMethod::DisplaySetVcp,
            Self::DisplayEnsureCaptureTarget(_) => RpcMethod::DisplayEnsureCaptureTarget,
            Self::PolicyReportMasterState(_) => RpcMethod::PolicyReportMasterState,
            Self::PolicyExecAction(_) => RpcMethod::PolicyExecAction,
            Self::SunshineStatus(_) => RpcMethod::SunshineStatus,
            Self::SunshinePairBegin(_) => RpcMethod::SunshinePairBegin,
            Self::SunshinePairCancel(_) => RpcMethod::SunshinePairCancel,
            Self::SunshineEndSession(_) => RpcMethod::SunshineEndSession,
            Self::SessionPing(_) => RpcMethod::SessionPing,
            Self::ClipboardOffer(_) => RpcMethod::ClipboardOffer,
            Self::ClipboardPull(_) => RpcMethod::ClipboardPull,
            Self::Unknown { .. } => RpcMethod::Unknown,
        }
    }

    fn encode_value<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::HostInfo(v) => v.encode(e, ctx),
            Self::HostPrivacyStatus(v) => v.encode(e, ctx),
            Self::HostNetworkInterfaces(v) => v.encode(e, ctx),
            Self::DisplayList(v) => v.encode(e, ctx),
            Self::DisplayReadVcp(v) => v.encode(e, ctx),
            Self::DisplaySetVcp(v) => v.encode(e, ctx),
            Self::DisplayEnsureCaptureTarget(v) => v.encode(e, ctx),
            Self::PolicyReportMasterState(v) => v.encode(e, ctx),
            Self::PolicyExecAction(v) => v.encode(e, ctx),
            Self::SunshineStatus(v) => v.encode(e, ctx),
            Self::SunshinePairBegin(v) => v.encode(e, ctx),
            Self::SunshinePairCancel(v) => v.encode(e, ctx),
            Self::SunshineEndSession(v) => v.encode(e, ctx),
            Self::SessionPing(v) => v.encode(e, ctx),
            Self::ClipboardOffer(v) => v.encode(e, ctx),
            Self::ClipboardPull(v) => v.encode(e, ctx),
            Self::Unknown { result } => match result {
                Some(raw) => raw.encode(e, ctx),
                None => {
                    e.null()?;
                    Ok(())
                }
            },
        }
    }

    fn decode_for_method(method: &RpcMethod, raw: Option<RawCbor>) -> Result<Self, decode::Error> {
        fn required<T: for<'b> Decode<'b, ()>>(raw: Option<RawCbor>) -> Result<T, decode::Error> {
            let raw = raw.ok_or_else(|| decode::Error::message("missing result payload"))?;
            decode_single(raw.as_bytes())
        }

        Ok(match method {
            RpcMethod::HostInfo => Self::HostInfo(required(raw)?),
            RpcMethod::HostPrivacyStatus => Self::HostPrivacyStatus(required(raw)?),
            RpcMethod::HostNetworkInterfaces => Self::HostNetworkInterfaces(required(raw)?),
            RpcMethod::DisplayList => Self::DisplayList(required(raw)?),
            RpcMethod::DisplayReadVcp => Self::DisplayReadVcp(required(raw)?),
            RpcMethod::DisplaySetVcp => Self::DisplaySetVcp(required(raw)?),
            RpcMethod::DisplayEnsureCaptureTarget => {
                Self::DisplayEnsureCaptureTarget(required(raw)?)
            }
            RpcMethod::PolicyReportMasterState => Self::PolicyReportMasterState(required(raw)?),
            RpcMethod::PolicyExecAction => Self::PolicyExecAction(required(raw)?),
            RpcMethod::SunshineStatus => Self::SunshineStatus(required(raw)?),
            RpcMethod::SunshinePairBegin => Self::SunshinePairBegin(required(raw)?),
            RpcMethod::SunshinePairCancel => Self::SunshinePairCancel(required(raw)?),
            RpcMethod::SunshineEndSession => Self::SunshineEndSession(required(raw)?),
            RpcMethod::SessionPing => Self::SessionPing(required(raw)?),
            RpcMethod::ClipboardOffer => Self::ClipboardOffer(required(raw)?),
            RpcMethod::ClipboardPull => Self::ClipboardPull(required(raw)?),
            RpcMethod::Unknown => Self::Unknown { result: raw },
        })
    }
}

/// RPC 响应信封；`result` 与 `error` 二选一。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// 对应请求的标识。
    pub request_id: RequestId,
    /// 对应方法。
    pub method: RpcMethod,
    /// 成功结果或协议错误。
    pub outcome: Result<RpcResult, WireError>,
}

impl Response {
    pub(crate) fn wire_field_count(&self) -> u64 {
        3
    }

    pub(crate) fn encode_wire_fields<W: encode::Write, C>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        // 成功结果变体必须与方法一致，否则编码失败：调用方（服务端
        // write_response）回退为该 request_id / method 的 internal 错误。
        if let Ok(result) = &self.outcome
            && result.method() != self.method
        {
            return Err(encode::Error::message("result type does not match method"));
        }
        e.str("request_id")?;
        self.request_id.encode(e, ctx)?;
        e.str("method")?;
        if self.method == RpcMethod::Unknown {
            e.str("unknown")?;
        } else {
            self.method.encode(e, ctx)?;
        }
        match &self.outcome {
            Ok(result) => {
                e.str("result")?;
                result.encode_value(e, ctx)?;
            }
            Err(error) => {
                e.str("error")?;
                error.encode(e, ctx)?;
            }
        }
        Ok(())
    }
}

impl<C> Encode<C> for Response {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        e.map(self.wire_field_count())?;
        self.encode_wire_fields(e, ctx)
    }
}

impl<'b, C> Decode<'b, C> for Response {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let len = d
            .map()?
            .ok_or_else(|| decode::Error::message("indefinite maps are not supported"))?;
        let mut request_id = None;
        let mut method = None;
        let mut result = None;
        let mut error = None;
        for _ in 0..len {
            let key = d.str()?;
            match key {
                "request_id" => {
                    if request_id.is_some() {
                        return Err(decode::Error::message("duplicate key request_id"));
                    }
                    request_id = Some(RequestId::decode(d, ctx)?);
                }
                "method" => {
                    if method.is_some() {
                        return Err(decode::Error::message("duplicate key method"));
                    }
                    method = Some(RpcMethod::decode(d, ctx)?);
                }
                "result" => {
                    if result.is_some() {
                        return Err(decode::Error::message("duplicate key result"));
                    }
                    result = Some(RawCbor::decode(d, ctx)?);
                }
                "error" => {
                    if error.is_some() {
                        return Err(decode::Error::message("duplicate key error"));
                    }
                    error = Some(WireError::decode(d, ctx)?);
                }
                _ => d.skip()?,
            }
        }
        let request_id =
            request_id.ok_or_else(|| decode::Error::message("missing required key request_id"))?;
        let method = method.ok_or_else(|| decode::Error::message("missing required key method"))?;
        if result.is_some() == error.is_some() {
            return Err(decode::Error::message(
                "response must contain exactly one of result or error",
            ));
        }
        let outcome = if let Some(error) = error {
            Err(error)
        } else {
            Ok(RpcResult::decode_for_method(&method, result)?)
        };
        Ok(Self {
            request_id,
            method,
            outcome,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicbor::Encoder;

    // 构造 map(5) 请求信封，params 值用原始字节拼接（可为畸形 CBOR）。
    fn envelope_with_raw_params(params: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut e = Encoder::new(&mut buf);
            e.map(5).unwrap();
            e.str("type").unwrap().str("request").unwrap();
            e.str("request_id").unwrap().bytes(&[9u8; 16]).unwrap();
            e.str("delivery").unwrap().str("at_least_once").unwrap();
            e.str("method").unwrap().str("host.info").unwrap();
            e.str("params").unwrap();
        }
        buf.extend_from_slice(params);
        buf
    }

    #[test]
    fn peek_head_checks_frame_structure_before_scanning() {
        // (a) 超深嵌套；(b) 不定长数组；(c) 截断。
        let mut deep = vec![0x81u8; 40];
        deep.push(0x00);
        let cases: Vec<Vec<u8>> = vec![deep, vec![0x9f, 0xff], vec![0xa1]];
        for bad in &cases {
            let payload = envelope_with_raw_params(bad);
            crate::wire::message::SCAN_TYPE_CALLS.with(|c| c.set(0));
            assert!(Request::peek_head(&payload).is_none());
            let calls = crate::wire::message::SCAN_TYPE_CALLS.with(|c| c.get());
            assert_eq!(calls, 0, "scan_type must not run on unvalidated bytes");
        }
        // 正向对照：合法信封 params 空表 → Some 且 scan_type 被调用。
        let good = envelope_with_raw_params(&[0xa0]);
        crate::wire::message::SCAN_TYPE_CALLS.with(|c| c.set(0));
        assert_eq!(
            Request::peek_head(&good).map(|(_, m)| m),
            Some(RpcMethod::HostInfo)
        );
        assert!(crate::wire::message::SCAN_TYPE_CALLS.with(|c| c.get()) >= 1);
    }
}
