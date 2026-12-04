# Round 06 — M3：mDNS 发现与 CPace 配对、Win ↔ Mac 文件剪贴板、环境策略编辑器与完整画板收尾

> 状态：已完成开发、跨平台无人验证与 14 轮独立只读审查收口（末轮 `findings: 0`，2026-12-05，待所有者裁定合并 `main` 与完成待现场验收）　里程碑：M3　分支：`round-06`　基线：`main` = `8bb63298bdf93bc577ac0fe86a0b24c35478277e`　工作树：`C:\Users\Click\.t3\worktrees\workstation-hub\round-06-494010fa4fd1fee0`

## 角色（所有者 2026-12-04 指定）

- **核心主控（本会话）**：Antigravity / `Gemini 4 Neon (High)`（负责任务卡拆解、分批编排、门禁协调、对审查 findings 做“是否触发审查代替设计 / 非阻断机制类修复”校准；**不直接参与编码**）
- **开发者（coder）**：T3 `delegate_task` → `pi` / `cliproxy-dmit/yzrs/step-5`（`thinking: max`，`isolation: "shared"`）
- **审查者（review）**：T3 `delegate_task`（`role: "review"`）→ `pi` / `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，`isolation: "shared"`；严格只读、不改文件、不做 git 写操作、不跑构建/测试；每轮新开独立审查任务，审查前后核验 `git status --porcelain` 与 `HEAD` 一致）

## 目标

完成 M3 里程碑全部三项核心能力及其 `ws-ui` / `ws-cli` 端到端闭环：
1. **mDNS 局域网发现 + CPace 配对**：服务端仅在 `daemon.toml` 允许接口广播 `_workstation-hub._udp.local.`（仅暴露 `v=1` 与 SPKI 前 8 字节）；主控端按 E12 结论使用 RFC 6762 § 6.7 legacy 单播应答查询（不绑 5353、无防火墙弹窗）；服务端仅经本地 UDS 打开单窗口 CPace 配对（8 位无歧义 base32 配对码、最多 3 次失败即关闭、TTL 自动过期），主控端经 `wsh-pair/1` 完成绑定双方 TLS SPKI 的 `draft-irtf-cfrg-cpace-18` CPaceRistretto255 密钥交换与双向确认并原子写入信任库与 `hosts.toml`；已绑定主机发现新地址支持安全合并到端点。
2. **Win ↔ Mac 文件剪贴板（仅 Windows ↔ macOS，D4）**：扩展 `clipboard.offer` / `clipboard.pull` 与 `wsh-data/1` 支持 `kind = file`、分片 BLAKE3 校验与 `offset` 断点续传（`.part` 原子重命名）；默认按需拉取，按主机可选开启小文件自动落盘（默认关闭，单项及总量 ≤ 8 MiB，从不自动拉取文件夹，D6）；严格执行路径与文件名净化（含 NFC/NFD 与大小写冲突检测）、权限位剥离、Windows `Zone.Identifier` (`ZoneId=3`) / macOS `com.apple.quarantine` 来源标记、`0700` `clip-cache/`（macOS 排除备份与 Spotlight、LRU 2 GiB / 6 h、主控锁屏清空）及三层防回环；敏感条目一律不同步。
3. **环境策略编辑器与全量画板收尾**：补齐第 5 种触发器 `master_lid_closed` 与 `ws-local` 策略增删改/校验/热生效接口（继续强走 `display_sleep` 实时远端授权核验、`custom_hook` 强制 `at_most_once`、严禁远程锁屏）；按两段式（4A 固定样例收口 SHA → 4B 只改数据绑定）落地画板 07（局域网发现与 CPace 配对）、画板 08（设置 · 环境策略编辑器）并解锁画板 01/02/03/04/05/06/09 中的全部 R6 区域。

## 前置

- **前置轮次**：R0–R5 全部已完成并合入本地 `main`（`8bb6329`）。
- **前置实验（规则 11）**：`E12`（[`rounds/round-00/E12-firewall-standby.md`](../round-00/E12-firewall-standby.md)）已通过并明确：Windows Public 网络下被动绑 5353 会触发防火墙确认，主控端发现**必须**采用 RFC 6762 § 6.7 legacy 单播应答查询（临时端口 `0.0.0.0:0` 发查询、收单播回复），且因 Mac `bridge0` 桥接有线网，发现结果必须按 SPKI 过滤；`E7` 已通过（macOS 剪贴板 `alwaysAllow`）。
- **画板正本（规则 3）**：画板 01–09（含 R6 新增的 `AddHostDiscover.dc.html` / `.png` 与 `SettingsPolicies.dc.html` / `.png`）已全部入库并通过索引检查。
- **目标机（规则 10）**：Windows 主控 = ROG（`CKROG14AIR`，本机，隔离 `CARGO_TARGET_DIR=D:\target-r6`）；macOS 服务端 = Mac mini M4（SSH 别名 `mac`，仅使用隔离 `/tmp/ws-r6-*` 与独立测试端口，绝不碰生产 `7443`）。

## 裁定门（按 `ROUNDS.md` § 0.6 按推荐项开工并标「待确认」）

| # | 问题 | 推荐 | 备选 | 理由 / 状态 |
|---|---|---|---|---|
| 1 | mDNS 实现方式与依赖 | **自实现精简 RFC 6762 § 6.7 模块，直接依赖已在锁文件中的 `socket2`（MIT OR Apache-2.0）** | 引入 `mdns-sd` crate | E12 实测 `mdns-sd` 默认绑 5353 会在 Windows Public 触发防火墙弹窗；自写极简 DNS-SD 收发可精确控制临时端口单播查询与服务端 `mdns_interfaces` 白名单，且空闲零额外后台轮询。**按推荐项开工，待确认** |
| 2 | CPace 密码学原语与传输通道 | **`draft-irtf-cfrg-cpace-18` CPaceRistretto255（新增直接依赖 `curve25519-dalek`，BSD-3-Clause）+ 独立 QUIC ALPN `wsh-pair/1`（配对专用 TLS 1.3 校验器调用 `verify_tls13_signature` 导出双方真实 SPKI，CPace 密钥确认严格绑定 `client_spki_sha256 \|\| server_spki_sha256`）** | 引入第三方小众 `cpace` crate 或跑在无 TLS UDP 上 | `curve25519-dalek` 为 Rust 生态主流审计级实现、BSD-3-Clause 兼容 GPL-3.0、`ws-core` 保持 `#![forbid(unsafe_code)]`；`wsh-pair/1` 复用 quinn 传输可靠性且坚持规则 4/7「身份只从已验证 TLS 握手推导」。**按推荐项开工，待确认** |
| 3 | 文件剪贴板条目边界（目录与符号链接） | **仅支持普通文件（单文件或多普通文件）；遇到目录、符号链接、硬链接或特殊文件一律在源端/接收端拒绝，不打包目录** | 递归打包目录为 tar/zip | 03 § 2 明确「从不自动拉取文件夹」、research/04 § 4.4 明确拒绝符号链接与硬链接；禁止目录打包避免路径穿越/zip 炸弹与大目录同步阻塞，完全覆盖画板 01/03/06 文件传输边界。**按推荐项开工，待确认** |
| 4 | 文件名 Unicode NFC/NFD 冲突检测依赖 | **新增直接依赖 `unicode-normalization`（MIT OR Apache-2.0）** | 手写简化 ASCII 折叠 | research/04 § 4.4 明确要求处理大小写与 Unicode NFC/NFD 冲突（NTFS ↔ APFS 典型安全坑），`unicode-normalization` 轻小、纯安全 Rust、许可证完全兼容。**按推荐项开工，待确认** |
| 5 | `ws pair open --ttl <sec>` 服务端入口 | **同时支持 `ws-daemon pair open --ttl <sec>` 与 `ws-cli`（Unix 侧经 `ws.sock` UDS 调用 `trust.pair_open`），Windows 侧 `ws.exe pair open` 继续返回 `not_supported`** | 仅 `ws-daemon pair open` | 画板 07 与 04 § 1.3 展示的命令均为 `ws pair open --ttl 120`；两端同构让服务端直接复制命令即可用，同时严守「配对窗口仅限服务端本机 UDS」安全边界。**按推荐项开工，待确认** |
| 6 | 策略编辑器 `policy.put` 与 `display_sleep` 授权策略 | **`policy.put` 支持增/改规则、校验并原子写盘热生效；凡含 `display_sleep` 且 `enabled = true` 的规则，保存前必须与 `policy.set_enabled` 同样实时校验全部目标 `allow_remote_display_sleep = true`，未授权允许保存为禁用态（`enabled = false`），绝不代改远端配置** | 未授权时连禁用态也不允许保存 | 既保证用户可编辑草稿规则，又死守 02 § 3.3 / 4.1 物理安全红线。**按推荐项开工，待确认** |

### 新增直接依赖清单（规则 1）

