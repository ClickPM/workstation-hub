# 2026-11-30 红队架构审计记录与处置映射

> **审计对象**：`README.md` + `docs/research/01–04` + `docs/architecture/01–04`（审计前版本）  
> **审计方法**：逐份全文审阅；对照旧原型 `workstation-dashboard`；在目标 Mac mini M4 本机做只读实测；通过 GitHub API 核对 Sunshine `v2026.914.233613`（2026-09-15 最新稳定版）与 master、moonlight-qt `v6.2.0`、`Capati/odin-imgui` 源码；下载并校验官方 `Sunshine-macOS-arm64.dmg` 签名。  
> **审计结论**：审计前评分 4/10，不可直接开工。本文件记录全部发现及其在修订版文档中的处置位置。后续文档中的「审计 P0-x / S-x」等标注均指向本文件。

---

## 一、实机实测基线（Mac mini M4，2026-11-30）

| 项 | 实测值 | 影响 |
|---|---|---|
| 机型 / 系统 | `Mac16,10` / **macOS 27.2.1 (26B131)** | 文档原写 27.0.1，已全部更新 |
| `bridge0` 成员 | `en0`（内置千兆）、`en7`（USB 千兆网卡）、`en2`/`en3`/`en4`（雷电） | 雷电与有线 LAN **同一二层域** |
| `bridge0` 地址 | `192.168.100.169/24` + `10.0.0.2/24`（同一接口），默认网关 `192.168.100.1` 亦在 `bridge0` | “雷电信道 / LAN 信道”不能按远端 IP 推断 |
| Arch `10.0.0.3` | ARP 表项位于 Mac `bridge0` | Windows↔Arch“雷电直连”经 Mac 软件网桥转发，Mac 为单点 |
| MTU | `bridge0` = 1500（含千兆成员，无法开巨帧） | 大文件吞吐预期须下调 |
| Wi‑Fi `en1` | 位于另一个 /21 共享网段，拥有独立默认路由，ARP 可见大量邻居 | 守护进程/Sunshine/mDNS 不得监听该网段 |
| 电源 | `SleepDisabled 1`；`displaysleep` 被 `parsecd` 阻止 | 熄屏策略与 Parsec 回退共存时冲突 |
| 工具 | `/opt/homebrew/bin/m1ddc` 存在；`betterdisplaycli`、Sunshine 未安装 | — |
| `CGSession` | 已不存在 | 与原文档一致 |

---

## 二、发现清单与处置映射

### P0（阻塞项）

| ID | 发现 | 处置位置 |
|---|---|---|
| P0-1 | 网络拓扑模型与实机不符：雷电/有线同处 `bridge0`；Arch 雷电路径依赖 Mac；吞吐预期过高；监听面暴露到 Wi‑Fi 共享网段 | research/01 §1.4；research/04 §2；arch/02 §二、§三；arch/04 §1.1 第 6 步 |
| P0-2 | MVP 侧车前提不成立：`--display-mode borderless` 实为无边框全屏（`WM_FULLSCREEN_DESKTOP`）；moonlight-qt 用 SDL2；跨进程 owner（`GWLP_HWNDPARENT`）同样挂接输入队列 | research/03 §3.2；arch/01 §4.3 |
| P0-3 | Sunshine 配对/切流逻辑过时：`/api/pin` 需 `pairing_id`；源码无 “All sessions must be disconnected” 503；`apps/close` 后 `/resume` 必 503；SCK 仅在 master | research/03 §2.3、§4；arch/02 §1.3 |
| P0-4 | DDC 切换 × Mac 显示拓扑 × Sunshine 采集耦合未分析；“虚拟屏设为主屏”与“窗口零散乱”矛盾 | research/03 §2.1、§4；research/04 §1.3；arch/03 E2 |
| P0-5 | 配对/信任协议未定义：SAS 与 PIN 混用；`host_id` 自声明；无头服务端无法确认 SAS；rustls 校验器陷阱 | arch/01 §五；arch/02 §1.2；arch/04 §1.4 |
| P0-6 | Windows 进程/所有权模型缺陷：策略引擎归属不明、托盘态丢事件、CLI/GUI 双写、FFI 自相矛盾 | **决策变更**：Windows 拆为 `ws-agent.exe` + `ws-ui.exe`；arch/01 §一–§三；arch/02 §四 |
| P0-7 | Gate 0.2 要求重签官方 `Sunshine.app`：其已为 Developer ID（LizardByte LLC, `F8XQ7XCN2R`）+ 公证 + hardened runtime，重签有害 | research/03 §2.1；arch/03 Gate G3 |

