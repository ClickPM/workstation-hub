# 01 — 总体系统架构设计（方案 B′ · GPL-3.0）

> **修订版 v2（2026-11-30，红队审计后）**。本文定义 `workstation-hub` 的定型架构：**Windows 主控端 = Rust 后台进程 `ws-agent.exe` + Odin 界面进程 `ws-ui.exe`（D3D11 + Dear ImGui 1.92+）**，协作服务端 = Rust `ws-daemon`，全仓 **GPL-3.0-or-later**，不实施远程自动锁屏。
>
> **相对 v1 的关键变更**（依据见 [审计记录](../reviews/2026-11-30-red-team-audit.md)）：
> 1. 取消进程内 Rust `staticlib`（`ws-client-ffi`），Windows 端拆为 agent + UI 双进程，策略引擎与 Win32 感知统一归 Rust（审计 P0-6）。
> 2. 信任引导 MVP 仅走 SSH；mDNS + CPace 配对延后到 M3；身份锚定公钥 SPKI 而非证书指纹或自声明字段（P0-5）。
> 3. 信道模型按 **Windows 本机出口网卡** 分类，引入 `via_host` 依赖，以“双连接热备 + 幂等 RPC”替代 Make-Before-Break（P0-1、C1–C3）。
> 4. MVP 串流为 **独立顶层窗口** 的 `moonlight-qt`，不建立任何跨进程 owner/parent 关系（P0-2）；Sunshine 切流只走 `/resume`，禁止 `apps/close`（P0-3）。
> 5. Mac 采集目标改为 `ws-daemon` 托管的 **常驻虚拟屏**（`CGVirtualDisplay`），不再依赖专有 BetterDisplay（P0-4、F19）。**2026-12-01 D1 改裁**：默认采集物理屏，虚拟屏只用于切走输入会掉 HPD 的显示器（§ 4.3 第 4 条）。
>
> **v2.1（同日）待定项收口**（见审计记录 §四）：
> - 采集目标（D1）：原定常驻虚拟屏，2026-12-01 经 E2 改裁为默认采集物理屏、虚拟屏按需；
> - Sunshine 跟进官方预发布版（D2，2026-12-01 改裁；原为只用稳定版）；
> - **剪贴板只做 Windows ↔ macOS，Linux 不做剪贴板同步**（D4）；
> - 不采用像素哈希（D5）；
> - 文件自动落盘默认关闭，单项 ≤ 8MB（D6）。

---

## 一、系统全景拓扑与组件分工

```mermaid
graph TB
    subgraph win["Windows 主控端（全部为当前用户态进程，无需管理员）"]
        UI["ws-ui.exe（Odin）\nWin32 窗口 / 托盘 / Per-Monitor V2 DPI\nD3D11 Flip-Model SwapChain + Dear ImGui 1.92+\nV1：libwsstream 零拷贝合成 + 键鼠捕获"]
        AGENT["ws-agent.exe（Rust，登录自启）\nquinn mTLS / 信道管理 / Host 注册表（唯一写者）\n策略引擎 + Win32 感知（windows crate）\n本地 DDC (dxva2) / 剪贴板 (CF_HDROP) / 串流编排"]
        CLI["ws.exe（Rust CLI）"]
        MLQ["moonlight-qt（MVP）\n独立顶层窗口"]
        UI <-->|"命名管道 workstation-hub.{SID}\nws-local：CBOR 请求/快照/增量"| AGENT
        CLI -->|"同一命名管道"| AGENT
        AGENT -->|"CreateProcess：pair --pin / stream"| MLQ
    end

    subgraph mac["Mac mini M4（macOS 27.2.1，bridge0 = 雷电×3 + 有线×2）"]
        MAC_D["WorkStationDaemon.app（ws-daemon，Aqua LaunchAgent）\nIOAVService DDC（跳过无 IORegistry 路径的显示器） · NSPasteboard\n按需虚拟屏 (CGVirtualDisplay) · caffeinate/pmset\nprivacy_status 自检 · 仅监听 bridge0 地址"]
        MAC_SUN["Sunshine.app（官方 Developer ID + 公证，禁止重签）\n预发布版（ScreenCaptureKit 采集 + 原生 VideoToolbox）+ Core Audio Tap\nHEVC · lan_encryption_mode=2"]
        MAC_D -->|"https://127.0.0.1:47990\nGET/POST /api/pin（pairing_id）"| MAC_SUN
    end

    subgraph linux["Arch Linux 130（systemd --user + linger，GDM 自动登录）"]
        LNX_D["ws-daemon（不依赖 Wayland 会话）\nlibddcutil（i2c 组）· Sunshine 托管\n不做剪贴板同步（已移出范围）"]
        LNX_SUN["Sunshine（官方 Arch 包 + pacman hook 维持 setcap）\n强制 EDID + KMS + VAAPI · 与 GNOME RDP 共存"]
        LNX_D -->|"https://127.0.0.1:47990"| LNX_SUN
    end

    AGENT <-->|"控制连接 + 热备连接（QUIC mTLS）\n按需独立数据连接"| MAC_D
    AGENT <-->|"雷电路径经 Mac bridge0 转发（via_host=mac）\n或 LAN/Wi‑Fi 直连"| LNX_D
    MLQ <-->|"GameStream RTSP/ENet/RTP（强制加密）"| MAC_SUN
    MLQ <-->|"GameStream（强制加密）"| LNX_SUN
```

