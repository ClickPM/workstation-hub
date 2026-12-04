# ROUNDS — 轮次总览与 roadmap

> 本文只管三件事：**哪一轮做什么（里程碑片段 / 画板区域 / 前置实验）、验收什么、开工前要所有者裁定什么**。
> 流程、角色与硬性规则在 [`AGENTS.md`](AGENTS.md)，任务卡模板在 [`rounds/TEMPLATE.md`](rounds/TEMPLATE.md)，每轮开工 `cp rounds/TEMPLATE.md rounds/round-NN/round-NN.md` 后按本文对应节填。
> 里程碑与工期的正本是 [`docs/architecture/03-phase0-validation-and-roadmap.md`](docs/architecture/03-phase0-validation-and-roadmap.md)；本文把它切成轮次，**两边冲突时以 03 为准并回改本文**。
> 轮次编号只增不改。§ 1 的 R1–R6 切分已于 2026-11-30 由所有者裁定（§ 3 第 2 项，按推荐）。

## 0. 拆解原则

1. **Phase 0′ 先行**（规则 11）：R0 的 13 项实验每项都要有结论（通过 / 启用退路）记入 `rounds/round-00/`，依赖它的轮次才开工。
2. **先核心后壳**：协议与核心（R1）→ 服务端（R2）→ 主控 agent 与 CLI（R3）→ 界面（R4 起）。核心各轮用 CLI（`ws` / `ws.exe`）与集成测试验收，不等界面。
3. **画板是界面边界，按区域归属轮次**（§ 2）：一张画板可以分几轮实现，但每个区域只归一轮；画板没有的界面（诊断页、局域网发现页、策略编辑器……）**先出修订简报补画板**再进轮次（规则 3）。
4. **界面轮分两段**：先用固定样例数据把画板区域画出来（画板阶段），再接 `ws-local` 快照与增量（接线阶段）；接线阶段只换数据源，判据是 `git diff <画板阶段收口提交>..HEAD -- client-odin/ui` 只动数据绑定。
5. **平台实测按机器分配**（规则 10）：Windows 项在 ROG 主控、mac 项在 Mac mini、linux 项在 Arch 130 上实测，任务卡记命令与输出。
6. **裁定门**：每轮「裁定」项在开工前要所有者拍板；有推荐项的可按推荐项开工并标「待确认」，无推荐项的不裁定不开工。裁定结果写回对应文档，本文只标「已裁定」。

## 1. 轮次拆解

| 轮次 | 里程碑 | 内容 | 前置实验 | 验收要点 |
|---|---|---|---|---|
| **R0** | Phase 0′ | 13 项编号实验（E1–E15，E10 / E14 已删：G1 E11；G2 E1 / E12；G3 E3 / E2 / E4 / E5 / E7 / E8；G4 E9；G5 E6 / E13 / E15）+ G1 的 G1-UI / G1-SNS 两项检查，每项一份 `rounds/round-00/E<N>-<短名>.md`；spike 放 `rounds/round-00/spikes/` | — | 每项有结论；被推翻的架构结论已回改 `docs/` |
| **R1** | M1-① | 工程骨架：Cargo workspace、`rust-toolchain.toml`、`pins/upstream.json`、`deny.toml`、`scripts/validate.sh`、CI（GitHub Actions，§ 3 第 6 项）、`client-odin/vendor/imgui` 按 pins 拉取并 gitignored（§ 3 第 5 项）；`ws-proto`（CBOR 帧、RPC / 事件目录、版本协商）+ `ws-core`（quinn mTLS、SPKI 校验器与负向测试、会话重放与幂等、双连接热备信道管理） | E1、E12、E15 | validate 全绿；校验器负向测试；故障注入下 `via_host` 降档 ≤ 3s（E1 通过标准） |
| **R2** | M1-② | `ws-daemon`（mac / linux）：显式地址监听、DDC、显示电源、`privacy_status`、Sunshine 托管（官方预发布版、强制配置、`pairing_id` 配对）、采集目标（mac：默认物理屏，虚拟屏按需，D1 改裁）、IOAVService DDC（mac） | E2、E3、E5、E9、E13 | Mac mini / Arch 130 实测；空闲 RSS ≤ 30 MB |
| **R3** | M1-③ | `ws-agent` + `ws.exe`：Win32 感知、策略引擎（3 条核心规则）、本地 DDC、Host 注册表（唯一写者、原子落盘、Actor 差量协调）、`ws hosts list/check/put/remove/bootstrap`、加固版 SSH 引导、`ws-local` 命名管道服务 | G1-SNS、E8、E13、E15 | ROG 实测；拔插雷电线 20 次状态一致、无泄漏 |
| **R4** | M1-④⑤ | `ws-ui` 最小版：窗口 / 托盘 / DPI / 主题模块（浅 + 深）、主机树、信道 / 显示器 / 串流卡、状态栏；串流编排（一次性自动配对、moonlight-qt 独立窗口、切信道走 `/resume`） | E11、G1-UI、E4、E5、E6 | 画板 01 / 02 对应区域对照；E4 指标达标；**M1 验收**（旧组件下线，见 03 § 四） |
| **R5** | M2 | `ws-ui` 完整界面：SSH 引导向导与端点编辑、快速切换浮层、设置 · 剪贴板、环境策略卡、事件流；Win ↔ Mac 文本 / 图片剪贴板（三层防回环、尺寸上限、敏感过滤） | E7 | 画板 01–06 对应区域对照；图片 Win ↔ Mac 往返不回环；**M2 验收** |
| **R6** | M3 | mDNS 发现 + CPace 配对、Win ↔ Mac 文件按需拉取与可选自动落盘、策略编辑器 | E12（mDNS 部分） | 画板 07 / 08 已入库（局域网发现与 CPace 配对、策略编辑器）；**M3 验收** |
| V1 | V1 | `libwsstream` 内嵌零拷贝串流，**单独立项**（立项条件见 03 § 二 V1） | E6 结论 | — |