### P1 — 安全（S）

| ID | 发现 | 处置位置 |
|---|---|---|
| S1 | SSH 引导：参数注入、`StrictHostKeyChecking=no`（旧仓库 `src/main.rs:837`）、远端拼串、`/tmp` 可预测路径、Windows agent 为命名管道而非 `SSH_AUTH_SOCK` | arch/04 §1.1 |
| S2 | Sunshine：`lan_encryption_mode` 默认 `NEVER`；GameStream 4 位 PIN 走明文 HTTP；`bind_address` 仅单地址 | research/03 §2.3；arch/02 §3.4 |
| S3 | Mac 监听面暴露到 Wi‑Fi 共享网段（7443、mDNS、Sunshine） | arch/01 §五；arch/02 §3.4 |
| S4 | 剪贴板：解码炸弹、zstd 炸弹、大小写/Unicode/尾点冲突、未加 MOTW/quarantine、缓存残留、云剪贴板、GNOME 扩展 D-Bus 暴露 | research/04 §4.4；arch/01 §五 |
| S5 | Windows 本地特权边界未定义 | arch/02 §4.1 |

### P1 — 并发与协议（C）

| ID | 发现 | 处置位置 |
|---|---|---|
| C1 | 事件序号“追平”未定义；RPC 无幂等；`custom_hook` 非幂等 | arch/02 §1.4 |
| C2 | 检测时延自相矛盾（<300ms vs 6s）；K=3 实际 3–4.5s | arch/02 §二 |
| C3 | 同连接拥塞窗口共享，大文件挤压心跳 | arch/02 §1.1（独立数据连接） |
| C4 | 编码未定；Postcard 不支持跳过未知字段 | arch/02 §1.1（定为 CBOR） |
| C5 | `hosts_changed` 热协调竞态 | arch/04 §三（Host Actor） |
| C6 | Windows：USB4 网卡“未识别网络”→公用配置文件、mDNS 入站被拦；术语 GSO→USO/URO | research/04 §2；arch/03 E12 |
| C7 | S0ix 进程冻结；`RegisterPowerSettingNotification` 注册即回调 | research/04 §3.2 |

### P1 — OS 运维（O）

| ID | 发现 | 处置位置 |
|---|---|---|
| O1 | macOS 一键引导非零人工：SSH 下 keychain 锁定致 `codesign` 失败、`launchctl bootstrap` 需 Aqua 会话、TCC 不可远程授予、剪贴板隐私（Paste from Other Apps）待验证 | arch/04 §1.1；arch/01 §3.2；arch/03 E7/E8 |
| O2 | Arch：linger 早于 GNOME 会话、GDM 自动登录、gsd/GDM 空闲挂起、Wayland DPMS、`setcap` 升级丢失、NVIDIA EDID | research/04 §3.4；arch/04 §1.1 |
| O3 | GNOME Shell 扩展：版本门控、合成器进程内阻塞、D-Bus 暴露；存在 Mutter RemoteDesktop D-Bus / portal Clipboard 替代 | **决策 D4：Linux 剪贴板同步移出范围**，E10 取消；research/04 §4.1 |
| O4 | Mac 电源现状与 Parsec 冲突；“熄屏不锁屏”的安全取舍未写明 | research/04 §3.1 |

### P1 — 客户端与串流（U）/ 剪贴板（B）