| Crate | 许可证 | 用途与理由 | 归属 Crate |
|---|---|---|---|
| `socket2` | `MIT OR Apache-2.0` | mDNS 服务端在 `ws-daemon` 平台层绑定 / 加入组播；核心客户端 legacy 查询使用 Tokio UDP | `ws-core` / `ws-daemon`（服务端仅 macOS / Linux） |
| `curve25519-dalek` | `BSD-3-Clause` | `draft-irtf-cfrg-cpace-18` CPaceRistretto255 群运算与哈希到曲线，支持纯安全 API | `ws-core` |
| `subtle` | `BSD-3-Clause` | CPace 确认 MAC 的常量时间比较，避免配对确认时序侧信道 | `ws-core` |
| `zeroize` | `Apache-2.0 OR MIT` | CPace ISK、配对码与配对秘密在 drop 时内存清零 | `ws-core` |
| `unicode-normalization` | `(MIT OR Apache-2.0) AND Unicode-3.0` | 文件剪贴板跨 NTFS/APFS 的 Unicode NFC/NFD 冲突检测与文件名净化 | `ws-core` |
| `winapi-util` | `Unlicense OR MIT` | Windows 安全封装 `GetFileInformationByHandle`，在 `ws-core` 保持 `forbid(unsafe_code)` 的同时拒绝硬链接 | `ws-core`（仅 Windows） |

全部直接与传递依赖均受 `cargo deny check` 门禁验证。`ws-ui` 不引入任何 Dear ImGui 之外的第三方 UI 库。

## 交付物与批次拆解

### 批次 0：契约先行（规则 4）
- `docs/architecture/02-protocol-and-ffi-spec.md`：
  - § 1.1 / § 1.2：定义 `wsh-pair/1` 配对连接、CPace-Ristretto255-SHA512 握手帧（`pair_hello` / `pair_msg` / `pair_confirm` / `pair_result`）与 SPKI 绑定、单窗口 3 次限流规则；
  - § 1.5：定义「R6 文件剪贴板」线协议、`kind = file`、`entries`、多文件流帧封装、`offset` 断点续传、路径净化、权限位、MOTW/`com.apple.quarantine`、`clip-cache/` 0700 + LRU 2 GiB/6h + 锁屏清空；
  - § 3.1 / § 3.3 / § 3.4：`hosts.toml` `[hosts.clipboard]` 新增 `auto_fetch_files` / `auto_fetch_max_bytes`；`policies.toml` 新增 `master_lid_closed`；`daemon.toml` 放开 `auto_fetch_files = true`；
  - § 4.1：`ws-local` 新增 `discover.scan` / `discover.list`、`trust.pair_open` / `trust.pair_close`、`hosts.pair_cpace`、`clipboard.pull`、`clipboard.settings`（扩展 `auto_fetch_files?`）、`policy.validate` / `policy.put` / `policy.delete` 及扩展的 `LocalPolicyRuleSummary` / `LocalClipboardState`（含 `auto_fetch_files`、`pending_files`、`file` recent 条目）。

### 批次 1：`ws-proto` + `ws-core`
- `crates/ws-proto/`（保持 `#![forbid(unsafe_code)]`）：配置 Schema 更新、线协议文件/断点续传/CPace 类型、`ws-local` 全部 M3 方法与结构（向后兼容旧版可选字段）。
- `crates/ws-core/`（保持 `#![forbid(unsafe_code)]`）：
  - `cpace.rs`：`draft-irtf-cfrg-cpace-18` CPaceRistretto255、8 位 Crockford/无歧义 base32 配对码（`XXXX-XXXX`）、双向 MAC 密钥确认、配对窗口状态机（单窗口、TTL、3 次失败锁死）；
  - `tls.rs` + `pair.rs`：`wsh-pair/1` 专用配对认证校验器（严格调用 `verify_tls13_signature` + 证书有效性检查，导出真实对端 SPKI，带完整负向测试）与 QUIC 配对端/服务端流程；
  - `mdns.rs`：RFC 6762 § 6.7 DNS-SD 报文编解码、服务端接口绑定应答器（仅 `_workstation-hub._udp.local.`，TXT 仅 `v=1` + `spki=<16hex>`）、客户端临时端口 legacy 单播查询与 SPKI 聚合；
  - `clipboard_files.rs`（或扩展 `clipboard.rs`）：跨平台文件路径与文件名净化器（绝对路径、`..`、保留设备名、NTFS ADS `:`、尾点/空格、控制字符、大小写冲突、NFC/NFD 冲突、`MAX_PATH`、符号链接/硬链接拒绝）与 `wsh-data/1` 文件分片 + `offset` 断点续传协议。

### 批次 2：`ws-daemon` + `ws-cli`（服务端 UDS）
- `crates/ws-daemon/`：
  - `local.rs` / `cli.rs` / `run.rs` / `service.rs`：UDS 实现 `trust.pair_open` / `trust.pair_close`（仅本地 UDS，远端 QUIC 一律拒绝）；QUIC 服务接受 `wsh-pair/1` 并在 CPace 成功后原子写入 `trust.toml`、热更新 TLS 信任库并关闭窗口；
  - `mdns.rs`（或 `net.rs` 集成）：仅按 `daemon.toml` `[network].mdns_interfaces` 在允许接口上启动 mDNS 应答器（只通告 `listen` 中的端口与地址，不泄露主机名/OS）；
  - `clipboard.rs` + `platform/macos/clipboard.rs`（仅 macOS，Linux 继续拒绝）：`public.file-url` 普通文件采样与发布、文件分片传输与 `offset` 断点续传、`.part` 原子重命名、`clip-cache/` `0700` + `.metadata_never_index` + 备份排除 + LRU 2 GiB/6h、`com.apple.quarantine` 来源标记、可选 ≤ 8 MiB 自动落盘、防回环与敏感过滤；
  - 规则 6：`unsafe` 仍严格仅限 `crates/ws-daemon/src/platform/`，每处带 `// SAFETY:`。
- `crates/ws-cli/`（保持 `#![forbid(unsafe_code)]`）：Unix 侧经 UDS 接入 `ws pair open --ttl <sec>` / `ws pair close`，Windows 侧保持 `ws pair open` 明确提示仅限服务端本机执行。

### 批次 3：`ws-agent` + `ws.exe`
- `crates/ws-agent/`：
  - `discover.rs`：按需 mDNS legacy 单播查询（仅允许出口网卡：雷电/有线，排除 Wi‑Fi，不绑 5353），按 SPKI 前 8 字节聚合，与 `HostRegistry` 比对标注未绑定 / 已绑定（含新增地址）；
  - `pair.rs` / `main.rs` / `local_ipc.rs`：`discover.scan` / `discover.list`、`hosts.pair_cpace`（对发现地址跑 `wsh-pair/1` CPace、校验完整 SPKI 前缀匹配、经 `HostRegistry` 原子写入 `hosts.toml` 并启动 Host Actor）；
  - `clipboard.rs` + `win32/clipboard.rs`：Windows `CF_HDROP` 普通文件监听与写入（`CanUploadToCloudClipboard = 0` + 防回环 + 敏感过滤）、`clipboard.pull` 按需拉取、可选 `auto_fetch_files`（≤ 8 MiB 普通文件自动落盘）、`offset` 断点续传与 `.part` 原子重命名、路径净化、`Zone.Identifier` (`ZoneId=3`)、`%LOCALAPPDATA%\workstation-hub\clip-cache\` `0700` + LRU 2 GiB/6h + `SessionLocked` 清空缓存；
  - `policy.rs` + `win32/sensors.rs`：接入 `Trigger::MasterLidClosed`、`policy.validate` / `policy.put` / `policy.delete`（原子写回 `policies.toml` + 热生效 + `display_sleep` 实时远端授权校验 + `custom_hook` 强制 `at_most_once` + 严禁远程锁屏）；
  - 规则 6：`unsafe` 仍严格仅限 `crates/ws-agent/src/win32/`，每处带 `// SAFETY:`。
- `crates/ws-cli/`：`ws discover`、`ws pair cpace ...`（如需要仅限本地 IPC）、`ws clipboard pull <host_id> <offer_id>`、`ws clipboard settings --auto-fetch-files true|false`、`ws policy list|reload|delete`（简洁实用、手写解析不引入 clap）。

### 批次 4A：`ws-ui` 画板样例阶段（打收口 SHA，规则 3 & ROUNDS § 0.4）
- `client-odin/ui/`：
  - 新增画板 07（`r6_discover.odin`：添加主机 · 局域网发现与 CPace 配对页签，含发现列表、SPKI 前缀、合并端点按钮、CPace 配对卡片、3/3 尝试徽章、复制 `ws pair open --ttl 120`、8 位配对码输入与校验、倒计时圆环、备注名、确认配对/取消、允许接口底栏）；
  - 新增画板 08（`r6_policies.odin`：设置 · 环境策略编辑器页，含重载配置/新建规则、规则列表与删除/开关、规则编辑表单含 ID/开关/校验通过徽章/5 种触发器 + 防抖或 VID/PID/4 种动作 + 添加删除动作/`display_sleep` 熄屏不锁屏安全警示条/还原/保存并热生效）；
  - 解锁既有画板 01/02（剪贴板卡文件开关与文件拉取行、策略卡新建规则入口）、03（拉取最近剪贴板文件）、04/05/09（局域网发现页签）、06（文件传输方式下拉与环境策略分类）；
  - 全部颜色/尺寸/字号/间距集中在 `client-odin/ui/theme.odin`，页面零字面量；
  - 完成构建、Odin UI 测试、mock 抓图后打独立 **4A 收口提交** 并记录 SHA。

