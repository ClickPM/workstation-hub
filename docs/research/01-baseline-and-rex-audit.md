# 01 — 现状基线审计与 Superlogical Rex 架构参考

> 本文档对应工作流的第一部分基线调研：完整审计现有 [workstation-dashboard](../../../workstation-dashboard) 仓库的能力、代码债务与可复用底层机制，并对 [Superlogical Rex](https://www.superlogical.com/rex/docs/installation) 官方文档进行一手拆解，明确哪些架构模式可以直接吸收、哪些必须自研改造。
>
> **修订版 v2（2026-11-30，红队审计后）**：
> - 新增 §1.4 实机网络拓扑实测；
> - macOS 版本基线更正为 27.2.1；
> - Rex 客户端技术栈改标为弱证据；
> - §三映射表同步架构 v2：Windows 双进程、SSH 信任引导、双连接热备。
>
> 详见 [审计记录](../reviews/2026-11-30-red-team-audit.md)。

---

## 一、现有 `workstation-dashboard` 代码库审计

### 1.1 当前组件清单
当前仓库是一个**零外部 crate 依赖的纯 Rust Win32 套件**（`workstation-dashboard/Cargo.toml:1-23`，编译产物启用 `opt-level = "z"`、LTO 与 strip），由 3 个 Windows GUI 子系统二进制与 2 个 `include_str!` 内嵌脚本桥接组成（`src/mac_lock.rs:18-19`）：

| 组件 | 路径与规模 | 运行形态 | 核心职责 |
|---|---|---|---|
| 主仪表盘 | `src/main.rs` (1874 行) + `src/mac_lock.rs` (577 行) | 用户态托盘应用 | GDI 手绘界面、Win32 遥测、本地/SSH DDC 切换、Mac 联动锁屏状态机 |
| USB4 路由守护 | `src/bin/usb4_route_watch.rs` (365 行) | **管理员权限计划任务** (`Workstation-USB4-RouteWatch`) | 监听地址变化后通过 `route.exe` 改写 `.169` / `.130` 静态路由，强杀并重启 Parsec |
| USB 到达监听 | `src/bin/monitor_usb_arrival.rs` (319 行) | **管理员权限计划任务** (`Workstation-Monitor-USB-Arrival`) | 监听显示器 USB Hub 接入后 SSH 触发 Mac `m1ddc` 切回 USB-C 输入 |
| Win 事件桥接 | `scripts/windows-lock-events.ps1` (281 行) | 被 `mac_lock.rs` 派生 `powershell.exe` 现编译运行 | 运行时 C# WinForms (`Add-Type`) 监听 `LOCK`/`UNLOCK`/`LID`/`SUSPEND`/`RESUME` 并写 stdout |
| Mac 守护安装 | `mac/install.sh` (313 行) | 通过 SSH 管道在 Mac 上 `xcrun swiftc -O` 编译 | 安装 `Aqua` `LaunchAgent` (`com.workstationhub.mac-lock`)，实现死人开关与 `SACLockScreenImmediate` |

部署脚本 `deploy.ps1:1-50` 将构建目录硬编码到 `D:\target\workstation-dashboard`，复制产物到 `%LOCALAPPDATA%\WorkstationAutomation` 后触发 UAC (`RunAs`) 更新上述两个计划任务；`build.rs:12` 还硬编码了 Windows SDK `10.0.26100.0\x64\rc.exe`。

### 1.2 已实证可复用的底层资产
尽管上层工程形态粗糙，仓库已在目标硬件（ROG 幻14 Air + Mac mini M4 / macOS 27.0.1 + 小米 4K 显示器）上实证了多条关键底层链路：

1. **Win32 DDC/CI 与 EDID 匹配（`src/main.rs:871-939`）**：
   - `EnumDisplayMonitors` → `GetMonitorInfoW` → `EnumDisplayDevicesW(..., EDD_GET_DEVICE_INTERFACE_NAME=1)` 获取 PnP/EDID 设备名 → `GetPhysicalMonitorsFromHMONITOR` → `SetVCPFeature(h, 0x60, val)` → `DestroyPhysicalMonitors`。
2. **Mac mini M4 HDMI 2.1 的 `m1ddc` 可行性（`src/bin/monitor_usb_arrival.rs:186-219`）**：
   - 实证 `/opt/homebrew/bin/m1ddc display uuid=... set input 16` 可直接通过 Mac mini M4 的 HDMI 2.1 口将共用显示器切回 Windows USB-C。
3. **Win32 顶层隐藏窗口事件捕获（`scripts/windows-lock-events.ps1:118-214`）**：
   - 已踩坑确认：**不能使用 `HWND_MESSAGE`**（纯消息窗口收不到 `WM_WTSSESSION_CHANGE` 和 `WM_POWERBROADCAST` 系统广播），必须创建普通顶层隐藏窗口并配合 `WTSRegisterSessionNotification`、`WTSQuerySessionInformationW(WTSInfoEx=25)`、`RegisterPowerSettingNotification(GUID_LIDSWITCH_STATE_CHANGE)` 与 `RegisterSuspendResumeNotification`。
4. **Win32 USB 与网络接口热感知**：
   - `RegisterDeviceNotificationW(GUID_DEVINTERFACE_USB_DEVICE)` + `CM_Get_Device_ID_ListW`（`src/bin/monitor_usb_arrival.rs:158-174,298-311`）
   - `NotifyAddrChange`（`src/bin/usb4_route_watch.rs:360`）、Per-Monitor V2 DPI (`SetProcessDpiAwarenessContext(-4)`，`src/main.rs:1804`)、托盘菜单与最小化/隐藏零轮询守卫（`src/main.rs:1645-1652`）。
5. **macOS 27.0.1 `Aqua` LaunchAgent 与单调时钟租约（`mac/README.md:14-18`、`mac/install.sh:36-114,295`）**：
   - 实证 macOS 27.0.1 已移除 `CGSession -suspend`（2026-11-30 复核：Mac 已升级到 **27.2.1**，`CGSession` 仍不存在）；必须运行在 `LimitLoadToSessionType=Aqua` 登录会话中才能调用窗口服务；使用 `ProcessInfo.processInfo.systemUptime` 做单调时钟租约可免疫系统时间跳变。（注：新架构已砍掉“离开时锁屏”需求，但 `Aqua` 会话约束与单调时钟租约模式仍可直接复用于“归来唤醒 / 断联租约 / 常驻虚拟屏托管”。）

### 1.3 结构性债务与“简陋”根源
1. **100% 硬编码单机拓扑**：IP/网段（`10.0.0.1/2/3`、`192.168.100.169/.130`、`192.168.100.0/24`）、SSH 用户名 `clcik`、Parsec `MAC_PEER_ID`、显示器 ID `XMI27A1` / `VID_1A86&PID_8091` / `MAC_DISPLAY_UUID` 全部写死在源码常量中（`src/main.rs:17-89,597,699-700,840`；`src/bin/monitor_usb_arrival.rs:21,172,199`），无配置文件、无主机注册表、无局域网发现。
2. **进程派生式 SSH 控制面**：每 3 秒派生 `ssh.exe` + 3 个读写线程 + 50ms 轮询（`src/mac_lock.rs:437-522`），另有每 5 秒轮询 Mac 状态的 SSH（`src/main.rs:794-810`）。且主机密钥校验分裂：`mac_lock` 强制 `StrictHostKeyChecking=yes`（`src/mac_lock.rs:459`），而 `main::run_ssh` 关闭了校验（`StrictHostKeyChecking=no`，`src/main.rs:837`），`monitor_usb_arrival` 则完全未指定。
3. **提权改路由与日志文本抓取**：`usb4_route_watch.rs:226-343` 依赖管理员权限调 `route.exe`，通过抓取 `C:\ProgramData\Parsec\log_cl.txt` 文本决定是否强杀 `parsecd.exe`（`TerminateProcess`）。此外 `src/main.rs:237,243,742-761` 使用 32 位 `GetIfEntry` 字节计数器，在 20Gbps 雷电直连下每 ~1.6 秒溢出归零，导致速率显示失真（新项目必须改用 64 位 `GetIfEntry2`）。
4. **沉重的胶水事件桥与文件轮询 IPC**：为了在 `mac_lock.rs` 里规避 `unsafe` Win32 调用而启动 `powershell.exe` 现编译 C# WinForms（`src/mac_lock.rs:195-211`）；Mac 侧使用基于目录的 `requests/<uuid>` + `responses/<uuid>` + `pulse` 每 500ms 文件轮询（`mac/install.sh:138-206`），且强制目标 Mac 安装 Xcode CLT (`swiftc`)。
5. **不可扩展的 GDI 界面**：手绘 `RoundRect` + `DrawTextW`（`src/main.rs:1079-1565`），固定 `[8]` 热区数组、全局 `static mut` 状态、每次重绘创建 8 个 GDI 字体，无法承载配置表单、IME 输入、主机发现或串流视口。
6. **核心需求缺口**：完全没有 Arch Linux (`130`) 协作守护进程、没有内嵌视频串流、没有跨端剪贴板同步、没有通用策略引擎。

### 1.4 实机网络拓扑实测（2026-11-30，Mac mini M4 本机只读探测，v2 新增）
旧仓库把 `10.0.0.x` 当作“雷电专线”、把 `192.168.100.x` 当作“LAN”，并在 `usb4_route_watch.rs:297-299` 把 `.169 → 10.0.0.2`、`.130 → 10.0.0.3` 写进 Windows 静态路由。本机实测如下：

| 项 | 实测结果 |
|---|---|
| 机型 / 系统 | `Mac16,10` / macOS 27.2.1 (26B131) |
| `bridge0` 成员 | `en0`（内置千兆）、`en7`（USB 千兆网卡）、`en2`/`en3`/`en4`（雷电） |
| 地址 | `10.0.0.2/24` 与 `192.168.100.169/24` **同在 `bridge0` 上**；默认网关 `192.168.100.1` 也走 `bridge0` |
| Arch `10.0.0.3` | ARP 表项位于 `bridge0`，说明要经 Mac 的软件网桥转发 |
| MTU | 1500（网桥含千兆成员，无法开巨帧） |
| Wi‑Fi `en1` | 位于另一个 /21 共享网段，有独立的默认路由，ARP 表可见大量其他主机 |
| 电源 | `SleepDisabled 1`；`displaysleep` 被 `parsecd` 阻止 |
| 工具 | `m1ddc` 位于 `/opt/homebrew/bin`；未安装 Sunshine、`betterdisplaycli`；已安装 Parsec |

**架构含义**：
- “雷电”与“有线”是同一个二层域里的不同路径，端点类型必须按 Windows 本机的出口网卡判定；
- Windows↔Arch 的雷电路径依赖 Mac 在线（`via_host`），Mac 是这条路径的单点；
- 守护进程、Sunshine 与 mDNS 必须显式排除 Wi‑Fi 共享网段；
- 大文件吞吐受软件网桥与 MTU 1500 限制，具体以实测为准。

详见 research/04 §2.1 与 arch/02 §二。

---

## 二、Superlogical Rex 技术架构深度拆解

以下结论均核验自 `superlogical.com/rex/docs` 一手文档（`installation`、`linux/installation`、`linux/server-modes`、`linux/shared-server`、`linux/login-server`、`linux/remote-access`、`windows/installation`、`windows/running`、`automate/server-api`、`automate/cli`、`customize/config`、`reference/api`、`reference/cli`、`reference/events`、`reference/lua`、`reference/mac-settings`）。

### 2.1 C/S 分离与单二进制守护进程模型
- **状态完全下沉服务端**：Rex Server 守护进程持有全部持久化会话、窗口、块（block）、进程与配置；GUI 客户端（macOS/Windows/iOS）与 CLI 均为无状态瘦客户端，随时 attach / detach（`linux/server-modes`、`automate/cli`）。
- **单二进制兼任 Server 与 CLI**：同一个 `rex` / `rex.exe` 可执行文件同时提供 `rex server run|start|stop|install` 与客户端命令（`windows/installation`、`reference/cli`）。
- **多 OS 守护进程形态**：
  - **Linux**：支持 *Personal*（`systemd --user` + `loginctl enable-linger`，监听 `$XDG_RUNTIME_DIR/rex`，按需拉起闲置退出）、*Shared*（`rex.socket` systemd socket activation，以 `rex` 系统用户运行于 `/run/rex/server.sock`）、*Login*（root broker 读 `/etc/rex/accounts.jsonc` + PAM，按用户拉起独立服务端且支持 broker 热升级不停服）。并支持 `rex server install ssh://...` 一键远程安装。
  - **Windows**：以 `RexServer-<SID>` Windows 服务运行，主动降权为**受限非管理员 Token**，仅暴露所有者独占命名管道 `\\.\pipe\rex-<SID>`（`windows/running`）。
  - **macOS**：GUI App 协同本地服务端进程；值得注意的是 **`server.apple.privacy_status`** 与 **`server.apple.grant_file_access`** API 显式揭示了一个 macOS 硬规律——macOS 将服务端视为独立的 `responsible_path` 进程并单独审计其 TCC 隐私权限，因此必须提供运行期 TCC 自检接口。（*注：公开文档未披露 `Rex Server.app` 的具体 bundle 启动 API 是 `SMAppService` 还是 `launchd` plist，属于未公开实现细节。*）

### 2.2 控制面、事件流与数据面三分离
- **自描述版本化控制 RPC**：客户端通过 `server.version` 协商 `api_revision` 与 `api_min_revision`，支持 `help.all` / `rex api list --json` / JSON Schema 校验，并严格执行向前兼容（忽略未知字段与事件）。
- **实时结构化事件推送**：统一 `{type, payload}` 推送流（`rex events --json`），客户端无需轮询。
- **一次性票据隔离数据面（`data.connect`）**：当需要高吞吐流（如终端流或文件传输）时，客户端先在控制面申请**单次有效、绑定用户、短 TTL 的 Ticket**，随后另建 WebSocket 到 `/api/data` 发送 `HELLO` + Ticket + 子协议，保证大流量绝不阻塞控制命令与心跳（`reference/api`）。
- **模块化能力块**：服务端按块声明能力（如 `fs` 原子先写临时文件再 rename 的文件传输、`tunnel` 端口转发 `rex forward -L/-R`），可按需禁用（如 `--no-fs`）。

### 2.3 传输层、身份模型与配置机制
- **默认纯本地监听**：默认只绑本地 Unix Socket (`0600`/`0660`) 或 Windows Owner Named Pipe；特权级本地管理接口（`server.config_reload`、`server.tailscale.*`、`server.apple.*`）**远程调用一律返回 HTTP 403**。
- **远程传输途径与安全短板**：
  - 支持 `ssh://` 隧道（复用系统 `ssh` 与 `SSH_AUTH_SOCK`）、内置 `tsnet`（Tailscale 自动 HTTPS 证书）、`tailnet://:7297`，以及明文 `--extra-listen http://<ip>:7297 --allow-anonymous`。
  - **官方明确承认的认证短板**（`linux/remote-access`、`linux/login-server`）：*“Rex trusts a caller based only on how they connect today... A full authentication and authorization system is planned”*——即目前依赖传输层身份（UID/SID/Tailscale 节点），局域网直连缺少独立身份认证。
- **主机列表、mDNS 与配置热重载**：
  - `Host { id, label, host_id, endpoints: [...] }` 支持有序多端点列表与 `rex hosts check` 并发探活，通过 `host_id` 检测“IP 被 DHCP 分配给另一台机器”的漂移风险，并缓存上次应答成功的端点；提供 `rex home set` 实现跨端同步主机清单。
  - **无 mDNS/Bonjour 自动发现**：Rex 文档中不存在局域网 mDNS 发现。
  - 服务端配置采用 `init.lua`，支持 `rex config check` 与 `server.config_reload` 校验失败原子回滚，并用 `config.hash` + `instance_id` 做客户端状态同步。
- **客户端技术栈参考**：据第三方公开技术报道（*注：`superlogical.com/rex/docs` 官方文档未显式声明*），Rex 采用 Go 服务端/CLI + Zig `libghostty` 终端引擎 + Swift macOS 端 + **Odin Windows 端**。**（v2 复核）该说法只见于第三方站点（如 Terminal Trove），Rex Windows 客户端是否已正式可用各方说法也不一致，属于弱证据，不作为本项目选用 Odin 的依据。**

---

## 三、对 `workstation-hub` 的架构映射：直接吸收 vs 自研改造

| 维度 | 直接吸收 Rex 的模式 | 必须针对本项目自研 / 改造的部分 |
|---|---|---|
| **守护进程与打包** | 单二进制 Server+CLI (`daemon run/install/status`)；Linux `systemd --user` + `linger`；macOS `Aqua` 会话 + `privacy_status` TCC 权限自检接口；前后端严格状态分离 | macOS 服务端打包为 `.app`，在**构建机**上用 `rcodesign` 和项目自持的自签证书签名：签名要求绑定叶证书，重编后 TCC 授权不丢；目标机 SSH 会话里 keychain 是锁定的，无法 `codesign`。这替代了原来的 `swiftc` 现场编译。Windows 端借鉴 Rex“状态放在后台、GUI 是瘦客户端”的做法，拆为 `ws-agent` + `ws-ui` |
| **控制/数据通道** | 版本化自描述 RPC (`api_revision`) + 实时 `{type, payload}` 事件推送 + 票据隔离的数据流 (`data.connect` 思路) | 控制面不再派生 `ssh.exe` 子进程（SSH 只用于一次性引导）；改用持久 **QUIC (`quinn`) + mTLS**：控制连接承载 RPC、带序号可重放的事件与租约，另有热备连接，以及按需建立的独立数据连接（单独的拥塞控制，凭票据传输）；4K 视频走 Moonlight 的 UDP/RTP |
| **多主机与多信道** | `Host { id, label, host_id, endpoints[] }` 模型、`host_id` 指纹防串台、并发探活 | Rex 只按顺序试连并缓存上次成功的端点，**不会在雷电恢复后主动升档**。需要自研：按**本机出口网卡**给端点分类、`via_host` 依赖、优先级 + `K=3` 防抖、**双连接热备**升降档、会话重放与 RPC 幂等。全程无需管理员权限的 `route.exe` |
| **认证与局域网发现** | 敏感本地管理 RPC 的远程 403 边界 | **严禁使用 Rex 的 `--allow-anonymous`**。自研 **mTLS（自签 Ed25519）+ SPKI 锚定**：`host_id = SHA-256(SPKI)`，只从握手中推导。MVP 的信任只通过 SSH 引导交换；M3 再引入 mDNS/DNS-SD 发现与 CPace 配对码（由服务端本地打开配对窗口，限制尝试次数），不采用 6 位 SAS |
| **OS 感知与硬件控制** | 服务端能力块声明（`ddc` / `power` / `clipboard` / `stream_sunshine`）+ 配置原子校验回滚 | Rex 面向 PTY 终端复用，完全没有 OS 硬件能力。需自研 Win32 原生 S0ix/WTS/USB 感知、C/S 协同 DDC/CI 协议、Sunshine 免 PIN 托管、以及 Windows ↔ macOS 富剪贴板（Linux 剪贴板已移出范围） |
