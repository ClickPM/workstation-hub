# Round 05 — 阶段二：ws-ui 完整界面与 Devin Review 收口

> 状态：已合并 main（`fbca69a`，2026-12-04，所有者指示直接合并；待现场验收与推送）　里程碑：M2　分支：`round-05-ui`　基线：`58243d5b5704fd9806c62096b85faf69cf2814a9`（含 PR #5 / #6）

## 角色

- 开发者：
  - 2026-12-03 初版至 `d16d50a`：Devin Fusion（`gpt-6.2-sol (xhigh)` + `SWE-2.1 Medium`），所有者指定。
  - **2026-12-03 交接**：主控 Antigravity `Gemini 4 Neon (High)`（负责分发、验收与审查把关）；开发执行器 T3 驱动 `pi` + `cliproxy-dmit/yzrs/step-5`（`thinking: max`），所有者 2026-12-03 指定并授权进入无人值守推进模式。
- 审查者：
  - **2026-12-03 指定**：独立只读 T3 审查任务，执行器 `pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy），跨模型独立于主控（`Gemini 4 Neon`）与开发者（`Step 5`）；已于 2026-12-03 通过只读连通性冒烟验证。

## 目标与前置

完成 PR #5 / #6 的 9 项缺陷及回归单测、BACKLOG P1 显示器移除增量、画板 01–06 的 R5 区域和 `ws-local` 接线。E7 结论与剪贴板后端验收记录见 [阶段一](round-05.md)，R4 的 01/02 区域与两阶段方法见 [R4](../round-04/round-04.md)。R6 的画板 07/08 已入库，但不进入本阶段。

## 裁定门

所有者确认 1–6 全部按推荐执行。

1. PR #5 / #6 全部 9 项收口并补回归单测。
2. 契约先行：`policy.set_enabled`、可选 `policies` 状态、原子落盘并热重载。Mac 熄屏规则默认关，需在 Mac 本机显式确认物理安全取舍并启用 `allow_remote_display_sleep`；权限缺失或未知不允许启用，UI 不代改远端配置。
3. Agent 保留最近 64 条脱敏元数据，由可选 `events` 快照与增量推送。
4. 剪贴板仅显示脱敏元数据，差异记入 `design/DIVERGENCE.md`。
5. R6 和未画子页入口保留禁用占位；03 不显示文件拉取。画板 05 为收起态，画板 09 为展开态；使用所有者提供的正式设计稿，不自行补画。
6. 2A 固定样例完成画板后打收口 SHA；2B 只改数据绑定与视图状态。接线后统一独立只读审查。

2B 补充裁定（所有者确认三项均按推荐）：

1. SSH 正式安装所需构件由 `ws-agent` 从部署时指定的位置读取；04 不增加选包控件。
2. 扩展 `hosts.check` 只读探测未保存的候选端点；09 的 RTT 只展示当前地址、经由和绑定组合的真实结果，不提前写配置。
3. `ws-agent` 提供熄屏规则的只读授权预检，实际启用时仍实时核验全部目标；未知或未授权不启用，UI 不修改远端配置。

## 交付物

- `crates/ws-agent/`、`crates/ws-daemon/`：9 项修复与单测、显示器移除、策略/事件/引导进度/现场清单支撑；协议或配置语义先更新 `docs/architecture/02-protocol-and-ffi-spec.md` 再落代码。
- `client-odin/ui/` 与 `client-odin/ipc/`：画板 01–06、09 固定样例的 2A 收口 SHA 为 `5e9c4ac0bca6830a19f03d281eb99f60057b7d27`。2B 用该提交比较 `client-odin/ui`，确认不改布局或主题 token；接线、交互与实机验收另记。
- 画板 05 收起态与画板 09 展开态（所有者正式稿，归档提交 `f0bf651`）为 2A 边界；`design/README.md`、`design/DIVERGENCE.md`、`ROUNDS.md`、`rounds/BACKLOG.md` 状态待完成后更新。

## 验收

- ROG：`scripts/validate.sh` 7/7，`odin test client-odin/ipc`，普通与 `-Diagnostics` 0 警告且静态 CRT（`LIBCMT`），`--smoke-recovery` 10/10 并采样句柄和内存。
- Mac mini：隔离源码/target 执行 `cargo clippy --workspace --all-targets --locked -- -D warnings` 与 `cargo test --workspace --locked`。
- 双机仅隔离测试管道/端口：01–06 抓图、设置和策略持久化、端点热生效、SSH dry-run/取消、规则 7/8 负向检查。现场批次另记原生双向文本/图片、延迟渲染、敏感条目、峰值 RSS、托盘及跨 DPI；不把未做当通过。

## 禁止

仅 `D:/variFlight_work/ws-r5-ui`，ROG 仅 `D:/target-r5-ui`；Mac 不碰生产 `7443`、不从 `/` 或 `~` 遍历。不提权、不改生产状态或用户配置、不碰专有应用、不锁屏/睡眠/重启。任何方向不合并；推送和 Draft PR 等所有者另行授权。

## 代码审查

前两轮 `--scope branch`（`main...HEAD`），第 3 轮起 `--scope since --base <上次已审 SHA>`。审查前后核对工作树与 HEAD 未变，逐项回填和复审，0 high 且采纳项复审收敛至 0 findings。执行器硬失败记录证据并停，不换模型。

### 第 1 轮（全量 `main...HEAD`，基线 `a60fa70`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=a60fa705919de9bc8921c8d9a9e9386a10b8636d`、`git status --porcelain` 均为空。
- **结论**：`findings: 12（high 7 / P2 5 / P3 0）` — 采纳整改 11 条（7 high + 4 P2），第 12 条（P2 目标机实测）拆分处理（补测隔离在途 SSH 取消，其余按任务卡边界保留在待现场批次）。
  1. `[high]` `crates/ws-agent/src/policy.rs:304` 热重载可绕过熄屏规则实时授权检查 → **采纳** → `reload_from_disk` 对新增或由关转开的含 `display_sleep` 规则在锁外复用 `sleep_targets_allowed` 校验，未授权则拒绝重载保留旧规则；补测 `reload_rechecks_newly_enabled_display_sleep_rules`。
  2. `[high]` `crates/ws-agent/src/policy.rs:646` 快速禁用再启用让旧策略继续执行 → **采纳** → `PolicyState` 新增 `rule_generations`，禁用/变更递增代次，`run_actions` 步间复核代次阻止旧触发续跑；补测 `disable_reenable_invalidates_in_flight_rule_actions`。
  3. `[high]` `crates/ws-agent/src/main.rs:548` 端点保存可在主机移除后发布旧主机并复活 → **采纳** → `HostRegistry` 维护主机提交代次，`finish_hosts_put_result` 在注册表序列化边界内核对当前存在与代次后再发增量，过期结果不发 `Upsert`；补测 `stale_hosts_put_result_does_not_resurrect_removed_host`。
  4. `[high]` `crates/ws-agent/src/main.rs:487` 替换同 ID 端点后新地址显示旧 RTT → **采纳** → `endpoint_rtts` 绑定 `(addr, via_host, bind_local_ip)` 配置指纹，变更或探测失败即失效旧记录；补测 `endpoint_rtt_is_not_reused_after_same_id_address_replacement`。
  5. `[high]` `crates/ws-agent/src/stream.rs:397,2273` 便携 INI 目录清理跨主机碰撞 → **采纳** → `host_portable_dir` 加 `blake3(host_id)` 确定性后缀区分特殊字符与大小写，单主机清理仅触及唯一目录；补测 `host_portable_dirs_do_not_fold_distinct_host_ids`、`cleanup_portable_ini_only_touches_its_unique_host_dir`。
  6. `[high]` `crates/ws-agent/src/stream.rs:1263,1288` 首次配对排队后仍用入队前 Active 地址 → **采纳** → 取得 `first_pair_lock` 与 `portable_lock` 后重读 `active_endpoint`；补测 `pair_rereads_active_endpoint_after_first_pair_lock`、`pair_returns_not_reachable_when_active_endpoint_disappears_while_queued`。
  7. `[high]` `client-odin/ipc/r5_endpoint_view.odin:385,436` 无效地址进入工作表且保存失败静默 → **采纳** → 新增 `valid_endpoint_addr`（与后端 `normalize_endpoint_addr` 对齐）在草稿行拦截非法地址不入表不清空输入，保存失败经保存按钮既有 tooltip 提示错误并保留工作表编辑内容（不改画板布局与 token）；补测 `r5_endpoint_addr_validation_rejects_invalid_drafts`、`r5_endpoint_save_error_tip_preserves_working_rows_and_clears_on_edit`。
  8. `[P2]` `client-odin/ipc/r5_endpoint_view.odin:297,468` 收起态「测试端点」丢弃未保存工作表探测结果 → **采纳** → 区分整表候选探测与草稿探测，解码并投影匹配工作表的 `reachable` RTT/kind，编辑后清零；补测 `r5_endpoint_table_probe_projects_results_and_invalidates_on_edit`。
  9. `[P2]` `client-odin/ipc/client.odin:1077` 实时快速切换缺少画板 03 现场清单入口 → **采纳** → 为已启用且 SPKI 有效的远端主机生成 `.Checklist` 快捷项（`badge=nil` 不填伪造计数）复用既有处理器；补测 `r5_quick_actions_projection_and_routing`。
  10. `[P2]` `client-odin/ipc/r5_state.odin:595,827` Mac 临时离线时无法关闭已启用的剪贴板同步 → **采纳** → 已配置的 macOS 主机在离线且已启用时允许关闭（总开关与已开子开关），开启与传输仍要求 `supported`；补测 `r5_offline_enabled_mac_clipboard_can_only_be_turned_off`。
  11. `[P2]` `client-odin/ui/r5_settings.odin:151` 布局尺寸字面量 `8`/`58` 绕过主题模块 → **采纳** → 迁入 `client-odin/ui/theme.odin`（`Settings_Host_Name_Gap` / `Settings_Unsupported_Right`），像素零变化。
  12. `[P2]` `rounds/round-05/round-05-ui.md:90,93` 原生剪贴板与正式 SSH 安装取消缺目标机证据 → **拆分处置** → ① 已在 ROG 上针对本地阻滞 TCP 端口补测真实 `hosts.bootstrap(progress=true)` 进入 step 1 后同连接 `hosts.cancel_bootstrap` 实时终止与连接恢复（不触碰 Mac 生产配置/服务）；② 原生 Win↔Mac 双向剪贴板复制粘贴/延迟渲染/敏感格式过滤与正式安装到生产主机，按本任务卡「验收/禁止」段明确归入待现场批次（不改生产状态、不污染现场剪贴板、不把未做当通过），不在无人模式越界执行。