### 批次 4B：`ws-ui` IPC 接线阶段（不改布局与主题 token）
- `client-odin/ipc/`：新增全部 R6 `ws-local` CBOR 编解码与状态投影（`r6_discover.odin`、`r6_clipboard_files.odin`、`r6_policies.odin` 及对应 `*_test.odin`）。
- `client-odin/ui/`：仅替换数据绑定与交互路由，核验 `git diff <4A_SHA>..HEAD -- client-odin/ui` 不改布局结构与主题 token。
- 更新 `design/README.md`（画板 01–09 状态改为已实现）与 `design/DIVERGENCE.md`（如有平台/原生实现偏离，如实记录、不隐瞒）。

### 批次 5：全平台门禁与双机隔离实测
- ROG：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` 7/7 全绿；`odin test client-odin/ipc`、`odin test client-odin/ui` 0 泄漏通过；`client-odin/build.ps1` 普通与 `-Diagnostics` 0 警告且静态 CRT（`LIBCMT`）；`--smoke-recovery` 10/10；画板 07/08 及更新区域浅深色抓图校验。
- Mac mini（隔离 `/tmp/ws-r6-*` 与独立测试端口如 `17447`，绝不碰生产 `7443`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` + `cargo test --workspace --locked` 全绿；双机隔离端到端冒烟（mDNS legacy 发现、CPace 正常与 3 次错误锁死、Win↔Mac 文件按需拉取与断点续传/quarantine/MOTW、策略增删改热生效）。

### 批次 6：独立只读审查与主控校准收口
- 由 `review`（`pi` + `openai-codex/gpt-6.2-sol` `thinking: xhigh`）严格只读审查：前两轮 `--scope branch`（`main...HEAD`），第 3 轮起 `--scope since --base <上次已审 SHA>`。
- 主控逐条校准：
  - 真缺陷（安全漏洞、状态错乱、内存/资源泄漏、规则 1–12 违规）→ 下发最小修复给 `coder` 并补回归测试；
  - 触发「审查代替设计」或「非阻断 finding 建议机制类修复」→ 主控明确拦截，不采纳或记入 `rounds/BACKLOG.md` 并写明理由，防止无止境膨胀循环。
- 收口至 0 high 后更新本任务卡与 `ROUNDS.md` 进度表，**停下汇报所有者等待合并 `main` 与推送指示**。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | Rust 全仓门禁 | `CARGO_TARGET_DIR=D:\target-r6` 下 `"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh` 7/7 全通过（fmt / clippy `-D warnings` / test / `cargo deny check` / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引） | ROG |
| 2 | Mac 跨平台编译与测试 | Mac mini 隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 与 `cargo test --workspace --locked` 全绿 | Mac mini |
| 3 | CPace 与配对安全负向 | 自动化覆盖：正确配对码双向认证并写信任库/hosts；错误码 3 次失败后关闭窗口；篡改 SPKI / 换密钥 / 证书过期被拒；远端 QUIC 调用 `trust.pair_open` 被拒 | 自动化 + 双机 |
| 4 | mDNS 发现与 E12 约束 | `ws-agent` 仅临时端口 legacy 单播查询（不绑 5353）；`ws-daemon` 仅 `mdns_interfaces` 广播且 TXT 仅 `v=1` + `spki` 前 8 字节；同一 SPKI 多地址合并；已绑定主机新地址支持合并到端点 | 自动化 + 双机 |
| 5 | Win ↔ Mac 文件剪贴板 | 普通文件双向按需拉取与 `offset` 断点续传；可选 ≤ 8 MiB 自动落盘（默认关）；拒绝目录/符号链接/路径穿越/设备名/ADS/NFC-NFD 冲突；验证 Windows `Zone.Identifier` (`ZoneId=3`)、macOS `com.apple.quarantine`、`0700` `clip-cache/`、锁屏清空与防回环；Linux 继续拒绝 | 自动化 + 双机 |
| 6 | 环境策略编辑器 | `policy.validate` / `put` / `delete` / `reload` 原子落盘热生效；5 种触发器（含 `master_lid_closed`）与 4 种动作；`display_sleep` 启用实时校验远端授权、禁止远程锁屏、`custom_hook` 强制 `at_most_once` | 自动化 + ROG |
| 7 | `ws-ui` 两段式与构建 | 4A 收口 SHA 留痕；4B `client-odin/ui` 不改布局与主题 token；`build.ps1` 普通与 `-Diagnostics` 0 警告静态 CRT；`odin test` 0 泄漏；`--smoke-recovery` 10/10；画板 07/08 抓图与画板正本一致 | ROG |
| 8 | 资源预算（规则 12） | 新增能力空闲零高频轮询（mDNS 仅按需扫描、文件仅按需拉取、分片有界）；空闲 RSS 维持预算内（Win ≤ 30 MB / Mac ≤ 80 MB） | ROG / Mac mini |
| 9 | 独立只读审查 | `pi` + `openai-codex/gpt-6.2-sol (xhigh)` 审查 0 high 收口，审查前后工作树零改动 | ROG |

## 禁止

- 仅在本工作树 `C:\Users\Click\.t3\worktrees\workstation-hub\round-06-494010fa4fd1fee0` 修改文件；Rust 构建隔离使用 `CARGO_TARGET_DIR=D:\target-r6`；Mac mini 仅使用隔离 `/tmp/ws-r6-*` 与测试端口，严禁触碰生产 `7443` 或 `/`、`~` 全盘遍历。
- 不加画板 01–09 之外的新页面或功能（规则 3）；不越运行单元边界（规则 2）；不在上游源码里改代码（规则 5）；不扩大 `unsafe` 允许目录（规则 6）。
- 不提权、不修改 OS 路由表或防火墙规则（规则 7）、不实现远程自动锁屏、不把配对码/私钥/剪贴板正文写入日志或仓库（规则 8）。
- 严禁自行合并 `main`（含把 `main` 合进 `round-06` 或把 `round-06` 合进 `main`）或 `git push`（合并时机归所有者）。

## 代码审查

- **审查器与模型**：独立只读 T3 审查任务，`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy），跨模型独立于主控（`Gemini 4 Neon`）与开发者（`Step 5`）。前两轮使用全量 `--scope branch`（`main...HEAD`），第 3 轮起使用 `--scope since --base <上一轮已审提交>`。

### 第 1 轮（全量 `main...HEAD`，基线 `b41b4a5`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-144241-983-review.prompt.md`；审查前后核验 `HEAD = b41b4a57d6ce5cff6e508e530df64d39e01c0a15`、`git status --porcelain` 均为空。
- **结论**：`findings: 27（high 24 / P2 3 / P3 0）` — 经主控逐条校准，全部 27 条均采纳整改（#1 / #6 采纳正面最小合规修法并同步契约，#26 补齐 Arch Linux 130 与 Mac `IP_RECVIF` 目标机实测，需真人在桌面前操作的项诚实保留在「待现场批次」）：
  1. `[high]` TLS 常态校验锚定 SPKI → **采纳** → 常态（配对窗口关闭）在 `ClientCertVerifier::verify_client_cert` 直接严格比对 `TrustStore`；仅本机 UDS 打开配对窗口短时段内允许有效自签证书进入握手，且 `wsh/1` / `wsh-data/1` 在读取任何流前复核 `TrustStore` 并以 `pinned_key_mismatch` 关闭，同步回写 `02` § 1.2 并补负向测试。
  2. `[high]` 配对连接无限等待与共享名额 → **采纳** → 独立 4 条并发配额 + 2 s（无窗口）/ 15 s（受窗口剩余 TTL 裁剪）硬截止。
  3. `[high]` 配对服务端两处 `accept_bi()` 争抢首条流 → **采纳** → 主处理器先独占 `accept_bi()`，再启动额外流监视并在所有退出路径 `abort()`。
  4. `[high]` 另一配对连接退出 `close_all()` 误杀已验证连接或新窗口 → **采纳** → 引入 `(window_id, conn_id)` 注册表，提交时仅关闭同窗口其它连接。
  5. `[high]` 一次配对码提交对多地址重放耗尽 3 次尝试 → **采纳** → 收到结构化 `pair_reject` / `pinned_key_mismatch` 立即返回，仅连接层故障尝试下一地址。
  6. `[high]` mDNS 以源子网代替接口白名单 → **采纳** → 在 `crates/ws-daemon/src/platform/mdns.rs` 用非阻塞 `AsyncFd` + macOS `IP_RECVIF` / Linux `IP_PKTINFO` 按内核真实 `if_index` 收发，并补 `MSG_CTRUNC` / `cmsg_len` 边界校验与 `// SAFETY:`，彻底拒绝跨网卡同子网包。
  7. `[high]` 发现扫描串行耗尽首个接口超时 → **采纳** → 在同一全局 timeout 内并发查询全部允许接口。
  8. `[high]` Mac 出站文件 offer 兑换首票后即消费无法续传 → **采纳** → 文件票据仍一次性兑换，源 offer 保留至确认成功/剪贴板变化/过期。
  9. `[high]` Windows 出站文件失败后未以原 `offer_id` 续传 → **采纳** → 来源序号与元数据未变时保留原 `offer_id` 并按 Mac 返回的 `offset` 续传。
  10. `[high]` 锁屏清理后仍可新建缓存或阻塞写晚落盘 → **采纳** → 持久化 `session_locked` 门禁 + 串行化缓存写入与清空，解锁恢复。
  11. `[high]` 文件 offer 未限制文件名长度与待拉取元数据总字节 → **采纳** → 单文件名限制 ≤ 255 字节，每主机 `pending_files` 元数据总字节限制 ≤ 64 KiB。
  12. `[high]` 失败 `.part` 不受总量清理且持续运行缺 6 小时过期清理 → **采纳** → 失败前缀同样纳入 LRU 总量约束，增加低频 15 分钟 / 6 小时过期清理并跳过活跃 `.part`。
  13. `[high]` Mac 在写入 quarantine 之前 rename 生成最终文件 → **采纳** → 先在 `.part` 上完成 `0600` 权限与 `com.apple.quarantine`，全部成功后再原子 rename。
  14. `[high]` 同批 `report` 与 `report.part` 暂存名碰撞 → **采纳** → 批量冲突检查把全部最终名与 `<name>.part` 纳入同一大小写不敏感 + NFC 归一化集合。
  15. `[high]` Windows 手动拉取可绕过文件 offer 序号防重放 → **采纳** → 通过严格单调序号防重放检查后才发布到 `pending_files`。
  16. `[high]` 失效文件 offer 返回 `pulling` 后静默丢弃 → **采纳** → 返回 `pulling` 前复核会话与有效期，失效即置 `Expired` 并回 `ticket_expired`；会话更替主动发布 `Expired`。
  17. `[high]` `client-odin/main.odin` 进入发现页/策略页初始化分支恒假 → **采纳** → 在 `ui.draw()` 前捕获 `old_page`，绘制后比较触发进入回调并补单测。
  18. `[high]` `client-odin/ipc/r6_policies.odin` 加载策略规则双重释放 `e.message` → **采纳** → 移除重复 `delete` 并释放后置空，补回归单测。
  19. `[high]` `client-odin/ipc/r6_clipboard_files.odin` 拉取响应 `host_id` UAF 且晚到 `pulling` 覆盖终态 → **采纳** → 查表后再释放 `host_id`，禁止将 `completed`/`failed`/`expired` 回退为 `pulling`。
  20. `[high]` `client-odin/ipc/r6_policies.odin` 删除未选中策略按 `selected_id` 误删 → **采纳** → 请求记录目标 `deleted_id` 并按目标 ID 移除。
  21. `[high]` `client-odin/ipc/r6_policies.odin` DDC 下拉显示与提交索引空间错位 → **采纳** → 统一采用过滤后的有效 `monitor_id` 列表顺序。
  22. `[high]` `client-odin/ipc/r6_discover.odin` / `ui/r6_discover.odin` 重新扫描后配对卡片指向错设备 → **采纳** → 卡片绑定完整 `pair_spki_prefix`，刷新后唯一重定位，消失/绑定/重复即关闭并清空缓冲。
  23. `[high]` `crates/ws-agent/src/policy.rs` 合盖与熄屏防抖共用表互相误取消 → **采纳** → 按挂起规则的 `Trigger` 独立取消。
  24. `[high]` `crates/ws-agent/src/policy.rs` 原地保存策略删后追加改顺序 → **采纳** → 更新既有规则（含改名）原地替换，仅新建才追加。
  25. `[P2]` 任务卡缺 `subtle` / `zeroize` 登记 → **采纳** → 已补记入任务卡依赖清单。
  26. `[P2]` 目标机实测缺 Linux 平台与部分项 → **采纳/拆分** → 已补齐 Arch Linux 130（`clippy -D warnings` + 588 passed）与 Mac mini `IP_RECVIF` + `SIGTERM` 0 秒优雅停机真机实测；需真人桌面前操作的原生文件复制粘贴与 UI 点击继续诚实保留在「待现场批次」。
  27. `[P2]` `match_vid_pid` 未按契约去空白转大写归一化 → **采纳** → 先 `trim().to_ascii_uppercase()` 再校验并写入规则。