**实测拓扑要点**（详见 research/01 §1.4）：Mac `bridge0` 同时承载 `10.0.0.2/24` 与 `192.168.100.169/24`，成员为 3 个雷电口与 2 个有线口，MTU 1500；Arch 的 `10.0.0.3` 经 Mac 软件网桥可达。因此“雷电”与“有线”是同一二层域内的不同路径，Mac 是 Windows↔Arch 雷电路径的单点。

---

## 二、运行单元职责边界

| 运行单元 | 唯一归属 | 明确禁止 |
|---|---|---|
| **`ws-ui.exe`（Odin，`client-odin/`）** | 1. Win32 窗口、托盘、Per-Monitor V2 DPI（`WM_DPICHANGED` 时重设缩放与字号）。<br>2. D3D11 设备与 Waitable Flip-Model SwapChain、Dear ImGui 界面（单视口、事件驱动重绘）。<br>3. 将 agent 推送的状态快照渲染为界面；把用户意图转为 `ws-local` 请求。<br>4. V1：持有 `libwsstream`，负责视频合成、串流 HUD、`WH_KEYBOARD_LL` 捕获与 `Win→Cmd` 映射。 | **禁止**持有业务状态（主机表、信道、策略、剪贴板）；<br>**禁止**直接访问网络、注册表文件或硬件 API（DDC、电源）；<br>**禁止**与任何外部进程窗口建立 owner/parent 关系。 |
| **`ws-agent.exe`（Rust，`crates/ws-agent`）** | 1. 所有网络：quinn mTLS、信道管理（双连接热备）、数据连接、mDNS（M3）。<br>2. Host 注册表与 `hosts.toml` 的**唯一写者**；Host Actor 差量协调。<br>3. 策略引擎与 Win32 感知：WTS 会话、`PowerRegisterSuspendResumeNotification`、`GUID_CONSOLE_DISPLAY_STATE` / `GUID_LIDSWITCH_STATE_CHANGE`、`CM_Register_Notification`、`NotifyIpInterfaceChange`、`INetworkListManagerEvents`。<br>4. 本地 DDC（`dxva2.dll`）、Windows 剪贴板（`AddClipboardFormatListener` + `CF_HDROP`/PNG/`CF_DIBV5`）。<br>5. 串流编排：Sunshine 配对、启动 moonlight-qt、选择目标端点与码率档。<br>6. 本地 IPC 服务（命名管道），供 `ws-ui` 与 `ws.exe` 使用。 | **禁止**创建可见 UI（仅一个用于接收系统广播的隐藏顶层窗口，**非** `HWND_MESSAGE`）；<br>**禁止**以管理员身份运行或修改系统路由表；<br>**禁止**通过远端 QUIC 接受特权操作。 |
| **`ws-daemon`（Rust，mac/linux）** | 1. QUIC 服务端、信任库、会话重放缓冲。<br>2. 平台能力：DDC（mac 为进程内 IOAVService，枚举时跳过没有 IORegistry 路径的显示器）、显示电源、剪贴板（**仅 mac**）、按需虚拟屏（mac）、`privacy_status` 自检。<br>3. Sunshine 本机托管（`127.0.0.1:47990`）：配对、状态、显式结束会话。<br>4. 本地 CLI / UDS（`0600`）特权接口。 | macOS 上**禁止**实现自动锁屏；<br>**禁止**监听 `0.0.0.0`（必须显式列出地址）；<br>**禁止**在切流路径调用 `/api/apps/close`。 |
| **`libwsstream`（C++，`stream-engine/`，仅 V1）** | 链接于 `ws-ui.exe` 进程内：GameStream HTTP/配对 + `moonlight-common-c` + FFmpeg D3D11VA + Opus/WASAPI；**自持 D3D11 设备**（与 UI 同一适配器 LUID），以 NT 共享句柄 + `IDXGIKeyedMutex` 向 UI 交付帧。 | **禁止**管理窗口；<br>**禁止**自行做信道探测（端点与码率由 agent 经 UI 下发）；<br>**禁止**与 UI 共用 immediate context。 |