## 2. 画板区域 → 轮次

画板清单与计数以 [`design/README.md`](design/README.md) 为准；看画板前先看 [`design/DIVERGENCE.md`](design/DIVERGENCE.md)。

| 画板 | 区域 | 轮次 |
|---|---|---|
| 01 / 02 主窗口 | 标题栏、主机树、底部状态栏、主题模块（浅 / 深） | R4 |
| 01 / 02 | 信道卡（Active / Standby 拓扑、编辑端点入口）、显示器卡（当前视频源、输入源单选即 DDC 切换、「我手动切过输入」）、串流卡（含预览上的开始串流、窗口 / 无边框全屏）、「测试全部端点」 | R4 |
| 01 / 02 | 环境策略卡、事件卡、剪贴板卡的文本 / 图片部分 | R5 |
| 01 / 02 | 剪贴板卡「文件」同步类型开关（小文件自动落盘 ≤ 8 MB）、文件条目拉取按钮 | R6 |
| 03 快速切换浮层 | 主机分组动作（DDC 切换、串流、现场清单）、`ssh://` 直接添加主机 | R5 |
| 03 | 「拉取 <最近的剪贴板文件>」 | R6 |
| 04 / 05 添加主机 | SSH 引导八步向导（含主机密钥人工核对）、CLI 实时输出、端点表（排序 / 出口网卡 / `via_host`）、现场一次性清单 | R5 |
| 04 / 05 | 「局域网发现」页签入口（页面见画板 07） | R6 |
| 06 设置 · 剪贴板 | 本机 ⇄ 主机总开关 / 文本 / 图片 / 敏感条目、主机列表 | R5 |
| 06 | 文件（传输方式下拉含 ≤ 8 MB 自动落盘、来源标记） | R6 |
| 07 添加主机 · 局域网发现与 CPace 配对 | mDNS 发现列表（SPKI 前缀 / 新地址合并）、CPace 8 位 base32 配对与 3 次尝试限流 | R6 |
| 08 设置 · 环境策略编辑器 | 规则列表、触发器/条件与动作编辑器、`display_sleep` 安全警示与 `at_most_once` 约束 | R6 |
| 09 添加主机 · 添加端点（展开态） | 05 的端点表内联新增行（地址、出口、经由、绑定、探测、添加 / 取消） | R5 |

## 3. 裁定门（2026-11-30 所有者裁定：全部按推荐）