### 第 2 轮（全量 `main...HEAD`，基线 `69bcac5`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-162036-80-review.prompt.md`；审查前后核验 `HEAD = 69bcac511a7c7d83217b3399eb033597aba2544c`、`git status --porcelain` 均为空。
- **结论**：`findings: 20（high 17 / P2 3 / P3 0）` — 经主控逐条校准，采纳整改 19 条（#1–#19），#20（需真人在双机桌面前操作的交互验收）按 R5 惯例诚实保留在「待现场批次」，整改提交 `b09e716`（R2-B Odin）与 `c784418`（R2-A Rust + `02` § 1.2 契约）：
  1. `[high]` CPace 超时导致磁盘 `trust.toml` 与运行时 `TrustStore` 分裂 → **采纳** → 原子写盘与内存 `TrustStore` 刷新在独立不可取消任务中顺序执行，外层超时仅终止等待响应，补超时不取消提交回归测试。
  2. `[high]` 配对连接挤占受信连接全局配额 → **采纳** → 同步更新 `02` § 1.2，入站 QUIC 设 `max_connections + pair_headroom`（默认 `64 + 4`）并对 `connecting.await` 施加 `hello_timeout`，ALPN 识别后由独立的受信 `trusted_slots`（64）与配对信号量（4）分别记账，补双向配额隔离回归测试。
  3. `[high]` 第 3 次失败仅关当前连接，同窗其余在途连接未关闭 → **采纳** → 失败计数归零时复用按 `window_id` 关连接逻辑立即关闭同窗其余在途连接，仅保留当前连接发送 `pair_locked`，补并发回归测试。
  4. `[high]` 普通连接失败被误映射为 `PinnedKeyMismatch` 截断多地址回退 → **采纳** → `PairServerCertVerifier` 仅在 SPKI 前缀实际不符时置位标志，其他传输/ALPN 故障允许继续回退下一候选地址，补正/负向回归测试。
  5. `[high]` CPace 密钥派生与契约声明不一致（误引 RFC 9807 且 `AD` 未入 `ISK`）→ **采纳** → `02` § 1.2 与 `crates/ws-core/src/cpace.rs` 严格对齐 `draft-irtf-cfrg-cpace-18`（2026-02）`CPaceRistretto255` Initiator-Responder 模式（`G.DSI = b"CPaceRistretto255"`、`G.DSI_ISK = b"CPaceRistretto255_ISK"`、`ADa`/`ADb` 参与 `transcript_ir`、64 字节 `ISK` 再经 BLAKE3 派生 32 字节确认密钥），并嵌入官方 Appendix B.3 完整端到端标准测试向量与 `ADa`/`ADb`/`CI`/`sid` 篡改负向测试。
  6. `[high]` Mac 按序号放行续传未核对同一 `offer_id` 与元数据 → **采纳** → 记录完整 offer 身份（`seq`/`offer_id`/`total_bytes`/净化 `entries`），不匹配时在建目录与发票前直接拒绝。
  7. `[high]` Windows 缓存路径仅按 `offer_id` 隔离，跨主机可混用 `.part` 前缀 → **采纳** → 目录按 `clip-cache/<host_spki_sha256>/<offer_id>/` 隔离并核对元数据标记，无法证明同源同元数据时重置从 0 续传。
  8. `[high]` Mac 未发布到剪贴板的文件被 `is_complete` 误判为已完成 → **采纳** → 显式记录已发布 `offer_id`，`publish_files` 失败或被 `changeCount` 拒绝时不标完成并清理未发布产物以允许重试。
  9. `[high]` Windows 缓存初始化失败把文件条目永久留在 `Pulling` → **采纳** → 进入 `Pulling` 后的所有早期错误出口统一落终态并推送 `clipboard` delta。
  10. `[high]` Windows 对已过期 offer 仍返回 `pulling` 且吞掉远端 `ticket_expired` → **采纳** → 跟踪本地过期截止直接返回 `ticket_expired`；显式识别远端 `ErrorCode::TicketExpired` 并置非可重试 `Expired`。
  11. `[high]` Mac 文件剪贴板缺近期写入元数据指纹防回环 → **采纳** → 在 Mac 文件发布与采样两侧接入净化文件元数据 BLAKE3 指纹（不读正文）至 `recent` 抑制窗口。
  12. `[high]` 文件流在 Tokio 工作线程同步执行磁盘 I/O 阻塞超时取消 → **采纳** → 发送读片与接收写盘/刷盘/重命名下沉 `spawn_blocking` 并在每步复核截止与取消。
  13. `[high]` mDNS 扫描外层截止丢弃已收到的合法响应 → **采纳** → 外层与内层共享单一绝对 `Instant` 截止，到期交回已聚合响应。
  14. `[high]` 仅按单主机 64 KiB 限制文件元数据，多主机总快照仍可超 1 MiB → **采纳** → `state_snapshot` 对全主机 `pending_files` 施加全局编码预算（≤ 256 KiB）并按确定性顺序裁剪。
  15. `[high]` 概览页“新建规则”被同帧页面进入回调覆盖为第一条既有规则 → **采纳** → `live_policy_editor_open` 保留 `dirty` 新草稿，不再从规则列表回填覆盖。
  16. `[high]` 策略编辑期间 `resync_required` 丢弃未保存草稿并留下分裂表单 → **采纳** → 区分订阅缓存与未提交草稿；新快照到达后无草稿则重初始化，有草稿则核对目标（远端删除则安全保留草稿降级为新建并提示）。
  17. `[high]` 多个待拉取文件行共用 ImGui `PushIDInt(750)` 与 `##clip-file-pull` → **采纳** → 按 `行号 + offer_id` 唯一化控件 ID，无 `offer_id` 历史行不生成可操作按钮。
  18. `[P2]` mDNS 跨报文与跨接口聚合无总前缀数上限 → **采纳** → 在收包聚合与跨接口合并两处均设 `64` 前缀上限（单前缀地址上限 `32`）。
  19. `[P2]` `CF_HDROP` 要求双 NUL 恰好在 `GlobalSize` 结尾 → **采纳** → 遇首个双 NUL 即结束列表，兼容 Windows `GlobalAlloc` 尾部填充并继续拒绝缺终止符/截断。
  20. `[P2]` 原生文件剪贴板与画板 07/08 真实桌面交互仍缺目标机验收 → **保留待现场** → 涉及人类桌面资源管理器/Finder 复制粘贴、系统锁屏与真机界面点击（且严禁无人值守修改用户剪贴板/生产状态），按 R5 惯例保留在下方「待现场批次」，不把未做当通过。