| ID | 发现 | 处置位置 |
|---|---|---|
| U1 | V1 共享 `ID3D11Device` 的锁与设备丢失协议缺失 | research/03 §3.3；arch/02 §4.3 |
| U2 | ImGui 绑定滞后（Capati 1.92.9b vs 上游 1.93.1）、`L-4/odin-imgui` 已 404、“MVP 零 C++”不成立、IME/DPI/空闲重绘 | research/02 §2；arch/01 §三 |
| U3 | CRT 统一、cbindgen→Odin 需二次转换、崩溃转储 | arch/01 §3.2（双进程后 Rust 不再链入 Odin） |
| U4 | `active_video_owner` 脑裂自愈 | research/04 §1.3；arch/02 §1.3 |
| U5 | 对 Odin 未使用与 Zig 相同的评判标准 | research/02 §三 |
| B1 | 先哈希后公告；RGBA 像素哈希开销大且跨系统不稳定；Tier 1 自动推送造成磁盘/网络抖动；RSS 预算失真 | research/04 §4.2–§4.3；arch/03 M2/M3 |

### P2 — 范围与工期

| ID | 发现 | 处置位置 |
|---|---|---|
| W1 | 按原范围 Phase 1 现实约 23–31 人周（原 2.5–3.5 周）；Phase 2 自相矛盾（libwsstream 单项 4–6 人周 vs Phase 2 全部 4–6 周） | arch/03 §二、§三 |
| W2 | 建议砍除/延后：Make-Before-Break、三页签弹窗、导入导出、Home 同步、TCP 转发、RGBA 哈希、Tier 1 默认开启、虚拟屏宽限期、HUD、自定义 VCP UI | arch/03 §二 |

---

## 三、事实核验纠错表

