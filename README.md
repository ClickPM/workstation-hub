# Workstation Hub — 通用跨端协同工作台

> **状态**：架构设计修订版 v2（2026-11-30，红队审计后），待 Phase 0′ 实机验证  
> **前身**：[workstation-dashboard](../workstation-dashboard)（单机硬编码原型）  
> **开源协议**：`GPL-3.0-or-later`

---

## 一、项目愿景

`workstation-hub` 要把早期为个人固定工位（Windows ROG 幻14 Air + Mac mini M4 + Arch Linux 130）硬编码的自动化脚本与 GDI 仪表盘，抽象成一个**通用、轻量、C/S 分离的桌面协同工作台**：

1. **C/S 分离**
   - Windows 主控端由两部分组成：Rust 后台进程 `ws-agent` 承载全部业务状态，Odin 界面进程 `ws-ui` 负责显示；
   - macOS 与 Linux 协作服务端运行 Rust 守护进程 `ws-daemon`；
   - 参考 Superlogical Rex“状态在后台、GUI 是瘦客户端”的模式。
2. **显示器模式与 DDC/CI**
   - 支持三种拓扑：显示器接主控端、接服务端、多输入共享；
   - 通过 C/S 协同安全切换输入源（VCP `0x60`）；
   - 当前视频源（`active_video_owner`）是推导出来的状态，出现脑裂时能自愈。
3. **灵活的 Host 管理与多信道优先级切换**
   - 添加主机：SSH 一键引导（附一份一次性现场清单）、手动多端点、同构 CLI `ws hosts`；mDNS 发现与 CPace 配对放到 M3；
   - 信道切换：端点按 Windows 本机出口网卡分类，优先级为雷电 > 有线 > Wi‑Fi，采用双连接热备与防抖升降档；
   - 不需要管理员权限，也不修改 OS 路由表。
4. **环境感知与服务端策略联动**
   - 主控端在 `ws-agent` 内捕获锁屏、S0ix 现代待机、合盖、热插拔与网络变化；
   - 由此驱动服务端执行非锁屏类策略：息屏/唤醒、DDC 切换、串流准备、自定义 Hook；
   - “熄屏不锁屏”需按主机显式开启。
5. **服务端与客户端集成串流**
   - 服务端托管上游官方 Sunshine 预发布版（跟进 GitHub Releases 最新 pre-release），用 `pairing_id` 自动配对，免去手抄 PIN；
   - Mac 端默认采集物理屏（串的是 Mac 的真实桌面和窗口）；显示器切到 Mac 时结束串流，切回主控端时经 `/resume` 重连；只有切走输入会掉 HPD 的显示器才启用虚拟屏；
   - MVP 用 `moonlight-qt` 作为独立窗口；
   - V1 用 `libwsstream` 实现零拷贝内嵌，单独立项。
6. **Windows ↔ macOS 富剪贴板**
   - 文字与图片自动同步；
   - 文件默认按需拉取；小文件自动落盘是按主机开启的可选项（单项 ≤ 8MB）；
   - 落地文件打来源标记，并做完整的路径净化；
   - Linux（Arch）不做剪贴板同步，需要时使用 GNOME RDP（`:3389`）会话自带的剪贴板。

---

## 二、核心架构决策（v2）

| 决策项 | 选型 | 关键取舍 |
|---|---|---|
| **Windows 主控端** | **方案 B′：`ws-agent.exe`（Rust）+ `ws-ui.exe`（Odin + D3D11 + Dear ImGui 1.92+）** | 两个进程之间只有 `ws-local`（命名管道 + CBOR），没有进程内 Rust↔Odin 的 C-ABI。好处：策略在 UI 关闭时照常运行；CLI 与 UI 共用同一个单写者；崩溃互相隔离；托盘态不会丢事件。ImGui 本身是 C++，所以 MVP 已需要 MSVC 工具链；接受 ImGui 没有内联 IME 预编辑这一局限。 |
| **协作服务端** | **Rust `ws-daemon`**（macOS 为 Aqua `.app`，在构建机用 `rcodesign` 自签；Linux 为 `systemd --user`） | 放弃 Zig：标准库没有 TLS 服务端，0.16 的 `std.Io` 刚完成重构。与 `ws-agent` 共享 `ws-proto` / `ws-core`。内存预算：空闲 ≤ 30MB，峰值 ≤ 80MB。 |
| **信任模型** | **mTLS（Ed25519）+ SPKI 锚定** | `host_id = SHA-256(SPKI)`，只从握手中推导。MVP 的信任只通过 SSH 引导交换；M3 引入 CPace（服务端本地开配对窗口，限制尝试次数）。不采用 6 位 SAS。 |
| **串流** | **上游官方 Sunshine 预发布版；MVP 用 `moonlight-qt` 独立窗口 → V1 用 C++ `libwsstream`** | Mac 的官方 `Sunshine.app` 是 Developer ID 签名且已公证，**禁止重签**。强制 `lan_encryption_mode=2`。切流只走 `/resume`，不调用 `apps/close`。Mac 的采集目标是常驻虚拟屏，与 DDC 切换解耦。 |
| **剪贴板范围** | **仅 Windows ↔ macOS** | GNOME 不提供 data-control，Linux 上的方案都依赖私有 API 或合成器内扩展，因此移出范围。不采用像素哈希；文件默认按需拉取。 |
| **分发协议** | **GPL-3.0-or-later** | 与 `moonlight-common-c` 和 Sunshine 兼容；CI 用 `cargo deny` 做许可证门禁；不捆绑任何专有组件。 |
| **离开时锁屏** | **已砍掉** | 消除 `loginwindow` 与 Sunshine 的冲突，也不再依赖私有 API `SACLockScreenImmediate`。 |