### 第 3 轮（整改 diff `69bcac5..HEAD`，基线 `abb962d`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-213803-1280-review.prompt.md`；审查前后核验 `HEAD = abb962d939a2302791dbfefd635d76e4f8a831b1`、`git status --porcelain` 均为空。
- **结论**：`findings: 14（high 13 / P2 1 / P3 0）` — 全部 14 条均采纳做最小精准修复并补回归单测，整改提交 `8eac2be`（R3-B Odin）与 `0f7fa62`（R3-A Rust + `02` § 1.2 契约）：
  1. `[high]` mDNS 扫描外层截止轮先命中定时器丢弃刚就绪接口结果 → **采纳** → 外层在共同 `deadline` 后保留 100 ms 收尾窗口优先收割各接口聚合结果，补扫描层回归测试。
  2. `[high]` 迟到错误确认收到 `Err(Closed)` 经 `unwrap_or(0)` 误关同窗已赢得提交权的连接 → **采纳** → 仅 `Ok(0)` 触发同窗关闭与 `pair_locked`，`Err(Closed)` 仅返回 `pair_window_closed`，补并发 A/B 配对回归测试。
  3. `[high]` QUIC 总量门因 draining 连接占满而挡住另一类空闲配额，且配额测试未真实占槽 → **采纳** → 同步更新 `02` § 1.2 明确活跃信号量隔离与外层入站资源天花板（启用配对时为 `max_connections + PAIR_MAX_CONCURRENT_CONNS * 2`，默认 `64 + 8`），测试改为真实持有 `wsh-pair/1` 活跃槽并覆盖 draining 期间受信槽可用。
  4. `[high]` CPace 契约漏写确认 transcript 的 `b"wsh-pair-context-v1"` 前缀 → **采纳** → 在 `02` § 1.2 补回精确前缀并在 `cpace.rs` 补独立公式固定向量测试断言完整 transcript 与 MAC。
  5. `[high]` 内部缓存标记 `.offer-meta` / `.published` 与合法用户文件名冲突 → **采纳** → Windows 与 Mac 用户文件统一隔离至 `<offer_dir>/files/<sanitized_name>`，内部标记留于 `<offer_dir>/` 根层，补同名用户文件回归测试并同步 `02`。
  6. `[high]` Mac 续传未绑定目录前缀与含 `mtime` 完整元数据、旧序号可能触碰缓存 → **采纳** → 旧序号与同序号不符在触碰缓存前直接拒绝；缓存按 `<peer_spki>/<offer_id>/` 隔离并在 `.offer-meta` 持久化完整身份与 `mtime`，不匹配则清空旧 `files/` 从 0 开始。
  7. `[high]` Mac 已发布文件因磁盘标记失败或并发重试被误删 → **采纳** → 发布与清理共用 owned transfer guard，OS 发布成功后立即记录共享内存状态，磁盘标记失败不撤销，`is_complete` 与清理均识别内存状态。
  8. `[high]` 取消文件流提前释放缓存写门禁，后台 `spawn_blocking` 写任务仍可修改缓存 → **采纳** → owned guard 连同取消标志与截止一起移入 `spawn_blocking` 直至任务真正退出，锁屏清理与续传不再与旧写任务交错。
  9. `[high]` 发送端文件流仍在 Tokio worker 上同步打开与逐片校验文件身份 → **采纳** → 打开、取长度与 `validate_captured_files_with_identities` 全部移入 `spawn_blocking`，异步侧复核取消与截止后再发片。
  10. `[high]` 已过期 Windows 文件 offer 可被排队任务改回 `Pulling` → **采纳** → 自动与手动任务转入 `Pulling` 前于状态锁内复核终态与 `expires_at`，已过期绝不复活。
  11. `[high]` 文件拉取失败/过期终态通知使用 `try_send` 可能被静默丢弃 → **采纳** → 释放状态锁后改用 `send().await` 投递终态通知，仅进度更新保留 `try_send`。
  12. `[high]` 策略改名保存期间遇 `resync_required` 丢弃在途保存响应并误报远端删除 → **采纳** → 同连接 `resync_required` 保留在途策略变更请求 ID 与 `saving` 状态，保存在途期间暂缓远端删除降级直至响应处理完毕；真断连仍清理。
  13. `[high]` Mac 防回环指纹仅含 `(name, size)` 误吞另一目录同名同大小不同文件 → **采纳** → 发布与采样指纹统一纳入本地元数据 `(name, size, dev, ino, mtime)`（不读正文），区分同缓存重建 URL 与不同文件。
  14. `[P2]` mDNS 无有效 A 记录的条目占用 64 个发现前缀名额 → **采纳** → 仅在至少有 1 个有效 A 记录时建立/保留前缀键，跨报文与跨接口合并忽略空集合。

### 第 4 轮（整改 diff `abb962d..HEAD`，基线 `1e8b972`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-222901-1649-review.prompt.md`；审查前后核验 `HEAD = 1e8b972ddc5d57595c6bb51cee8eddb8749af5e4`、`git status --porcelain` 均为空。
- **结论**：`findings: 13（high 6 / P2 7 / P3 0）` — 全部 13 条均采纳做最小精准修复并补回归单测，整改提交 `003be19`（R4-B Odin）与 `e12811d`（R4-A Rust）：
  1. `[high]` Windows 手动重试 `Failed` 项被 worker 守卫拦截 → **采纳** → 区分 `Manual` 与 `Automatic`，手动允许未过期 `Failed` 转入 `Pulling` 重试，自动绝不复活终态。
  2. `[high]` Windows 远端 `ticket_expired` 在可取消 future 内投递终态通知可能被丢弃 → **采纳** → 传输 future 返回终态结果，退出 `select!`/超时分支后统一写入终态并 `notify.send().await`。
  3. `[high]` macOS 发布前重算 30 s 截止导致整次传输超时后仍改写剪贴板 → **采纳** → 接收、finalize、指纹采样、发布任务及 AppKit 写入闭包全程共享同一个绝对 `deadline` 与取消标记。
  4. `[high]` macOS `remove_unpublished_finals` 等访问 `files/` 前未做 `validate_directory_path` → **采纳** → 访问/清理/finalize/采样 `files/` 前一律先做 `validate_directory_path` 拒绝符号链接。
  5. `[high]` macOS 同 `offer_id` 元数据冲突会删除已发布文件或误判已完成 → **采纳** → 已发布 offer 仅接受完整身份重放，任意字段冲突直接拒绝且不动现有目录，仅对未发布目录做不匹配清理。
  6. `[high]` macOS `maintain_cache` 的 LRU 许可留在异步栈上可早于后台清理释放 → **采纳** → 将 `OwnedSemaphorePermit` 移入 `spawn_blocking` 直至 LRU 清理退出才释放。
  7. `[P2]` `blocking_file_task` 阻塞闭包启动后调用 `task()` 前未复查取消与截止 → **采纳** → 闭包内先调用 `check_file_control` 再执行 `task()`。
  8. `[P2]` macOS 内存 `published` 集合不随 LRU 淘汰释放 → **采纳** → 成功淘汰 offer 目录时同步移除对应内存 `published` 记录。
  9. `[P2]` Windows 断连通知在通道满时 `tokio::spawn` 无界任务 → **采纳** → 状态更新返回 `changed`，仅实际变更时由已有异步处理器直接 `send().await`。
  10. `[P2]` Odin 策略保存失败提示被普通快照协调立即清除 → **采纳** → `policy.put` 失败后仅在 `dirty && !is_new && seq != 0 && 原规则缺失` 时协调降级，普通失败完整保留错误提示。
  11. `[P2]` mDNS 不可用 IPv4（`0.0.0.0`/组播）在过滤前占用 64 个前缀名额 → **采纳** → 填表占名额前先过滤 `is_unspecified() || is_multicast()`。
  12. `[P2]` 发送端阻塞校验测试顺序等待导致假通过 → **采纳** → 改为单线程 Tokio runtime 下验证旁路任务在 120 ms 阻塞期间完成且线程 ID 独立于 worker。
  13. `[P2]` macOS `.offer-meta` 落盘清理与发布前指纹重采样在 Tokio worker 同步执行 → **采纳** → 移入 `spawn_blocking` 且缓存修改阶段携带 owned permit。

