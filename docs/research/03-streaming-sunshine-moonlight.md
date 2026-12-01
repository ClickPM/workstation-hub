# 03 — 串流方案可行性：Sunshine 服务端与 Moonlight 客户端

> **修订版 v2（2026-11-30，红队审计后）**。本文评估需求 5（Sunshine + Moonlight 串流，控制端集成进客户端）在 **Mac mini M4（macOS 27.2.1）**、**Arch Linux 130（无头合盖 GNOME Wayland）** 与 **Windows 主控端** 上的可行性。
>
> 事实核验基线：
> - Sunshine 最新稳定版 `v2026.914.233613`（2026-09-15）与 master 源码；
> - 官方 `Sunshine-macOS-arm64.dmg` 签名实测；
> - moonlight-qt `v6.2.0`（2026-10-04）源码。
>
> v1 中被推翻的说法见 [审计记录](../reviews/2026-11-30-red-team-audit.md) F2–F8、F16。
>
> **v2.1 决策**：Mac 采集常驻虚拟屏（D1）；Sunshine 只用稳定版（D2）。
> **2026-12-01 改裁（E3 实测）**：D2 改为**跟进官方预发布版**，见 § 2.1「视频采集」。
> **2026-12-01 改裁（E2 实测）**：D1 改为**默认采集物理屏**，显示器切到 Mac 时结束串流，虚拟屏只用于切走输入会掉 HPD 的显示器，见 § 2.1「显示拓扑耦合」。

---

## 一、服务端选型：上游 `LizardByte/Sunshine`

- **结论不变**：Mac 与 Arch 都使用上游官方 Sunshine，不用 Apollo / Vibepollo。后两者的核心卖点（按客户端分辨率动态创建虚拟显示器）依赖 Windows 专用的 SudoVDA，在 macOS 和 Linux 上用不了。
- **分发形态**：
  - macOS 官方提供 `Sunshine-macOS-arm64.dmg`，内含 `Sunshine.app`；
  - Arch 官方提供 `sunshine-<ver>-x86_64.pkg.tar.zst`。
- **跨端分辨率匹配**：默认采集物理屏，由 moonlight 缩放；只有启用虚拟屏时才按主控屏分辨率创建（见 §2.1），不依赖专有的 BetterDisplay。

---

## 二、协作服务端平台实况

### 2.1 Mac mini M4（macOS 27.2.1，HDMI 2.1 接 4K 显示器）
- **视频采集**
  - 稳定版 v2026.914 使用 **AVFoundation**，源码中没有 `sc_capture.*`；
  - **ScreenCaptureKit 后端 2026-11-11 才合入 master**（#5511，在可用时优先于 AVFoundation）；更早的 #5201 未合入即关闭；
  - ~~**决策（D2）：使用稳定版**，只跟随正式发布版升级；等 SCK 后端进入正式发布版后，再评估是否切换。~~
  - **D2 改裁（所有者 2026-12-01，E3 实测）：跟进官方 GitHub Releases 的最新预发布版**（更新的正式版同样接受；不用 CI artifact / 第三方构建）。实测（ROG moonlight-qt 6.2.0，雷电，4K60 HEVC）：
    - 稳定版 v2026.914（FFmpeg `hevc_videotoolbox` 封装 + AVFoundation）：4K 只有约 30 FPS，光标明显滞后，属上游已知问题 #5441（FFmpeg VT 封装自带排队，维护者实测 4K ≈ 100 ms）；
    - 预发布版 v2026.1128.53041（原生 VideoToolbox 编码器 #6086 + ScreenCaptureKit 采集 #5511，仍是硬件编码）：日志 `Creating encoder [hevc_vt]`、`SCCapture stream configured: 3840x2160 @ 60 fps`；主机处理延迟平均 29.5 ms（21–51 ms）；拖动时约 60 FPS；配合 moonlight 远程桌面鼠标模式 + 本地光标（`Ctrl+Alt+Shift+C`），所有者评定跟手程度可接受、接近 Parsec。
    - 升级（直接替换官方 `.app`，未重签）后屏幕录制 / 辅助功能授权保留，没有新弹窗。
    - 预发布版新增 `libvirtualhid` 的「Virtual HID Broker」与手柄许可证检查（`gamepads.virtualhid-license-invalid`），只影响手柄，桌面键鼠仍走 CoreGraphics 后端；对规则 1 的影响待查。
