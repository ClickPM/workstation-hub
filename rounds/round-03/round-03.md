# Round 03 — `ws-agent` + `ws.exe`（Windows 主控端）

<!-- 保存为 rounds/round-03/round-03.md；该轮其他管理产出放同一目录。 -->

> 状态：已完成（2026-12-02，合入 main）　里程碑：M1-③　分支：`round-03`（独立 worktree，路径 `D:\variFlight_work\ws-r3`）　基线：`main` = `408567c`　PR：[#4](https://github.com/ClickPM/workstation-hub/pull/4)

## 角色（由所有者指定；空着就先问，不自选）

- 主控：Antigravity 主会话 / `Gemini 4 Neon (XHigh)`（所有者指定 2026-12-02）：写任务卡与任务书、核实回报、判定审查结论、维护进度表与台账、推送并开 PR；**不写产品代码**。
- 开发者：Antigravity 开发子 agent（Swarm worker `dev`）/ `Gemini 4 Neon (XHigh)`（所有者指定 2026-12-02）：在 `D:\variFlight_work\ws-r3` 按任务书编码、跑门禁与实测、提交（不推送）。
- 审查者：Antigravity 只读审查子 agent（每次审查新开独立 `invoke_subagent`，`EnableWriteTools: false`）/ `Gemini 4 Neon (XHigh)`（所有者指定 2026-12-02）。
- **独立性说明**：本轮开发、审查均为 Gemini 4 Neon，以子 agent 隔离保证独立性，所有者 2026-12-02 指定；已登记到 [`docs/review-workflow.md`](../../docs/review-workflow.md) § 2。每次审查新开只读子代理，不进入共享 swarm 看板，看不到开发子 agent 的对话与回报，审查前后核对 `git status --porcelain`。
- **额度受限 / 异常记录**：2026-12-02 17:09:56，worker `dev`（`ed1ca695`）在交付物 C 已提交（`0703435`）、Mac 与 Arch 远程验证执行完毕之际被系统报 `NOT_FOUND (code 404): Requested entity was not found` 中止（非 quota 报错，当时剩余额度 96%）；主控核实提交完整与三机无锁残留后，将在第三批另行新建隔离开发子 agent 接续。

## 目标

按 [`ROUNDS.md`](../../ROUNDS.md) § 1 R3 与 [`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) M1-③ 在 Windows（ROG `CKROG14AIR`）落地 `ws-agent.exe` 与 `ws.exe`（控制面闭环主控端：Win32 感知、本地 DDC、运行期出口网卡分类与雷电热备、Host 注册表唯一写者 + Actor 差量协调、策略引擎 3 条核心规则、加固版 SSH 引导、`ws-local` 命名管道服务与同构 CLI），并补齐 CI Windows 门禁、BACKLOG P4/P5 遗留项与跨端 `edid_hash` 一致性。

## 前置

- **Phase 0′ 实验结论（规则 11）**：`G1-SNS`、`E8`、`E13`、`E15` 及 `E1`、`E4`、`E5` 结论均已入库（R0，2026-12-01）。实现严格遵循各记录「结论」段（如 `PowerRegisterSuspendResumeNotification` 传 `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS`、忽略注册即首次回调、Windows DDC `0x60` 读回标 `active_only`、禁止沿用旧仓库改路由表的行为等），不直接拷贝 spike 代码进 `crates/`。
- **上游轮次与基线**：R1（`cc0b18c`）、R2（`5061cb5`）与 PR #3（`408567c`，Mac HDMI `vcp_readback` 改 `active_only`）已合入 `main`。
- **阶段 A 环境门实测（2026-12-02，ROG `CKROG14AIR`）**：
  - **工具链**：`rustc 1.98.1 (48a229cea 2026-09-01)`、`cargo 1.98.1`、`cargo-deny 0.22.2`（用户态装于 `%USERPROFILE%\.cargo\bin\cargo-deny.exe`）、MSVC VS 2022 Build Tools、Git Bash 5.2.37（`C:\Program Files\Git\bin\bash.exe`）、Python `C:\Python314\python.exe`、`gh` 已登录 `ClickPM`（ADMIN）、`OpenSSH_for_Windows_9.5p2`、`CARGO_TARGET_DIR=D:\target`、`core.autocrlf=true`。
  - **另两台机器**：`ssh mac`（Darwin arm64 `ClcikdeMac-mini.local`，`dev.workstationhub.daemon` 运行中 pid 1257）、`ssh 130`（Linux x86_64 `archlinux`，`ws-daemon` active），三机均无 `.ws-dev-*.lock` 残留。
  - **桌面拓扑**：在线——`以太网 4`（`USB4(TM) P2P Network Adapter`，Up 20 Gbps，`10.0.0.1/24`，ifIndex 15，`Find-NetRoute -RemoteIPAddress 10.0.0.2` 直走 `以太网 4`）；`WLAN`（Up 573.5 Mbps）；`XMI27A1`（Mi Monitor）经 USB‑C 接入。
  - **CPU 与 BACKLOG P5 重算**：ROG 为 `AMD Ryzen 9 8945HS w/ Radeon 780M Graphics`（8 物理核 / **16 逻辑处理器**）。按 `ws-proto` 现行 `HashSet<&str>` 顶层键去重，1 MiB 病态帧最坏临时内存 = `16 × (1 + 4.25) = 84.0 MiB > 80 MB`（超出规则 12 传输/峰值预算），故本轮须按 BACKLOG P5 最小修法先改 `02 § 1.5` 限制请求信封顶层键数上限（32），再改 `ws-proto`。
  - **跨端 `edid_hash` 实测发现**：ROG USB‑C 读 `XMI27A1` 基本块 `EDID[12..16] = 13 00 00 00`（原 `EDID[8..18]` 算法得 `xmi27a1-e169ae8480f24a3f`），与 Mac HDMI `EDID[12..16] = 12 01 00 00`（`xmi27a1-9a5e19b758511d6b`）不一致；但 `0xFF` ASCII 序列号描述符 `"5877500079568"` 两端逐字节一致（见裁定门 #3）。

## 裁定门

<!-- 每项写成「问题 + **加粗推荐项** + 备选 + 一句理由」，整批问所有者；无推荐项的不裁定不开工。裁定结果写回对应文档，这里只标「已裁定（<日期>）」。 -->

| # | 问题 | 推荐 | 备选 | 理由 | 状态 |
|---|---|---|---|---|---|
| 1 | 本轮主控 / 开发者 / 审查者 | —（所有者指定） | — | 2026-12-02 指定全由 Gemini 4 Neon (XHigh) 在 Antigravity 内完成，子 agent 隔离开发与只读审查 | 已裁定（2026-12-02），见「角色」 |
| 2 | BACKLOG「撤销 ws 信任时是否连带取消该主控端在 Sunshine 里的配对」（影响 `ws hosts remove` 语义） | —（**无推荐项**） | ① 只撤销 ws 信任与配置，不碰 Sunshine 配对；② 连带取消该主控端在 Sunshine 中的配对（需在 02 新增配对记录与 unpair RPC） | 涉及信任撤销后是否保留旧串流权限的安全与产品取舍，不替所有者决定；裁定前 `ws hosts remove` 先只做移除主机配置、撤销本地锚定与 Actor 优雅退出 | **已裁定（2026-12-02，不取消 Sunshine 配对：仅撤销 ws 信任与配置，已归档 BACKLOG-CLOSED）** |
| 3 | `XMI27A1` 跨端 `edid_hash` 不一致（02 § 3.2 待核对项实测推翻） | **先改 `02 § 3.2` 并把 `edid_hash` 算法收进 `ws-proto` 共用**：身份字段改用 `manufacturer(8..10) + product(10..12) + week/year(16..18)` + 优先取 `0xFF` ASCII 序列号描述符（去首尾空白），无 ASCII 序列号时回退 `EDID[12..16]`；同步更新 `ws-daemon` 与 `ws-agent` | 保留 `EDID[8..18]`，在 `displays.toml` 为每个输入口单独配置 `edid_hash` | 02 § 3.2 明确约定不一致时先改契约再改两端，优先取 `0xFF` ASCII 序列号可让 `XMI27A1` 在 Win/Mac 产出完全一致的 24 字符 `edid_hash` | 已裁定（2026-12-02，按推荐） |
| 4 | 现场批次怎么安排 | **凡需人在场操作/目视的场景（拔插雷电线 20 次、实际切走显示器输入、SSH 未知主机密钥人工核对、锁屏/睡眠/重启感知、UAC/弹窗，以及并入的 R2 现场批次第 2 项虚拟屏目视）统一跳过并攒入本卡「现场批次」；单测/模拟/只读实测照常完成** | 分批打断所有者现场验证 | 遵循所有者「统一攒批、不中断编码」指示 | 已裁定（2026-12-02，按推荐） |
| 5 | SSH 引导验收如何避开 Mac / Arch 已运行的 7443 服务及回滚 | **在 `ws-daemon` 补齐 04 § 1.1 第 6 步所需的 `ws-daemon net list --json`；SSH 引导全流程实测走隔离测试前缀 + 临时端口（如 `17443`，不碰 `7443` 生产服务与既有安装目录），验证投递/校验/安装/信任交换/端点生成/取消与回滚；对 `7443` 在运服务只做跨机联调（测完清测试信任项）；若按 #3 与 `net list` 需原地更新已安装 `ws-daemon`，按 R2 五步法持 `~/.ws-dev-7443.lock` 备份旧版升级并保留 `.bak` 回滚** | 停掉 `7443` 生产服务直接覆盖重装做引导测试 | 既实测全链路与失败回滚，又不破坏 R2 已验收的生产服务 | 已裁定（2026-12-02，按推荐） |
| 6 | Windows 提权边界 | **产品代码（`ws-agent.exe` / `ws.exe`）与测试全程以当前普通用户运行（规则 7），不改防火墙/路由/网卡/`HKLM`/计划任务；命名管道用当前用户 SID 的 DACL，身份密钥用用户范围 DPAPI；仅允许用户态无提权安装 `cargo-deny@0.22.2` 到 `%USERPROFILE%\.cargo\bin`，需提权的步骤一律列给所有者** | 测试临时提权 | 严格遵守规则 7 与环境限制 § 5 B | 已裁定（2026-12-02，按推荐） |
| 7 | GitHub 授权范围 | **参照 R1/R2，授权主控推送 `round-03`、开草稿 PR、查看/重跑 CI、逐条回复 Devin Review 评论；审查收口且 CI 全绿后，先请所有者确认再 `gh pr ready` 与 `gh pr merge --merge` 合入 `main`** | 每次 push / 重跑 CI 均单独请示 | 兼顾推进效率与所有者对合并 `main` 的最终控制 | 已裁定（2026-12-02，按推荐） |
| 8 | `ws-cli` 遵守规则 6（`#![forbid(unsafe_code)]`）实现 02 § 4.1 命名管道服务端进程校验 | **`crates/ws-agent` 增加带默认 feature `"agent"` 的 `lib.rs`，把 Windows 命名管道客户端安全封装（取当前用户 SID + 连接管道 + `GetNamedPipeServerProcessId` / `QueryFullProcessImageNameW` 校验）放在规则 6 允许的 `crates/ws-agent/src/win32/ipc/`；`ws-cli` 在 Windows 下以 `default-features = false` 仅依赖该封装，保持 `#![forbid(unsafe_code)]` 且不引入 agent 网络/业务依赖** | 申请放宽规则 6 允许 `ws-cli` 写 `unsafe`；或放弃服务端映像路径校验 | 同时满足规则 6、02 § 4.1 与 `ws.exe` 轻量性 | 已裁定（2026-12-02，按推荐） |

## 交付物

**A. CI Windows 门禁 + BACKLOG P4 / P5（第一批）**
- `crates/ws-core/tests/unit.rs`：给仅 Unix 的 `Identity::load_or_create` 测试加 `#[cfg(unix)]`（修 BACKLOG P4）。
- `.github/workflows/ci.yml`：Windows job 补齐 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`（覆盖 `ws-agent`、`ws-cli`）。
- `docs/architecture/02-protocol-and-ffi-spec.md` § 1.5（先改契约，规则 4）+ `crates/ws-proto/src/wire/rpc.rs`：限制请求信封顶层键数上限为 `32`（修 BACKLOG P5，防 16 核并发解码超 80 MB）。

**B. 契约补全与跨端共用（先改 `02`，规则 4）**
- `docs/architecture/02-protocol-and-ffi-spec.md` § 3.2 + `crates/ws-proto`：`edid_hash` 改为优先使用 `0xFF` ASCII 序列号描述符（裁定门 #3），收进 `ws-proto` 供 `ws-agent` 与 `ws-daemon` 共用；同步 `crates/ws-daemon/src/display.rs`。
- `docs/architecture/02-protocol-and-ffi-spec.md` § 4.1：补全 `ws-local` 本轮方法（`hosts.*`、`channel.force`、`display.*`、`policy.*`、`trust.*`）的 params / result 与 `state_snapshot` 五节结构；标明 `stream.*`（R4）、`clipboard.*`（R5）、`trust.pair_open`（R6）在 R3 返回 `not_supported`。
- `crates/ws-daemon/src/cli.rs`：补齐 `04 § 1.1` 第 6 步所需的 `ws-daemon net list --json`。

**C. `ws-agent` Win32 平台层（`crates/ws-agent/src/win32/`，规则 6 唯一允许 `unsafe` 位置，每处带 `// SAFETY:`）**
- `crates/ws-agent/src/win32/dpapi.rs`：Windows 本机 Ed25519 身份密钥 DPAPI（用户范围）加密持久化与原子落盘（不覆盖已有密钥，规则 8 / 9）。
- `crates/ws-agent/src/win32/sensors.rs`：隐藏顶层窗口（`WS_OVERLAPPEDWINDOW`，**非** `HWND_MESSAGE`）接收 `WM_WTSSESSION_CHANGE`、`GUID_CONSOLE_DISPLAY_STATE` / `GUID_LIDSWITCH_STATE_CHANGE`（首次注册回调仅初始化不触发策略）、`PowerRegisterSuspendResumeNotification`（传 `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS`）、`CM_Register_Notification`（MONITOR / USB_HUB / USB_DEVICE）、`NotifyIpInterfaceChange` / `NotifyUnicastIpAddressChange`（处理 `Row == NULL` 初始通知，按关心 LUID 过滤）与独立 STA 线程 `INetworkListManagerEvents`；退出时完整注销所有句柄。
- `crates/ws-agent/src/win32/egress.rs`：`GetBestInterfaceEx` + `MIB_IF_ROW2` 实现 `ws_core::channel::NetEnvironment`，按运行时出口网卡判 `usb4_tb | wired | wifi | other` 与 `not_reachable_from_here`（无直达子网接口时即使默认路由可达也判 `not_reachable_from_here`）。
- `crates/ws-agent/src/win32/ddc.rs`：`dxva2.dll` 枚举显示器 + 注册表读 EDID 计算共用 `edid_hash` + `GetVCPFeatureAndVCPReply` / `SetVCPFeature`，Windows 一路 `vcp_readback = active_only`（E13：非当前源报 `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND`）。
- `crates/ws-agent/src/win32/ipc/`：命名管道 `\\.\pipe\workstation-hub.<用户SID>` 服务端（仅当前用户 SID 的 DACL、`PIPE_REJECT_REMOTE_CLIENTS`、`FILE_FLAG_FIRST_PIPE_INSTANCE`）与客户端安全连接封装（供 `ws-cli` 以 `default-features = false` 复用，含 `GetNamedPipeServerProcessId` + `QueryFullProcessImageNameW` 映像路径校验）。
- `crates/ws-agent/src/win32/atomic.rs`：原子落盘辅助（`hosts.toml.tmp` → `FlushFileBuffers` → `.bak` → `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，共享冲突重试 5×100ms，失败回滚）。
- `crates/ws-agent/src/win32/crash.rs`：panic hook + `SetUnhandledExceptionFilter` → 日志与 minidump（不记密钥，规则 8）。

**D. `ws-agent` 核心子系统（`crates/ws-agent/src/`，零 `unsafe`）**
- 运行时：Tokio `worker_threads(2)`，全部通道有界（规则 12），空闲零高频轮询。
- Host 注册表（`registry.rs`）：唯一写者、Schema 校验（`ws-proto::config::hosts`）、原子落盘与 `.bak` 回滚、文件监视手工编辑（校验通过热生效、失败回滚并发通知）、Host Actor 差量协调（每台主机独立 Tokio 任务，不共享锁；新增 / 移除或禁用先取消传输 + `LeaseDisarm` + 优雅退出 / 端点变更遵守冷却 / 改 `id` 视为移除 + 新增，其他主机零中断）。
- 并发诊断 `hosts check`（`04` § 二）：并发 QUIC 握手 + SPKI 核验 + `session.ping` + 运行时出口网卡分类，输出 `reachable | pinned_key_mismatch | not_reachable_from_here | blocked_by_dependency | down/timeout | version_incompatible`。
- 协同显示与 owner 推导（`display.rs`）：汇总本地（Windows `active_only`）与各远端（Mac `active_only`、Linux `unreliable`）的 `display.read_vcp(0x60)` 及 HPD/EDID/USB 信号推导 `active_video_owner: Known(host, confidence) | Unknown`；切输入前重探测，`display.set_vcp` 带 `expected_owner`（64 位小写 hex `host_id`）与 `switch_cooldown_s`，写入成功不直接判生效、3 s 内按 `active_only` 读回确认；支持强制重同步。
- 策略引擎（`policy.rs`）：加载校验 `policies.toml` 与热重载；实现 M1 三条核心规则（`master_usb_arrived` 按 `match_vid_pid` → `ddc_switch`；`master_display_off` 带 `coalesce_ms` 防抖且忽略首次回调 → `display_sleep`；`master_session_unlocked` → `display_wake`）+ `master_session_locked` / `custom_hook`（`at_most_once`）透传 + `policy.report_master_state` 与 `PresenceLease`（15 s / 3 s）。
- 加固版 SSH 引导（`bootstrap.rs`）+ `extras/install.sh`：严格落实 `04 § 1.1` 步骤 0–7 与取消回滚（输入校验拒 `-` 开头、`C:\Windows\System32\OpenSSH\ssh.exe -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -- <target> <固定命令>`、`known_hosts` 查询与未记录时指纹人工确认、`mktemp -d` `0700` staging、`scp --` 上传、`shasum -a 256`/`sha256sum` 校验、stdin JSON 传参不拼 shell 字符串、原子安装与失败回滚、服务注册、SPKI 交换、`ws-daemon net list --json` 端点建议与排除共享网段、`hosts check` + `host.privacy_status` 生成现场一次性清单、`cancel_bootstrap` 杀子进程并回滚清理 staging）。
- `ws-local` 命名管道服务端（`local_ipc.rs`）：`LocalHello`、方法分发、`state.subscribe`（每订阅者有界队列 256，先推 `state_snapshot` 再推 `state_delta`，溢出丢积压发 `resync_required` 重发快照），远端 QUIC 不暴露任何本地特权方法（规则 7）。

**E. `ws.exe` 同构 CLI（`crates/ws-cli/`，`#![forbid(unsafe_code)]`）**
- 实现 `ws hosts list`、`ws hosts check [host_id]`、`ws hosts put <id> --endpoint ...`（裸 IP 自动补 `:7443`，保存前 `hosts check`，仅限已信任主机）、`ws hosts remove <id>`、`ws hosts bootstrap <ssh-target> [--dry-run] [--no-sunshine-pair] [--artifact <path>]`、`ws trust list | ws trust remove <spki>`、`ws pair open --ttl 120`（R6 前返回 `not_supported` 提示）。
- agent 不在时返回非零退出码并给出清晰提示（02 § 4.1）。

**新增直接依赖**
- 规则 1 清单内已裁定：`windows`（`=0.62.2`，仅 `cfg(windows)`）、`tokio`、`quinn`、`rustls`、`minicbor`、`serde`、`toml`、`sha2`、`thiserror`、`tracing`、`rand`。
- 清单外新增直接依赖：
  - `windows-core = "=0.62.2"`（`MIT OR Apache-2.0`，仅 `crates/ws-agent` `[target.'cfg(windows)'.dependencies]`）：`windows =0.62.2` 的配套核心 crate，用于在 `win32/sensors.rs` 通过 `#[windows_core::implement(INetworkListManagerEvents)]` 实现 COM 网络列表事件接收器；已通过 `cargo deny check`。
  - `serde_json = "=1.0.154"`（`MIT OR Apache-2.0`，纳入 workspace 并在 `crates/ws-agent` `agent` feature 启用；原已在 `Cargo.lock` 为 `ws-daemon` 锁定，零新增外部包）：用于解析 `ws-daemon net list --json` 端点列表及向 `extras/install.sh` stdin 序列化参数 JSON（杜绝 shell 拼接，04 § 1.1）；已通过 `cargo deny check`。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | 门禁与 CI | `"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 全绿；CI Linux / macOS / Windows（含 fmt / clippy `--all-targets` / test）全绿 | ROG、CI |
| 2 | BACKLOG P5 | 按 ROG 16 核重算超 80 MB；02 § 1.5 已更新；单测验证超 32 顶层键的请求信封在分配前被拒 | ROG、CI |
| 3 | 跨端 `edid_hash` 与本地 DDC（E13） | ROG USB‑C 读 `XMI27A1` 得到与 Mac HDMI 相同的 `edid_hash`；Windows 读 `0x60` 标 `active_only`；同值写验证路径正常；主控端按 Windows + Mac 双路 `active_only` 推导 owner（含单测覆盖 CAS、冷却、写成功但读回未变）；实切输入进现场批次 | ROG、Mac |
| 4 | Win32 感知（G1-SNS） | 隐藏顶层窗口非 `HWND_MESSAGE`；启动冒烟验证注册即回调标为初始态不触发策略；无泄漏注销全部句柄；锁屏/合盖/睡眠/真实 USB Hub 到达进现场批次 | ROG |
| 5 | 出口网卡与雷电热备 | ROG 实测 `GetBestInterfaceEx` + `MIB_IF_ROW2` 正确分类 `以太网 4`（`usb4_tb`）与 `WLAN`（`wifi`），无直达子网接口时判 `not_reachable_from_here`；集成测试模拟拔插雷电 20 次状态一致、句柄/任务零泄漏；真机拔插雷电线 20 次进现场批次 | ROG |
| 6 | Host 注册表与 Actor 差量协调 | 唯一写者、原子落盘（含共享冲突重试与 `.bak` 回滚）、手工改错 `hosts.toml` 自动回滚并发通知、单主机增删改不中断其他主机活跃连接 | ROG |
| 7 | 策略引擎 3 条核心规则 | `master_usb_arrived`（`match_vid_pid` → `ddc_switch`）、`master_display_off`（`coalesce_ms` 防抖且忽略首次回调 → `display_sleep`）、`master_session_unlocked`（→ `display_wake`）单测与跨机联调通过；`allow_remote_display_sleep = false` 时远端拒执行不影响主控 | ROG ↔ Mac/Arch |
| 8 | `ws-local` 命名管道与特权边界（规则 7） | ROG 实测校验 `\\.\pipe\workstation-hub.<SID>` DACL 仅含当前用户 SID、`PIPE_REJECT_REMOTE_CLIENTS` 生效、重复创建被 `FILE_FLAG_FIRST_PIPE_INSTANCE` 拒绝、`ws.exe` 校验服务端映像路径；订阅队列 256 溢出发 `resync_required` 并重发快照；远端 QUIC 拒特权调用 | ROG |
| 9 | 同构 CLI `ws.exe` | ROG 实测 `ws hosts list / check / put / remove / bootstrap --dry-run` 及 agent 未运行时的非零退出提示；对 Mac / Arch 在运 7443 服务完成跨机 `hosts check`（测完清临时信任项） | ROG ↔ Mac/Arch |
| 10 | 加固版 SSH 引导（04 § 1.1 / E15） | 拒 `-oProxyCommand=…`、`--` 紧贴目标、禁 `StrictHostKeyChecking=no/accept-new`、远端固定命令不拼 shell 字符串；Mac / Arch 隔离前缀 + 临时端口实测「投递 → sha256 校验 → 原子安装 → 信任交换 → `net list --json` 端点建议 → 失败与取消回滚清理 staging」；未知主机密钥人工核对进现场批次 | ROG → Mac/Arch |
| 11 | 密钥与隐私（规则 8） | Windows 身份私钥经 DPAPI 用户范围加密存储，日志 / 诊断 / 仓库零私钥、PIN、`pairing_id`、SSH 敏感输出泄露 | ROG |
| 12 | 资源预算（规则 12） | ROG 实测 `ws-agent.exe` 带连接空闲 10 min 工作集/私有内存 RSS ≤ 30 MB，峰值 ≤ 80 MB，全部通道有界，空闲零高频轮询（核对 CPU 时间与线程状态） | ROG |

## 禁止

- 默认继承：不加画板没有的界面功能（规则 3）；不越过运行单元边界（规则 2）；不在上游源码里改代码（规则 5）；不在 Phase 0′ 结论前写依赖它的产品代码（规则 11）。
- 不做 `ws-ui`、不做串流编排（`stream.*` 属 R4，返回 `not_supported`）、不做剪贴板（R5）、不做 mDNS / CPace（R6）。
- 不以管理员运行、不改系统路由表 / 防火墙 / 网卡配置 / `HKLM` / 计划任务。
- 不把显示器输入切到别的源；不重启 / 关机 / 睡眠 / 注销 / 锁屏任何机器；不碰 Parsec、Armoury Crate 与所有者工作副本 `D:\variFlight_work\workstation-hub`。
- 不碰 Mac / Arch 上正在运行的 7443 生产服务（除非按裁定门 #5 五步法持目录锁更新并留回滚）。

## 代码审查

- 审查器与模型：Antigravity 隔离只读审查子 agent（`invoke_subagent`，`EnableWriteTools: false`、`Model: "pro"` 实际运行 `gemini-4-hydrogen-tiered-xhigh`，与 `@dev` 的 `gemini-4-neon-xhigh` 天然模型隔离且每次新开，不进共享看板）
- 发起方式：`"C:\Program Files\Git\bin\bash.exe" scripts/review.sh`（不带 `--exec`，只生成 `.review/runs/<时间戳>-review.prompt.md` + 同名 `.diff`，再交只读子代理输出保存为同名 `.out.md`）
- 审查范围与基准提交：前两轮 `--scope branch`（`main...HEAD`）；第 3 轮起 `--scope since --base <上一轮已审提交>`
- 收敛与防循环规则：只把丢数据、漏凭据、越信任边界、打断串流、挂起、泄漏判为 high；毫秒级竞态、并发用户同时操作、纯编程错误防御一律降级或记 BACKLOG；同一逻辑连续第三次被报或判定矛盾按防循环记 BACKLOG 并在下轮 `--note` 写明「勿重复报」；累计 6 轮未收口则停下交所有者裁定。
- **第 1 轮**（`408567c...ea196dc`，`--scope branch`，`.review/runs/20261202-192358-781-review.out.md`，961 s，审查前后 `git status --porcelain` 均为空）：**`findings: 7（high 3 / P2 3 / P3 1）`**
  1. `[high]` `extras/install.sh:486-507` Linux 同版本升级回滚时 `if [ -f "$prev_file" ]` 命中后跳过 `$ver_bak` 恢复 → **采纳** → 改为先独立恢复 `$ver_bak`（或仅在无 `$prev_file` 时清理新装并 `try-restart`），补 Linux 隔离回归测试先失败后通过。
  2. `[high]` `crates/ws-agent/src/policy.rs:115-116` `LivePolicyExecutor::ddc_switch` 传 `force_resync = false`，命中永不失效的 `cached_owners` 会假成功空转 → **采纳** → 改为传 `true`，补模拟 OSD 切走后再触发策略的回归测试先失败后通过。
  3. `[high]` `crates/ws-agent/src/main.rs:290-292,314,354,650-668,686-695,721-754` `state_delta` 多数 `Upsert` 缺载荷、未按 `<host_id>:<edid_hash_or_connector>` 构 key 且 `bootstrap --dry-run` 误推增量 → **采纳** → 按 `02 § 4.1` 填充结构体载荷与 `Displays` key 并门控 `LocalBootstrapStatus::Completed`，补单元测试先失败后通过。
  4. `[P2]` `extras/install.sh:134-141` `awk` 降级解析用 GNU 三参 `match(raw, /.../, m)` 在 BSD `awk` / `mawk` 报错 → **采纳** → 改写为 POSIX `match` + `substr`，在 Mac BSD `awk` 与 Arch `awk` 上先失败后通过。
  5. `[P2]` `crates/ws-agent/src/{main.rs,registry.rs,policy.rs,bootstrap.rs,display.rs}` 在 `worker_threads(2)` 上直接同步执行文件 I/O、`atomic` 重试休眠、`sha256_file_hex` 与 Win32 DDC 调用 → **采纳** → 用现有 `tokio::task::spawn_blocking` 包裹同步路径，补并发计时器不饿死单测先失败后通过。
  6. `[P2]` `crates/ws-agent/src/main.rs:615-627` `sensor_task` 串行 `.await` 远端策略 RPC 可能延迟后续 `NetworkChanged` / 亮屏取消 → **审查边界（非阻断机制项），记 `rounds/BACKLOG.md`（P1）** → 本轮不新增队列机制，第 2 轮 `--note` 提示勿重复报。
  7. `[P3]` `crates/ws-agent/src/win32/sensors.rs:240-264` `should_emit_net` 为前缘 100ms 限流而非后缘防抖 → **审查边界（非阻断机制项），记 `rounds/BACKLOG.md`（P5）** → 本轮不新增定时器机制，第 2 轮 `--note` 提示勿重复报。
  - **第 1 轮整改与验证**：提交 `9532567`（R1-#1）、`19b9eba`（R1-#4）、`149c64a`（R1-#2）、`760f948`（R1-#3）、`829c31f`（R1-#5）；5 项先失败回归 / Arch `.bak` 回滚 / Mac BSD `awk` 复现全部先败后过，主控在 ROG 复核 `scripts/validate.sh`（7/7，`ws-agent` 44 + bin 3 / `ws-cli` 3）与 `--no-default-features` clippy 通过，Dev 在 Mac 与 Arch 同过 `validate.sh` 7/7 且三机零 `.ws-dev-*.lock` 残留。
- **第 2 轮**（`408567c...86affc8`，`--scope branch`，`.review/runs/20261202-201129-1840-review.out.md`，927 s，`gemini-4-hydrogen-tiered-xhigh`，审查前后 `git status --porcelain` 均为空）：**`findings: 5（high 3 / P2 1 / P3 1）`**
  1. `[high]` `crates/ws-agent/src/registry.rs:566-586` `HostRegistry::rollback_to_last_good` 优先调用 `rollback_file(&path)` 用旧 `.bak` 覆盖磁盘导致 `SelfWriteSuppressor` 失配并把运行态悄然回退到更早版本 → **采纳** → 删除 `.bak` 回滚分支，直接原子写回内存权威快照 `last_good`，先写先失败单测再修。
  2. `[high]` `extras/install.sh:380-413,430-462,487-536,554-558` 与 `crates/ws-agent/src/bootstrap.rs:1209-1228` 未清理历史 `.bak`/`.current.prev` 且预检失败后无条件回滚会将正常在线 daemon 降级，且 macOS/Linux 首次安装与 macOS 升级回滚缺少服务卸载/重载 → **采纳** → 在 `$STAGING_DIR/.install_state` 落状态标记，无标记不回滚，`fresh` 卸载移除新建应用/服务，macOS 升级回滚配对 `bootout` + `bootstrap`，在 Mac/Arch 隔离验证先败后过。
  3. `[high]` `crates/ws-agent/src/main.rs:224-345,375-412,547-557` `AgentLocalService` 丢弃 `RemoteEvent` 载荷（覆盖远端健康/租约降级状态、忽略 `DisplayChanged`/`OwnerChanged`）并漏发 `ChannelStateChanged`、`Applied` 告警清除/`added`/`removed`、`hosts_remove`、`trust_remove` 等 `state_delta` → **采纳** → `HealthTracker` 合并远端健康态、显示事件刷新并推 `Topic::Displays`、补齐各处 `Hosts`/`Channels`/`Health` 增量，先写单测再修。
  4. `[P2]` `crates/ws-agent/src/local_ipc.rs:593-610` `state.subscribe` 在 `snapshot()` 与管线写出之后才注册广播器，窗口期内增量静默丢失 → **采纳** → 改为在 `snapshot().await` 之前注册广播器并按 `seq <= baseline_seq` 去重（含 `Resync` 重设基准），先写先失败并发单测再修。
  5. `[P3]` `extras/install.sh:127-223` 无 `python3` 走 POSIX `awk` 降级分支时缺少 `VERSION` / `ARTIFACT_NAME` / `EXPECTED_SHA256` / `REGISTER_SERVICE` / `LISTEN_PORT` 的 shell 二次校验 → **采纳** → 在 shell 二次防御段用 POSIX `case` 补齐 5 字段格式与范围校验并测通先败后过。
  - **第 2 轮整改与验证**：提交 `f1b0623`（R2-#1）、`025fbea`（R2-#5）、`df0632a`（R2-#2）、`07f1409`（R2-#3）、`ee5d48c`（R2-#4）；5 项先失败回归 / Mac 与 Arch 隔离 `install.sh` 复现全部先败后过，主控在 ROG 复核 `scripts/validate.sh`（7/7，`ws-agent` 46 + bin 4 / `ws-cli` 3）与 `--no-default-features` clippy 通过，Dev 在 Mac 与 Arch 同过 `validate.sh` 7/7 且三机零 `.ws-dev-*.lock` 残留。
- **第 3 轮**（`86affc8..65f9a21`，`--scope since --base 86affc8`，`.review/runs/20261202-205632-1016-review.out.md`，374 s，`gemini-4-hydrogen-tiered-xhigh`，审查前后 `git status --porcelain` 均为空）：**`findings: 5（high 1 / P2 3 / P3 1）`**
  1. `[high]` `crates/ws-agent/src/main.rs:341-436, 638-671` `hosts_put` 禁用主机与 `hosts.toml` 重载切换启停/SPKI 直接中止旧 Actor 时未发出 `ChannelStateChanged(false)`，且 `hosts_put` / `Applied` 未同步 `HealthTracker` 与 `Topic::Health`（`Applied` 会广播过期 `Healthy`/`Active`）→ **采纳** → 在 `Applied`、`hosts_put`、`emit_bootstrap_delta(Completed)` 按 `enabled && state == Active` 同步 `host_active` / 清理 `remote_health` 并补发 `Topic::Health` 增量，先写先失败单测再修。
  2. `[P2]` `crates/ws-agent/src/main.rs:129-158` `message_implies_lease_expired` 含 `lease` 即判过期，把 `"presence lease renewed"` 在后续断连时误报为 `lease: expired` → **采纳** → 改为仅匹配 `expired`，并在 `!active` 分支不沿用原 `Healthy` 恢复文案作为降级原因，先写先失败单测再修。
  3. `[P2]` `crates/ws-agent/src/main.rs:564-576` `ChannelEvent::Snapshot` 只解析健康字段、忽略 `snap.state["displays"]`，建连前订阅的客户端漏收初始远端屏幕 → **采纳** → 识别顶层 `"displays"` 键后刷新该主机缓存并补发 `Topic::Displays` Upsert，先写先失败单测再修。
  4. `[P2]` `crates/ws-agent/src/main.rs:415-434, 524-540, 684-693, 850-862` `Topic::Displays` 在远端拔屏或删主机时未追踪发射 `DeltaOpKind::Remove` → **审查边界（非阻断状态追踪机制项），记 `rounds/BACKLOG.md`（P1）** → 本轮仅 `ws-cli` 未启用 UI 订阅，记入 BACKLOG 排入 R5 `ws-ui` 接线前补齐，第 4 轮 `--note` 提示勿重复报。
  5. `[P3]` `extras/install.sh:600-610` `do_rollback_linux` `upgraded` 分支残留 `elif [ ! -f "$prev_file" ]`，跨版本升级（如 `0.1.0 -> 0.2.0` 无 `0.2.0.bak`）回滚后未删新建 `0.2.0/` → **采纳** → 先还原 `$cur_link` 并删 `$prev_file`，当无 `$ver_bak` 且 `prev_target != ver_dir` 时删除 `$ver_dir`，在 Arch 先失败复现再修。
  - **第 3 轮整改与验证**：提交 `1da3a60`（R3-#1）、`66b4a2d`（R3-#2）、`ba176ee`（R3-#3）、`142a937`（R3-#5）；4 项先失败回归 / Arch `0.1.0 -> 0.2.0` 跨版本回滚复现全部先败后过，主控在 ROG 复核 `scripts/validate.sh`（7/7，`ws-agent` 46 + bin 7 / `ws-cli` 3）与 `--no-default-features` clippy 通过，Dev 在 Mac 与 Arch 同过 `validate.sh` 7/7 且三机零 `.ws-dev-*.lock` 残留。
- **第 4 轮**（`65f9a21..9c9c8ad`，`--scope since --base 65f9a21`，`.review/runs/20261202-212520-687-review.out.md`，244 s，`gemini-4-hydrogen-tiered-xhigh`，审查前后 `git status --porcelain` 均为空）：**`findings: 1（high 0 / P2 1 / P3 0）`**
  1. `[P2]` `crates/ws-agent/src/main.rs:323-361` `emit_bootstrap_delta` 用 `.entry(...).or_insert(is_active)` 未刷新重引导已有在线主机的 `host_active` / `remote_health`，且未向订阅者发射 `Topic::Health` 增量 → **采纳** → 在 `host` 存在分支改用 `insert` 同步 `host_active`、`!is_active` 时移除 `remote_health` 并追加该主机的 `Topic::Health` `Upsert`（避免 host 不存在时误发幽灵条目），先写先失败单测再修。
  - **第 4 轮整改与验证**：提交 `85ffe69`（R4-#1）；更新 `bootstrap_dry_run_emits_no_delta_and_completed_carries_host_summary`（2 ops vs 3 ops 先失败后通过）并新增 `r4_1_rebootstrap_active_host_resets_health_and_emits_health_delta`（先失败后通过，且验证未知 `host_id` 不发幽灵增量），主控在 ROG 复核 `scripts/validate.sh`（7/7，`ws-agent` 46 + bin 8 / `ws-cli` 3）与 `--no-default-features` clippy 通过，Dev 在 Mac 与 Arch 同过 `validate.sh` 7/7 且三机零 `.ws-dev-*.lock` 残留。
- **第 5 轮**（`9c9c8ad..34a0cba`，`--scope since --base 9c9c8ad`，`.review/runs/20261202-214712-1351-review.out.md`，162 s，`gemini-4-hydrogen-tiered-xhigh`，审查前后 `git status --porcelain` 均为空）：**`findings: 0（high 0 / P2 0 / P3 0）`**，R4-#1 整改核验通过、无新增缺陷，PR #4 Devin Review 评论为 `[]`。按 [`AGENTS.md`](../../AGENTS.md) 复审收口标准（最新一轮 0 high、全部采纳项已复审、3 条非阻断机制项记 [`rounds/BACKLOG.md`](../BACKLOG.md)、2 条已完成遗留项归档 [`rounds/BACKLOG-CLOSED.md`](../BACKLOG-CLOSED.md)）完成审查收口，等待所有者确认裁定门与合并 `main` 时机。

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-03/BLOCKED.md`，停下呼人。禁止放宽验收标准自我通过。

## 本轮实测

<!-- 完成后回填：实际数字（含资源预算，规则 12）、踩的坑、与设计 / 计划的偏离及原因；平台相关改动附目标机命令与输出（规则 10）。 -->

### 2026-12-02 · 第一批：交付物 A（BACKLOG P4、CI Windows 门禁、BACKLOG P5）

- **提交**（主控核实后推送，基线 `006ac41`）：
  - `6c74811`（3 文件：`crates/ws-core/tests/unit.rs`、`crates/ws-daemon/src/fsutil.rs`、`crates/ws-daemon/examples/wsc_dev.rs`）— 修复 BACKLOG P4：`ws-core` 仅 Unix 身份测试加 `#[cfg(unix)]`，同时补齐 Windows `--all-targets` 实测暴露的 `ws-daemon` `fsutil.rs` 测试模块与 `examples/wsc_dev.rs` 平台门控。
  - `77b90ae`（1 文件：`.github/workflows/ci.yml`）— Windows job 补齐 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`。
  - `95c36d7`（3 文件：`docs/architecture/02-protocol-and-ffi-spec.md`、`crates/ws-proto/src/wire/rpc.rs`、`crates/ws-proto/tests/protocol.rs`）— 按规则 4 先改 `02 § 1.5` 限制 `request` 信封顶层键数上限为 `32`（防 16 核并发解码超 80 MB），再增 `MAX_REQUEST_ENVELOPE_KEYS = 32` 与 3 个边界测试（修复前 33 键解码与 `peek_head` 均失败，修复后 `4 passed; 0 failed`）。
- **主控复核门禁（ROG）**：`"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 全部 7 步通过（`cargo fmt --check` / `cargo clippy --all-targets` / `cargo test` 176 passed / `cargo deny check` ok / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）。GitHub Actions PR #4（`46840819264`）三平台全绿（`macos` 1m10s、`windows` 3m42s、`linux` 2m44s）。三机零 `.ws-dev-*.lock` 残留。

### 2026-12-02 · 第二批：交付物 B（跨端 `edid_hash` / `ws-local` / `net list`）+ 交付物 C（`ws-agent` Win32 平台层）

- **提交**（主控核实后推送，基线 `afcabc9`）：
  - `3d1d1d3`（6 文件：`docs/architecture/02-protocol-and-ffi-spec.md`、`crates/ws-proto/Cargo.toml`、`crates/ws-proto/src/{lib,edid}.rs`、`crates/ws-daemon/src/display.rs`、`Cargo.lock`）— B1：按裁定门 #3 先改 `02 § 3.2` 定义跨端 `edid_hash`（优先 `0xFF` ASCII 序列号，回退 `EDID[12..16]`），收进 `ws_proto::edid` 共用，实测 ROG USB‑C 与 Mac HDMI 对 `XMI27A1` 均产出 `xmi27a1-66a124b6238499cd`。
  - `d2d2813`（3 文件：`docs/architecture/02-protocol-and-ffi-spec.md`、`crates/ws-proto/src/local.rs`、`crates/ws-proto/tests/protocol.rs`）— B2：先改 `02 § 4.1` 补全 R3 `ws-local` 方法、`hosts.bootstrap` 两段式主机密钥确认与五节 `state_snapshot` 契约，并补齐 `ws-proto::local` 类型与往返单测。
  - `750f34e`（2 文件：`crates/ws-daemon/src/cli.rs`、`crates/ws-daemon/src/main.rs`）— B3：新增 `ws-daemon net list --json`（`04 § 1.1` 第 6 步）。
  - `0703435`（11 文件：`Cargo.lock`、`crates/ws-agent/{Cargo.toml,src/lib.rs}`、`crates/ws-agent/src/win32/{mod,atomic,crash,ddc,dpapi,egress,sensors}.rs`、`crates/ws-agent/src/win32/ipc/mod.rs`）— C：实现 `ws-agent` `default = ["agent"]` feature 分层与 7 个 Win32 平台模块（注：过程中主控介入 `taskkill` 结束卡在管道测试 FIFO 死锁的测试进程 PID `32876` 并指明 `ipc/mod.rs` 顺序修复）。
- **三端复核实测**：
  - **ROG**：`"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 7 步全过（`ws-agent` 16 + `ws-core` 108 + `ws-proto` 81 = 205 passed, 0 failed；`cargo deny check` ok）；`cargo clippy -p ws-agent --no-default-features --all-targets --locked -- -D warnings` 通过。实测关键输出：
    - `XMI27A1`：`edid_hash = xmi27a1-66a124b6238499cd`（与 Mac 一致），`read_vcp(0x60) => Ok((16, 22))`。
    - `egress`：`10.0.0.2:7443 (bind 10.0.0.1)` → `以太网 4`（`Usb4Tb`, LUID `1689399783849984`）；`1.1.1.1:443` → `WLAN`（`Wifi`）；未持有的 `bind_local_ip` → `NotReachableFromHere`。
    - `ipc`：`ROG named pipe DACL SDDL => D:(A;;FA;;;S-1-5-21-2838313908-2378861538-419715443-1006)`；重复首实例被 `ERROR_ACCESS_DENIED (5)` 拒绝；错误期望 exe 路径被拒；`ws-local` 帧往返通过。
    - `sensors`：隐藏顶层窗口非 `HWND_MESSAGE`；2 s 冒烟捕获 6 条初始回调（含 `DisplayState { state: 1, initial: true }`、`LidState { open: true, initial: true }`、`NetworkChanged ×4 initial`），正常关闭无挂起。
    - `dpapi` / `atomic` / `crash`：用户范围 DPAPI 密文无明文、并发/损坏用例通过；原子写 `.bak`/共享冲突重试/回滚无残留通过。
  - **Mac（`~/ws-dev/r3-b2` 隔离验证后已删）**：`scripts/validate.sh` 7 步全过、`ws-agent --no-default-features` clippy 通过、`ws-daemon net list --json` 正常输出 `bridge0`/`en0..en7` JSON；`7443` 在运服务未碰。
  - **Arch（`~/ws-dev/r3-b2` 隔离验证后已删）**：`scripts/validate.sh` 7 步全过、`ws-agent --no-default-features` clippy 通过、`ws-daemon net list --json` 正常输出 `enp0s20f0u1`/`wlp3s0` 等接口 JSON；`7443` 在运服务未碰。
  - **锁残留核对**：ROG、Mac、Arch 三机 `ls -d ~/.ws-dev-*.lock` 均无匹配。

### 2026-12-02 · 第三批 A：CI 断言修复 + `ws-core` 信道扩展 + `ws-agent` 核心模块

- **提交**（基线 `6e621da`）：
  - `2ec78e7`（2 文件：`crates/ws-agent/src/win32/{ipc/mod.rs,sensors.rs}`）— 修复 Batch 2 `windows-2025` CI 两项测试断言（不弱化 ROG 检查）：管道 DACL 直接解析内核 ACE 的规范 SID（兼容内置管理员 RID `-500` 的 `LA` 缩写并仍校验 `AceCount == 1`），`sensors` 改用 `GetPwrCapabilities().LidPresent` 区分笔记本（ROG 仍强制要求 `LidState { initial: true }`）与无合盖 VM。
  - `8c10441`（4 文件：`crates/ws-core/src/{channel.rs,client.rs}`、`crates/ws-core/tests/{failover.rs,support/mod.rs}`）— `ws-core` 新增 `ChannelHandle::update_endpoints`、`ChannelHandle::force_endpoint`（含 `ChannelStatus.forced_endpoint`）、`ChannelHandle::shutdown` 尽力 `LeaseDisarm`（`ttl_ms = 0`），并在 `failover.rs` 新增含 `simulated_20x_tb_replug_consistent_and_zero_leak` 在内的 4 项集成测试。
  - `2f0c42e`（3 文件：`crates/ws-agent/Cargo.toml`、`crates/ws-agent/src/win32/{mod.rs,watch.rs}`）— 启用 `windows` crate `Win32_System_IO` feature，实现基于 `ReadDirectoryChangesW` + `OVERLAPPED` + `CancelIoEx` 的零轮询配置目录监视器（150 ms 防抖合并 + 自写抑制）。
  - `7219d8e`（4 文件：`crates/ws-agent/src/{lib.rs,paths.rs,check.rs,registry.rs}`）— 实现隔离路径规划 `paths`、并发 `hosts.check`（`Reachable` / `PinnedKeyMismatch` / `NotReachableFromHere` / `BlockedByDependency`）与唯一写者 `HostRegistry`（原子落盘、`.bak` 回滚、坏外部编辑回滚告警、per-host Actor 差量协调、`via_host` 上下线联动、`hosts.put`/`hosts.remove`，其中裁定门 #2 暂保留“不联动取消 Sunshine 配对”钩子注释）。
  - `13886d6`（4 文件：`crates/ws-agent/src/{lib.rs,display.rs,policy.rs,local_ipc.rs}`）— 实现 `DisplayCoordinator`（双路严格 `active_only`、`expected_owner` SPKI CAS、`switch_cooldown_s`、切后 `<= 3s` 回读确认）、`PolicyEngine`（M1 三条规则、`initial: true` 严格抑制、`coalesce_ms` 防抖、`custom_hook` `at_most_once`、`policy.report_master_state`）、`LocalIpcServer`（单用户 DACL、`FILE_FLAG_FIRST_PIPE_INSTANCE`、最大 16 并发客户端、R3 方法路由与 R4–R6 `not_supported`、256 有界订阅队列溢出 `ResyncRequired` + 新快照）。
  - `a745009`（1 文件：`crates/ws-agent/src/win32/watch.rs`）— 为 `win32::watch` 仅 Windows 辅助项补齐平台门控以通过 Linux/macOS clippy。
- **主控复核门禁**：
  - **ROG**：`"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 7 步全过（`ws-agent` 36 passed、`ws-core` 单元 2 + `failover` 33 passed、`cargo deny check` ok、两项 `unsafe`/`forbid` 门与画板门均通过）；`cargo clippy -p ws-agent --no-default-features --all-targets --locked -- -D warnings` 0 警告。
  - **锁残留核对**：ROG、Mac、Arch 三机 `ls -d ~/.ws-dev-*.lock` 均无残留（Dev 另已在 Arch `~/ws-dev/r3-b3a` 实测 `validate.sh` 7 步全过并已清理）。

### 2026-12-02 · 第三批 B：SSH 引导 / `ws-agent.exe` / `ws.exe` 与跨机 / 10 分钟 RSS 实测

- **提交**（基线 `5dd8c4b`）：
  - `1412176`（7 文件：`.gitattributes`、`Cargo.toml`、`Cargo.lock`、`crates/ws-agent/{Cargo.toml,src/lib.rs,src/bootstrap.rs}`、`extras/install.sh`）— 交付物 D：加固版 SSH 引导与纯 LF POSIX 安装/回滚脚本 `extras/install.sh`（stdin JSON、SHA-256 校验、macOS `.app`/LaunchAgent 与 Linux `current` 软链/systemd 原子安装、RFC 8731 之前首版两段确认、取消回滚）。
  - `9e15bbf`（1 文件：`crates/ws-agent/src/main.rs`）— 交付物 D：`#![forbid(unsafe_code)]`、`worker_threads(2)`，装配 DPAPI、Egress、HostRegistry、DisplayCoordinator、PolicyEngine、BootstrapManager、SensorHub、ConfigDirWatcher、LocalIpcServer 与 `ctrl_c` `LeaseDisarm` 优雅退出。
  - `2a193d1`（3 文件：`Cargo.lock`、`crates/ws-cli/{Cargo.toml,src/main.rs}`）— 交付物 E：`ws.exe` 同构 CLI（`#![forbid(unsafe_code)]`、无 `clap`、`connect_verified` 映像校验、`hosts list/check/put/remove/bootstrap/cancel-bootstrap`、`trust list/remove`、`pair open`）。
  - `d0fe8ec`（3 文件：`crates/ws-cli/src/main.rs`、`crates/ws-agent/src/bootstrap.rs`、`extras/install.sh`）— 补齐非 Windows `cfg` 门控与隔离 `XDG_RUNTIME_DIR`。
  - `d02ab46`（1 文件：`crates/ws-agent/src/bootstrap.rs`）— 解决 ROG Windows OpenSSH 9.5p2 `ssh-keyscan.exe` 对 OpenSSH 10.5/10.6 报 `unsupported KEX method sntrup761x25519-sha512@openssh.com`，新增纯 Rust RFC 8731（`curve25519-sha256`）只读密钥扫描回退，并过滤 `docker0`/`br-*` 容器网桥。
- **主控复核门禁与构建（ROG）**：
  - `"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 7 步全过（`ws-agent` lib 42 + bin 1 passed、`ws-cli` 3 passed、`ws-core`/`ws-proto` 全过、`cargo deny check` ok、两项 `unsafe`/`forbid` 门与画板门均通过）；`cargo clippy -p ws-agent --no-default-features --all-targets --locked -- -D warnings` 0 警告；`cargo build --release --locked -p ws-agent -p ws-cli` 通过。
  - Batch 3A CI 复跑（`46856602827` / `46856609350`）`macos` / `windows` / `linux` 三平台全绿。
- **主控独立实测：未启动报错 + 跨机对接 Mac/Arch 生产 `7443` + `release` 10 分钟空闲 RSS 压测（验收 #7 / #9 / #11 / #12）**：
  - 未启动 `ws-agent.exe` 时 `D:\target\release\ws.exe --pipe-suffix r3soak hosts list` 退出 `1`，明确提示 `ws-agent is not running (named pipe not found: ... Start ws-agent.exe first.)`。
  - 在隔离目录 `D:\target\r3-soak-verify` 生成 DPAPI 身份（仅将临时公钥 SPKI 前缀 `66bdc19355c68153` 经 UDS 临时写入 Mac/Arch `trust.toml`，生产 `7443` PID `1257` / `1193738` 全程未中断），实测：
    - `ws hosts list`：`mac`（`os=Macos state=Active active=tb standby=lan egress=Usb4Tb/以太网 4`）与 `arch`（`os=Linux state=Active`）双主机在线；
    - `ws hosts check`：4 端点全绿 `reachable`（`mac tb 10.0.0.2:7443 rtt=0ms`、`mac lan 192.168.100.169:7443 rtt=1ms`、`arch tb 10.0.0.3:7443 rtt=0ms via=mac`、`arch lan 192.168.100.130:7443 rtt=0ms`，均为 `以太网 4(Usb4Tb) api_rev=1`）；
    - `ws hosts put arch ...` 保存前诊断通过；`ws hosts bootstrap mac --dry-run` 探测 `OS=Macos arch=arm64`（`DryRunOk`）；`ws trust list` 正常；`ws pair open --ttl 120` 退出 `1` 返回 `not_supported`；`ws hosts remove arch/mac` 均返回 `removed=true`；
    - **10 分钟空闲 RSS 长稳实测**（`ws-agent.exe` release 版 PID `39100`，双机 `7443` 在连，19:04:02–19:14:02 每分钟采样 `min=0..10`）：
      - **Working Set（RSS）**：`17.82–18.07 MB`（规则 12 上限 **≤ 30 MB**）；
      - **Private Bytes**：`3.75–3.98 MB`；
      - **Peak Working Set**：`18.07 MB`（规则 12 上限 **≤ 80 MB**）；
      - **CPU 时间**：`31.2 ms` → `1046.9 ms`（600 s 总计 `~1.02 s`，空闲仅 QUIC/PresenceLease 心跳，零高频轮询）；
      - **句柄 / 线程**：`Handles 258 → 242`（稳定无泄漏）、`Threads 14 → 6–11`；
      - 日志仅记录 `spki_prefix=66bdc19355c68153`，零私钥/凭据泄露；测完已清 Mac/Arch 临时 SPKI 与临时目录。
- **Dev 跨端实测（均在 `d02ab46`）**：
  - Mac 与 Arch `scripts/validate.sh` 7 步全过、`ws-agent --no-default-features` clippy 通过；
  - 隔离端口 `17443` + 临时 `known_hosts` 实测 `-oProxyCommand=` 拒绝、未知主机密钥 RFC 8731 指纹匹配（Mac `SHA256:JMRs...` / Arch `SHA256:JINp...`）、篡改 SHA-256 触发 `install.sh` 退出 `10` 自动回滚、Mac/Arch 原子安装 + `suggested_listen`（排除 Wi‑Fi 与 `docker0`/`br-*`）+ Arch `10.0.0.3 via_host=mac` + `host.privacy_status` 现场清单、及在途取消清理 staging（零残留）；
  - 三机 `ls -d ~/.ws-dev-*.lock` 与 `~/ws-dev/r3-*` 均无残留，`ws-daemon trust list` 无临时测试项。

## 现场批次（待所有者就绪）

> 按 § 5 A 收集所有需人在场操作 / 目视的场景，编码期间一律跳过并汇总于此，等所有者一次验证。

1. **（R2 并入，可选）虚拟屏串流画面的目视确认（R2 验收 6 观感部分）**
   - 前提：ROG 侧 moonlight-qt 与 Mac Sunshine 已配对可用。
   - 步骤：Mac 运行 `wsd_dev capture-cycle` 虚拟屏阶段时用 moonlight 连 Mac，目视确认画面是一块 1440×900（HiDPI）空桌面；结束后确认切回物理屏。
   - 需要所有者做的：看画面并确认。
2. **雷电线真机拔插 20 次（R3 验收 5）**
   - 前提：在 ROG 启动 `D:\target\release\ws-agent.exe`（或配合 `--root D:\target\r3-onsite --pipe-suffix onsite`）并连接已互信的 Mac（`10.0.0.2:7443` `usb4_tb` + `192.168.100.169:7443` `wired`）；先记录初始 PID 与内存 `Get-Process ws-agent | Select Id,WorkingSet64,HandleCount`。
   - 步骤：运行 `D:\target\release\ws.exe hosts list`（加相同 `--pipe-suffix`）确认 `active=tb`；拔掉雷电线后 300 ms 内再次执行 `ws.exe hosts list` 确认切到 `active=lan`；插回雷电线等约 8–10 s 后再查确认自动回切 `active=tb`。重复物理拔插共 **20 次**，结束后查 `ws.exe hosts check` 与 `Get-Process ws-agent | Select WorkingSet64,PeakWorkingSet64,HandleCount,Threads`。
   - 预期结果：20 次均平滑切换并回切 `tb`，状态一致，`WorkingSet64` 无持续上涨、句柄数稳定不泄漏（Peak ≤ 80 MB、稳态 ≤ 30 MB）。
3. **实际切走 XMI27A1 输入源（R3 验收 3）**
   - 前提：ROG USB‑C 与 Mac HDMI 均接入 XMI27A1，ROG `ws-agent.exe` 与 Mac `ws-daemon` 正常运行，且 `displays.toml` 已配置该显示器输入映射。
   - 步骤：先用 `ws-daemon`/本地读确认当前源；用显示器 OSD（或触发本地 `display.set_vcp` 切换至 Mac HDMI 输入后切回）实际切走再切回输入源。
   - 预期结果：切到 Mac HDMI 时 Windows 端 VCP `0x60` 退化或失配，Mac 端 `active_only` 读回确认 `owner = mac`（3 s 窗口内 `confirmed = true`）；切回 ROG USB‑C 时 Windows 端 `active_only` 读回恢复 `owner = master-windows`。
4. **SSH 引导未知主机密钥人工核对（R3 验收 10）**
   - 前提：使用临时隔离根目录及空临时 `known_hosts`（或确认目标不在 `~/.ssh/known_hosts`），备好目标平台 `ws-daemon` 构件。
   - 步骤：执行 `D:\target\release\ws.exe hosts bootstrap <target> --artifact <ws-daemon-path>`；当 CLI 输出 `host_key_confirmation_required` 与 `SHA256:...` 指纹时，在目标机对照 `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` 核对一致后输入 `yes`（或传 `--confirm-host-key <sha256>` 重调）。
   - 预期结果：未确认前不修改 `known_hosts` 且零写入远端；人工确认后完成投递、sha256 校验、原子安装、SPKI 交换、端点建议与现场一次性清单生成。
5. **锁屏 / 合盖 / 睡眠 / 真实 USB Hub 到达与断开感知（R3 验收 4 / 7）**
   - 前提：`D:\target\release\ws-agent.exe` 运行中，`policies.toml` 已配置 `master_usb_arrived`（`match_vid_pid` 匹配真实 Hub VID/PID）、`master_display_off`、`master_session_locked` / `master_session_unlocked`。
   - 步骤：待启动稳态后（忽略刚启动时的 `initial: true` 回调），依次执行：① `Win+L` 锁屏再解锁；② 短暂合盖/熄屏并唤醒；③ 物理插拔带目标 VID/PID 的 USB Hub（如 XMI27A1 内置 Hub）。观察 `ws-agent` 日志与远端 `ws-daemon` 状态。
   - 预期结果：仅在实际事件触发时按规则下发动作（无开机初始风暴）；`coalesce_ms` 内亮屏能取消待发熄屏；`custom_hook` 严格仅触发一次（`at_most_once`）。