---

## 三、文档导航

### 调研与可行性（`docs/research/`）
| 文档 | 核心内容 |
|---|---|
| [01-baseline-and-rex-audit.md](docs/research/01-baseline-and-rex-audit.md) | 旧仓库代码审计、可复用资产、**实机网络拓扑实测**、Rex 架构拆解，以及“吸收 vs 改造”映射 |
| [02-tech-stack-evaluation.md](docs/research/02-tech-stack-evaluation.md) | Rust vs Zig；Odin UI 方案横评；双进程方案 B′ 的取舍；用与 Zig 相同的标准审视 Odin |
| [03-streaming-sunshine-moonlight.md](docs/research/03-streaming-sunshine-moonlight.md) | Sunshine 在 Mac/Arch 上的实况（以源码与签名实测为准）、显示拓扑耦合、配对 API、moonlight-qt 侧车事实、切流方案 |
| [04-core-subsystems-research.md](docs/research/04-core-subsystems-research.md) | DDC 脑裂自愈、多信道与拓扑、S0ix/24H2 感知、Arch 会话启动链、Win ↔ Mac 剪贴板传输/防回环/安全 |

### 架构与工程规范（`docs/architecture/`）
| 文档 | 核心内容 |
|---|---|
| [01-system-architecture.md](docs/architecture/01-system-architecture.md) | 总体拓扑、运行单元边界、Monorepo 布局、构建签名与许可证、运行期子系统、安全与信任边界 |
| [02-protocol-and-ffi-spec.md](docs/architecture/02-protocol-and-ffi-spec.md) | `ws-proto` 线协议（CBOR、会话重放、幂等）、信道管理（热备）、TOML 配置、`ws-local` 本地协议、V1 `libwsstream` C-ABI |
| [03-phase0-validation-and-roadmap.md](docs/architecture/03-phase0-validation-and-roadmap.md) | Phase 0′ 的 13 项实验、M1/M2/M3/V1/V2 路线图、工期估算、旧仓库退役清单 |
| [04-host-management-and-onboarding.md](docs/architecture/04-host-management-and-onboarding.md) | 加固后的 SSH 引导、现场一次性清单、手动端点、CLI、M3 发现与配对、Host Actor 热协调 |

### 审计记录（`docs/reviews/`）
| 文档 | 核心内容 |
|---|---|
| [2026-11-30-red-team-audit.md](docs/reviews/2026-11-30-red-team-audit.md) | 实测基线、P0/P1/P2 发现及其在各文档中的处置位置、事实核验纠错表、来源 |

### UI 参考与内置主题（`docs/ui-reference/`）
| 文档 / 配置 | 核心内容 |
|---|---|
| [docs/ui-reference/README.md](docs/ui-reference/README.md) | 8 张 Windows Rex 无损截图索引、布局拆解、浅色/深色色板，以及 Odin + Dear ImGui 映射规范 |
| [default-light.toml](docs/ui-reference/themes/default-light.toml) / [default-dark.toml](docs/ui-reference/themes/default-dark.toml) | 内置默认主题（Interface / Terminal 精确色值 + ANSI 16 色） |
| [themes.json](docs/ui-reference/themes/themes.json) | 机器可读的全量主题、`ui_defaults` 与 `ImGuiCol_*` 映射表 |

### 设计稿（`design/`，`ws-ui` 的功能边界）
| 文档 | 核心内容 |
|---|---|
| [design/README.md](design/README.md) | 画板索引：`ws-ui` 设计稿 v2.1 六张画板（主窗口浅 / 深、Ctrl+K 快速切换、添加主机 SSH 引导两态、设置 · 剪贴板）的源文件、PNG 基准与状态 |
| [design/DIVERGENCE.md](design/DIVERGENCE.md) | 实现与画板的偏离清单 |