### 第 2 轮（全量 `main...HEAD`，基线 `48af92f`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=48af92fa7950834f4eefac658a74c37910f53687`、`git status --porcelain` 均为空。
- **结论**：`findings: 8（high 6 / P2 2 / P3 0）` — 全部 8 条采纳并按最小修复整改。
  1. `[high]` `crates/ws-agent/src/main.rs:719,1950` / `registry.rs:1264` 并发修改剪贴板设置推进主机代次吞掉端点增量 → **采纳** → `set_clipboard` 不再推进主机结构代次（剪贴板继续独立校验租约）；补测 `clipboard_settings_do_not_swallow_in_flight_hosts_delta`。
  2. `[high]` `crates/ws-agent/src/policy.rs:238,317,741` 重启让热重载拒绝的含熄屏混合规则生效 → **采纳** → 启动读入的已启用含 `display_sleep` 规则记入 `unverified_sleep_rules`（不改磁盘），执行任意动作前须先通过 `sleep_targets_allowed` 实时全目标校验；补测 `startup_unverified_mixed_sleep_rule_waits_for_live_authorization`。
  3. `[high]` `crates/ws-agent/src/policy.rs:560,674` 禁用再启用仍执行禁用前选中的规则 → **采纳** → 在匹配规则的同一把锁内捕获规则代次并传给即时执行与防抖路径；补测 `matched_rule_generations_are_captured_before_sequential_execution`、`matched_debounced_rule_generation_is_captured_before_waiting`。
  4. `[high]` `crates/ws-agent/src/stream.rs:397,1194,2099` 升级后未清理旧无哈希托管目录里的明文 Moonlight 凭据 → **采纳** → 启动与无活跃会话关停时（`shutdown` 经 `spawn_blocking`）仅扫描一层带 `portable.dat` 常规标记且非重解析点/符号链接的托管目录及其非重解析点 `Moonlight Game Streaming Project` 子目录，清理 INI 与 `.bak`；补测 `startup_and_shutdown_cleanup_all_managed_portable_inis_only`。
  5. `[high]` `crates/ws-agent/src/main.rs:1593,1632` / `registry.rs:889` `hosts.check` 可能把旧信任身份 RTT 写给新身份 → **采纳** → 探测携带注册表主机代次，收尾在注册表锁内复核代次后再缓存与发布；补测 `hosts_check_discards_rtt_when_host_identity_changes_during_probe`。
  6. `[high]` `client-odin/ui/r5_endpoints.odin:46,215` 未指定 IP（`0.0.0.0` / `::`）可进入端点工作表 → **采纳** → 解析后拒绝 IPv4/IPv6 未指定地址，与后端 `check.rs` 严格对齐；补测 `r5_endpoint_addr_validation_rejects_invalid_drafts`、`test_endpoint_unspecified_draft_validation_preserves_input`。
  7. `[P2]` `crates/ws-agent/src/policy.rs:714` / `registry.rs:1268` 已删规则和主机 ID 永久占用代次表 → **采纳** → 改为仅存现存 ID + 全局单调递增计数器；补测 `rule_generations_track_only_current_rules_and_never_reuse_ids`、`host_revisions_ignore_clipboard_and_track_only_current_hosts`。
  8. `[P2]` `client-odin/ui/r5_settings.odin:102` 间距字面量 `8` 绕过主题模块 → **采纳** → 迁入 `client-odin/ui/theme.odin`（`Settings_Intro_Toggle_Gap`），像素零变化。