| # | 原文说法 | 核验结论 | 依据 |
|---|---|---|---|
| F1 | Mac 运行 macOS 27.0.1 | 实为 **27.2.1 (26B131)** | 本机 `sw_vers` |
| F2 | 上游 Sunshine 已支持 ScreenCaptureKit | 仅 **master**（#5511，2026-11-11 合入，“prefer SCK over AVFoundation where available”）；稳定版 v2026.914 无 `sc_capture.*` | GitHub API 对比 tag/master |
| F3 | 须用本机自签证书重签 `Sunshine.app` | 官方包为 Developer ID + 公证 + hardened runtime，**禁止重签**；自签仅用于自家 `WorkStationDaemon.app` | `codesign` / `spctl` 实测 |
| F4 | `/api/pin` 新版必填 `name` | 需 `{"pairing_id"(32 hex), "pin", "name"}`；`GET /api/pin` 列出待配对，`DELETE` 取消；有过期与 503 “Too many pending pairing sessions” | `confighttp.cpp`、`nvhttp.cpp` @ v2026.914 |
| F5 | `/resume` 遇 503 “All sessions must be disconnected” | 源码无此 503。现存 503：编码/采集初始化失败（“Is a display connected and turned on?”）、“No running app to resume”、待配对过多；应用运行中再 `/launch` 返回 400 | `nvhttp.cpp` |
| F6 | `apps/close` + `/launch` 可约 1.5s 恢复且窗口零散乱 | `apps/close` 后 `/resume` 必 503；`/launch` 触发 `configure_display` 与 prep-cmd | 同上 |
| F7 | moonlight-qt 基于 SDL3；`borderless` 为无边框窗口 | **SDL2**；`borderless` → `WM_FULLSCREEN_DESKTOP`（无边框全屏）；`pair <host> --pin` CLI 存在 | `app.pro`、`commandlineparser.cpp` @ v6.2.0 |
| F8 | `GWLP_HWNDPARENT` 可规避输入队列挂接 | 跨进程 owner/owned 与 parent/child 同样挂接输入队列 | Raymond Chen, *The Old New Thing* (2013-04-12) |
| F9 | MVP 阶段零 C++ | Dear ImGui 为 C++，绑定需 premake + MSVC 构建 | `Capati/odin-imgui` README |
| F10 | 绑定来源 `L-4/odin-imgui` | 该仓库 404；`Capati/odin-imgui` 绑定 **1.92.9b-docking**，上游最新 **1.93.1**（2026-11-26） | GitHub API |
| F11 | Windows USB4Net 关闭 UDP GSO | Windows 为 USO/URO，术语错误，行为待实测 | — |
| F12 | 雷电下 100MB 约 50–100ms | 需 8–16 Gbps 持续 QUIC 吞吐；MTU 1500 软件网桥 + 用户态 QUIC 现实约 0.3–1s，待实测 | `bridge0` 实测 |
| F13 | `10.0.0.x`=雷电、`192.168.100.x`=有线为独立信道 | 同一 `bridge0` 二层域；Arch 雷电路径经 Mac | `ifconfig` / ARP |
| F14 | GNOME 剪贴板只能靠 Shell 扩展 | `ext-data-control` 确未合入（mutter#524 仍开）；但存在 Mutter RemoteDesktop D-Bus 剪贴板（私有、无兼容承诺）与 portal Clipboard 两种可评估替代 | mutter D-Bus XML、xdg-desktop-portal 文档、Chromium `clipboard_gnome.cc` |
| F15 | （遗漏）macOS 剪贴板隐私 | 15.4 引入预览；`NSPasteboard.accessBehavior` 对通用剪贴板默认“询问”；26/27 是否默认强制**未证实** → 必测 | Apple 文档、mjtsai |
| F16 | （遗漏）Sunshine LAN 加密 | `lan_encryption_mode` 默认 `ENCRYPTION_MODE_NEVER` | `config.cpp` |
| F17 | Zig 0.15/0.16 状态 | 0.16.0 已于 2026-04 发布（`std.Io` 接口落地）；未见 std TLS Server，结论维持；同一标准须适用于 Odin | Zig 0.16.0 Release Notes |
| F18 | Rex Windows 客户端为 Odin | 仅第三方站点称 Windows 端为 Odin、服务端为 Go；Windows 客户端可用性说法冲突 → 弱证据，不作选型背书 | Terminal Trove 等 |
| F19 | 依赖 `betterdisplaycli` | BetterDisplay 为专有软件，不可随 GPL 包分发；改为 `CGVirtualDisplay` 自实现，BetterDisplay 仅作用户自装回退 | — |
| F20 | Win11 24H2 SSID 需位置授权 | 属实；补充：微软建议 `WlanConnectionProfileDetails.GetConnectedSsid` | Microsoft Learn |
| F21 | K=3 防抖约 1.5–2s | 按 1500ms 间隔实为 3–4.5s；修订后改为 1000ms × 3 | 内部一致性 |

**已核实属实**：Core Audio Process Tap 已进入稳定版（`av_audio.h` `setupSystemTap`）；macOS 输入由 `libvirtualhid` 承载；无 `Origin`/`Referer` 的请求不触发 CSRF 校验（仍需 Basic Auth）；`ping_timeout` 默认 10s；`origin_web_ui_allowed=pc` 有效；ImGui #5878 仍 open；`CGSession` 已移除；moonlight-common-c / moonlight-qt / Sunshine 均为 GPL-3.0；M4 无 AV1 硬编（与公开资料一致，未独立复核）。

---

## 四、Phase 0′ 待定项决策收口（2026-11-30，v2.1）