> MVP 阶段 Windows 侧唯一的进程内跨语言边界是 **Odin ↔ Dear ImGui（C++）**；Rust 与 Odin 之间只有进程间协议，不存在 C-ABI、CRT 冲突与跨分配器释放问题。

---

## 三、Monorepo 布局与构建流水线

### 3.1 目录布局
```text
workstation-hub/                       # LICENSE: GPL-3.0-or-later
├── Cargo.toml                         # Rust workspace
├── deny.toml                          # cargo-deny：许可证/漏洞/重复依赖门禁
├── crates/
│   ├── ws-proto/                      # 线协议与本地协议（CBOR）、配置 Schema、错误码
│   ├── ws-core/                       # quinn mTLS、SPKI 校验器、信道管理、Host Actor、会话重放、剪贴板核心
│   ├── ws-daemon/                     # mac/linux 服务端（src/platform/{macos,linux}/）
│   ├── ws-agent/                      # Windows 后台进程（src/win32/{sensors,ddc,clipboard,ipc}/）
│   └── ws-cli/                        # `ws` / `ws.exe`：经本地 IPC 访问 agent/daemon
├── client-odin/                       # ws-ui.exe（Odin 源码）
│   ├── main.odin                      # 窗口、托盘、D3D11、事件循环（MsgWaitForMultipleObjectsEx）
│   ├── ipc/                           # ws-local 客户端：重叠 I/O 管道 + CBOR 编解码
│   ├── ui/                            # 主题、字体（msyh.ttc 动态加载）、各页面
│   ├── vendor/imgui/                  # 固定版本 Capati/odin-imgui（1.92.9b-docking）+ premake 构建脚本
│   └── stream/                        # V1：libwsstream 合成与输入捕获
├── stream-engine/                     # [V1] CMake + MSVC C++20 libwsstream
├── extras/
│   ├── macos-bundle/                  # Info.plist、LaunchAgent 模板、rcodesign 配置
│   └── linux/                         # systemd user 单元、Sunshine setcap pacman hook
└── docs/
    ├── research/                      # 调研 01–04
    ├── architecture/                  # 架构规范 01–04
    └── reviews/                       # 审计记录
```