### 第 3 轮（整改 diff `48af92f..HEAD`，基线 `4d26e53`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=4d26e53c56ee1853a5780869bc77f07c611c74d5`、`git status --porcelain` 均为空。
- **结论**：`findings: 7（high 6 / P2 1 / P3 0）` — 全部 7 条采纳并按最小修复整改。
  1. `[high]` `crates/ws-agent/src/stream.rs:1164` / `main.rs:2329,2378` 第二个被拒实例与退出顺序可能误删在用 INI → **采纳** → `StreamManager` 通过安全标准库 `File::try_lock()` 独占托管目录锁 `.ws-agent.lock`，仅持有独占锁的实例执行启动与关停清理，且 `main.rs` 关停先停 `stream.shutdown()` 再释放管道；补测 `second_instance_without_dir_lock_never_cleans_first_instance_ini`。
  2. `[high]` `crates/ws-agent/src/stream.rs:453–465,506–535` 批量清理可能穿过 `moonlight_dir` junction 或误删非托管目录 → **采纳** → 校验 `moonlight_dir` 自身及逐级子路径与目标 INI/`.bak` 均非符号链接/重解析点、校验 `portable.dat` 内容精确为 `b"1"` 且 `canonicalize` 前缀在 `moonlight_dir` 内；补测 `cleanup_requires_exact_agent_portable_marker_contents`、`cleanup_skips_symlinked_managed_ini`、`cleanup_skips_junction_moonlight_root`（Windows）与 `cleanup_skips_symlinked_moonlight_root`（Unix）。
  3. `[high]` `crates/ws-agent/src/policy.rs:678–688,735–748` 启动授权查询期间亮屏/解锁无法取消熄屏规则 → **采纳** → `pending_display_off` 带单调 token 并在远端授权等待期间保留取消句柄，仅授权通过且未取消时才移除并执行；补测 `display_off_authorization_wait_remains_cancellable_by_wake_or_unlock`。
  4. `[high]` `crates/ws-agent/src/registry.rs:1303–1310,1448–1456` / `main.rs:735–769` 剪贴板切换重建 actor 后端点保存可能混发旧在线态 → **采纳** → `HostRegistry` 维护每主机有界 `actor_generation`，`finish_hosts_put_result` 在锁内先同步缓存 RTT，再按 `(host_revision, actor_generation)` 原子采样 `Hosts/Channels/Health` 并在 actor 更换时有界重采样；更新回归测试 `clipboard_settings_do_not_swallow_in_flight_hosts_delta`。
  5. `[high]` `crates/ws-agent/src/main.rs:1697–1727` / `registry.rs:579–593` 全量 `hosts.check` 单机变更吞掉他机结果 → **采纳** → 改为逐主机复核代次 `publish_for_matching_host_revisions`；补测 `hosts_check_publishes_unchanged_host_when_another_host_changes_during_probe`。
  6. `[high]` `crates/ws-agent/src/main.rs:1659–1723` 单机 RTT 变化导致用旧整行覆盖他机新状态 → **采纳** → 按主机缓存待发增量，仅发布自身 RTT 缓存确有变化且代次匹配的主机；补测 `hosts_check_emits_only_hosts_whose_cached_rtt_changed`。
  7. `[P2]` `client-odin/ui/mock_state_test.odin:113–121` 草稿保留测试未经过实际提交路径 → **采纳** → 在 `r5_endpoints.odin` 抽出生产提交辅助 `try_accept_endpoint_draft` 并在单测中真实触发断言不发射 `Endpoints_Add`、原输入保留且编辑器仍打开（`test_endpoint_draft_submission_preserves_rejected_input`）。

### 第 4 轮（整改 diff `4d26e53..HEAD`，基线 `9331192`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=93311922da4673a7c727cb74071de45229435005`、`git status --porcelain` 均为空。
- **结论**：`findings: 6（high 6 / P2 0 / P3 0）` — 全部 6 条采纳并按最小修复整改。
  1. `[high]` `crates/ws-agent/src/stream.rs:504,1264` / `main.rs:2377,2426` 首次启动缺 `moonlight` 目录未持锁 → **采纳** → `try_acquire_managed_dir_lock` 安全创建缺省目录后校验并加锁，配对/串流/切流/清理均以持锁为前置条件；补测 `first_instance_creates_and_locks_missing_dir_and_rejects_second_instance`。
  2. `[high]` `crates/ws-agent/src/main.rs:2540–2541` / `stream.rs:2155–2189` 关停清理期间仍可受理新启动 → **采纳** → 引入 `shutting_down` 原子关停门，关停入口第一时间拒接新配对/启动/切流并收束在途写路径后再停会话、清理 INI、最后释放目录锁；补测 `shutdown_blocks_pair_and_start_before_and_after_completion`。
  3. `[high]` `crates/ws-agent/src/stream.rs:480–500,605–634` 通用 `portable.dat` 不能证明目录归 agent 托管 → **采纳** → 写入专属标记 `.ws-agent-managed`，批量清理仅认专属标记或 `persisted.hosts` 已知历史配对目录名 + `portable.dat`；补测 `startup_and_shutdown_cleanup_all_managed_portable_inis_only`、`cleanup_requires_exact_agent_managed_marker_contents`。
  4. `[high]` `crates/ws-agent/src/policy.rs:496,581–592` 亮屏/解锁被 `report_master_state(Awake)` 挡在取消逻辑前 → **采纳** → 亮屏/解锁先立即取消待执行熄屏任务再上报远端状态；强化回归测试 `display_off_authorization_wait_remains_cancellable_by_wake_or_unlock`（保持 `Awake` 上报在途阻塞）。
  5. `[high]` `crates/ws-agent/src/registry.rs:608–640` / `main.rs:745–804` 端点保存可能混发不同 `ChannelStatus` 的 `Hosts`/`Channels`/`Health` → **采纳** → 单次读取 `ChannelStatus` 同时构造 `Hosts`/`Channels` 并推导 `Health`，发布前比对 `ChannelStateSnapshot` 变化即重采样；补测 `hosts_put_resamples_same_actor_status_before_publishing_hosts_channels_health`。
  6. `[high]` `crates/ws-agent/src/main.rs:1731–1770` / `registry.rs:645–660` 全量 `hosts.check` 未校验 `via_host` 依赖代次 → **采纳** → 逐主机核验自身与全部 `via_host` 依赖代次，跳过受影响主机、正常发布无关主机；补测 `hosts_check_skips_via_host_dependents_but_publishes_independent_host`。