- **硬件编码**：M4 媒体引擎支持 H.264/HEVC 编码，**不支持 AV1 编码**（只能 AV1 解码），所以锁定 HEVC。
- **音频**：Core Audio Process Tap 已进入稳定版（`av_audio.h` 中的 `setupSystemTap` / `CATapDescription`），`audio_sink` 留空即可采集系统声音；只有想在串流时让本机扬声器静音，才需要额外装 BlackHole。
- **输入**：macOS 输入由 `libvirtualhid` 承载。其手柄相关能力带有许可证状态检查，键鼠不受影响。
- **签名与 TCC**
  - 实测官方 `Sunshine.app`：`Developer ID Application: LizardByte LLC (F8XQ7XCN2R)`，已公证，启用 hardened runtime，带 `com.apple.security.device.audio-input` 权限声明；
  - 它的签名要求锚定在开发者团队上，所以**官方包升级后 TCC 授权会保留**；
  - **严禁重签**：重签会破坏公证、触发 Gatekeeper，并清空已有授权（审计 P0-7）。自签证书只用于自家的 `WorkStationDaemon.app`；
  - 首次授予“屏幕录制”“辅助功能”“系统录音”必须在 Mac 前操作；
  - 屏幕录制的周期性复确认弹窗会出现在 Mac 的屏幕上。当显示器切在 Windows 输入时会发生什么，由 E3 实测。
- **显示拓扑耦合（v1 遗漏，审计 P0-4）**
  - **核心场景**：用户在 Windows 前，共享显示器切到 USB‑C 输入，同时把 Mac 串流到 Windows。
  - **关键问题**：显示器切走输入后，Mac 的 HDMI 是否还保留 HPD。
    - 若 HPD 消失，Mac 就没有可采集的显示器，Sunshine 返回 503 `Failed to initialize video capture/encoding. Is a display connected and turned on?`，窗口被重排，分辨率回落。
  - **方案**：由 `ws-daemon` 通过私有 `CGVirtualDisplay` API 创建**常驻虚拟屏**（开源的 DeskPad 用的就是这个 API）。
    - 开机创建、永不销毁；
    - 分辨率与主控屏一致；
    - Sunshine 的 `output_name` 固定指向它；
    - **不把它设为主显示器**，以免菜单栏和 Dock 迁移、物理屏上的窗口被重排。
  - **决策（D1）：采用常驻虚拟屏，不采集物理屏。**
    - 窗口归属：显示器切走输入后，若 HDMI 的 HPD 消失，macOS 会把窗口迁到虚拟屏，这是可接受的；若 HPD 保持，物理屏上的窗口不会出现在串流画面里，UI 需要提示用户。
    - E2 负责验证实现以及上述行为。
  - **D1 改裁（2026-12-01，E2 实测）：默认采集物理屏。**
    - XMI27A1 切输入时 HDMI 的 HPD 不掉，物理屏一直在线，串流不受影响、窗口不被重排；反而串虚拟屏时 Mac 的窗口都留在物理屏上，串流里只有空桌面。
    - 所有者裁定显示器切到 Mac 时不需要维持串流：agent 结束 moonlight，切回主控端时 `/resume`。
    - 虚拟屏只用于切走输入会掉 HPD 的显示器。启用时要注意：显示器编号每次重建都会变，Sunshine 的 `output_name` 必须在每次创建后重写并重启 Sunshine，否则它约 7s 后静默改采物理屏；运行中用 `applySettings` 切模式会丢掉 HiDPI，只能在创建时定模式；显示器重配置回调要在 AppKit 运行循环里才收得到；只要虚拟屏存在 `m1ddc` 就会崩溃（Mac DDC 因此改为 `ws-daemon` 自实现 IOAVService，跳过没有 IORegistry 路径的显示器）。
  - v1 的“把虚拟屏设为主显示器”变通（针对 `libvirtualhid` 鼠标坐标被限制在主屏的问题），只有在 E3 证明当前版本仍有此问题时才重新评估。