### 3.2 构建、签名与分发
- **Windows**
  - `ws-agent.exe` / `ws.exe`：`x86_64-pc-windows-msvc`，`-C target-feature=+crt-static`，`panic = "abort"`；panic hook 先写日志与 minidump 再中止。
  - `ws-ui.exe`：Odin + `vendor/imgui`（premake + MSVC，统一 `/MT`）+ `d3d11.lib`/`dxgi.lib`。**MVP 已需要 MSVC C++ 工具链**（Dear ImGui 本身为 C++）。V1 加入 `libwsstream` 与 FFmpeg（允许以 DLL 随安装目录分发，不再追求“单文件”）。
  - 两个进程均注册 `SetUnhandledExceptionFilter` → `MiniDumpWriteDump`；每个发布版本归档 PDB，链接使用 `/DEBUG:FULL`。
  - 自启：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 启动 `ws-agent.exe`（无需管理员）；`ws-ui` 检测到 agent 不在时负责拉起，崩溃后按指数退避重启。
- **macOS（`WorkStationDaemon.app`）**
  - 在 Mac 本机或 macOS CI 上构建 `aarch64-apple-darwin`；在**构建机**用 `rcodesign` 和项目自持的自签 P12 签名（P12 在主控端以 DPAPI 加密保存，或作为 CI secret）。签名要求绑定叶证书，重编后 TCC 授权不丢失。
  - 不在目标机 SSH 会话里调用 `codesign`：该会话中 login keychain 处于锁定状态，会以 `errSecInternalComponent` 失败（审计 O1）。
  - 经 `scp`/`sftp` 投递的文件不带 `com.apple.quarantine`，不触发 Gatekeeper；若改为浏览器下载分发，再评估 Developer ID 签名与公证。
  - **官方 `Sunshine.app` 一律不重签**：安装时用 `spctl -a -vv` 校验 `Notarized Developer ID` 且 Team ID 为 `F8XQ7XCN2R`（审计 P0-7）。
- **Arch Linux**：本机或 `cargo-zigbuild` 构建 `x86_64-unknown-linux-gnu`；Sunshine 使用官方 Arch 包，`extras/linux/` 提供 pacman hook，在升级后重新执行 `setcap cap_sys_admin+p`（先确认官方包自身是否已处理）。
- **许可证门禁**：CI 运行 `cargo deny check licenses`（含 rustls 加密后端 ring / aws-lc 的许可证）；FFmpeg 以 `--enable-gpl --enable-version3` 或 LGPL 配置构建；OpenSSL 3 为 Apache-2.0；不捆绑任何专有组件（BetterDisplay 仅作用户自装回退）。

---

## 四、核心子系统运行期架构

### 4.1 `ws-agent` 内部结构
- **Tokio 运行时**：`worker_threads(2)`；每台主机一个 **Host Actor**（独占该主机的连接、取消令牌与在途请求），注册表只向 Actor 发送差量消息，不共享锁。
- **Win32 感知线程**：创建隐藏顶层窗口（非 `HWND_MESSAGE`），注册 WTS / 电源 / 设备通知；`RegisterPowerSettingNotification` **注册时会立即回调一次当前值，首次回调只用于初始化状态，不触发策略**（审计 C7）。COM `INetworkListManagerEvents` 运行在独立 STA 线程。
- **剪贴板线程**：`AddClipboardFormatListener`；写入远端来源内容后记录 `GetClipboardSequenceNumber()`，并设置 `CanUploadToCloudClipboard = 0`。
- **本地 IPC**：命名管道服务端（见 arch/02 §4.1），向每个订阅者推送“快照 + 增量”，队列溢出时发送 `resync_required` 后重发快照，保证 UI 不会静默丢状态。

### 4.2 协同显示器与环境策略
1. **状态汇聚**：agent 汇总本机传感器与各服务端上报（EDID 在线、HPD、Sunshine 状态）。
2. **`active_video_owner` 为推导状态**：取值 `Known(host, confidence)` 或 `Unknown`。任何 HPD/EDID 变化、USB Hub 到达、`0x60` 读回都会触发重新推导；切换前先重新探测，`display.set_vcp` 携带 `expected_owner` 做比较后再设置（CAS）。UI 提供“我手动切过输入”按钮，用于强制重新同步（审计 U4）。
3. **非锁屏策略**：解锁/到位 → 唤醒显示；USB Hub 到达 → 经当前 owner 切换输入；主控熄屏或租约过期 → 服务端只执行可逆动作（熄屏、暂停任务）。“熄屏但不强制锁屏”会削弱 Mac 的物理安全，按主机显式开启，默认关闭（审计 O4）。
4. **S0ix**：主控进入现代待机后进程会被冻结，`on_master_sleep` 只能尽力投递；`PresenceLease`（TTL 15s）过期是唯一可信的“主控离开”判据。