| # | 问题 | 推荐 | 备选 | 理由 | 状态 |
|---|---|---|---|---|---|
| 1 | 各轮开发者 / 审查者的 agent 与模型 | —（**无推荐项**：按所有者要求，开发阶段由所有者逐轮指定） | — | 初始化时明确不钉死 | 每轮开工前指定 |
| 2 | § 1 的 R1–R6 切分 | **按本切分** | 按 03 原样只切 M1 / M2 / M3 三大轮 | M1 6–8 周单轮太大，审查一轮覆盖不住 | 已裁定（2026-11-30，按推荐） |
| 3 | 规则 6 `unsafe` 只在 `ws-agent/src/win32/` 与 `ws-daemon/src/platform/` | **按 AGENTS.md 规则 6 现文** | 全仓禁 `unsafe`、平台调用全走安全封装 crate | `windows` crate 与 IOKit / CoreGraphics 调用离不开 `unsafe`，收进平台层可审 | 已裁定（2026-11-30，按推荐） |
| 4 | 规则 1 已裁定依赖清单 | **按 AGENTS.md 规则 1 现文（取自架构文档已点名的库）** | 逐个依赖再裁定 | 架构文档已论证过 | 已裁定（2026-11-30，按推荐） |
| 5 | `client-odin/vendor/imgui` 的来源（R1） | **按 pins 拉取、目录 gitignored，构建脚本自写入库** | 源码直接入库 | 与规则 5「不在上游源码里改代码」一致，仓库不背上游体积 | 已裁定（2026-11-30，按推荐） |
| 6 | CI 平台（R1） | **GitHub Actions：Linux 跑 fmt / clippy / test / deny，Windows / macOS 跑构建** | 只在本机跑 validate | 许可证门禁需要每次 PR 都跑 | 已裁定（2026-11-30，按推荐） |

## 4. 进度表