### 第 5 轮（整改 diff `9331192..HEAD`，基线 `37c838a`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=37c838a735c171b57d9b61e48515b6602b1c6322`、`git status --porcelain` 均为空。
- **结论**：`findings: 5（high 5 / P2 0 / P3 0）` — 采纳整改 4 条（#1 / #3 / #4 / #5），#2 与 #3 互斥由主控按规则 9 裁定采纳 #3、历史无标记目录记 BACKLOG。
  1. `[high]` `crates/ws-agent/src/stream.rs:1605–1678,1968–1982,2271–2315` 关停可能漏停刚登记的配对会话并残留 INI → **采纳** → `shutdown()` 先设 `shutting_down` 再排空 `portable_lock`，重新枚举并循环停清全部会话，持锁清理 INI 后释放目录锁；补测 `shutdown_drains_pair_holding_portable_lock_before_cleanup`。
  2. `[high]` `crates/ws-agent/src/stream.rs:405–416,659–676,1326–1336` 新清理规则漏掉 `9331192` 含哈希无标记目录 → **不采纳（与 #3 互斥，记 BACKLOG）** → `9331192` 为本分支未发布中间提交，且 #3 已指出仅凭净化名与通用 `portable.dat` 放行存在误删用户文件风险（规则 9）；保留无专属标记目录不猜删，R4 历史崩溃遗留目录清理另记入 `rounds/BACKLOG.md`（P5）。
  3. `[high]` `crates/ws-agent/src/stream.rs:659–695,1326–1331` 已配对主机净化名 + `portable.dat` 启发式仍可能误删用户 INI → **采纳** → 彻底删除 `known_legacy_dirs` + `portable.dat` 启发式分支，批量清理严格只认 `.ws-agent-managed` 专属标记；补测 `startup_and_shutdown_cleanup_only_agent_marked_portable_inis`。
  4. `[high]` `crates/ws-agent/src/registry.rs:674–685` / `main.rs:795–821,1316–1359` 同一 Actor 在复核后释放 `watch` 读守卫导致 `Health` 回退 → **采纳** → `publish_if_host_and_actor_match` 保留 `watch::Ref` 读守卫至同步发布闭包返回后释放；补测 `publish_holds_watch_read_guard_until_sync_closure_returns`。
  5. `[high]` `crates/ws-agent/src/registry.rs:1035–1055` / `main.rs:1758–1783` `hosts.check` 代次门禁漏掉间接 `via_host` 依赖 → **采纳** → 沿 `via_host` 用显式栈与 `HashSet` 递归收集传递依赖代次并防环；补测 `check_hosts_revisions_include_transitive_via_host_dependencies`、`hosts_check_skips_transitive_via_host_dependents_but_publishes_independent_host`。

### 第 6 轮（整改 diff `37c838a..HEAD`，基线 `bd5e947`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=bd5e947a9acc326fcf0e7fb3fc1b8c906986a3f1`、`git status --porcelain` 均为空。
- **结论**：`findings: 4（high 1 / P2 3 / P3 0）` — 全部 4 条采纳整改并补充回归测试。
  1. `[high]` `crates/ws-agent/src/stream.rs:1612–1616,2237–2245,1437–1452` 配对准备失败和关停仍可删除无专属标记的用户 INI → **采纳** → 将全部便携 INI 删除路径（批量清理、逐主机异步清理、退出监听）统一收敛至 `remove_managed_portable_ini`，强制校验托管根、非符号链接/重解析点、`host_dir` 父级关系、`.ws-agent-managed` 专属常规标记与子目录 canonical 前缀；补测 `pair_failure_and_shutdown_preserve_user_ini_when_managed_marker_is_a_directory`。
  2. `[P2]` `crates/ws-agent/src/registry.rs:1038–1077` 全量诊断按目标重复保存传递依赖导致 $O(N^2)$ 无界分配 → **采纳** → 改为 $O(V+E)$ `CheckHostsRevisionSnapshot`（每台可达主机与直接 `via_host` 边各存一次），发布门禁用迭代反向 BFS 传播失效；补测 `check_hosts_revision_snapshot_propagates_transitive_staleness`、`check_hosts_revision_snapshot_is_linear_for_long_dependency_chain`。
  3. `[P2]` `crates/ws-agent/src/main.rs:4799–4831` 传递依赖回归测试依赖异步离线传播时序 → **采纳** → 移除对 `mac`/`arch` 即时探测 `BlockedByDependency` 的竞态断言，保留结果总数、`workstation` 探测及缓存/发布核心断言。
  4. `[P2]` `crates/ws-agent/src/registry.rs:2061–2086` `watch` 守卫回归测试在单线程运行时用 `sleep(100ms)` + `!is_finished()` 可能假通过 → **采纳** → `HostActorEntry` 直接保存 `watch::Receiver<ChannelStatus>`，单测改为多线程运行时下由独立 OS 线程执行并发状态写入的并发烟测（验证发布闭包期间写入未完成、返回后解除阻塞并生效）。