- **光标与点击**：macOS 15 上出现过光标消失（`#3433`）等问题，需要在 27.2.1 上重新验证（E3）。Windows 的 `Win`/`Alt`/`Ctrl` 需要在客户端映射为 `Cmd`/`Opt`/`Ctrl`。
- **`loginwindow`**：Mac 锁屏后，登录窗口的安全输入会阻断注入的按键，所以 Sunshine 无法远程解锁。本项目已砍掉“离开时自动锁屏”，但 Mac 自身节能锁屏或手动锁屏依然会造成这个问题，UI 需要说明。
- **当前机器状态**：已安装 Parsec，`parsecd` 正在阻止显示器睡眠；`SleepDisabled 1`。

### 2.2 Arch Linux 130（x86_64 无头合盖，GNOME Wayland + 原生 RDP `:3389`）
- **采集后端**
  - `capture = kms`：直接读 DRM/KMS 帧缓冲，可全程零拷贝送入 VAAPI，无需弹窗授权，适合无头。需要 `CAP_SYS_ADMIN`（`setcap cap_sys_admin+p`）。
    - ~~**注意**：`pacman` 升级会替换二进制，导致 `setcap` 丢失。需要一个 pacman hook 在升级后重新设置（先确认官方包的安装脚本是否已经处理）。~~ **E9 实测**：官方包安装脚本会重设 `cap_sys_admin,cap_sys_nice=p`，`pacman -U` 升级后保留，**不需要 hook**；包自带的 udev 规则（`TAG+="uaccess"`）也让会话用户直接获得 `/dev/uinput` 写权限。
  - `capture = portal`：首次运行需要交互授权；在 GDM 无头 Remote Login 模式下，键鼠会注入物理 `seat0`，而不是进入虚拟会话，因此不采用。
- **无头合盖配置**（Phase 0 E9 验证完整启动链）：
  1. logind：`HandleLidSwitch=ignore`、`HandleLidSwitchExternalPower=ignore`。
  2. 内核参数：`video=<CONN>:e drm.edid_firmware=<CONN>:edid/custom.bin`（Intel/AMD 可用；**NVIDIA 专有驱动不支持**）。
     - **E9 实测（2026-12-01）**：合盖时 eDP 仍 connected / enabled（mutter 只在有外接屏时关内屏），所以**不强制 EDID 也有可采集输出**，但分辨率就是内屏 1920×1200。
     - 想要 2K / 4K 而强制 HDMI 口：本机 HDMI 是 DP++ 双模口，无真实设备时 i915 双模探测失败（`err -6`），按 Type‑1 DVI 适配器限 TMDS 165 MHz，2560×1440 与 4K 全部 `CLOCK_HIGH` 被拒，**与 EDID 内容无关**。**结论：>1080p 改用 HDMI 4K 假负载**（E9 退路，所有者已选）。
     - RDP（gnome-remote-desktop `screen-share-mode = 'extend'`）的 2K 来自 mutter 按客户端新建的虚拟屏，KMS 采集采不到它。
  3. **GDM `AutomaticLogin`**：保证无人值守重启后能自动进入 GNOME 会话（需要处理 keyring 解锁）。
  4. **关闭自动挂起**：对用户和 `gdm` 分别设置 `org.gnome.settings-daemon.plugins.power sleep-inactive-ac-type 'nothing'`，否则空闲约 20 分钟后会睡眠。
  5. Sunshine：`capture = kms`、`encoder = vaapi`、`adapter_name = /dev/dri/renderD128`；GNOME Desktop Sharing（`:3389`）作为应急通道共存。
  6. 在假 EDID 输出上执行 `display_sleep` 没有意义，还会让 KMS 停帧，因此该主机默认不下发熄屏策略。