| ID | 待定项 | 决策 | 文档影响 |
|---|---|---|---|
| D1 | Mac 采集目标：常驻虚拟屏 vs 物理屏 | **常驻虚拟屏**（`CGVirtualDisplay`，开机创建、永不销毁、不设为主屏） | E2 从“选型”改为“验证实现与窗口归属” |
| D2 | Sunshine 稳定版 vs nightly | **稳定版**（当前 v2026.914，AVFoundation 采集），只跟随正式发布版升级；SCK 后端进入正式版后再评估 | E3 只验证稳定版 |
| D3 | macOS 27 是否会弹“从其他 App 粘贴”授权 | **未知**，保留 E7 实测及其退路（Mac→其他端改为显式触发） | 无变化 |
| D4 | Arch 的 GNOME 剪贴板后端 | **砍掉 Linux 剪贴板同步**；剪贴板只做 Windows ↔ macOS。Arch 上需要时使用 GNOME RDP（`:3389`）会话自带的剪贴板 | 删除 E10 与 `extras/gnome-clipboard-ext`；Linux 版 `ws-daemon` 不再依赖 Wayland 会话环境 |
| D5 | 像素级第 3 层防回环 | **不采用**（按推荐）；第 3 层只保留“最近写入”BLAKE3 环形表；“图片往返不回环”列为 M2 验收用例 | 删除 E14 |
| D6 | 小文件自动落盘阈值 | **默认关闭，可按主机开启，单项 ≤ 8MB，从不自动拉取文件夹**（按推荐） | E1 只用于确定码率档位与吞吐预期 |

> **D2 后续（2026-12-01）**：E3 实测稳定版在 M4 上 4K 仅约 30 FPS、光标滞后，所有者改裁为**跟进官方预发布版**（v2026.1128.53041 起），见 [E3](../../rounds/round-00/E3-sunshine-stable.md)。本表保留原裁定作为历史。
>
> **D1 后续（2026-12-01）**：E2 实测 XMI27A1 切输入时 HDMI HPD 不掉，而串虚拟屏时 Mac 窗口留在物理屏、串流里看不到；所有者裁定显示器切到 Mac 时不需要维持串流，D1 改为**默认采集物理屏、虚拟屏只用于切走输入会掉 HPD 的显示器**；Mac DDC 改为 `ws-daemon` 自实现 IOAVService（跳过没有 IORegistry 路径的显示器），不再回退 `m1ddc`，见 [E2](../../rounds/round-00/E2-virtual-display.md)。

Phase 0′ 实验由 15 项减为 13 项；M2 由 5–7 周调为 4–6 周；不含内嵌串流的总排期由 17–24 周调为 16–23 周。

---

## 五、参考来源

- Raymond Chen — [Is it legal to have a cross-process parent/child or owner/owned window relationship?](https://devblogs.microsoft.com/oldnewthing/20130412-00/?p=4683)
- Microsoft Learn — [Wi-Fi access location changes](https://learn.microsoft.com/en-us/windows/win32/nativewifi/wi-fi-access-location-changes)
- Apple — [NSPasteboard.AccessBehavior.default](https://developer.apple.com/documentation/appkit/nspasteboard/accessbehavior-swift.enum/default.md)
- mjtsai — [Pasteboard Privacy Preview in macOS 15.4](https://mjtsai.com/blog/2025/05/12/pasteboard-privacy-preview-in-macos-15-4)
- GNOME — [mutter#524 Support wlr-data-control](https://gitlab.gnome.org/GNOME/mutter/-/issues/524)
- Debian sources — [org.gnome.Mutter.RemoteDesktop.xml (mutter 49.4)](https://sources.debian.org/src/mutter/49.4-1/data/dbus-interfaces/org.gnome.Mutter.RemoteDesktop.xml)
- xdg-desktop-portal — [org.freedesktop.portal.Clipboard](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html)
- Chromium — [remoting/host/linux/clipboard_gnome.cc](https://chromium.googlesource.com/chromium/src.git/+/main/remoting/host/linux/clipboard_gnome.cc)
- Zig — [0.16.0 Release Notes](https://ziglang.org/download/0.16.0/release-notes.html)
- Terminal Trove — [Rex by Superlogical](https://terminaltrove.com/terminals/rex-terminal/)
- LizardByte — [Sunshine PR #5201](https://github.com/LizardByte/Sunshine/pull/5201)、[Discussion #777](https://github.com/orgs/LizardByte/discussions/777)