### 第 5 轮（整改 diff `1e8b972..HEAD`，基线 `0f3ebd6`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-231603-1219-review.prompt.md`；审查前后核验 `HEAD = 0f3ebd6176ce7fd6887ae3dba750490daddf24b1`、`git status --porcelain` 均为空。
- **结论**：`findings: 8（high 5 / P2 3 / P3 0）`（Odin 侧 0 finding）— 全部 8 条均采纳做最小精准修复并补回归单测，整改提交 `fd5debb`（R5-A Rust）：
  1. `[high]` Windows 已写入 `CF_HDROP` 后在返回前超时被外层误判 `Failed` → **采纳** → `CF_HDROP` 写入成功瞬间置 `applied` 并同步落本地 `Completed`，平台提交移出可取消 `select!` 等已开始阻塞任务退出后再判定。
  2. `[high]` Windows 本地 `Completed` 被推迟到 QUIC 确认之后 → **采纳** → 本地 `Completed` 与完成通知先于 QUIC 确认落定，QUIC 确认改为有截止的尽力发送且不回写本地终态。
  3. `[high]` Windows 两个到期路径漏写 `Expired` → **采纳** → 手动出队分支与 `refresh_file_pull_state` 均把已到期 `Pending`/`Failed`/`Pulling` 显式转为 `Expired`（保留已有终态）。
  4. `[high]` macOS `changeCount()` 查询跨过发布截止后仍执行写入 → **采纳** → 抽取 `commit_file_publish` 在 `changeCount()` 返回后、`clearContents()` 前复核同一 `deadline` 与取消标记。
  5. `[high]` macOS LRU 淘汰其他 peer 目录误清当前 peer 内存 `published` 记录 → **采纳** → 仅当被淘汰路径精确等于 `self.offer_dir(offer_id)` 时才移除内存记录。
  6. `[P2]` Windows 断连重复通知并给注册表桥接施加背压 → **采纳** → 断连分支同步更新文件状态后复用分支已有 `emit_clipboard_upsert`，移除重复 `send().await`。
  7. `[P2]` mDNS 跨接口前缀配额测试未走 `DiscoveryService::scan` → **采纳** → 改为经 fake backend + `DiscoveryService::scan` 喂入 70 个无效前缀与 1 个合法 LAN 前缀验证。
  8. `[P2]` 单线程 Tokio 阻塞校验测试依赖 120 ms 墙钟睡眠 → **采纳** → 改为 `oneshot + std::sync::mpsc` 确定性信号同步与线程 ID 断言。

### 第 6 轮（整改 diff `0f3ebd6..HEAD`，基线 `5527482`，2026-12-04）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261204-234642-187-review.prompt.md`；审查前后核验 `HEAD = 5527482f94d69bb3825ddbb22ed093a4d09f1e5a`、`git status --porcelain` 均为空。
- **结论**：`findings: 8（high 4 / P2 4 / P3 0）` — 7 项代码/测试 finding 全部采纳整改（提交 `df32822`），#8（需真人在双机桌面前操作的原生剪贴板/锁屏交互）补记目标机自动化专项测试统计并继续诚实保留在「待现场批次」：
  1. `[high]` Windows 完成通知可能永久漏掉本次 `recent` 条目 → **采纳** → `record_entry` 提前至 `Completed` 与完成通知之前（仍在 QUIC 确认之前），补通知时点断言测试。
  2. `[high]` Windows 锁屏清缓存被提交后的 QUIC 确认拖住 → **采纳** → 本地提交、状态更新与收尾完成后立即释放 `cache_guard` 与活跃保护，QUIC 确认改为 `select!` 监听租约失效与截止且不回写 `Completed`。
  3. `[high]` Windows 提交前准备阶段（`encode_hdrop`）失去取消与截止 → **采纳** → 引入 `AtomicU8` 提交相位（`Preparing / Committing / Applied / Aborted`）经 CAS 与外层超时/取消竞争：未进提交前外层立即按取消/超时落 `Failed`、阻塞任务绝不写剪贴板；已进提交后等待落定确保 `Applied` 必落 `Completed`。
  4. `[high]` 提前置 `Completed` 解除尚未收尾文件的 LRU 保护 → **采纳** → 新增独立 `active_file_commits` 集合与 RAII `ActiveFileGuard`，`maintain_cache` 同时保护 `Pulling` 与提交收尾中目录。
  5. `[P2]` QUIC 确认失败测试未保证客户端观察到断连 → **采纳** → 等待客户端实际观察到 QUIC 连接关闭后再放行确认并断言返回 `Err`。
  6. `[P2]` 阻塞校验测试在回归单线程 worker 时会挂死 → **采纳** → 在 `release_rx.recv()` 前直接 `assert_ne!(current_tid, runtime_tid)`。
  7. `[P2]` mDNS `scan` 跨接口配额测试仅配单接口 → **采纳** → 改为双假接口（接口 1 返回 64 无效前缀，接口 2 稍晚返回合法 LAN IPv4）。
  8. `[P2]` 原生剪贴板交互缺目标机实测 → **记录专项单测 + 保留待现场** → 补记 ROG `win32::clipboard`（21 passed）/ `clipboard_cache`（5 passed）与 Mac mini `ws-daemon clipboard`（39 passed）目标机实跑统计；需真人操作的桌面资源管理器/Finder 复制粘贴与真机锁屏（严禁无人值守改写用户系统剪贴板或锁屏）继续诚实保留在「待现场批次」。

### 第 7 轮（整改 diff `5527482..HEAD`，基线 `4f7d8b3`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-001519-231-review.prompt.md`；审查前后核验 `HEAD = 4f7d8b3f1bba24135a0cf273660dd30d779a9867`、`git status --porcelain` 均为空。
- **结论**：`findings: 4（high 4 / P2 0 / P3 0）` — 全部 4 条均采纳整改（提交 `254949d`）：
  1. `[high]` Windows 仍可能发布缺少本次 `recent` 条目的 `Completed` 状态 → **采纳** → 在 `on_applied` 回调内同一次 `Inner` 加锁同时写入文件 `recent` 与 `Completed`，移除异步侧延后写 `recent`，补单测确认慢收尾期间快照已原子包含两者。
  2. `[high]` 提交等待新增租约订阅可能同步卡住 Tokio worker → **采纳** → 启动阻塞任务前预先取得两个租约的 `watch::Receiver`，`select!` 仅轮询已有接收端；Win32 平台层在 `on_applied` 返回后立即显式释放两个 `lock_live()` 守卫、不跨 `metadata` 收尾。
  3. `[high]` 准备阶段超时后脱离等待的任务仍持有 `cache_guard` → **采纳** → `cache_guard` 保留在异步外层，赢得 `Preparing -> Aborted` CAS 后立即释放门禁；补回归测试验证旧准备任务保持阻塞时锁屏清理立即取得门禁清空缓存。
  4. `[high]` 并发 LRU 清理仍可用旧快照误删提交收尾中的目录 → **采纳** → `maintain_cache` 先取得 `cache_lock` 再采样最新活跃集合并将 owned 门禁移入 `spawn_blocking`，消除唯一重入调用点，补旧快照回归测试。

### 第 8 轮（整改 diff `4f7d8b3..HEAD`，基线 `1b9527b`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-003747-381-review.prompt.md`；审查前后核验 `HEAD = 1b9527b95cb8bf2ea1a0f019f98a9ffedac18b74`、`git status --porcelain` 均为空。
- **结论**：`findings: 5（high 2 / P2 3 / P3 0）` — 全部 5 条均采纳整改（提交 `600c741`，仅涉及 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）：
  1. `[high]` 缓存门禁把整个 registry 通知桥和同连接取消请求堵在文件传输后面 → **采纳** → 移除 `offer_authenticated` 与 `pull_file` 对 `maintain_cache().await` 的同步等待，保留启动、周期及写入结束后的维护，补持锁立即返回回归测试。
  2. `[high]` 空闲 LRU 扫描与锁屏重叠时 UI 快照仍返回旧剪贴板状态 → **采纳** → 在 `recent_and_pending_file_offers` 同一次 `Inner` 加锁内检查 `session_locked`，锁屏时立即返回空 `recent` 与空 `pending_files`，补锁屏与真实 `maintain_cache` 重叠回归测试。
  3. `[P2]` 租约释放回归会先卡死快照到达不了超时探测 → **采纳** → 先跑带超时租约探测（超时先放行平台线程再 panic），确认释放后再在慢收尾仍阻塞时读快照。
  4. `[P2]` 准备超时测试未等脱离任务退出即读提交计数 → **采纳** → 增测试钩子 `platform_task_done_hook`，有界等待阻塞任务退出后再断言零提交。
  5. `[P2]` LRU 回归测试未严格证明清理任务已停在等门禁处 → **采纳** → 持门禁期间以 `pin!` 显式轮询一次 `cleanup.as_mut().poll(...)` 确认 `Poll::Pending` 后再创建 `ActiveFileGuard`。

### 第 9 轮（整改 diff `1b9527b..HEAD`，基线 `e9d12bc`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-005513-352-review.prompt.md`；审查前后核验 `HEAD = e9d12bc61615da0aab849ffc6f8b9481f75376c5`、`git status --porcelain` 均为空。
- **结论**：`findings: 3（high 2 / P2 1 / P3 0）` — 全部 3 条均采纳整改（提交 `4b96ee9`，仅涉及 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）：
  1. `[high]` 延迟的锁屏清理会删除解锁后新收到的文件 offer → **采纳** → `on_session_locked()` 同锁同步清空 `files`/`recent`/`high_water`/`outbound_files`（保留 `active_file_commits` 由 `ActiveFileGuard::drop` 自然释放），延后任务 `clear_locked_cache_disk()` 仅清磁盘，补回归测试。
  2. `[high]` 全量快照跨越锁屏时仍会返回先收集主机的旧元数据 → **采纳** → `snapshot()` 遍历完全部主机路由后、预算裁剪前复查 `session_locked`，已锁屏则清空每行 `recent` 与 `pending_files`，补双主机回归测试。
  3. `[P2]` LRU 回归测试轮询的是 `JoinHandle` 而非直接推进 `maintain_cache()` future → **采纳** → 直接 `pin!(coord.maintain_cache())` 并显式轮询确认 `Poll::Pending` 后再创建 guard 与有界等待。