### 开发流程（AI 自动化开发，移植自 [AcpAgentClient](https://github.com/ClickPM/AcpAgentClient)）
| 文档 | 核心内容 |
|---|---|
| [AGENTS.md](AGENTS.md) | **开发规范正本**：轮次与迭代、角色与执行器（开发者 / 审查者的 agent 与模型由所有者在开发阶段指定）、硬性规则 1–12 |
| [ROUNDS.md](ROUNDS.md) | Phase 0′ 与 M1–M3 的轮次拆解、画板区域 → 轮次、裁定门、进度表 |
| [docs/review-workflow.md](docs/review-workflow.md) | 独立审查的发起（`scripts/review.sh`）、取回与失败处置 |
| [rounds/](rounds/README.md) / [iterations/](iterations/README.md) | 任务卡模板、BACKLOG 台账、迭代流程 |

---

## 四、实施路线图总览

```text
Phase 0′ (2–3 周)        M1 (6–8 周)              M2 (4–6 周)            M3 (4–6 周)             V1 (10–16 周，单独立项)
13 项实机实验             控制面闭环                界面与剪贴板            发现、配对与文件         内嵌零拷贝串流
- 拓扑/吞吐/防火墙        - QUIC mTLS + SPKI       - ws-ui 完整界面        - mDNS + CPace          - libwsstream
- 采集目标 × DDC 切换     - 热备信道 + via_host    - Win↔Mac 文本/图片     - Win↔Mac 文件按需拉取  - 自持设备 + keyed mutex
- Sunshine 预发布版/配对/切流 - SSH 引导 + CLI       - 诊断页                - 策略编辑器            - HUD + 键鼠捕获
- macOS 剪贴板隐私        - C/S DDC + 3 条策略
- Arch 无头启动链         - moonlight-qt 独立窗口
```

不含内嵌串流的完整功能合计约 **16–23 周**（1 名开发者 + AI 辅助）；V1 视 Phase 0′ E6 的结论决定是否立项。

---

## 五、修订记录

| 版本 | 日期 | 说明 |
|---|---|---|
| v1 | 2026-11 | 调研与架构初稿（方案 B：Odin + Rust `staticlib`） |
| v2 | 2026-11-30 | 根据[红队审计](docs/reviews/2026-11-30-red-team-audit.md)修订：Windows 拆为双进程；信任模型改为 SSH 引导 + SPKI 锚定；信道改为按出口网卡分类 + `via_host` + 双连接热备；Sunshine 配对与切流按 v2026.914 源码重写；MVP 串流改为独立窗口；剪贴板改为“元数据公告 + 文件按需拉取”；Phase 0 扩为 2–3 周 15 项实验；工期重估 |
| v2.1 | 2026-11-30 | Phase 0′ 待定项收口（[审计记录 §四](docs/reviews/2026-11-30-red-team-audit.md)）：Mac 采集常驻虚拟屏；Sunshine 只用稳定版；Linux 剪贴板同步移出范围（删除 E10）；不采用像素哈希（删除 E14）；文件自动落盘默认关闭、单项 ≤ 8MB；macOS 剪贴板授权是否弹窗仍待 E7 实测。实验减为 13 项，M2 调为 4–6 周，总排期 16–23 周 |
| — | 2026-12-01 | D2 改裁（Phase 0′ E3 实测）：Sunshine 由「只用稳定版」改为**跟进官方预发布版**——稳定版 v2026.914（FFmpeg VideoToolbox 封装 + AVFoundation）在 M4 上 4K 约 30 FPS、主机处理延迟约 100 ms；预发布版 v2026.1128.53041（原生 VideoToolbox #6086 + ScreenCaptureKit #5511）4K60 下所有者评定跟手可接受（[E3](rounds/round-00/E3-sunshine-stable.md)） |
| — | 2026-12-01 | 所有者裁定删除「Sunshine 媒体端口由 pf / nftables 限定到允许的网卡」（规则 7、E15 ⑤）：身份认证放在 C/S 握手阶段，Sunshine 侧依靠自身配对证书与加密 |
| — | 2026-12-01 | D1 改裁（Phase 0′ E2 实测）：Mac 采集目标由「常驻虚拟屏」改为**默认采集物理屏**——XMI27A1 切输入时 HDMI HPD 不掉（E13 / E2），而串虚拟屏时 Mac 的窗口都留在物理屏、串流里看不到；所有者裁定显示器切到 Mac 时不需要维持串流（agent 结束 moonlight，切回时 `/resume`）；虚拟屏只用于切走输入会掉 HPD 的显示器。Mac DDC 由 `ws-daemon` 经 IOAVService 自实现，枚举时跳过没有 IORegistry 路径的显示器，不再回退 `m1ddc`（E2：有虚拟屏时 `m1ddc` 崩溃）（[E2](rounds/round-00/E2-virtual-display.md)） |
| — | 2026-11-30 | 归档 `ws-ui` 设计稿 v2.1（[`design/`](design/README.md)，六张画板 + PNG 基准）；按 AcpAgentClient 的 AI 自动化开发流程初始化开发规则与约束（[`AGENTS.md`](AGENTS.md)、[`ROUNDS.md`](ROUNDS.md)、`rounds/`、`iterations/`、独立审查），开发者 / 审查者的 agent 与模型留待开发阶段由所有者指定 |