| 轮次 | 状态 | 分支 → 合并提交 | 开发者 / 审查者 | 审查结论 | 任务卡 |
|---|---|---|---|---|---|
| R0 | 已完成（2026-12-01，已合并 main） | `round-00` → 快进合并（2026-12-01，所有者指示） | Devin / Fusion；免审（所有者指定） | 未审查（所有者指定） | [round-00](rounds/round-00/round-00.md) |
| R1 | 已完成（2026-12-01，合并 main） | `round-01` → `cc0b18c`（PR [#1](https://github.com/ClickPM/workstation-hub/pull/1) `--merge`，2026-12-01） | Devin Fusion / Codex `gpt-6.2-sol`（总监督 Claude Opus 5.5） | Codex 6 轮收口：findings 24 → 19 → 9 → 3 → 2 → 2，最新一轮 0 high；PR 自动审查 1 条 high 已整改并复审；不采纳 / 越界 5 条均附理由，余项记 BACKLOG | [round-01](rounds/round-01/round-01.md) |
| R2 | 已完成（2026-12-02，合并 main） | `round-02` → `5061cb5`（PR [#2](https://github.com/ClickPM/workstation-hub/pull/2) `--merge`，2026-12-02）；补充 `round-02-readback` → `408567c`（PR [#3](https://github.com/ClickPM/workstation-hub/pull/3) `--merge`，2026-12-02，Mac HDMI `vcp_readback` 改 `active_only`） | Devin Fusion → 第八批起改用 Antigravity `gemini-4-neon`（Devin 额度用完）/ Codex `gpt-6.2-sol`（总监督 Claude Opus 5.5） | Codex 8 轮：findings 24 → 16 → 11 → 7 → 2 → 0 → 6 → 3；PR 自动审查 6 条，采纳的 4 条已整改并复审；第 8 轮的 3 条按防循环规则记入 BACKLOG；不采纳或越界的条目均附理由；验收 5 已于 R2 现场批次 #1 完成（PR #3），仅余验收 6 虚拟屏目视确认（可选）并入 R3 现场批次 | [round-02](rounds/round-02/round-02.md) |
| R3 | 已完成（2026-12-02，合并 main） | `round-03` → PR [#4](https://github.com/ClickPM/workstation-hub/pull/4)（`--merge`，2026-12-02；基线 `408567c`） | Antigravity `Gemini 4 Neon (XHigh)` 隔离开发子 agent / 隔离只读审查子 agent（`gemini-4-hydrogen-tiered-xhigh`，主控 `Gemini 4 Neon (XHigh)`；所有者 2026-12-02 指定） | 5 轮独立只读审查收口：findings 7 → 5 → 5 → 1 → 0，最新一轮 0 high；3 条非阻断机制项记 BACKLOG；验收 3/4/5/7/10 实人场景与 R2 虚拟屏目视确认并入现场批次 | [round-03](rounds/round-03/round-03.md) |
| R4 | 已完成开发、无人联调与审查收口（2026-12-03，待现场验收与合并确认） | `round-04` → Draft PR [#5](https://github.com/ClickPM/workstation-hub/pull/5)（基线 `92f2f94`，阶段一收口 `97212f81`） | 阶段一初版 Devin Fusion → 接手后主控 Antigravity 主会话 / 隔离开发 `dev-rust`、`dev-ui`、`dev-ui-2`（`Gemini 4 Neon (High)`）/ 隔离只读审查 `pro`（所有者 2026-12-02 指定） | 4 轮独立只读审查收口：findings 10 → 5 → 1 → 0，最新一轮 0 high；PR 自动评论 0；阶段一与阶段二现场项并入待现场批次 | [round-04](rounds/round-04/round-04.md) |
| R5 | 阶段一与阶段二均已完成无人验证、独立审查收口并合并 main（2026-12-04，待现场验收与推送） | 阶段一：`round-05-backend` → `dfabd1b`（PR [#6](https://github.com/ClickPM/workstation-hub/pull/6) `--merge`）；阶段二：`round-05-ui` → `fbca69a`（`--no-ff`，2026-12-04，所有者指示直接合并） | 阶段一：Devin Fusion → Antigravity `Gemini 4 Neon (High)` / `codex` `gpt-6.2-sol (xhigh)` + Mac `agy` `claude-opus-5-5-high`；阶段二：Devin Fusion 初版至 `d16d50a` → 主控 Antigravity `Gemini 4 Neon (High)` + 开发 `pi` `cliproxy-dmit/yzrs/step-5 (max)` / 独立只读审查 `pi` `openai-codex/gpt-6.2-sol (xhigh)`（所有者 2026-12-03 指定） | 阶段一 5 轮收口（17 → 8 → 4 → 1 → 0）；阶段二 13 轮收口（12 → 8 → 7 → 6 → 5 → 4 → 3 → 2 → 2 → 2 → 2 → 2 → 1，末轮 **0 high / 0 代码 findings**，仅 1 条 BACKLOG 措辞已修补）；3 项低危/原语边界（R4 无标记历史目录、同用户文件系统 TOCTOU、特制 ACL 空暂存目录）记 BACKLOG；原生 Win↔Mac 剪贴板粘贴/延迟渲染/敏感过滤、正式 SSH 安装在途取消回滚、峰值 RSS、托盘与跨 DPI 目视确认入待现场批次 | [round-05](rounds/round-05/round-05.md) / [round-05-ui](rounds/round-05/round-05-ui.md) |
| R6 | 已完成开发、三平台无人验证、14 轮独立只读审查收口并合并 main（2026-12-05，待现场验收与推送） | `round-06` → `336668e`（`--no-ff`，2026-12-05，所有者指示直接合并；基线 `8bb6329`，4A 收口 `173df51`） | 主控 Antigravity `Gemini 4 Neon (High)` + 开发 `pi` `cliproxy-dmit/yzrs/step-5 (max)` / 独立只读审查 `pi` `openai-codex/gpt-6.2-sol (xhigh)`（所有者 2026-12-04 指定） | 14 轮独立只读审查收口：findings 27 → 20 → 14 → 13 → 8 → 8 → 4 → 5 → 3 → 2 → 2 → 3 → 1 → **0**（末轮 **0 high / 0 P2 / 0 P3**）；ROG `validate.sh` 7/7（510 passed）、Odin IPC 63/63 + UI 16/16（0 泄漏、`theme.odin` 0 diff）、Mac mini 665 passed + 真机 `IP_RECVIF` mDNS/UDS/RSS 实测、Arch Linux 130 613 passed；Explorer/Finder 原生文件复制粘贴、真机锁屏与桌面画板 07/08 交互入待现场批次 | [round-06](rounds/round-06/round-06.md) |