### 第 7 轮（整改 diff `bd5e947..HEAD`，基线 `c9bb9e8`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=c9bb9e82e7ce45e3b9958a23bfdff78c7b76f812`、`git status --porcelain` 均为空。
- **结论**：`findings: 3（high 2 / P2 1 / P3 0）` — 全部 3 条采纳整改并补充跨平台回归测试。
  1. `[high]` `crates/ws-agent/src/stream.rs:465,487,1626` 无专属标记主机目录若已有用户 `Moonlight.ini.bak` 且 `Moonlight.ini` 为目录，准备阶段先写标记后失败导致清理误删用户备份 → **采纳** → 写入任何标记或 INI 前先检查归属：无有效 `.ws-agent-managed` 标记且已存在 `Moonlight.ini` 或 `.bak` 时直接拒绝准备，不写标记不动既有路径；补测 `pair_failure_and_shutdown_preserve_unmanaged_backup_when_ini_path_is_directory`。
  2. `[high]` `crates/ws-agent/src/stream.rs:469,2500` 准备阶段仍可经符号链接/Windows junction 子目录写入明文私钥而退出清理跳过 → **采纳** → `prepare_host_portable_dir` 写入前按与清理一致的路径校验逐层检查托管根、`hosts`、主机目录与便携子目录（`ensure_safe_managed_dir` + canonical 前缀），遇符号链接/重解析点/非目录项立即拒绝；补测 `prepare_rejects_symlink_or_junction_portable_subdir_without_writing_ini`（覆盖 Windows junction 与 Unix symlink）。
  3. `[P2]` `crates/ws-agent/src/registry.rs:2110–2118` `watch` 守卫并发烟测不宜表述为与 OS 调度无关的写锁竞争确定性证明 → **采纳** → 保留并发烟测并修正单测注释、断言文案及本任务卡表述。

### 第 8 轮（整改 diff `c9bb9e8..HEAD`，基线 `b78f89f`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=b78f89f846165928131df9b0286b47f7034e9e94`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 2 / P2 0 / P3 0）` — 采纳整改 1 条（#2），#1 按威胁模型与规则 1/6/审查边界不采纳并记 BACKLOG。
  1. `[high]` `crates/ws-agent/src/stream.rs:543–550,574–575` 便携目录校验与原子写之间存在同用户进程级文件系统 TOCTOU 窗口 → **不采纳（记 BACKLOG）** → `ws-agent` 以当前用户无特权运行且独占 `.ws-agent.lock`，同用户进程原本即可直接访问 DPAPI `moonlight.state.dpapi` 与命名管道；彻底消除系统调用 TOCTOU 需引入目录句柄绑定写入/替换的新 `unsafe` FFI 或外部依赖，超出当前威胁模型及规则 1/6 与审查边界，已记入 `rounds/BACKLOG.md`（P5）。
  2. `[high]` `crates/ws-agent/src/stream.rs:503–536,570–575` 无归属标记时不该凭不存在检查认领已有目录 → **采纳** → `prepare_host_portable_dir` 改为独占 `create_dir(&host_dir)` 新建并先写 `.ws-agent-managed`（写失败清理空目录）；任何已存在目录只要缺少有效 `.ws-agent-managed` 常规标记即刻拒绝，不再认领；补测 `prepare_rejects_preexisting_empty_unmanaged_host_dir`。

### 第 9 轮（整改 diff `b78f89f..HEAD`，基线 `ca383c0`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=ca383c045865eaf0f398de832fb66f379278caa2`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 1 / P2 1 / P3 0）` — 全部 2 条采纳整改并补充回归测试。
  1. `[high]` `crates/ws-agent/src/stream.rs:459–476,496–519` 首次创建 `host_dir` 后、写标记前进程异常退出会残留无标记目录导致该主机无法再配对或串流 → **采纳** → 首次初始化改在 `.init-*` 临时 staging 目录写好 `.ws-agent-managed`、`portable.dat` 与空便携子目录（不写明文 INI）后原子 `rename` 到最终 `host_dir`，失败即清 staging；发布与复用统一走托管标记/子目录校验；补测 `prepare_staging_publish_never_leaves_unmarked_host_dir_and_subsequent_prepare_succeeds`。
  2. `[P2]` `crates/ws-agent/src/stream.rs:515–519,3231–3271` 符号链接/junction 回归测试未预置有效归属标记，实际先因缺标记返回未命中子目录校验 → **采纳** → 预置有效 `.ws-agent-managed` 标记并显式断言命中 `unsafe portable subdirectory`，保留外部目标无 `Moonlight.ini` 断言。

### 第 10 轮（整改 diff `ca383c0..HEAD`，基线 `4a9870b`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=4a9870b81295f01a797facca0fb1a754a942f681`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 1 / P2 1 / P3 0）` — 全部 2 条采纳整改并补充回归测试。
  1. `[high]` `crates/ws-agent/src/stream.rs:461–498,830–875` 初始化中断后已写归属标记的 `.init-*` 暂存目录不会被重启/关停回收 → **采纳** → 暂存目录改用 `create_new` + `sync_all` 仅写预期三项；在独占锁保护的 `cleanup_all_managed_portable_inis` 中新增 `remove_managed_staging_dir`，严格校验归属标记、路径安全与三项白名单（空子目录/`portable.dat`/`.ws-agent-managed`）后按固定顺序非递归回收，任何无标记或含额外内容目录原样保留；补测 `cleanup_reclaims_marked_staging_dir_only_when_contents_are_expected`。
  2. `[P2]` `crates/ws-agent/src/stream.rs:3241–3295` 孤儿暂存目录测试命名超出实际覆盖范围 → **采纳** → 重命名为 `orphaned_unmarked_staging_dir_does_not_block_prepare_and_is_preserved`，如实反映覆盖范围。

### 第 11 轮（整改 diff `4a9870b..HEAD`，基线 `a553fe3`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=a553fe38bd497145546c94306795139c8550cf9b`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 2 / P2 0 / P3 0）` — 全部 2 条采纳整改并补充双平台回归测试。
  1. `[high]` `crates/ws-agent/src/stream.rs:1084–1092` 合法主机 ID（如 `.init-mac`）的正式目录按 `.init-` 前缀被误判为暂存目录导致重启漏清明文私钥 → **采纳** → 暂存目录迁至同级 `moonlight_dir/staging/init-*`，批量清理分离扫描 `hosts/`（全量清 INI，不做前缀分流）与 `staging/`（严格白名单回收暂存目录）；补测 `cleanup_cleans_ini_for_host_id_starting_with_dot_init`。
  2. `[high]` `crates/ws-agent/src/stream.rs:928–943` 删除暂存目录返回非 `NotFound` 错误后已丢失 `.ws-agent-managed` 标记导致后续清理无法重试 → **采纳** → `remove_dir` 非 `NotFound` 失败时以 `create_new`（`write_new_staging_file`）不覆盖地恢复 `.ws-agent-managed` 标记，保留对无标记目录的严格校验；补测 `cleanup_restores_marker_and_retries_when_staging_remove_dir_fails`（覆盖 Windows 句柄占用与 Unix 只读父目录）。