### 第 10 轮（整改 diff `e9d12bc..HEAD`，基线 `4b7f2c7`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-010456-420-review.prompt.md`；审查前后核验 `HEAD = 4b7f2c7ef2e43fb7f5874f3c676a06b2da68624f`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 2 / P2 0 / P3 0）` — 全部 2 条均采纳整改（提交 `fbad1ac`，仅涉及 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）：
  1. `[high]` 延迟清盘期间，锁屏前开始处理的 `offer()` 仍能在二次加锁后把已清空的 `high_water` 和 `files` 写回 → **采纳** → 将 `session_locked` 检查、`high_water` 更新与 `files` 插入合并至唯一一次 `Inner` 加锁内，与 `on_session_locked()` 严格互斥，补确定性回归测试。
  2. `[high]` `snapshot()` 跨越锁屏和解锁时仍会返回先收集主机的旧元数据 → **采纳** → 先完成全部主机的 `clipboard_route().await`，再在唯一一次 `Inner` 加锁内统一读取 `session_locked` 与所有主机的 `recent`/`pending_files`（`lease.live()` 严守锁序在 `Inner` 锁外检查），补双主机跨越锁屏+解锁回归测试。

### 第 11 轮（整改 diff `4b7f2c7..HEAD`，基线 `bc55fb6`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-011350-786-review.prompt.md`；审查前后核验 `HEAD = bc55fb66f628cac4cc774b32ddb61d51db9319f6`、`git status --porcelain` 均为空。
- **结论**：`findings: 2（high 2 / P2 0 / P3 0）` — 全部 2 条均采纳整改（提交 `80c63e8`，仅涉及 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）：
  1. `[high]` `offer()` 将 `Inner` 加锁放在校验和序号采样之后，锁屏期间进入的 offer 若在间隙解锁仍可写入 → **采纳** → 将唯一 `Inner` 加锁与 `session_locked` 检查前移至 `offer()` 入口，在同一临界区完成校验、`port.sequence()`、`high_water` 与 `files` 更新，补互斥回归测试。
  2. `[high]` `snapshot()` 锁外核验 `lease.live()` 期间跨越锁屏仍会返回旧元数据 → **采纳** → `Inner` 增 `lock_epoch: u64`（每次锁屏递增），`snapshot()` 在 `trim_snapshot_file_budget()` 前复核 `session_locked` 与 `lock_epoch`，变化时清空所有行元数据并保留主机设置，补租约核验期间锁屏与锁屏+解锁回归测试。

### 第 12 轮（整改 diff `bc55fb6..HEAD`，基线 `e47c28e`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-012508-1948-review.prompt.md`；审查前后核验 `HEAD = e47c28e0393a4d274c5a820f7bb78f550facd75c`、`git status --porcelain` 均为空。
- **结论**：`findings: 3（high 2 / P2 1 / P3 0）` — 全部 3 条均采纳整改（提交 `6801c82`，仅涉及 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）：
  1. `[high]` `offer()` 等待 `Inner` 后才采样序号可能覆盖等锁期间的新复制 → **采纳** → 在等待 `Inner` 前捕获到达时刻 OS 序号 `expected_os_seq`，保留锁内锁屏判定及元数据写入，补序号 100→101 回归测试。
  2. `[high]` `snapshot()` 在 `trim_snapshot_file_budget()` 期间跨越锁屏仍会返回旧元数据 → **采纳** → 将 `session_locked / lock_epoch` 复核移到 `trim_snapshot_file_budget()` 之后紧邻返回前，测试覆盖租约核验后及裁剪后锁屏（含锁屏+解锁）。
  3. `[P2]` `offer()` 回归测试用 25 ms 超时推断等锁存在假通过 → **采纳** → 在钩子暂停、尚未启动锁屏线程前确定性断言 `inner.try_lock()` 返回 `WouldBlock`。

### 第 13 轮（整改 diff `e47c28e..HEAD`，基线 `1d81174`，2026-12-05）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-013410-750-review.prompt.md`；审查前后核验 `HEAD = 1d8117412a656cddf9673f7c965da1779c666b8d`、`git status --porcelain` 均为空。
- **结论**：`findings: 1（high 1 / P2 0 / P3 0）` — 采纳整改（提交 `aba180b`，仅 `+58/-4`）：
  1. `[high]` `offer()` 锁外采样 OS 序号后、获取 `Inner` 前若完成「锁屏 + 解锁」仍会写入旧元数据 → **采纳** → 新增无锁 `lock_state: AtomicU64`（bit 0 = 锁屏，高 63 位 = `lock_epoch`），在 `offer()` 入口无锁读取 `entry_lock`/`entry_epoch` 并保留锁外采样 OS 序号，拿到 `Inner` 后校验 `session_locked || lock_epoch != entry_epoch` 拒绝跨锁屏窗口的旧 offer，补 `offer_before_inner_hook` 回归测试。

### 第 14 轮（整改 diff `1d81174..HEAD`，基线 `f54c635`，2026-12-05，收口）

- **执行器与只读核验**：`pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`），任务书 `.review/runs/20261205-014100-531-review.prompt.md`；审查前后核验 `HEAD = f54c635e00f113e5010441c507931ed6843a43fe`、`git status --porcelain` 均为空。
- **结论**：**`findings: 0`（0 high / 0 P2 / 0 P3）** — 第 13 轮唯一 high 已完全闭合，未发现引入回归，达到 R6 审查收口标准。

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-06/BLOCKED.md` 停下呼人，禁止放宽验收标准。

## 本轮实测

- **环境与隔离基线**：工作树 `C:\Users\Click\.t3\worktrees\workstation-hub\round-06-494010fa4fd1fee0`（分支 `round-06`，基线 `main = 8bb63298bdf93bc577ac0fe86a0b24c35478277e`）；ROG Rust 隔离 `CARGO_TARGET_DIR=D:\target-r6`；`client-odin/vendor/imgui` 按 `scripts/fetch-imgui.sh` 拉取 `odin-imgui @ 5402a803e04966bbaf1c3a4632ed44e1a59f9af8`。
- **4A 画板收口基线与 4B UI 铁律核验**：
  - 4A 固定样例收口提交 SHA：`173df514c7be103f302305ac3e2e3839ecff0859`。
  - 4B 核验 `git diff 173df514c7be103f302305ac3e2e3839ecff0859..638e5ab -- client-odin/ui/theme.odin` 为 0 行；`client-odin/ui/` 仅改动数据绑定与交互回调，未改动布局尺寸与主题 token。
  - 抓图产出（gitignored `client-odin/out/diagnostics/r6-4a-captures/`）：画板 01/02/03/06/07/08 浅/深色与画板 07/08 窄窗口共 12 张非空 PNG，目视确认无重复图标文案、无截断、可纵向滚动。
- **ROG 全量门禁与 Odin 构建/测试**：
  - `CARGO_TARGET_DIR=D:\target-r6` 下 `"C:\Program Files\Git\bin\bash.exe" scripts/validate.sh`：**7/7 全通过**（`fmt` / `clippy -D warnings` / `cargo test --workspace --locked` 共 **443+ passed, 0 failed** / `cargo deny check` ok / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）。
  - `powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 warnings / 0 errors**；静态 CRT 校验 ImGui 库指令为 `LIBCMT`，两 exe 均无 `MSVCRT`/`VCRUNTIME`/`UCRT` DLL 导入。
  - `odin test client-odin/ipc -collection:wsui_deps=client-odin/out/odin`：**50/50 通过，0 内存泄漏**。
  - `odin test client-odin/ui -collection:wsui_deps=client-odin/out/odin`：**12/12 通过，0 内存泄漏**。
  - `ws-ui.exe --mock --smoke-recovery`：**10/10 通过**（exit 0，句柄稳定 1062，private 约 83.4 → 87.2 MB）。