### 4.3 串流工作流（MVP）
1. **配对**（一次性，优先经雷电路径）：agent 生成 4 位 PIN → 启动 `moonlight.exe pair <ip> --pin <PIN>` → 经控制连接调用 `sunshine.pair_begin`，daemon 在本机轮询 `GET /api/pin`，等到对应待配对会话出现后，带 `pairing_id` 调用 `POST /api/pin`。
2. **启动**：agent 启动 `moonlight.exe stream <ip> Desktop --display-mode windowed|borderless`，作为**独立顶层窗口**运行。`borderless` 的实际含义是在 moonlight-qt 所在显示器上**无边框全屏**；Odin 只负责启动、退出，以及首次出现时一次性移动到目标显示器（不建立 owner 关系）。
3. **切换信道**：活动端点下线 → agent 结束本地 moonlight-qt 进程 → 在新端点重新执行 `stream`（内部走 `/resume`）。旧会话由 Sunshine 的 `ping_timeout`（默认 10s）回收；**切流路径禁止调用 `/api/apps/close`**。E4 实测：不带 `--absolute-mouse` 约 2.6s 恢复画面，带上时 moonlight 的启动警告多耗 3–4s（约 6s）；未出现 503，也未触发 prep-cmd 的 `undo`。**待解决**：moonlight-qt 会改用 mDNS 学到的地址，不一定使用命令行给出的端点（E4 中雷电路径靠的是旧仓库的 `/32` 主机路由），R3 前需验证在不改路由的前提下如何让它按信道选端点。
4. **Mac 采集目标（D1，2026-12-01 经 E2 改裁）**：默认采集**物理屏**，Sunshine 不设 `output_name`（采集主显示器），串流画面就是 Mac 的真实桌面和窗口。
   - **串流只在显示器归主控端时存在**：`active_video_owner` 变为 Mac 时，agent 结束本地 moonlight-qt 进程（同样不调用 `/api/apps/close`）；切回主控端后重新执行 `stream`（内部走 `/resume`）。所有者裁定：显示器在 Mac 上时不需要维持串流。
   - **虚拟屏只用于切走输入会掉 HPD 的显示器**（`displays.toml` 对该输入标注 `hpd_on_switch_away = "dropped"`）：agent 经 `display.ensure_capture_target { target = "virtual" }` 让 `ws-daemon` 创建虚拟屏（扩展排列，**不设为主显示器**），daemon **每次创建后**把它当前的 `CGDirectDisplayID` 写入 Sunshine `output_name` 并重启 Sunshine。显示器编号每次重建都会变；Sunshine 指向不存在的编号时不报错，约 7s 后静默改采物理屏（E2）。
   - Sunshine 跟进**官方预发布版**，当前 v2026.1128.53041，ScreenCaptureKit 采集 + 原生 VideoToolbox 编码（D2，2026-12-01 改裁，见 [E3](../../rounds/round-00/E3-sunshine-stable.md)）。
   - E2 实测（XMI27A1，[E2](../../rounds/round-00/E2-virtual-display.md)）：切输入时 HDMI HPD 不掉，物理屏保持在线，窗口不被重排；串流期间 Sunshine 持有防熄屏断言，Mac 熄屏导致采集中断时 Sunshine 会立刻把屏幕重新点亮；不串流时 Mac 熄屏，显示器约 5s 后自动扫描到其他输入。