### 第 12 轮（整改 diff `a553fe3..HEAD`，基线 `d34864b`，2026-12-04）

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=d34864b7e0aaf89371a3ae704ea3d769b0e118d8`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 2 / P2 0 / P3 0）` — 采纳整改 #1 及 #2 错误透出，特制 ACL 原语边界记 BACKLOG。
  1. `[high]` `crates/ws-agent/src/stream.rs:1133` `staging/` 扫描未限定 `init-*` 前缀可能回收用户复制到 `staging/backup` 的备份目录 → **采纳** → `MANAGED_STAGING_DIR_PREFIX = "init-"` 同时用于 `staging/` 扫描与 `remove_managed_staging_dir` 内部防线，`hosts/` 保持不做前缀分流；在 `cleanup_reclaims_marked_staging_dir_only_when_contents_are_expected` 中补充 `staging/backup` 保留回归断言。
  2. `[high]` `crates/ws-agent/src/stream.rs:937–953` 恢复 `.ws-agent-managed` 标记失败时错误被丢弃、特制 ACL 下无法同时保持非空与可删 → **采纳错误透出 + 原语边界记 BACKLOG** → 不再静默丢弃 `write_new_staging_file` 恢复错误，在返回错误中同时携带删除错误与恢复错误；定制 Windows ACL 同时允许删标记却禁止 `remove_dir` 与 `create_new` 属文件系统原语边界（最坏仅遗留 0 字节空目录且零凭据/用户数据风险），按审查边界记入 `rounds/BACKLOG.md`（P5）。

### 第 13 轮（整改 diff `d34864b..HEAD`，基线 `390af90`，2026-12-04）— 审查收口

- **执行器**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy）；审查前后核验 `HEAD=390af90c807bb8b0cca482a667902f5b35aeb40d`、`git status --porcelain` 均为空。
- **结论**：`findings: 1（high 0 / P2 1 / P3 0）` — **代码 0 findings、high 清零，达到收口标准**。
  1. `[P2]` `rounds/BACKLOG.md:138` 新增 ACL 边界条目误称「仅在权限恢复前残留」 → **采纳（纯文档修正）** → 按最小修复改为「可能残留一个不含文件的空目录；权限恢复后也不会自动清理」（未改代码；按 `AGENTS.md` 纯文档改动不再发复审）。

## 实测与现场批次

- 批次 1（PR #6 剪贴板，隔离工作树）：ROG `cargo test -p ws-agent --locked clipboard` 33/33 通过、`cargo clippy -p ws-agent --all-targets --locked -- -D warnings` 通过、`git diff --check` 通过；Mac mini 隔离 `/tmp/ws-r5-ui-1796260635-r5batch` `cargo test -p ws-daemon --lib --locked clipboard` 18/18 通过。
- 批次 2（PR #5 串流与剪贴板复审收紧，ROG）：`cargo fmt --all` 通过；`cargo test -p ws-agent --locked stream` lib 12/12 通过且 main 命中 1/1 通过；`cargo test -p ws-agent --locked clipboard` 33/33 通过；`cargo test -p ws-agent --locked win32::atomic` 4/4 通过；`cargo clippy -p ws-agent --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过。
- 批次 2 整改返修（串流配对/停止/退出锁序与便携 INI 清理，ROG）：`cargo fmt --all` 通过；`cargo test -p ws-agent --locked stream` lib 12/12 通过且 main 命中 1/1 通过；`cargo clippy -p ws-agent --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过。剪贴板与 atomic 文件未改动，未重复对应测试。
- 批次 3（BACKLOG P1 #4 显示器删除 delta，ROG）：`cargo fmt --all` 通过；`cargo test -p ws-agent --locked --bin ws-agent delta_tests` 10/10 通过；`cargo clippy -p ws-agent --bin ws-agent --tests --locked -- -D warnings` 通过；`git diff --check` 通过。

- 批次 4（策略启停与实时隐私/现场清单，隔离工作树）：ROG `cargo fmt --all` 通过；`cargo test -p ws-proto --locked --test protocol` 78/78 通过；`cargo test -p ws-agent --locked policy` lib 7/7 通过且 main 命中 1/1 通过；补充 `cargo test -p ws-agent --locked --bin ws-agent delta_tests` 11/11 通过；`cargo clippy -p ws-agent -p ws-proto --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过。Mac mini 隔离 `/tmp/ws-r5-ui-1796260635-r5batch` 已按 HEAD archive + 当前 diff 重建并复用 target，`cargo test -p ws-daemon --lib --locked rpc::host` 3/3 通过。整改返修（隐私同会话校验、同配置 reload 不取消防抖、动作间禁用复查）：`cargo fmt --all` 通过；`cargo test -p ws-agent --locked policy` lib 8/8 通过且 main 命中 1/1 通过；`cargo clippy -p ws-agent --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过。未标记完成或审查完成。
- 批次 5（有界脱敏 `events` 状态，隔离工作树）：捕获源为信道上线/离线/Active 端点切换、远端 `DisplayChanged`、完成且已记录的剪贴板接收/发送元数据、策略规则触发选择、bootstrap 完成并确认已配置主机后的 `host_added`、配置回滚告警；不创建 recurring task，事件仅保存在 agent 内存的新到旧 64 条有界环，UI 重连后经快照重放。ROG `cargo fmt --all` 通过；`cargo test -p ws-proto --locked --test protocol` 79/79 通过；`cargo test -p ws-agent --locked --bin ws-agent delta_tests` 12/12 通过；`cargo test -p ws-agent --locked --lib clipboard` 33/33 通过；`cargo clippy -p ws-agent -p ws-proto --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过（exit 0）。未标记完成或审查完成。

- 批次 6（SSH bootstrap 同连接进度与取消，隔离工作树）：`hosts.bootstrap` 增加 opt-in `progress`，进度仅含固定 step 0–7 与请求关联 id，不写远端 stdout/stderr、指纹、主机或路径；同连接在途时仅允许 `hosts.cancel_bootstrap`，省略 id 只取消本连接任务，断连/shutdown 请求普通取消与尽力 rollback（连接清理至多 30 s）。进度通道每任务 8 帧、服务最多 16 条本地连接，无新增 recurring task、轮询定时器或额外网络任务。ROG `cargo fmt --all` 通过；`cargo test -p ws-proto --locked --test protocol` 80/80 通过；`cargo test -p ws-agent --lib --locked bootstrap` 10/10 通过（含 progress/cancel/disconnect 与 invalid target 安全进度）；`cargo test -p ws-cli --locked` 8/8 通过；`cargo clippy -p ws-agent -p ws-cli --all-targets --locked -- -D warnings` 通过；`git diff --check` 通过（exit 0）。未进行真实 SSH、生产/Mac 访问，跨机真实 SSH/rollback/dry-run 未执行，未标记完成或审查完成。首次定向返修（取消作用域、连接关停与两类 listener failure 汇聚有界等待、收尾探测 bind-aware 出口）已实施：ROG `cargo fmt --all` 通过；`cargo test -p ws-agent --lib --locked local_ipc::tests` 9/9 通过（含半帧进度交错、late no-id false、ephemeral named pipe shutdown 等）；`cargo test -p ws-agent --lib --locked bootstrap::tests` 7/7 通过；`cargo test -p ws-agent --lib --locked check::tests` 3/3 通过；`cargo clippy -p ws-agent -p ws-core --all-targets --locked -- -D warnings` 通过；`git diff --check` exit 0。独立审查仍 pending。