- **Mac mini 隔离跨平台门禁（`/tmp/ws-r6-verify`，`CARGO_TARGET_DIR=/tmp/ws-r6-target`，测后清理源码目录）**：
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`：**0 warnings 通过**。
  - `cargo test --workspace --locked`：**606+ passed / 0 failed**（含 `ws-daemon` 212 + dispatch 16、`ws-cli` 10、`ws-core`、`ws-proto`、`ws-agent`）。
- **ROG ↔ Mac mini 双机隔离实测（ROG `--root D:\target-r6\e2e-r6-live --pipe-suffix r6live` ↔ Mac mini `/private/tmp/ws-r6-e2e-live` 端口 `17447`，`mdns_interfaces = ["bridge0"]`）**：
  - 真机排雷记录：首次实测发现三处真实 OS 网络栈坑并当场修复回归——① Windows 客户端需设 `IP_MULTICAST_IF`；② macOS `bridge0` 设 `IP_BOUND_IF` 会吞入站组播，改为 `SO_REUSEADDR + SO_REUSEPORT + bind(0.0.0.0:5353)` + 基于接口子网掩码的源 IP 白名单过滤；③ macOS 同接口多 IPv4 重复 `join_multicast_v4` 报 `EADDRINUSE (48)`，改为单接口单次入组。
  - 修复后真机 `ws.exe --pipe-suffix r6live discover --timeout 2500` 输出：
    ```text
    110dee33998190d8 bound=unbound
      10.0.0.2:17447 Usb4Tb 以太网 4
      192.168.100.169:17447 Usb4Tb 以太网 4
    ```
    与 Mac 隔离实例 `spki_sha256 110dee33998190d843b2875f...` 精确匹配；Windows 防火墙 `ws-agent` 规则数 `before=0 after=0`（无弹窗、无管理员步骤）。
  - Mac UDS `ws pair open --ttl 120` 格式校验通过（8 字符 `XXXX-XXXX`，不打印原文）、重复打开返回 `pair_busy`、`ws pair close` 返回 `closed true`；ROG `ws policy list` / `reload` 正常。
  - 空闲资源实测（规则 12）：ROG `ws-agent` `WorkingSet64` = `20.9–22.3 MB`（≤ 30 MB）；Mac `ws-daemon` `ps -o rss` = `68,528–68,736 KiB`（≈ `67.1 MB` ≤ 80 MB）。
  - 隔离与清理核验：测试进程均按精确 PID 终止，临时目录清理完毕，测后 `lsof -nP -iUDP:17447` 无监听，生产 `7443` 全程保持 PID `1257` 未受影响。
- **第 1 轮审查整改后三平台全量复测（2026-12-04，提交 `c9ed016` / `5881fc8` / `6820258`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**460 passed / 0 failed**）；`odin test client-odin/ipc` **55/55 通过（0 泄漏）**；`odin test client-odin/ui` **15/15 通过（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 warnings / 0 errors**；`--mock --smoke-recovery` **10/10 通过**；`client-odin/ui/theme.odin` 相对 4A 收口 SHA `173df51` 为 **0 行 diff**。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**624 passed / 0 failed**（`ws-daemon` 218 + dispatch 16）；真机隔离复测（端口 `17447`，`mdns_interfaces = ["bridge0"]`）：`mDNS responder bound by kernel if_index interface=17 bound=true`，ROG `ws.exe discover` 精准发现 `b659f44068fda816` 双端点（`10.0.0.2:17447` / `192.168.100.169:17447`），`SIGTERM` 优雅停机 `GRACEFUL_EXIT_RC=0 ELAPSED_S=0`，生产 `7443` 全程保持 PID `1257`。
  - **Arch Linux 130 (Linux x86_64)**：`ssh 130` 隔离目录 `/tmp/ws-r6-linux-verify`（`CARGO_TARGET_DIR=/tmp/ws-r6-linux-target`，测后清理源码目录，未触碰生产 `7443`）：`rustc 1.98.1`，`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**588 passed / 0 failed**（`ws-daemon` 183 + dispatch 15，含 Linux `IP_PKTINFO` mDNS、CPace、UDS 配对窗口与 `AsyncFd` 停机测试）。
- **第 2 轮审查整改后三平台全量复测（2026-12-04，提交 `b09e716` / `c784418`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**476 passed / 0 failed**）；`odin test client-odin/ipc` **59/59 通过（0 泄漏）**；`odin test client-odin/ui` **16/16 通过（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 warnings / 0 errors**；Diagnostics smoke **10/10 通过**；`client-odin/ui/theme.odin` 相对 4A 收口 SHA `173df51` 为 **0 行 diff**。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**640 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**601 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 3 轮审查整改后三平台全量复测（2026-12-04，提交 `8eac2be` / `0f7fa62`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**487 passed / 0 failed**）；`odin test client-odin/ipc` **62/62 通过（0 泄漏）**；`odin test client-odin/ui` **16/16 通过（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 warnings / 0 errors**；Diagnostics smoke **10/10 通过**；`client-odin/ui/theme.odin` 相对 4A 收口 SHA `173df51` 为 **0 行 diff**。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**654 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**610 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 4 轮审查整改后三平台全量复测（2026-12-04，提交 `003be19` / `e12811d`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**494 passed / 0 failed**）；`odin test client-odin/ipc` **63/63 通过（0 泄漏）**；`odin test client-odin/ui` **16/16 通过（0 泄漏）**；`client-odin/build.ps1` 普通与 `-Diagnostics` 均 **0 warnings / 0 errors**；Diagnostics smoke **10/10 通过**；`client-odin/ui/theme.odin` 相对 4A 收口 SHA `173df51` 为 **0 行 diff**。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**662 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**613 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 5 轮审查整改后三平台全量复测（2026-12-04，提交 `fd5debb`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**498 passed / 0 failed**）；Odin 未变动（延续 `003be19` 验证：IPC 63/63、UI 16/16、0 泄漏、构建 0 warning、smoke 10/10、`theme.odin` 0 diff）。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**665 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**613 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 6 轮审查整改后三平台全量复测（2026-12-05，提交 `df32822`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**501 passed / 0 failed**；其中 `cargo test -p ws-agent --locked win32::clipboard` **21 passed / 0 failed**、`clipboard_cache` **5 passed / 0 failed**）；Odin 未变动（延续 `003be19` 验证：IPC 63/63、UI 16/16、0 泄漏、构建 0 warning、smoke 10/10、`theme.odin` 0 diff）。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**665 passed / 0 failed**（其中 `cargo test -p ws-daemon --locked clipboard` **39 passed / 0 failed**；测后清理临时源码目录，未触碰生产 `7443` PID `1257`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**613 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 7 轮审查整改后三平台全量复测（2026-12-05，提交 `254949d`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**502 passed / 0 failed**）；Odin 未变动（延续 `003be19` 验证：IPC 63/63、UI 16/16、0 泄漏、构建 0 warning、smoke 10/10、`theme.odin` 0 diff）。
  - **Mac mini (macOS)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**665 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443` PID `1257`）。
  - **Arch Linux 130 (Linux x86_64)**：隔离目录 `cargo clippy --workspace --all-targets --locked -- -D warnings` 0 警告，**613 passed / 0 failed**（测后清理临时源码目录，未触碰生产 `7443`）。
- **第 8 轮审查整改后复测（2026-12-05，提交 `600c741`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（含剪贴板定向测试 **58/58 通过**）；Odin 未变动（延续 `003be19` 验证：IPC 63/63、UI 16/16、0 泄漏、构建 0 warning、smoke 10/10、`theme.odin` 0 diff）。
  - **Mac mini / Arch Linux 130**：本轮仅改动 Windows `ws-agent` 剪贴板两文件（`ws-daemon` / `ws-core` / `ws-proto` 0 改动），且执行时 ROG 已离开办公室网段（处于家庭 WLAN `192.168.3.186`、Tailscale 停止），`192.168.100.169` 与 `192.168.100.130` SSH 不可达；两台非 Windows 目标机延续第 7 轮提交 `254949d` 的全绿实测记录（Mac 665 passed / Linux 613 passed），后续回到办公室网段或连回 Tailscale 后可顺手补跑一轮最终确认。
- **第 9 轮审查整改后复测（2026-12-05，提交 `4b96ee9`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**506 passed / 0 failed**，剪贴板协调器 39/39、宽泛 `clipboard::` 60/60）；Odin 未变动（延续 `003be19` 验证）；Mac mini / Arch Linux 130 代码零改动且家庭网段不可达，延续第 7 轮全绿记录。
- **第 10 轮审查整改后复测（2026-12-05，提交 `fbad1ac`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**507 passed / 0 failed**，剪贴板定向测试 **61/61**）；Odin 未变动（延续 `003be19` 验证）；Mac mini / Arch Linux 130 代码零改动且家庭网段不可达，延续第 7 轮全绿记录。
- **第 11 轮审查整改后复测（2026-12-05，提交 `80c63e8`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**508 passed / 0 failed**，剪贴板定向测试 **62/62**）；Odin 未变动（延续 `003be19` 验证）；Mac mini / Arch Linux 130 代码零改动且家庭网段不可达，延续第 7 轮全绿记录。
- **第 12 轮审查整改后复测（2026-12-05，提交 `6801c82`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**509 passed / 0 failed**，剪贴板定向测试 **63/63**）；Odin 未变动（延续 `003be19` 验证）；Mac mini / Arch Linux 130 代码零改动且家庭网段不可达，延续第 7 轮全绿记录。
- **第 13 轮审查整改后复测（2026-12-05，提交 `aba180b`，仅改 `crates/ws-agent/src/clipboard.rs` 与 `clipboard/tests.rs`）**：
  - **ROG (Windows)**：`CARGO_TARGET_DIR=D:\target-r6` 下 `scripts/validate.sh` **7/7 全通过**（**510 passed / 0 failed**，剪贴板定向测试 **64/64**）；Odin 未变动（延续 `003be19` 验证）；Mac mini / Arch Linux 130 代码零改动且家庭网段不可达，延续第 7 轮全绿记录。
- **待现场批次（需真人在双机桌面前完成，不把未做当通过）**：
  - Win ↔ Mac 桌面资源管理器 / Finder 原生 `CF_HDROP` / `public.file-url` 真实文件复制粘贴、大文件断点续传中断恢复、`Zone.Identifier` / `com.apple.quarantine` 实机右键/属性检查及真机锁屏清空验证；
  - 真实桌面 `ws-ui.exe` 画板 07/08 交互点击与跨机 CPace 完整 UI 联调体验确认。
