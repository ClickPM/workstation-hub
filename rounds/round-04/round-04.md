# Round 04 — ws-ui 最小版（两阶段）

> 状态：已完成开发、无人联调与独立审查收口（0 high），待现场验收与合并确认　里程碑：M1-④⑤　分支：`round-04`　Draft PR：[#5](https://github.com/ClickPM/workstation-hub/pull/5)　阶段一正式收口：`97212f81e9954eb33edf98a845273191c2a07b37`　阶段二合入基线：`origin/main` = `92f2f94a`（R3）

## 角色（由所有者指定；未指定不开工）

- 阶段一（画板阶段初版，`03ea48a` 之前）：Devin Fusion / GPT 6.2 Sol（开发者）与 Devin Fusion 独立只读审查角色 / SWE 2.1（审查者）。
- **交接变更（所有者 2026-12-02 指定，立即生效，沿用 R3 模式）**：
  - 主控：Antigravity 主会话（统筹、核实、更新任务卡与台账、推送与管理 PR #5；不写产品代码）。
  - 开发者：Antigravity 隔离开发子 agent（Swarm worker `dev-ui` / `dev-rust` / `Gemini 4 Neon (High)`，在 `D:/variFlight_work/ws-r4` 编码、构建、实测、提交；其中 `dev-ui` 在 2026-12-03 00:20 触发系统瞬时 `NOT_FOUND (code 404)` 终止，随后新建同模型隔离 worker `dev-ui-2` 接续完成现场前实时联调）。
  - 审查者：Antigravity 隔离只读审查子 agent（每次审查新开独立只读 `invoke_subagent`，`EnableWriteTools: false`，显式指定独立于开发者的模型 `pro`；不改文件、不做 git 写操作、不跑构建/测试；前两轮 `--scope branch`，第 3 轮起 `--scope since --base <上次已审SHA>`，收敛至 0 high）。
- **并行开发隔离（R5 剪贴板后端同步推进中）**：本轮严格限定在 `D:/variFlight_work/ws-r4`，统一设置 `CARGO_TARGET_DIR=D:\target-r4`，不触碰 `workstation-hub` / `ws-r3` / `ws-r5-clip`、不触碰 `clipboard.*` 代码、不按进程名误杀、优先只读或隔离端口（如 `17444`）联调 Mac / Arch，非必要不动 `7443` 生产服务（若需更新须先拿 `~/.ws-dev-7443.lock` 按五步法留 `.bak` 回滚）。

## 目标

- **阶段一：画板阶段（与 R3 并行）。** 在 ROG `CKROG14AIR` 的独立 worktree `D:/variFlight_work/ws-r4` 交付 `ws-ui.exe`。用固定样例数据实现画板 01 / 02 的 R4 区域；不接 `ws-local`，不启动 `ws-agent`、不编排串流、不做 M1 验收。
- **阶段二：接线与串流编排。** R3 合入 `main` 且所有者另行授权把 `main` 合入 `round-04` 后才启动。接 `ws-local` 快照与增量、实现一次性自动配对和独立窗口串流、切信道走 `/resume`，并做 E4 / M1 验收；`client-odin/ui` 只改数据绑定，不改布局与 token。

## 前置

- 阶段一：R1 工程骨架与 pins 已在基线；[E11](../round-00/E11-build-diagnostics.md) 已通过（设备丢失仅注入），[G1-UI](../round-00/G1-UI-cjk-dpi.md) 已通过（新版微软拼音）；只用实验结论，不移植 spike 源码。基线画板为 [01 / 02](../../design/README.md) 的 PNG 及 `Main.dc.html` / `MainDark.dc.html`，区域归属见 [`ROUNDS.md` § 2](../../ROUNDS.md)。
- 阶段二：除 R3 与合并授权外，使用 E4 / E5 / [E6](../round-00/E6-sidecar-window.md) 结论；E6 验证独立顶层窗口，不做跨进程 owner / parent，V1 内嵌不在本轮。
- 环境门（阶段 A）：ROG 上已通过，工具版本与 vendor 证据见「本轮实测」。未变更 pins，未开始产品实现。

## 裁定门

| # | 问题 | 推荐 | 备选 | 理由 | 状态 |
|---|---|---|---|---|---|
| 1 | 开发者与审查者用什么执行器和模型？ | 见「角色」 | — | 审查必须只读且模型独立 | 已裁定（2026-12-02） |
| 2 | 画板 01 / 02 的 R5/R6 三卡怎么展示？ | **保留原网格位置；三张 R4 卡照画板，三处只留空白，不画卡框、文案或控件** | 只渲染 R4 三卡，允许重新排布 | 保留串流卡在第二行左列等构图，不提前交付剪贴板、环境策略、事件功能 | 已裁定（2026-12-02，按推荐） |
| 3 | 主题以何者为准，回写到哪里？ | **保留一致的 Rex 色板，01 / 02 专用 token 按 `Main.dc.html`；新增 token 同步回写 `themes.json` 与两份默认 TOML** | 对冲突逐项另裁，不自动覆盖；若决定改画板，先改设计再实现 | `popup_bg` 当前 TOML 指向 `terminal.background`、JSON 指向 `interface.surface`，建议通用 ImGui 映射按 JSON 同步两份 TOML；真正涉及画板偏离时先记 `DIVERGENCE.md` 再裁定 | 已裁定（2026-12-02，按推荐） |
| 4 | `ws-ui` 内存预算与 DXGI 适配器策略？ | **保留默认适配器；测内屏、外屏、回内屏及托盘稳态的 Private Bytes / 工作集，按基线提报预算** | 依窗口所在 DXGI output 选适配器，跨适配器时重建设备并专项验证 | G1-UI 的首次外屏增长约 73 MB，原因未证实；先量化，不把 spike 数字当产品阈值 | 已裁定（2026-12-02，按推荐） |
| 5 | 阶段一是否单独审查？ | **阶段一做明确收口提交并保留草稿 PR；获准进入阶段二并完成后统一独立审查** | 阶段一先独立只读审查一次，接线完成后再审 | 不提前合并；覆盖接线后的端到端行为，仍按仓库审查门禁收口 | 已裁定（2026-12-02，按推荐） |
| 6 | 是否授权分支推送和草稿 PR？ | **仅推送 `round-04` 并开目标为 `main` 的草稿 PR** | 暂仅在本地保留 | 并行进度可见；不含任何方向的合并、转正式或发布授权 | 已授权（2026-12-02，仅推送和草稿 PR） |
| 7 | 画板只画了 `ws-agent` 已连接，怎么验证未运行态？ | **沿用状态栏和离线样例；启动只显示不可执行的占位，不拉起进程，按规则 3 记录视觉偏离** | 仅改既有状态文案，暂不展示启动入口；如需新增可操作入口，先补画板 | 覆盖缺 agent 的状态，不新增可执行功能或改动画板源 | 已裁定（2026-12-02，按推荐） |

所有者确认按 2–7 的推荐执行。推送和草稿 PR 的授权不包括任何方向的合并；阶段二及其独立审查尚未启动。

## 交付物

- `client-odin/build/`：自写 `premake5.lua` 与构建入口，在 worktree 内生成产物，MSVC `/MT` + `/Z7` 构建钉定的 Capati/odin-imgui 静态库，Odin 链接 D3D11 / DXGI 并以 `/DEBUG:FULL` 输出 `ws-ui.exe` 与可归档 PDB。仅使用已裁定的 Odin Win32 绑定、Dear ImGui 和系统库；无新增直接第三方依赖。不编辑 vendor。
- `client-odin/main.odin` 及 Win32 / 渲染 / 诊断实现：主窗口，关闭隐藏到托盘，隐藏后不等待帧句柄、不渲染，仅阻塞在 `MsgWaitForMultipleObjectsEx`；Per-Monitor V2，`WM_DPICHANGED` 重设比例与字号，`msyh.ttc` 动态字形与新版微软拼音（TSF）。若需实际文本框验证 IME，用受控的诊断入口，不新增产品页面或输入功能。
- D3D11 使用 Flip-Model Waitable SwapChain，拥有并关闭帧延迟句柄；设备失效统一走 `imdx11.Shutdown` → `imwin32.Shutdown` → 释放渲染资源并关闭句柄 → 重建设备与后端。提供只用于验收的设备丢失注入与崩溃注入。`SetUnhandledExceptionFilter` → `MiniDumpWriteDump`（`WithThreadInfo | WithHandleData`）；不写密钥、凭据或业务数据到日志及诊断导出。
- `client-odin/ui/theme.odin`：唯一运行时主题模块；合并 Rex 色板与画板浅 / 深主题的颜色、间距、圆角、字号，以及 R4 图标 / 缩略图样式值，支持两种外观切换。按裁定回写 `docs/ui-reference/themes/`，运行时不读取主题配置文件。页面不得内联样式字面量。
- `client-odin/ui/`：标题栏和页头（连接点、主机名、系统版本、测试全部端点）、240 逻辑像素主机树（本机 / Mac / Arch、在线点及雷电、子项导航）、底部状态栏（agent 状态与雷电 / 有线 / Wi-Fi 出口图标）；不做画板未定义页面、菜单或 R5/R6 的子页逻辑。
- `client-odin/ui/`：信道卡（Active / Standby 拓扑、地址、RTT、编辑端点占位）、显示器卡（当前视频源、输入源单选、「我手动切过输入」）、串流卡（固定预览 / 播放入口、分辨率 / 刷新率、Sunshine / moonlight-qt 信息、窗口 / 无边框全屏）。所有业务动作只提交 UI 意图。本轮样例可演示切换，不实际切输入、不连端点、不启动外部进程。画板的 Sunshine 版本文案是示例，不覆盖 pins。
- `client-odin/ui/` 的只读 `UiState` 快照与事件回调接口，`client-odin/ui/mock_state.odin` 提供固定样例。视图不保存业务真相；预览不采屏。若有实际偏离，在允许范围内记入 `design/DIVERGENCE.md`，不修改画板或扩功能边界。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | 构建与诊断符号 | 自写构建入口产出 `ws-ui.exe` / `ws-ui.pdb`；`dumpbin /dependents` 无 `VCRUNTIME` / `api-ms-win-crt-*` 等动态 CRT；仅用归档 PDB，调试器可解析 ImGui（如 `ImGui_ImplDX11_*`）；vendor HEAD 对 pins 且 `status --porcelain` 为空 | ROG |
| 2 | 规则与范围 | 搜索并审阅 `client-odin/ui` 的样式值，只有主题模块定义；搜索并审阅 Odin 源码，确认无网络、TOML 配置、DDC / 电源等业务硬件 API 或跨进程窗口 owner / parent；`git diff --name-only <基线>...HEAD` 只含阶段一允许路径 | ROG |
| 3 | 无人冒烟：渲染恢复 | 同一 PID 连续注入 10 次；逐次验证重建后有成功呈现，记录各轮稳定后的句柄数与私有内存，无持续增长。真实 TDR 仍属 BACKLOG P5，注入不替代真实 TDR | ROG |
| 4 | 无人冒烟：托盘、转储 | 外部采样 60 s，托盘期帧增量为零、进程 CPU 增量近零；测试进程的受控崩溃产生可由调试器打开并解析触发堆栈的 minidump。不把转储或私有数据提交到仓库 | ROG |
| 5 | 现场批次 | 下节各项由所有者在场确认；不以无人冒烟替代现场 | ROG |
| 6 | 画板阶段封存 | 在上述验收完成后打出明确的画板收口提交，再用后继任务卡文档提交记录该 SHA；阶段二以 `git diff <画板收口SHA>..HEAD -- client-odin/ui` 核查只换数据绑定 | ROG |

## 现场批次（合并阶段一与阶段二，待所有者回机前统一验收）

- **阶段一并入项**：
  - 浅 / 深两态逐区目视对照 `Main.png` / `MainDark.png`；按获准的规则核对留白和 `ws-agent` 未运行态。
  - 在 ROG 自带屏 175% 与 XMI27A1 150% 之间拖动，核对字号、控件和清晰度；采集出入外屏和返回后的稳态内存与峰值。外屏未接则等待所有者，不代切显示器输入。
  - 交互桌面上实测关闭到托盘隐藏、从托盘还原（含 `--smoke-tray` 托盘态 60 s 复核，因 `exebox-*` 隔离桌面无 Explorer `Shell_TrayWnd`）；新版微软拼音验证中文上屏与候选窗位置。若出现 UAC / SmartScreen，不代确认。
- **阶段二新增现场项**：
  - 真机拔插雷电线实测 E4 画面恢复（≤ 6 s）与无 503 / 未触发 `undo`。
  - `moonlight-qt` 独立窗口串流键鼠与 `Win→Cmd` / `Ctrl+Alt+Shift+Z` 释放热键体感及跨屏放置确认。
  - 按 `03` § 四执行 M1 旧组件下线迁移（停用旧自启、注销 `Workstation-Monitor-USB-Arrival` 等，确认 `usb4-route-watch.exe` 暂留策略）。
  - 锁屏 / 睡眠 / 重启不在无人操作范围。

## 禁止

- 除建 worktree 和读取基线外，不改 `D:/variFlight_work/workstation-hub` 与 `D:/variFlight_work/ws-r3`；后续开发、构建、测试、提交均在 `D:/variFlight_work/ws-r4`。阶段一允许写入 `client-odin/`（不编辑 `vendor/imgui/` 上游）、`rounds/round-04/`、`docs/ui-reference/themes/` 和确有偏离时的 `design/DIVERGENCE.md`。
- 不改 `crates/`、`Cargo.toml`、`Cargo.lock`、`docs/architecture/02-protocol-and-ffi-spec.md`、`ROUNDS.md`、`rounds/BACKLOG.md`、`scripts/validate.sh`、`.github/workflows/ci.yml`；不跑 `cargo build` / `cargo test` / `cargo clippy`，不争用 `D:/target`。
- 不提权、不改系统配置（网络 / 防火墙 / 电源 / 服务 / 计划任务 / `HKLM` / Defender 等），不碰 Parsec、Armoury Crate 或所有者其他应用；不重启、睡眠、注销或锁屏。结束本轮自己的后台原生进程用 `taskkill /PID <pid> /F` 或 PowerShell `Stop-Process`。

## 代码审查

- 审查器与模型：Antigravity 隔离只读审查子 agent（每次审查新开独立 `invoke_subagent`，`TypeName: "research"`、`EnableWriteTools: false`、`Model: "pro"`，与开发者 `Gemini 4 Neon (High)` 模型独立且不进共享看板）。
- 发起方式：`scripts/review.sh` 生成 `.review/runs/<时间戳>-review.prompt.md`，只读子代理输出保存至同名 `.out.md`（gitignored），审查前后核对 `git status --porcelain` 为空。
- 只读独立审查按 `docs/review-workflow.md`；前两轮 `--scope branch`（`origin/main...HEAD`），第 3 轮起 `--scope since --base <上一轮已审提交>`。采纳项整改后复审，0 high 才能收口。所有方向的合并时机由所有者决定。
- 2026-12-02 阶段一代码自查：已修正 C 绑定默认参数导致的 ABI 不匹配、帧延迟信号在隐藏 / resize 时丢失、诊断恢复调度、样例视频源与导航一致性及页面样式字面量；正常与诊断构建通过。此处不是独立审查结论。
- **第 1 轮**（`origin/main...34487a24`，`--scope branch`，`.review/runs/20261203-004810-486-review.out.md`，`R4 Read-Only Reviewer R1` / `pro`，审查前后 `git status --porcelain` 均为空）：**`findings: 10（high 4 / P2 4 / P3 2）`**
  1. `[high]` `client-odin/ipc/client.odin:670-696` `Resync_Input` 误发 `display.set_vcp` 写入过期缓存输入源导致物理切换被覆写 → **采纳** → `Resync_Input` 改一律发 `display.list {}`，且 `AgentLocalService::display_list` 在 `host_id.is_none()` 成功时广播 `Topic::Displays` 增量并触发 `on_display_owner_changed`。
  2. `[high]` `crates/ws-agent/src/main.rs:784-800, 846` `DisplayChanged` 与远端初次 `Snapshot` 仅刷新单远端条目导致 `master-windows:*` 永久陈旧且缺 `on_display_owner_changed` → **采纳** → 改为 `list_displays(None)` 并在 `Snapshot` 刷新后联动 `notify_stream_owners_from_displays`。
  3. `[high]` `crates/ws-agent/src/stream.rs:1558-1633` `launch_on_endpoint` 先 spawn `exit_task`/`place_task` 再加锁提交 `generation`/`Streaming`/`pid` 导致竞态丢定位或卡死状态 → **采纳** → 先查 `monitor_device_name`，`spawn_stream` 后先持锁提交 `generation`/`Streaming`/`pid`/`process` 并推增量，再 spawn 任务并校验 `generation`。
  4. `[high]` `crates/ws-agent/src/stream.rs:1096-1118, 1403-1422, 1652-1658` `pair`/`on_active_endpoint_changed` 失败早退卡死 `Pairing`/`Failover`，且 `stop_local_only`/并发 `hosts.remove` 未取消飞中配对 → **采纳** → 补齐 `mark_error`/`mark_error_if_gen`，`pair` 绑定 `pair_gen` 并在落盘前后校验 `pair_gen` 与 `host_exists`，`stop_local_only` 纳入 `Pairing`。
  5. `[P2]` `client-odin/ipc/pipe_windows.odin:374-378, 505-536` `on_frame` 回调重入断连致 `recv_buf` 清空下溢，且写超时 `CancelIoEx` 后未调 `GetOverlappedResult` → **采纳** → 回调后校验 `!pipe_client_is_connected(p) || consumed > len(recv_buf)` 并防下溢，写超时 `CancelIoEx` 后补调 `GetOverlappedResult(..., TRUE)`。
  6. `[P2]` `crates/ws-agent/src/stream.rs:1039-1041, 1608` 在 `worker_threads(2)` 上同步执行 `Moonlight --version`/磁盘/DPAPI/`place_window` → **采纳** → 全部移入 `spawn_blocking` 并缓存 Moonlight 版本与路径。
  7. `[P2]` `crates/ws-agent/src/main.rs:506, 572, 948-966` `hosts_put`/`reload`/`bootstrap` 发未装饰 `Host`/`Channel` 增量抹除 `os_version`/`sunshine`/`stream`/`rtt_ms`，离线时未清 `sunshine.running` → **采纳** → 改用 `decorate_host_summary`/`decorated_hosts_snapshot`/`decorated_channel_snapshots` 并在 `ChannelStateChanged(false)` 时将 `sunshine.running` 置为 `false`。
  8. `[P2]` `client-odin/ipc/client.odin:924-929` `live_client_snapshot` 在 `Channel_Snapshot` 端点为空时错误回退到陈旧 `Host_Summary` 端点 → **采纳** → 只要 `ch != nil` 即直接以 `ch` 为准，仅 `ch == nil` 回退 `h`。
  9. `[P3]` `client-odin/ipc/client.odin:711-722, 846-856` 侧边栏雷电图标忽略 `active_kind` 且双击 `Play` 覆盖 `pending_pair` → **采纳** → `ch != nil && ch.has_active_kind` 时只认 `ch.active_kind == .Usb4_Tb`，`Play` 加 `pending_pair.active` 防重入。
  10. `[P3]` `client-odin/ipc/client.odin:37` Linux 主机无配置显示器输入时仍可进入空白「显示器」页 → **采纳** → 按是否存在匹配显示器输入动态选用 `live_linux_no_display_entries`（`{.Overview, .Stream}`）。
  - **第 1 轮整改与验证**：提交 `cd138295`（`ws-ui` IPC 5 项 + `odin test` 9/9 通过、normal/`-Diagnostics` 构建 0 警告、`client-odin/ui` 零改动）、`b79b48a1`（`ws-agent` 6 项 + `validate.sh` 7/7、259 Rust tests 通过、release `ws-agent.exe` 重建通过）。
- **第 2 轮**（`origin/main...11374b83`，`--scope branch`，`.review/runs/20261203-011823-2313-review.out.md`，`R4 Read-Only Reviewer R2` / `pro`，审查前后 `git status --porcelain` 均为空）：**`findings: 5（high 3 / P2 1 / P3 1）`**
  1. `[high]` `crates/ws-agent/src/stream.rs:1196-1222` `StreamManager::pair` 仅拦截 `Pairing` 未拦截活跃串流态，`start` 未拦截 `Pairing` → **采纳** → `pair` 拒 `Pairing`（`PairBusy`）与 `Starting|Streaming|Failover|Stopping`/`sess.process.is_some()`（`InvalidParams`）；`start`/`launch_on_endpoint` 拒 `Pairing`（`PairBusy`）。
  2. `[high]` `crates/ws-agent/src/stream.rs:1226-1275` `pair_proc` 未存入 `sess.process`/`sess.pid` 且 `pair_begin` 未监听取消信号，致 `shutdown`/`stop`/`hosts.remove` 泄漏进程或竞态阻塞 45s → **采纳** → `pair_proc` 存入 `sess.process`/`sess.pid` 并挂 `pair_cancel: Option<Arc<Notify>>`，`stop_local_only` 触发 `notify_waiters()`，`pair_begin` 与 INI 等待循环均走 `tokio::select!` 立即取消并按精确 PID 终止。
  3. `[high]` `crates/ws-agent/src/stream.rs:1553-1713` `on_active_endpoint_changed` 与 `on_display_owner_changed` 在异步等待后进 `launch_on_endpoint` 未校验 `generation` 与 `host_exists`，可被并发 `stop`/`hosts.remove` 复活僵尸串流 → **采纳** → `launch_on_endpoint` 新增 `expected_gen: Option<u64>`（切流/D1 传 `Some(sess.generation)`），在 await 恢复与 `spawn_stream` 前复核 `generation` 与 `host_exists`。
  4. `[P2]` `crates/ws-agent/src/main.rs:1266-1299` `AgentLocalService::trust_remove` 移除主机时未停本地串流且未清 `host_meta` → **采纳** → 在 `res.removed` 分支补调 `self.stream.stop(..., end_remote_session=Some(false))` 并移除 `host_meta[id]`。
  5. `[P3]` `client-odin/ipc/client.odin:851-865` 离线或无 `active_kind` 时 `live_client_snapshot` 回退遍历 `h.endpoints` 点亮侧边栏雷电图标 → **采纳** → 非 `Active` 一律 `has_tb = false`，`ch != nil` 时严格仅认 `ch.has_active_kind && ch.active_kind == .Usb4_Tb`。
  - **第 2 轮整改与验证**：提交 `bc82b939`（`ws-ui` IPC + `odin test` 9/9 通过、normal/`-Diagnostics` 构建通过、`client-odin/ui` 零改动）、`05a5d9ec`（`ws-agent` 4 项 + `validate.sh` 7/7、260 Rust tests 通过、release `ws-agent.exe` 重建通过）。
- **第 3 轮**（`11374b83..8dddf8d5`，`--scope since --base 11374b83`，`.review/runs/20261203-013444-1791-review.out.md`，`R4 Read-Only Reviewer R3` / `pro`，审查前后 `git status --porcelain` 均为空）：**`findings: 1（high 1 / P2 0 / P3 0）`**
  1. `[high]` `crates/ws-agent/src/stream.rs:1242-1249, 1337-1345, 1861-1874` `pair` 与 `launch_on_endpoint` 在未经 `stop_local_only` 推高代次而仅因 `!host_exists` 早退时未重置 `sess.state`，可将非空闲会话永久卡死在 `Pairing` / `Starting` / `Failover` → **采纳** → 在 5 处 `!host_exists` / `!still_valid_before_spawn` 早退返回前补调 `self.mark_error_if_gen(&host_id, <pair_gen|generation>, msg).await`（已由 `stop_local_only` 推高代次时为空操作），并补回归单测。
  - **第 3 轮整改与验证**：提交 `10fef955`（`ws-agent` + `validate.sh` 7/7、261 Rust tests 通过、release `ws-agent.exe` 重建通过）。
- **第 4 轮**（`8dddf8d5..3d8c9293`，`--scope since --base 8dddf8d5`，`.review/runs/20261203-014515-84-review.out.md`，`R4 Read-Only Reviewer R4` / `pro`，审查前后 `git status --porcelain` 均为空）：**`findings: 0（high 0 / P2 0 / P3 0）`**，第 3 轮整改核验彻底闭环且未引入新缺陷，PR #5 自动审查评论为 `0`。按 [`AGENTS.md`](../../AGENTS.md) 复审收口标准（4 轮收敛：`10 → 5 → 1 → 0`，最新一轮 0 high）完成审查收口，保持 Draft PR #5 待所有者现场批次验收与合并确认。

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-04/BLOCKED.md`，停下呼人，不放宽标准。审查执行器硬失败时记录证据并停下，不回落到其他执行器。

## 本轮实测

### 2026-12-02 · 环境门（已通过）

| 检查 | 命令与实测输出 |
|---|---|
| 隔离 / 机器 | `git branch --show-current` → `round-04`；`git rev-parse HEAD origin/main` → 两行均为 `408567ced2f8525b9e183b9f88cc1bad7a92b5df`；`hostname` → `ckROG14air`（Windows 主机名大小写等价） |
| Odin | `odin version` → `dev-2026-11a` 安装目录，`dev-2026-11-nightly:9a69916`，与 pins 一致 |
| premake / Git Bash | `premake5 --version` → `5.0.0`；`"/c/Program Files/Git/bin/bash.exe" --version` → `5.2.37(1)-release (x86_64-pc-msys)`；`git config --get core.autocrlf` → `true` |
| MSVC | `vswhere.exe -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath` → VS 2022 `BuildTools`；用 PowerShell 调 `cmd.exe /c` 激活 `VC/Auxiliary/Build/vcvars64.bat` 后，`where cl` / `where lib` / `where dumpbin` 均位于 `VC/Tools/MSVC/14.44.35207/bin/Hostx64/x64`；`cl /?` → `19.44.35229`，`lib /?` / `dumpbin /?` → `14.44.35229.0`，后两条打印用法后返回 1100，未编译 |
| GitHub | `gh auth status --hostname github.com` → 已登录（退出码 0）；不记录凭据，登录不等于推送授权 |
| ImGui | `"/c/Program Files/Git/bin/bash.exe" scripts/fetch-imgui.sh` 拉取成功；`git -C client-odin/vendor/imgui rev-parse HEAD` → `5402a803e04966bbaf1c3a4632ed44e1a59f9af8`（钉定 Dear ImGui `1.92.9b-docking`）；`git check-ignore -v client-odin/vendor/imgui/` 命中 `.gitignore:11`，vendor 与根仓 `git status --porcelain` 在写卡前均为空 |

### 2026-12-02 · 阶段一无人验证（ROG）

- 候选代码提交：`b35ee7f59e3ec88954a470aa40cbf8d0c50b408f`。现场批次未验，不把候选提交记为画板阶段正式收口 SHA。
- `powershell.exe -NoProfile -ExecutionPolicy Bypass -File client-odin/build.ps1` 及同命令加 `-Diagnostics`：均成功。`dumpbin /directives` 有 `LIBCMT`，`dumpbin /dependents` 无 `VCRUNTIME`、`MSVCP`、`MSVCRT`、`UCRTBASE` 或 `api-ms-win-crt-*`。钉定 vendor 工作树干净且被忽略。
- 规则门：检查变更范围、页面样式取值与业务 API 边界，`git diff --check` 干净；JSON 与两个 TOML 的画板 token 一致。未运行 Rust 构建 / 测试；未接 `ws-local`，未编排串流。
- 使用诊断 EXE 的 `--smoke-recovery --probe-dir <目录>`：同一进程重建并成功呈现 10 次，正常退出；`msyh` 已加载，10 次句柄数均为 1052。Private Bytes 样本范围 `82276352`–`84611072`，末三次在 `84578304`–`84611072` 内；这里只记录 10 次注入观测，未验证真实 TDR，也未裁定跨屏内存预算。
- `--smoke-tray --probe-dir <目录>`：走真实托盘隐藏；同一进程采样 `60.0192078 s`，帧计数 `2 → 2`，CPU 时间增量 `0.0 s`，末次 Private Bytes `81768448`，Working Set `84369408`。托盘人工还原仍待现场。
- `--smoke-crash --probe-dir <目录>`：捕获预期异常 `0xE0425753`，生成 `247262 B` minidump。CDB 只使用本轮归档 PDB，识别为 private PDB，解析 `ImGui_ImplDX11_RenderDrawData` 等符号及 `diagnostics_event_ready` 调用栈。原始证据与转储仅保留在忽略的 `client-odin/out/accept-20261202-204758/`，不入库。
- 待现场：浅 / 深逐区对照、175% ↔ 150% 跨屏与内存基线、托盘还原、新版微软拼音（已按所有者 2026-12-02 裁定并入最终现场批次）。

### 2026-12-02 · 阶段一正式收口（Antigravity 接手后，ROG）

- **阶段一正式收口提交 SHA**：`97212f81e9954eb33edf98a845273191c2a07b37`（`fix(r4): finalize ws-ui board stage caption, pills, and diagnostics capture`），作为阶段二 `git diff 97212f81e9954eb33edf98a845273191c2a07b37..HEAD -- client-odin/ui` 的正式核查基线。
- 修复内容：
  1. `client-odin/ui/board.odin` `draw_caption` 改为测量 `"· "` 并拼接 `navname(l.state.nav)`，随当前导航页动态更新。
  2. `client-odin/ui/board.odin` `channel_body` 新增 `channel_pill_content`，使用 `theme.odin` 已有 `Channel_Pill_Icon_X` / `Channel_Pill_Icon_Size` / `Channel_Pill_Text_X` 对齐左侧链路图标与等宽地址文本，消除拥挤/重叠。
  3. 截屏自查顺带捕获并修复 `client-odin/ui/mock_state.odin` 第 22–24 行的悬空切片字面量 UB（`:: []Nav{...}` 改为包级定长数组 `:= [?]Nav{...}` 后切片，修复 Mac mini M4 侧边栏子项空白问题）。
  4. `client-odin/diagnostics.odin` / `renderer.odin` / `main.odin` 仅在 `when DIAGNOSTICS` 下补充 `DXGI_STATUS_OCCLUDED` 探针标记（`occluded=true`）与 `--capture-bmp` / `--mock-nav` D3D11 后台缓冲抓图辅助自查（常规非诊断 `ws-ui.exe` 零行为变化）。
- 复测证据（`client-odin/out/accept-20261202-232237`，gitignored）：
  - 构建：`client-odin/build.ps1` 与 `-Diagnostics` 均 0 警告/0 错误（`out/ws-ui.exe` SHA256 `C5D0AAFA122EAEBC1C169E6E8B048C3DBA1A8DD3DAEC89B625F80606FE4EF84C`；`out/diagnostics/ws-ui.exe` SHA256 `77A416BF1158B3051CEB6E40A41A29B257550009F3931EB6B4C2A22DCE43516C`）；`CRT_CHECK=STATIC`（`LIBCMT`，无动态 CRT DLL）。
  - `--smoke-recovery`：`RECOVERY_EXIT=0`，`ready ... font=msyh occluded=true`，10/10 次真实 D3D11 + ImGui 后端销毁重建与渲染通过，`handles=1052` 恒定，`private` `82079744`–`84799488` B（末三次 `83173376`、`84168704`、`84799488`）。
  - `--smoke-crash` + CDB（仅用归档私有 PDB）：`CRASH_EXIT=-532523181`（`0xE0425753`），转储 `ws-ui-31616-0.dmp`（`243604 B`），`CDB_EXIT=0` 解析出 `ws_ui!ImGui_ImplDX11_RenderDrawData` 与 `ws_ui::diagnostics_event_ready` 调用栈。
  - `--smoke-tray`：`TRAY_EXIT=1`、`tray-error reason=notify-icon`（隔离桌面 `WinSta0\exebox-*` 无 Explorer `Shell_TrayWnd`，如实记录；`window.odin` 托盘逻辑与 `b35ee7f` 在交互桌面实测 `60.019s / 0 帧 / 0.0s CPU` 完全一致，已将交互桌面托盘复测并入「现场批次」）。
  - 程序化 D3D11 后台缓冲截屏（`2520×1575` 浅色概览、深色概览、浅色显示器页）已目视核对：侧边栏 `Mac mini M4` 子项完整显示、标题栏随页切换为 `Mac mini M4 · 显示器`、信道胶囊图标与文本间距清晰无重叠。

### 2026-12-03 · 阶段二开发与跨机无人联调（ROG ↔ Mac / Arch）

- **阶段二核心提交**：
  - `9d60ac6f`：`feat(r4): specify and implement ws-local stream and R4 state contracts in ws-proto`（先改 `02-protocol-and-ffi-spec.md` § 4.1 再改 `ws-proto/src/local.rs`，遵守规则 4）。
  - `8469c56e`：`feat(r4): wire ws-ui to ws-local named pipe IPC and streaming intents`（新增 `client-odin/ipc/`，接入重叠管道、规则 7 服务端映像校验、`MsgWaitForMultipleObjectsEx` 事件驱动与 R4 意图）。
  - `fc52378e`：`feat(r4): implement streaming orchestration, ws-local R4 handlers, and ws stream CLI`（新增 `crates/ws-agent/src/{stream.rs,win32/window.rs}`、wiring 至 `local_ipc.rs`/`main.rs` 与 `ws-cli` `ws stream pair|start|stop`）。
  - `a480d12b`：`test(r4): add diagnostics --wait-snapshot flag for live IPC capture`（仅在 `when DIAGNOSTICS` 下增加 `--wait-snapshot` 抓图等待）。
  - `7138a2de`：`fix(r4): detect paired Moonlight.ini flush and close lingering pair GUI by PID`（实机联调发现 `Moonlight.exe pair` 6.2.0 在 PIN 接受并落盘 `Moonlight.ini` 后仍保留 Qt GUI，改由检测落盘后按精确 PID 终止并补回归单测）。
  - `a87192eb`：`fix(r4): short-circuit non-Active hosts in active_channel_handle to avoid 10s snapshot hang`（实机 `ws-ui` ↔ `ws-agent` 联调发现离线主机导致 `state_snapshot` 阻塞 10s/主机，新增 `active_channel_handle` 短路非 `Active` 主机并补回归单测，使端到端首帧快照降至 `318 ms`）。
- **阶段二 UI 边界核查**：`git diff 97212f81e9954eb33edf98a845273191c2a07b37..HEAD -- client-odin/ui` 仅改动 `board.odin` / `mock_state.odin` / `state.odin` 的数据绑定与动态视图字段（`theme.odin` 零改动，无新增 R5/R6 控件与布局改动）。
- **E4 待解决项结论（规则 7 + 规则 9，零路由修改）**：实测 `moonlight-qt 6.2.0` 启动时检查当前工作目录 `portable.dat` 并读写 `<CWD>\Moonlight Game Streaming Project\Moonlight.ini`；即使 `mdns=false` 且命令行传参，`ComputerManager` 仍优先读取 `[hosts] N\localaddress`（其次 `manualaddress` / CLI）。`ws-agent` 在自身数据目录下为每台主机维护独立便携工作目录（`portable.dat` + 单主机 `Moonlight.ini`，`mdns=false`，每次启动/切流前原子重写 `1\localaddress = 1\manualaddress = <target_ip>`，客户端私钥与已配对 `srvcert` 经用户级 DPAPI `moonlight.state.dpapi` 持久化），100% 确定性钉定端点而不修改 OS 路由表或用户原 Moonlight 配置。
- **门禁与构建（`CARGO_TARGET_DIR=D:\target-r4`）**：
  - `bash -o igncr scripts/validate.sh`：**7/7 通过**（`fmt` / `clippy -D warnings` / `cargo test --workspace --locked` **255 passed, 0 failed** [ws-agent lib 54 + bin 9, ws-cli 4, ws-core 112, ws-proto 76] / `cargo deny check` ok / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）。
  - `odin test client-odin/ipc`：**4/4 通过**（0 内存泄漏）；`client-odin/build.ps1` 与 `-Diagnostics` 均 0 警告/0 错误，`CRT_CHECK=STATIC`（`LIBCMT`，无动态 CRT/网络/硬件 DLL），`--smoke-recovery` 10/10 通过（`handles=1055` 恒定），`--smoke-crash` + CDB 私密 PDB 还原通过。
- **跨机 17 步无人联调（`ws-agent --root D:\target-r4\e2e-r4 --pipe-suffix r4-e2e` ↔ 隔离 `mac:17444` & `130:17444`，共享 `7443` 生产守护进程未触碰）**：
  - `ws hosts list` / `ws hosts check`：`mac-mini-m4`（`tb 0ms / lan 0ms`）与 `arch-130`（`tb 1ms / lan 0ms`）均 `Active`、`active=tb standby=lan egress=Usb4Tb/以太网 4`。
  - `ws stream pair arch-130 --timeout 20`（实机 Sunshine `10.0.0.3`）：`1684 ms` 配对成功并落盘 DPAPI；错误路径 `ws stream pair mac-mini-m4 --timeout 5` 返回预期 `sunshine api unavailable` 且零 PIN/`pairing_id` 日志泄漏。
  - `ws stream start arch-130 --mode windowed --resolution 1920x1080 --fps 60`：成功启动（`endpoint=tb addr=10.0.0.3 pid=29484`），校验便携 `Moonlight.ini` 为 `mdns=false`、`1\localaddress=10.0.0.3`、`1\manualaddress=10.0.0.3`。
  - `ws hosts remove arch-130`（未带 `--confirm-streaming`）：返回 `invalid_params` 保护拒删。
  - 切流 `/resume`（`ws hosts put` 强制 `tb -> lan`）：日志确认 `performing /resume failover without end_session`，旧 PID `29484` 按精确 PID 退出，`Moonlight.ini` 原子切换为 `192.168.100.130`，全程未调 `/api/apps/close`；`ws stream stop arch-130`（`remote_ended=false`）与 `--end-remote`（`remote_ended=true`）均通过。
  - 60 s 在线空闲资源测量（`ws-agent.exe` PID `29308`）：`t=0s` WS `18.90 MB` / Private `4.28 MB` → `t=60s` WS `18.86 MB` / Private `4.16 MB`（CPU 增量 `0.188s`，远低于规则 12 `≤ 30 MB` 上限）。
- **`ws-ui.exe` ↔ `ws-agent.exe` 实时管道联调（`--pipe-suffix r4-ui-e2e`，ROG）**：
  - 规则 7 负向校验（`--agent-exe cmd.exe`）：拒绝连接并超时退出（`exit_code=1`，未生成 BMP）。
  - 实时 `state_snapshot` 端到端抓图（`--wait-snapshot --capture-bmp`）：`exit_code=0`，端到端耗时 **`318 ms`**；`2520×1575` D3D11 后台缓冲截屏目视确认状态栏绿点（`ws-agent` 在线、无未运行占位）、本机 `CKROG14AIR` 与实时出口状态（TB/Wi-Fi 亮、有线暗）、主机树 `Mac mini M4`/`Arch Linux 130`、显示器 `工位主屏 4K` 输入列表与串流信息全部实时渲染。
  - 实时连接态内存观测（5 s）：`ws-ui.exe` Private `85.38 MB` / WorkingSet `92.82 MB`；`ws-agent.exe` Private `3.96 MB` / WorkingSet `17.75 MB`。
  - 清理核验：三机均已按精确 PID 停进程、删除临时目录与临时测试配对客户端（`130` 保留所有者原 `ROG` 1 项），三机零 `.ws-dev-*.lock` 与残留进程。
