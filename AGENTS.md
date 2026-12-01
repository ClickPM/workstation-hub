# AGENTS.md

本文件是**本仓库唯一的开发规范正本**：项目定位、仓库结构、开发模式（轮次与迭代）、硬性规则、本地开发。
对**在此仓库工作的所有 agent** 一律生效（Claude Code、Codex、Cursor 等，不绑定某一个）。
Claude Code 经同目录的 [`CLAUDE.md`](CLAUDE.md) 指针读到这里——那份只有几行、不存内容，**不要往它里面加东西**。

> **本文只留五块**：项目定位、仓库结构、开发模式、硬性规则、本地开发。
> 愿景与架构决策在 [`README.md`](README.md)，调研 / 架构 / 审计在 `docs/`，画板在 `design/`，轮次拆解在 [`ROUNDS.md`](ROUNDS.md)，日常迭代在 [`iterations/`](iterations/README.md)。
> 本机、工具链与协作习惯的实测坑在 [`docs/agent-notes/`](docs/agent-notes/README.md)，**动手前先扫一眼那份索引**。
> **书写约定：硬性规则编号只增不改、不重排**——「规则 N」是跨 agent 的稳定契约，代码注释、任务卡、审查记录都按它引用；删掉的规则留「已废弃」占位，不腾号。
>
> 本流程移植自 [ClickPM/AcpAgentClient](https://github.com/ClickPM/AcpAgentClient) 的 AI 自动化开发流程（2026-11-30）：
> 「轮次 / 迭代」两条流程、设计稿即功能边界、独立审查做缺陷门禁、规则编号稳定、BACKLOG / DIVERGENCE 台账原样沿用；
> 硬性规则按本项目的技术栈与安全模型重写；**开发者与审查者的 agent / 模型不在本文钉死**，由所有者在开发阶段指定（见「角色与执行器」）。

## 项目定位

**Workstation Hub**：通用、轻量、C/S 分离的跨端协同工作台。Windows 主控端 = Rust 后台进程 `ws-agent` + Odin 界面进程 `ws-ui`（D3D11 + Dear ImGui 1.92+），macOS / Linux 协作服务端 = Rust 守护进程 `ws-daemon`；
覆盖显示器 DDC/CI 协同切换、多信道热备、环境感知策略、Sunshine + moonlight-qt 串流、Windows ↔ macOS 富剪贴板。全仓 **GPL-3.0-or-later**。

- **当前阶段**：架构 v2.1 已定、`ws-ui` 设计稿 v2.1 已入库，**待 Phase 0′ 实机验证**（13 项实验），尚无产品代码。
- **功能边界**：界面功能以 [`design/`](design/README.md) 的画板为唯一边界（规则 3）；非界面能力以 [`docs/architecture/`](docs/architecture/) 与 [`ROUNDS.md`](ROUNDS.md) 的里程碑为边界。两者都没有的功能一律不做，想到的进 [`rounds/BACKLOG.md`](rounds/BACKLOG.md) 等所有者裁定。
- 架构正本：[`01-system-architecture`](docs/architecture/01-system-architecture.md)（运行单元边界、Monorepo 布局、安全边界）、[`02-protocol-and-ffi-spec`](docs/architecture/02-protocol-and-ffi-spec.md)（线协议 / 本地协议 / 配置 / C-ABI 契约）、[`03-phase0-validation-and-roadmap`](docs/architecture/03-phase0-validation-and-roadmap.md)（实验与里程碑）、[`04-host-management-and-onboarding`](docs/architecture/04-host-management-and-onboarding.md)（SSH 引导与主机管理）；审计记录 [`docs/reviews/`](docs/reviews/)。

**用户回复默认中文**；代码、命令、路径、技术术语保持英文。

## 仓库结构

```
workstation-hub/
├── AGENTS.md                      开发规范正本（本文；所有 agent 共读）
├── CLAUDE.md                      Claude Code 的指针（只指向本文，不存内容）
├── README.md                      愿景、核心架构决策、文档导航、修订记录
├── ROUNDS.md                      轮次总览与 roadmap：里程碑 → 轮次、画板 → 轮次、裁定门、进度表
├── Cargo.toml / Cargo.lock        Rust workspace 与锁定依赖图
├── rust-toolchain.toml            Rust 工具链、组件与目标平台（与 pins 一致）
├── deny.toml                      cargo-deny 许可证 / 依赖 / 来源门禁
├── .cargo/config.toml             Cargo 目标配置（Windows MSVC +crt-static）
├── .github/workflows/ci.yml       GitHub Actions：Linux 验证 + macOS / Windows 构建
├── pins/upstream.json             上游钉版本唯一事实来源（规则 5）
├── crates/
│   ├── ws-proto/                  线协议 / 本地协议 / 配置 Schema / 错误码
│   ├── ws-core/                   mTLS、SPKI 校验、信道管理与会话
│   ├── ws-daemon/                 macOS / Linux 协作服务端；`src/platform/` 是规则 6 允许 unsafe 的位置
│   ├── ws-agent/                  Windows 后台进程；`src/win32/` 是规则 6 允许 unsafe 的位置
│   └── ws-cli/                    命令行入口 `ws`
├── client-odin/
│   └── vendor/imgui/              Capati/odin-imgui，按 pins 拉取、目录 gitignored
├── docs/
│   ├── research/                  调研 01–04（旧仓库审计、技术栈、串流、核心子系统）
│   ├── architecture/              架构规范 01–04（契约正本，规则 4）
│   ├── reviews/                   审计记录（红队审计等）
│   ├── ui-reference/              Rex 截图（视觉参考，非功能边界）+ themes/（主题色板正本）
│   ├── review-workflow.md         独立审查的发起、取回、失败处置
│   └── agent-notes/               工程实践、协作习惯与踩坑索引（非规范；冲突以本文为准）
├── design/                        画板：README（索引，功能边界清单）/ DIVERGENCE（实现偏离清单）/ ws-ui-v2.1/（.dc.html + PNG + canvas.json + _runtime）
├── rounds/                        README / TEMPLATE / BACKLOG / BACKLOG-CLOSED + round-NN/（任务卡、实验记录、BLOCKED）
├── iterations/                    README（迭代流程正本 + 清单）/ TEMPLATE / iteration-NN.md
├── .review/                       review-prompt.md（审查任务书，入库）+ runs/（审查产物，gitignored）
└── scripts/                       render-design.sh（画板 → PNG）、review.sh（实例化任务书并发起审查）、validate.sh（本地门禁）、fetch-imgui.sh（按 pins 拉取 odin-imgui）
```

**规划中**（按 [`01-system-architecture`](docs/architecture/01-system-architecture.md) § 3.1，随轮次落地，落地时同步改上图）：
`client-odin/` 的 `ws-ui` 源码、`stream-engine/`（V1 `libwsstream`）、`extras/{macos-bundle,linux}/`。
已裁定的落地方式（所有者 2026-11-30，按推荐）：`client-odin/vendor/imgui/` 按 pins 拉取、目录 gitignored，premake 构建脚本自写入库；CI 用 GitHub Actions——Linux runner 跑 fmt / clippy / test / `cargo deny`，Windows / macOS runner 跑构建。

## 开发模式：轮次与迭代

**两条并列的流程**：
- **轮次**（`rounds/`）承接里程碑级工作——Phase 0′ 实验、新子系统 / 新运行单元、改契约（规则 4）、改钉版本（规则 5）、新页面或一次 ≥ 3 张新画板、结构性重构、新平台。
- **迭代**（`iterations/`）承接其余日常工作——BACKLOG 收尾、缺陷修复、交互优化、单画板功能。正本在 [`iterations/README.md`](iterations/README.md)；判据在那里 § 0，拿不准按轮次。
- 硬性规则、审查边界、复审收口标准两边一字不差。

### 角色与执行器（开发者 / 审查者的 agent 与模型由所有者在开发阶段指定）

| 角色 | 由谁担任 | 约束 |
|---|---|---|
| **所有者** | 仓库所有者本人 | 裁定门、功能边界、**所有方向的合并时机**、执行器与模型的指定 |
| **开发者**（主会话） | **所有者在每轮 / 每个迭代开工时指定** agent 与模型，可以中途换 | solo 开发；把「开发者 agent / 模型」写进任务卡；规则对任何 agent 一视同仁 |
| **审查者**（独立审查） | **所有者在发起审查前指定**执行器（CLI / 子代理）与模型 | ① **只读**（不改文件、不做 git 写操作、不跑构建）；② **模型必须独立于开发者主会话**（不同模型，不继承主会话模型）；③ 同一轮审查只用一个执行器，不混两份 findings |

- **未指定就停下问**：任务卡里「开发者」或「审查者」一栏为空时，agent **不自选、不默认任何执行器或模型**，先问所有者，把答复写进任务卡再继续。
- **执行器硬失败就停下喊人**：未安装 / 未登录 / 启动失败 / 限流 / 后台进程已死而产物仍空 → 把现象与证据写进任务卡「代码审查」段，**等所有者指示**；不自动回落到别的执行器或子代理。「等得久」「改动小」不是理由；连接中断这类瞬时故障先原样重试一次。
- 执行器一经所有者指定并实测可用，把「发起命令 + 实测坑」补进 [`docs/review-workflow.md`](docs/review-workflow.md) § 2，供以后复用；本文不跟着改。

### 流程

```
设计（有 UI 变动时先做）：修订简报 → Claude Design 出稿 → 拉回 .dc.html → scripts/render-design.sh 重渲 PNG → 更新 design/README.md
                                             ↓
开工：cp rounds/TEMPLATE.md rounds/round-NN/round-NN.md，按 ROUNDS.md 该轮拆解填任务卡（含「开发者 / 审查者」两栏，由所有者指定）
  → 裁定门：任务卡列出的裁定项按「问题 + 加粗推荐项 + 备选 + 一句理由」整批问所有者；无推荐项的不裁定不开工
  → 实现（遵守规则 1–12）
  → 验证：scripts/validate.sh（首个编码轮落地）+ 任务卡验收项全过；平台相关改动在目标机实测（规则 10）
  → 独立审查：scripts/review.sh --exec "<所有者指定的只读执行器命令>"（产物落 .review/runs/<时间戳>-<kind>.out.md）
  → findings 逐条处理（采纳整改 / 不采纳写明理由），回填任务卡「代码审查」段
  → 有采纳整改的 findings → 再发一轮复审，直到 0 条 high
  → commit + 更新 ROUNDS.md 进度表（合并 main 的时机由所有者定）
```

- **审查范围**：轮次流程**前两轮**用全量范围（`--scope branch` = `main...HEAD`）；**第 3 轮起只审上一轮整改 diff**（`--scope since --base <上一轮已审提交>`）。前两轮是覆盖面的来源，第 3 轮起是门禁、不是覆盖。迭代流程默认一轮 `<分支基线>..HEAD`，有整改再审整改 diff。
- **复审收口标准**：不得带 **high 级**（阻塞性问题，或任何会丢数据、漏凭据、泄资源、逻辑错误、让进程挂起 / 状态脑裂的问题）收口；继续「整改 → 复审」直到此类 findings 清零才允许合并 `main`。低危改进项写明理由记 `rounds/BACKLOG.md` 后放行。禁止以「spike 会被替换」「概率低」为由跳过整改。
- **审查边界**：**严禁以审查代替设计**，审查是缺陷门禁，不负责长出方案；findings 指向设计缺陷时停下，回任务卡 / 所有者层面重定方案。**非严重阻塞性 findings 严禁新增机制类修复**（新队列 / 新协议 / 新抽象 / 新配置 / 新导出面），只允许最小改动（改判断、改文案、删代码）或记 BACKLOG。
- **免审只认所有者逐项指定**（通常是纯文档、设计稿入库），提交说明写明「未审查（所有者指定）」。合并只动了文档 / 注释时不发复审。
- **阻塞**：同一验收项针对性整改后连续 2 次仍不过 → 写 `rounds/round-NN/BLOCKED.md` 停下呼人，禁止放宽验收。
- **分支**：每轮在 `round-NN`（或 worktree 分支）开发，审查通过后由所有者决定合并 `main` 的时机——**包括把 `main` 合进轮次分支**；纯文档与微修可直接 `main`。
- **台账**：跨轮次发现的问题写 `rounds/BACKLOG.md`，不当场顺手改；出在上游（Sunshine、moonlight-qt、Dear ImGui、OS）的问题不是本项目的问题，不进 BACKLOG（实现因此偏离画板的记 `design/DIVERGENCE.md`）。

## 硬性规则

1. **许可证与依赖门禁。**（下列清单与规则 6 的 `unsafe` 范围已由所有者 2026-11-30 确认） 全仓 `GPL-3.0-or-later`；所有直接依赖的许可证必须与之兼容，CI 跑 `cargo deny check licenses`（含 rustls 加密后端的许可证），首个编码轮落地。**不捆绑任何专有组件**（BetterDisplay、Parsec 只作用户自装回退）。
   架构文档已点名的依赖视为已裁定：Rust 侧 `tokio`、`quinn`、`rustls`、`minicbor`、`serde` + `toml`（配置）、`windows`（Win32 绑定）、`zbus`、`mdns-sd`（M3）、`libddcutil` 绑定、`blake3`；Odin 侧 `core:sys/windows` 与钉版本的 `Capati/odin-imgui`（Dear ImGui 1.92.9b-docking）；V1 C++ 侧 `moonlight-common-c`、FFmpeg（`--enable-gpl --enable-version3` 或 LGPL 配置）、Opus。
   清单之外新增直接依赖，任务卡必须写明理由与许可证；`ws-ui` 不引 Dear ImGui 之外的第三方 UI 组件库。传递依赖不算引入，但同样受 deny 门禁约束。
2. **运行单元职责边界不可越界。** [`01-system-architecture`](docs/architecture/01-system-architecture.md) § 二的表是契约：
   `ws-ui` 不持有业务状态（主机表、信道、策略、剪贴板）、不直接访问网络 / 配置文件 / 硬件 API、不与外部进程窗口建立 owner / parent 关系；
   `ws-agent` 不创建可见 UI（只有一个接收系统广播的隐藏顶层窗口，非 `HWND_MESSAGE`）、不以管理员运行、不经远端 QUIC 接受特权操作；
   `ws-daemon` 不实现自动锁屏、不监听 `0.0.0.0`、不在切流路径调用 `/api/apps/close`；
   `libwsstream`（V1）不管理窗口、不自行做信道探测、不与 UI 共用 immediate context。Rust 与 Odin 之间只有进程间协议（`ws-local`），**没有 C-ABI**。
3. **设计稿是 `ws-ui` 的功能边界；样式只来自主题模块。** 画板（`design/` 里入库的 PNG 与索引）没有的界面功能不做；扩边界的唯一顺序是「先改设计稿（更新 `.dc.html`、PNG 与索引），再进轮次 / 迭代」。
   `ws-ui` 的颜色 / 尺寸 / 字号 / 间距只来自唯一的主题模块（取值正本 `docs/ui-reference/themes/` + 画板主题对象，见 `design/README.md`「样式取值」），页面代码里不写样式字面量；接线只换数据源，不改布局与 token。
   **实现与画板不一致时记 [`design/DIVERGENCE.md`](design/DIVERGENCE.md)**（实现先行须有所有者当场裁定 / 画板画错 / 实现有意少做或做不到），不要求回补设计稿；这一条不放开扩边界。
4. **契约先改文档，再改代码。** `ws-proto` 线协议、`ws-local` 本地协议、`hosts.toml` / `policies.toml` 等配置 Schema、错误码、V1 `libwsstream` C-ABI 的正本是 [`02-protocol-and-ffi-spec`](docs/architecture/02-protocol-and-ffi-spec.md)；改契约先改该文档（同一提交或前序提交），并按轮次流程走。
   协议里**不信任任何自声明身份字段**：`host_id = SHA-256(SPKI)` 只从 TLS 握手中已认证的对端证书推导。
5. **钉版本。** `pins/upstream.json`（首个编码轮建立）是上游版本的唯一事实来源：Rust 工具链（另由 `rust-toolchain.toml` 落实）、Odin 编译器、`odin-imgui` / Dear ImGui、Sunshine、moonlight-qt、V1 的 `moonlight-common-c` / FFmpeg。改版本先改 pins，再改 `docs/research/` 对应段，再拉取。
   Sunshine **跟进官方 GitHub Releases 的最新预发布版**（所有者 2026-12-01 改裁，取代原「只用官方稳定版」；更新的正式版同样接受；**不用 CI artifact、nightly 构建或第三方构建**），官方 `Sunshine.app` **一律不重签**（安装时 `spctl -a -vv` 校验 Notarized Developer ID，Team ID `F8XQ7XCN2R`）。不在拉取下来的上游源码里改代码。
6. **`unsafe` 只在平台层。** `ws-proto` / `ws-core` / `ws-cli` 的 crate 根写 `#![forbid(unsafe_code)]`；`unsafe` 只允许出现在 `crates/ws-agent/src/win32/` 与 `crates/ws-daemon/src/platform/`，每处带 `// SAFETY:` 注释写明依赖的不变量。扩到别的模块须所有者裁定，不自行放行。
7. **安全与特权边界。** 全部进程以当前用户运行，**不需要管理员、不修改 OS 路由表**；一次性管理员步骤只能出现在「现场清单」里由用户在本机完成。
   特权操作（配对窗口、信任库写入、配置覆盖写）**只走本地 IPC**：Windows 命名管道（当前用户 SID 的 DACL + `PIPE_REJECT_REMOTE_CLIENTS` + 服务端 `FILE_FLAG_FIRST_PIPE_INSTANCE`），Unix 为 `0600` 的 UDS；远端 QUIC 一律拒绝。
   rustls 自定义校验器必须调用 `verify_tls13_signature` 并比对锚定 SPKI，严禁直接返回 `HandshakeSignatureValid::assertion()`，且必须带负向测试（换密钥 / SPKI 不同 / 过期）。
   SSH 引导按 [`04-host-management-and-onboarding`](docs/architecture/04-host-management-and-onboarding.md) § 1.1 加固：拒绝以 `-` 开头的目标、`ssh` 目标前加 `--`、禁止 `StrictHostKeyChecking=no / accept-new`、远端不拼接 shell 字符串、先校验 sha256 再原子替换。
   Sunshine 强制 `lan_encryption_mode = 2` / `wan_encryption_mode = 2`、`origin_web_ui_allowed = pc`；媒体端口不另做网卡限定（所有者 2026-12-01 裁定删除原「pf / nftables 限定到允许的接口」）。**不实施任何远程自动锁屏。**
8. **密钥与隐私不入库、不入日志。** Ed25519 私钥、签名用 P12、Sunshine 管理凭据、配对 PIN、`pairing_id`、SSH 输出中的敏感行、剪贴板内容，一律不进仓库、不进日志与诊断导出（日志只记长度 / 类型 / 哈希前缀）。凭据存储：Windows 用 DPAPI（用户范围），mac / linux 为 `0600` 文件。标记为敏感的剪贴板条目一律不同步。`.env*`、`*.pem`、`*.key`、`*.p12` 已在 `.gitignore`。
9. **不动用户数据；写入要原子、可回滚。** `hosts.toml` 等本项目状态文件只有一个写者（Windows 侧是 `ws-agent`），一律「临时文件 + rename」；对第三方 / 系统配置的写入**只限架构文档列明的项**（Sunshine 强制配置项、pf anchor、nftables 片段、LaunchAgent plist、`systemd --user` 单元、HKCU `Run`），并能卸载回滚。
   剪贴板落地文件做完整路径与文件名净化并打来源标记（Windows `Zone.Identifier` ZoneId=3、macOS `com.apple.quarantine`），缓存目录 `0700`、锁屏时清空。禁止对用户文件做任何破坏性操作。
10. **平台改动在目标机实测。** 涉及 Win32 / macOS / Linux 平台 API、DDC、Sunshine / moonlight-qt 编排、SSH 引导、防火墙 / pf / nftables 的改动，必须在**该平台的实际机器**上实测，并把命令与输出记进任务卡；不得在别的平台上「推断通过」。
    实测拓扑：Windows 主控 = ROG 幻14 Air（`CKROG14AIR`）；macOS 服务端 = Mac mini M4（即本仓库所在的开发机，见 `docs/agent-notes/machines.md`）；Linux 服务端 = Arch Linux 130。
11. **Phase 0′ 门禁先于产品代码。** 依赖某项 Phase 0′ 实验（[`03`](docs/architecture/03-phase0-validation-and-roadmap.md) § 一的 E1–E15）的功能，在该实验结论（通过，或启用退路）记入 `rounds/round-00/` 之前**不写产品代码**；实验用的 spike 代码只放 `rounds/round-00/` 下，不进 `crates/` / `client-odin/`。实验结论推翻架构文档时，先改文档再继续。
12. **资源预算是验收项。** `ws-agent` / `ws-daemon` 空闲 RSS ≤ 30 MB（macOS 上的 `ws-daemon` 为 ≤ 80 MB：AppKit `NSApplication` 运行循环本身约占 60 MB，所有者 2026-12-01 裁定）、传输峰值 ≤ 80 MB；通道一律有界；空闲时零高频轮询（唯一例外是 macOS 剪贴板 `changeCount` 200 ms 轮询，闲置 / 熄屏退避到 500 ms）；`ws-ui` 隐藏到托盘时停止渲染。新增后台任务、轮询、缓冲时在任务卡写明对预算的影响，里程碑验收实测。

## 本地开发

> 本机与工具链的实测坑在 [`docs/agent-notes/`](docs/agent-notes/README.md)；下面只留每次都要用的入口。

- **当前可用的命令**：
  - `scripts/render-design.sh [设计稿目录]`：`.dc.html` → 同名 PNG（headless Edge / Chrome；改画板源后必跑）。
  - `scripts/review.sh [--scope branch|since|worktree] [--base <ref>] [--kind review|adversarial] [--note "<要点>"] [--exec "<执行器命令>"] [--wait]`：实例化审查任务书并发起审查，详见 [`docs/review-workflow.md`](docs/review-workflow.md)。
  - `scripts/validate.sh [--quick]`：本地门禁。完整模式依次跑 ① `cargo fmt --all -- --check` ② `cargo clippy --workspace --all-targets --locked -- -D warnings` ③ `cargo test --workspace --locked` ④ `cargo deny check` ⑤ 规则 6 `unsafe` 位置门 ⑥ `forbid(unsafe_code)` 门 ⑦ 画板索引一致性；`--quick` 只跑 ①⑤⑥⑦。
  - `scripts/fetch-imgui.sh`：按 `pins/upstream.json` 把 `Capati/odin-imgui` 拉到 `client-odin/vendor/imgui/` 并校验提交号。
- **前置**（按平台）：Rust 按 `rust-toolchain.toml`（rustup 自动安装；三平台）；cargo-deny 用 `cargo install --locked cargo-deny@0.22.2` 安装；Windows 另需 Odin、MSVC C++ 工具链（Dear ImGui 是 C++，MVP 就需要）、premake；macOS 构建 `aarch64-apple-darwin` 需在 Mac 本机，签名用 `rcodesign`（**不在目标机 SSH 会话里调用 `codesign`**，login keychain 锁定会报 `errSecInternalComponent`）；Linux 可用 `cargo-zigbuild` 交叉编译。
- **Windows 构建**：`ws-agent.exe` / `ws.exe` 用 `x86_64-pc-windows-msvc`；`+crt-static` 已在 `.cargo/config.toml`，`panic = "abort"` 已在 workspace `[profile.release]`；`ws-ui.exe` 的 ImGui 统一 `/MT`；发布版本归档 PDB（`/DEBUG:FULL`）。
- **CI**：push 到 `main` / `round-*` 与 PR 触发；Linux 跑 `scripts/validate.sh`，macOS / Windows 跑 `cargo build --workspace`。