### 2.3 控制面与 Sunshine 的集成
- **安装形态**：Sunshine 以系统软件包或 `.app` 安装，`ws-daemon` 只负责托管配置和调用接口，不把它嵌进自身二进制。
- **安全基线**（`ws-daemon` 负责检查并强制）：
  - `origin_web_ui_allowed = pc`：管理接口只允许 `127.0.0.1`；
  - 用 `sunshine --creds` 设置 32 字节随机管理员凭据；
  - **`lan_encryption_mode = 2`**：源码中默认值是 `ENCRYPTION_MODE_NEVER`，即局域网视频流默认明文（审计 S2）；
  - `wan_encryption_mode = 2`；
  - `bind_address` 只能填一个地址，而 Mac 的 `bridge0` 上有两个 IP，所以 Sunshine 不绑定地址，监听全部网卡（实测 `*:47984/47989/47990/48010`，含 Wi‑Fi `en1`）。原方案用 pf / nftables 把媒体端口限定到允许的网卡；**所有者 2026-12-01 裁定：身份认证放在 C/S 握手阶段，Sunshine 端口不再用 pf / nftables 限定网卡**。残余风险：同网段设备能查询 serverinfo、发起配对请求（E5 的按地址唯一匹配会拒绝歧义，但会让当次配对失败），以及 `/pair` 明文 + 4 位 PIN 的中间人风险（见下文）。
- **管理 API 现状**（v2026.914）：
  - 需要 HTTP Basic Auth；
  - 不带 `Origin`/`Referer` 的非浏览器请求不触发 CSRF 校验；
  - 配对接口：
    - `GET /api/pin`：列出待配对会话；
    - `POST /api/pin {"pairing_id": "<32 位十六进制>", "pin": "1234", "name": "ROG"}`：提交 PIN；
    - `DELETE /api/pin {"pairing_id"}`：取消配对；
  - 待配对会话会过期；同时待配对的会话过多时返回 503 `Too many pending pairing sessions`。
- **免手抄 PIN 的自动配对流程**：
  1. `ws-agent` 生成随机 4 位 PIN，执行 `moonlight.exe pair <ip> --pin <PIN>`（MVP；V1 改为 `ws_stream_pair_begin`）；
  2. 通过已认证的控制连接调用 `sunshine.pair_begin { pin, client_name }`；
  3. `ws-daemon` 在本机轮询 `GET /api/pin`（最长 30s），要求**恰好一个**待配对会话的 `address` 属于发起方主控端的控制连接对端地址，再带上 `pairing_id` 提交。匹配不到或匹配到多个时直接失败，不做猜测，并 `DELETE /api/pin` 清理。**E5 实测**：moonlight-qt 在 `/pair` 里固定上报 `devicename=roth`，名称不能用来匹配；同一台机器上的两个 moonlight 身份连地址都相同，只能拒绝；PIN 错误时 `POST` 约 10s（`ping_timeout`）后返回 `false`；待配对会话 5 分钟过期，moonlight 放弃后会话仍会残留；
  4. Sunshine 完成证书交换并持久化，此后 moonlight 以证书锚定 Sunshine 的 HTTPS 证书。
- **残余风险**：GameStream 的 `/pair` 走明文 HTTP 47989，只有 4 位 PIN，局域网内的主动中间人可以穷举。
  - 缓解：配对只做一次，且优先在雷电端点上完成；
  - 但雷电口在 Mac 上与有线 LAN 桥接，**并不是物理隔离**，风险只是降低，没有消除。

---