- 批次 7（2A mock-only 画板 03/04/05/06/09，隔离工作树）：实现并返修 03 Switcher、06 剪贴板设置、04 SSH 引导、05/09 端点与现场清单的固定样例视图；不触碰真实 SSH、剪贴板 payload、IPC、Rust、硬件或配置。返修后 04 使用响应式目标/checkbox、连续 0–7 进度、主机指纹确认卡、固定安全摘要、纵向滚动_extent 与固定 footer；05/09 使用数据驱动 draft probe、动态序号、横向 table scrolling、右侧裁剪标题/badges、Active accent pill、动态 onsite ready/total 与 scoped copy id。ROG `powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./client-odin/build.ps1 -Diagnostics` 通过（0 警告 / 0 错误）；`odin test client-odin/ui -collection:wsui_deps=client-odin/out/odin` 7/7 通过（含 endpoint reorder/add-owned、reject 后 retry、altered binding 不沿用绿色 sample probe）；`git diff --check` exit 0。已生成 light/dark mock capture：`r5-2a-ssh-*`、`r5-2a-endpoints-*`、`r5-2a-endpoint-add-*`，并以 diagnostics-only `--capture-size 900 650` 生成 `r5-2a-ssh-small-light` / `r5-2a-endpoints-small-light` 证明窄窗口纵向与 table 横向滚动；截图仅位于 ignored `client-odin/out/diagnostics`。未记录 2A 收口 SHA，独立审查仍 pending。