### 4.4 资源预算
- `ws-daemon` / `ws-agent` 空闲 RSS ≤ 30MB（macOS 上的 `ws-daemon` 为 ≤ 80MB：AppKit `NSApplication` 运行循环本身约占 60MB，所有者 2026-12-01 裁定，见 R2 裁定门 #6），传输峰值 ≤ 80MB：有界通道（`mpsc::channel(32)`，单片 256KB）、限制 `stream_receive_window`、图片解码前检查尺寸（≤ 1 亿像素）。
- 空闲时零高频轮询：唯一例外是 macOS 剪贴板 `changeCount` 轮询（200ms，系统闲置或熄屏时退避到 500ms）。`ws-ui` 隐藏到托盘时停止渲染，只阻塞在 `MsgWaitForMultipleObjectsEx` 上等待管道与窗口消息。

---

## 五、安全与信任边界

1. **身份**：每个节点持有一把 Ed25519 密钥；`host_id = SHA-256(SPKI)`，**只从 TLS 握手中已认证的对端证书推导**，协议中不信任任何自声明的身份字段。锚定 SPKI 而非证书指纹（证书可以轮换）。
2. **证书校验器**：rustls 自定义 `ServerCertVerifier` / `ClientCertVerifier` 必须调用 `verify_tls13_signature` 并比对锚定的 SPKI，严禁直接返回 `HandshakeSignatureValid::assertion()`。CI 必须包含负向测试：换一把密钥、证书有效但 SPKI 不同、证书过期。
3. **信任引导**：MVP **只**通过 SSH 引导（SSH 会话本身就是已认证通道）交换双方 SPKI。M3 引入 mDNS 发现 + CPace：服务端必须先在本机执行 `ws pair open --ttl 120` 打开配对窗口；同一时间只允许一个窗口；最多尝试 3 次后锁定；握手记录绑定双方 SPKI。**不采用 6 位数字比对 SAS**。
4. **监听面**：`ws-daemon` 只监听配置中显式列出的地址（Mac 为 `bridge0` 上的两个地址，**排除 Wi‑Fi `en1` 所在共享网段**）；mDNS 只在允许的接口上广播。Sunshine：`origin_web_ui_allowed = pc`、`lan_encryption_mode = 2`、`wan_encryption_mode = 2`；Sunshine 端口不另做网卡限定（所有者 2026-12-01 裁定：身份认证放在 C/S 握手阶段，Sunshine 端口不再用 pf / nftables 限定网卡；Sunshine 侧依靠自身的配对证书与加密）。
5. **本地特权边界**：配对窗口、信任库写入、配置覆盖写只允许通过本地 IPC 调用——Windows 命名管道（仅当前用户 SID 的 DACL + `PIPE_REJECT_REMOTE_CLIENTS` + 服务端 `FILE_FLAG_FIRST_PIPE_INSTANCE` 防抢占），Unix 为 `0600` 的 UDS。远端 QUIC 一律拒绝这类请求。
6. **密钥与凭据存储**：Windows 用 DPAPI（用户范围）；mac/linux 存为 `0600` 文件（`~/Library/Application Support/WorkstationHub/`、`$XDG_CONFIG_HOME/workstation-hub/`）；Sunshine 管理凭据为 32 字节随机值。
7. **剪贴板**：路径与文件名净化（见 research/04 §4.4）；落地文件打来源标记（Windows `Zone.Identifier` ZoneId=3，macOS `com.apple.quarantine`）；缓存目录 `0700`，排除备份与索引，锁屏时清空；解码与解压设上限；标记为敏感的条目一律不同步。
8. **SSH 引导加固**：拒绝以 `-` 开头的目标，所有 `ssh.exe` 调用都在目标前加 `--`；禁止 `StrictHostKeyChecking=no/accept-new`；远端不拼接 shell 字符串，安装器先校验 sha256 再原子替换（详见 arch/04 §1.1）。
9. **开源合规**：全部自有组件以 GPL-3.0-or-later 发布；MVP 调用的 moonlight-qt 为独立进程（GPL-3.0），V1 在进程内链接 `moonlight-common-c`（GPL-3.0），两者都兼容。