## 三、Windows 主控端集成

### 3.1 `moonlight-common-c`（GPL-3.0）能力边界
| 已提供 | 集成方需自行实现 |
|---|---|
| `LiStartConnection` / `LiStopConnection` / `LiInterruptConnection` | GameStream HTTP/HTTPS：证书生成、双向 TLS、四步 `/pair`、`/serverinfo`、`/applist`、`/launch`、`/resume`、`/cancel` 的 XML 解析 |
| RTSP 加密协商与 AES 流加解密 | 硬件解码与 D3D11 渲染：FFmpeg `libavcodec` + D3D11VA → NV12/P010 纹理 → YUV→RGB 着色器 |
| 内置定制版 ENet，RTP FEC 解包 | 音频：`libopus` 多声道解码 → WASAPI 事件驱动播放 + 抖动缓冲 |
| 回调分发与输入编码（`LiSendMouseMoveEvent`、`LiSendKeyboardEvent2`、`LiSendUtf8CharEvent` 等） | 键鼠捕获：Raw Input、`WH_KEYBOARD_LL` 拦截 `Win`/`Alt+Tab`（并把 `Win` 映射为 `Cmd`）、保留一个退出捕获的组合键、`ClipCursor` |

### 3.2 集成方案对比与分期
| 维度 | A：Odin 直接绑定 FFmpeg/OpenSSL | B：C++ `libwsstream`（**V1**） | C：`moonlight-qt` 独立窗口（**MVP**） |
|---|---|---|---|
| 机制 | Odin `foreign import` 直接调 moonlight-common-c、FFmpeg、OpenSSL、WASAPI COM | C++ 库链接进 `ws-ui.exe`，**自持 D3D11 设备**，通过 NT 共享句柄 + keyed mutex 交付帧 | agent 执行 `moonlight.exe stream <ip> Desktop --display-mode windowed\|borderless`，作为**独立顶层窗口**运行 |
| 工程量 | 不采用 | **10–16 人周**：moonlight-qt 的 `nvhttp`/配对模块依赖 Qt 网络、XML、SSL，D3D11 渲染器与它自己的 SDL 渲染框架耦合，帧节奏、音频抖动缓冲、HDR 都要重做，实际上是重写 | **约 1 人周** |
| 画面融合 | — | 完全融入 ImGui，可做悬浮 HUD | 普通 DWM 窗口，不内嵌，没有自定义 HUD |
| 切信道恢复 | — | 目标 1.5–3s（定格最后一帧 + HUD），需实测 | 3–6s（结束进程并在新端点 `/resume`），E4 实测 |
| 许可证 | — | 进程内 GPL-3.0，与本项目协议兼容 | 进程隔离 |

**MVP 侧车的事实更正**（审计 P0-2）：
- moonlight-qt v6.2.0 基于 **SDL2**（不是 SDL3）；
- `--display-mode borderless` 对应 `WM_FULLSCREEN_DESKTOP`，即在窗口所在显示器上**无边框全屏**，无法嵌入 Odin 视口；
- 命令行原生支持 `pair <host> --pin <PIN>`；
- **禁止任何跨进程父子或 owner 关系**：`SetParent` 与 `SetWindowLongPtr(GWLP_HWNDPARENT)` 建立的跨进程关系都会挂接双方线程的输入队列（Raymond Chen 的结论）。允许的操作只有：窗口首次出现时，用 `SetWindowPos` 一次性移动到目标显示器。

### 3.3 V1 D3D11 设计要点（审计 U1）
- `libwsstream` 在 UI 指定的适配器上（传入 LUID）创建**自己的** D3D11 设备。混合显卡笔记本上，由 UI 选择驱动目标显示屏的那块 GPU。
- 解码输出拷贝到一个带 `IDXGIKeyedMutex` 的共享纹理；UI 用 `OpenSharedResource1` 打开，并在自己的设备上合成。两个设备不共用 immediate context，也就避开了 `SetMultithreadProtected` 只保证单次调用串行的问题。
- **设备丢失**（TDR、驱动更新、混合显卡切换）：任一方检测到 `DXGI_ERROR_DEVICE_REMOVED` 后，UI 重建自身设备，再调用 `ws_stream_reset_device`，期间保持最后一帧的画面。