- 批次 8（2B 第一绑定切片，隔离工作树）：仅在 Odin CBOR fixtures / `test_send_fn` 下接入 clipboard settings 与元数据、policies 普通切换、有界脱敏 events、03 quick actions、06 Settings privacy permission；不包含真实 SSH/endpoint wiring，远端熄屏授权仍未 shipped，live tests pending，不声明端到端通过。
- 批次 9（2B 后端支撑，ROG 隔离 target）：部署指定引导包目录、只读候选端点 `hosts.check`、只读 `policy.check_enable` 已按补充契约实现。`ws-proto` 协议 80/80、`ws-cli` 8/8、构件相关 3/3、候选探测 1/1、熄屏授权 1/1 通过；`ws-agent`/`ws-proto`/`ws-cli` 全目标 Clippy `-D warnings` 通过。端点测试证明未写盘，熄屏测试覆盖预检后撤销权限仍拒绝启用。未执行真实 SSH、远端探测、配对或熄屏。
- 批次 10（2B 客户端，转入无人值守）：SSH 请求、进度、指纹确认及同连接取消接线；最后一轮 SSH 修正的 IPC fixtures 25/25 通过，尚未重新构建该版本。随后只编辑文件：熄屏预检仅在概览显示策略卡时逐条读取，不做定时轮询，不在 Windows 改远端权限；回包须匹配规则与请求。离开再进入概览可重新检查授权。预检和新增回归尚待构建／测试；未接端点编辑，未做实机验收或独立审查。
- 无人值守取舍：端点先做只读链路；绑定下拉仅使用「自动」和已配置的值，不从样例推断本机地址。保存前须由 agent 核验表单打开时的主机锚点和端点基线，避免覆盖其他客户端的新配置。这两项已分开记入 `rounds/BACKLOG.md`。不启动终端、实机操作或审查执行器，不跳过后续验收门禁。
- 候选探测编码保留已配置的 `via_host` / `bind_local_ip`，只接受含 `candidate_checked=true`、目标主机与候选 ID 匹配的结果；非 `reachable`、无 RTT 或旧版 agent 回包都不会显示绿色 RTT。该编码与回归夹具已编辑，尚未运行；这不是端点实机验收。
- 端点只读界面草稿：画板 05／09 已接主机身份、现有端点、经由／绑定选择和测试按钮。探测未保存的组合不写盘；保存、接受与拖拽在新保存契约生效前保持禁用。该切片未构建或运行。
- 现场清单数据边界：现有 `host.privacy_status` 返回待处理项，不返回清单总项数，不能用缺项或空列表推导通过率。先接只读重新检查与服务端真实待处理项；总数未知时保留现有进度位置但不填样例数字。复制仅开放有明确白名单的指令，不把远端返回的描述当命令执行或复制。
- 批次 11（`hosts.put_endpoints` 端到端闭环 + `build.ps1` 修复 + Mac 跨平台门禁，主控接手后由 `pi` `step-5 (max)` 实施）：
  - 后端（`ws-proto` / `ws-agent` / `ws-daemon`）：按 `02` 第 401/433 行实现 `hosts.put_endpoints`，支持探测前/提交前双次校验打开表单时的 SPKI 与端点基线、探测使用显式 `bind_local_ip` 且不提前登记临时绑定、原子写盘与 Actor 热协调并复用 `Hosts`/`Channels`/`Clipboard`/`Health` delta；`ws-daemon` 目录内返回 `not_supported`；修复 `local_ipc.rs` 测试辅助 `with_cleanup` 在非 Windows 下的 `#[cfg(windows)]` 门控。
  - 前端（`client-odin/ipc/`）：接入 `hosts.put_endpoints` 编解码与完整端点编辑会话（`baseline_endpoints` / `working_endpoints` 拖拽重排、新增、编辑态候选探测、保存防重入、失败绝不回退 `hosts.put`、成功刷新基线、运行时 RTT/role 仅在配置一致时投影、关闭彻底释放零内存泄漏）；`client-odin/ui/` 未做任何布局或主题 token 改动。修复 `client-odin/build.ps1` 中 `Select-Object -First 1` 管道早停导致全新 PowerShell 进程 `$LASTEXITCODE` 为 `$null` 的问题。
  - **ROG 门禁与构建（`CARGO_TARGET_DIR=D:\target-r5-ui`）**：
    - `scripts/validate.sh` **7/7 全通过**（`fmt` / `clippy -D warnings` / `cargo test --workspace --locked` 345 passed / `cargo deny check` ok / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）；
    - `odin test client-odin/ipc -collection:wsui_deps=client-odin/out/odin` **36/36 通过（0 内存泄漏）**；
    - `odin test client-odin/ui -collection:wsui_deps=client-odin/out/odin` **7/7 通过（0 内存泄漏）**；
    - `client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 警告 / 0 错误**；`dumpbin /imports` 与 `/directives` 验证静态 CRT（`LIBCMT`，无 `VCRUNTIME140` / `MSVCP140` / `ucrtbase`）；
    - `ws-ui.exe --mock --smoke-recovery` **10/10 通过**（`exit_code=0`，`font=msyh`，`handles=1052` 全程恒定无泄漏，`private` 83.3 MB → 85.8 MB 稳定）。
  - **Mac mini 隔离门禁（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`，不碰生产 `7443`）**：
    - `cargo clippy --workspace --all-targets --locked -- -D warnings` 通过；
    - `cargo test --workspace --locked` 全通过（`ws-agent` 69+2、`ws-cli` 8、`ws-core`、`ws-daemon` 含 `dispatch` 16、`ws-proto` 6+80，0 failed）。
  - **双机隔离实测与抓图（ROG `--root D:\target-r5-ui\e2e-r5-live --pipe-suffix r5-live-e2e` ↔ Mac mini 隔离 `/tmp/ws-r5-e2e-mac` 端口 `17446`，生产 `7443` PID `1257` 全程未触碰）**：
    - 画板 01–06、09 浅/深色 12 张 mock 抓图 + 真实联调主窗口浅/深色 live 抓图（`--wait-snapshot`，`288 ms` / `290 ms`，2520×1575 @ 175% DPI）全部生成并校验像素非空（产物位于 gitignored `client-odin/out/diagnostics/r5-captures/`）；
    - 双机雷电信道 `Active`（`10.0.0.2:17446`）；剪贴板设置与普通策略开关落盘并在重启 `ws-agent` 后保持一致；远端未授权 `allow_remote_display_sleep=false` 时 `policy.check_enable` 返回 `allowed=false`、`policy.set_enabled(true)` 返回 `not_supported`；
    - 只读候选端点探测（`candidate_checked=true`，`tb=1ms` / `lan=1ms`，`hosts.toml` 未变）+ `hosts.put_endpoints` 热协调原子落盘成功 + 过时基线二提交返回 `invalid_params` 且 `hosts.toml` 不变；
    - SSH 引导：`dry_run=true, progress=true` 按序返回安全步骤 `[0, 1, 2]`（`dry_run_ok`，无原始输出泄漏）；选项注入 `-oProxyCommand=calc` 在 step `0` 拒绝；空闲 `hosts.cancel_bootstrap` 返回 `cancelled=false`；
    - 规则 7/8 负向检查：`--agent-exe cmd.exe` 拒连超时退出（未生成 BMP）；双机隔离日志零私钥 / PIN / `pairing_id` / 剪贴板正文泄漏；测试结束后已按精确 PID 停进程并清理双机临时目录。
  - **第 1 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **353 passed**，含全部 11 项整改新增回归单测）；`odin test client-odin/ipc` **40/40（0 泄漏）**、`odin test client-odin/ui` **7/7（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 警告 / 0 错误**；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` 75+2、`ws-cli` 8、`ws-core`、`ws-daemon`、`ws-proto` 6+80，0 failed）；
    - ROG 隔离 SSH 在途取消实测（本地阻滞 TCP 端口 `127.0.0.1:57779`，`--root D:\target-r5-ui\e2e-ssh-cancel --pipe-suffix r5-ssh-cancel`）：`hosts.bootstrap(dry_run=true, progress=true)` 按序推送安全步骤 `[0, 1]`，进入 step 1 并接受连接后同连接发送 `hosts.cancel_bootstrap {}`，返回 `cancelled=true`，`hosts.bootstrap` 在 `0 ms` 内返回 `status=cancelled`（仅含安全阶段摘要），同连接后续 `hosts.list` 正常恢复，零残留进程、未触碰 Mac 生产配置。
  - **第 2 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **361 passed**）；`odin test client-odin/ipc` **40/40（0 泄漏）**、`odin test client-odin/ui` **8/8（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 警告 / 0 错误**；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` 81+2、`ws-cli` 8、`ws-core`、`ws-daemon`、`ws-proto` 6+80，0 failed）。
  - **第 3 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **368 passed**，含 Windows junction 回归）；`odin test client-odin/ipc` **40/40（0 泄漏）**、`odin test client-odin/ui` **8/8（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 警告 / 0 错误**；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` 86+2 含 Unix symlink 回归、`ws-cli` 8、`ws-core`、`ws-daemon`、`ws-proto` 6+80，0 failed）。
  - **第 4 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **371 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（0 failed）。
  - **第 5 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **374 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（0 failed）。
  - **第 6 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **376 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（0 failed）。
  - **第 7 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **378 passed**，含 Windows junction 回归）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 94/94 含 Unix symlink 回归，0 failed）。
  - **第 8 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **379 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 95/95，0 failed）。
  - **第 9 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **380 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 96/96，0 failed）。
  - **第 10 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **381 passed**）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 97/97，0 failed）。
  - **第 11 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **383 passed**，含 Windows 目录句柄占用恢复标记重试回归）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 99/99，含 Unix 只读父目录恢复标记重试回归，0 failed）。
  - **第 12 轮审查整改后复测（2026-12-04）**：
    - ROG：`scripts/validate.sh` **7/7 通过**（`cargo test --workspace --locked` **383 passed**，含 `staging/backup` 保留断言）；`git diff --check` 通过；
    - Mac mini 隔离副本（`/tmp/ws-r5-ui-verify`，`CARGO_TARGET_DIR=/tmp/ws-r5-ui-target-r5`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告、`cargo test --workspace --locked` 全通过（`ws-agent` lib 99/99，0 failed）。
  - **待现场批次项（未做不宣称通过）**：原生 Win↔Mac 双向文本/图片实际复制粘贴与延迟渲染、敏感格式实机剪贴板条目过滤、正式 SSH 安装到目标机的在途取消/回滚、传输峰值 RSS 实测、托盘交互与跨 DPI 拖动目视确认。

单项针对性整改两次仍失败则写 `BLOCKED.md` 并停止该验收，不降低标准。