---

## 四、串流期间信道切换（雷电 ↔ LAN）

1. **协议约束（不变）**：`moonlight-common-c` 与 ENet 绑定单一对端 IP，不支持会话中迁移地址，所以换信道就必须在新 IP 上建立新会话。
2. **Sunshine 实际行为**（v2026.914 源码）：
   - 旧会话一直占用，直到 `ping_timeout`（默认 10s）超时才被回收；
   - 当前源码中**没有**“All sessions must be disconnected”这条 503，也没有按会话数拒绝 `/resume` 的逻辑；真正的 503 来自“没有显示器 / 编码器初始化失败”“没有运行中的应用”“待配对过多”；
   - 应用已在运行时再调 `/launch`，返回 400 `An app is already running on this host`；
   - **调用 `POST /api/apps/close` 之后，`/resume` 必然返回 503 `No running app to resume`**，只能重新 `/launch`，而 `/launch` 会触发 `configure_display` 和 prep-cmd。所以 v1 的“遇 503 就 `apps/close` 再重连”在因果上是反的（审计 P0-3）。
3. **修订后的工程方案**：
   - **采集目标与切流解耦**：采集目标（默认物理屏，按需虚拟屏）不绑定 prep-cmd，也不需要 15–30s 的宽限期状态机；显示器切到 Mac 时 agent 只结束本地 moonlight。
   - **切换路径**：
     1. 检测到断线：本机网卡下线事件 ≤ 300ms，或 Active 连接 3s 内未收到任何包；
     2. MVP：agent 结束本地 moonlight-qt，在新端点上执行 `moonlight.exe stream <new-ip> Desktop`（内部走 `/resume`）；
     3. V1：`ws_stream_switch_endpoint` 定格最后一帧并显示 HUD，在新 IP 上 `/resume`。
   - **切流路径禁止调用 `/api/apps/close`**，它只在用户显式“结束串流会话”时使用（`sunshine.end_session`）。
   - **码率档位**（以 E1 实测为准）：~~雷电 150–250 Mbps（受 `bridge0` MTU 1500 与 Mac 软件网桥限制）；有线 LAN 80–120 Mbps；Wi‑Fi 30–60 Mbps~~。
     **E1 实测修正（2026-12-01，见 `rounds/round-00/E1-throughput.md`）**：Win↔Mac 雷电 iperf3 TCP 6.6–7.7 Gbit/s，UDP 下行 1 Gbit/s 丢包 0.03%、2 Gbit/s 丢包 1%——`bridge0` 不是瓶颈，雷电档可用 moonlight-qt 的码率上限；Win↔Arch 经 `bridge0` 实为 Arch 侧 **USB 千兆网卡**（`enp0s20f0u1`，1000 Mb/s）接入，TCP ≈ 948 Mbit/s，UDP 500 Mbit/s 丢包 0.02%，Arch 档按千兆线速留余量；Wi‑Fi（ROG MT7922 → 路由 → Mac）TCP 40–70 Mbit/s、UDP 100 Mbit/s 丢包 12%，Wi‑Fi 档应低于原估的 30–60 Mbps，具体值在 E4 / E6 用真实串流定。ROG 没有有线网口，「有线 LAN」档在本拓扑下不存在。
   - **重叠期**：旧会话被回收前（≤ 10s）会出现两路并行编码。M4 的余量预计足够，具体在 E4 测量。
   - **雷电恢复后不抢断**：LAN 串流期间雷电重新可用时，不打断当前画面，只提示“雷电已就绪，可切回”，由用户决定或在下次启动时自动升档。
