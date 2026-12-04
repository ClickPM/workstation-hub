# Round 06 — M3：mDNS 发现与 CPace 配对、Win ↔ Mac 文件剪贴板、环境策略编辑器与完整画板收尾

> 状态：进行中　里程碑：M3　分支：`round-06`　基线：`main` = `8bb63298bdf93bc577ac0fe86a0b24c35478277e`　工作树：`C:\Users\Click\.t3\worktrees\workstation-hub\round-06-494010fa4fd1fee0`

## 角色（所有者 2026-12-04 指定）

- **核心主控（本会话）**：Antigravity / `Gemini 4 Neon (High)`（负责任务卡拆解、分批编排、门禁协调、对审查 findings 做“是否触发审查代替设计 / 非阻断机制类修复”校准；**不直接参与编码**）
- **开发者（coder）**：T3 `delegate_task` → `pi` / `cliproxy-dmit/yzrs/step-5`（`thinking: max`，`isolation: "shared"`）
- **审查者（review）**：T3 `delegate_task`（`role: "review"`）→ `pi` / `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，`isolation: "shared"`；严格只读、不改文件、不做 git 写操作、不跑构建/测试；每轮新开独立审查任务，审查前后核验 `git status --porcelain` 与 `HEAD` 一致）

## 目标

完成 M3 里程碑全部三项核心能力及其 `ws-ui` / `ws-cli` 端到端闭环：
1. **mDNS 局域网发现 + CPace 配对**：服务端仅在 `daemon.toml` 允许接口广播 `_workstation-hub._udp.local.`（仅暴露 `v=1` 与 SPKI 前 8 字节）；主控端按 E12 结论使用 RFC 6762 § 6.7 legacy 单播应答查询（不绑 5353、无防火墙弹窗）；服务端仅经本地 UDS 打开单窗口 CPace 配对（8 位无歧义 base32 配对码、最多 3 次失败即关闭、TTL 自动过期），主控端经 `wsh-pair/1` 完成绑定双方 TLS SPKI 的 RFC 9807 CPace 密钥交换与双向确认并原子写入信任库与 `hosts.toml`；已绑定主机发现新地址支持安全合并到端点。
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
| 2 | CPace 密码学原语与传输通道 | **RFC 9807 CPace-Ristretto255-SHA512（新增直接依赖 `curve25519-dalek`，BSD-3-Clause）+ 独立 QUIC ALPN `wsh-pair/1`（配对专用 TLS 1.3 校验器调用 `verify_tls13_signature` 导出双方真实 SPKI，CPace 密钥确认严格绑定 `client_spki_sha256 \|\| server_spki_sha256`）** | 引入第三方小众 `cpace` crate 或跑在无 TLS UDP 上 | `curve25519-dalek` 为 Rust 生态主流审计级实现、BSD-3-Clause 兼容 GPL-3.0、`ws-core` 保持 `#![forbid(unsafe_code)]`；`wsh-pair/1` 复用 quinn 传输可靠性且坚持规则 4/7「身份只从已验证 TLS 握手推导」。**按推荐项开工，待确认** |
| 3 | 文件剪贴板条目边界（目录与符号链接） | **仅支持普通文件（单文件或多普通文件）；遇到目录、符号链接、硬链接或特殊文件一律在源端/接收端拒绝，不打包目录** | 递归打包目录为 tar/zip | 03 § 2 明确「从不自动拉取文件夹」、research/04 § 4.4 明确拒绝符号链接与硬链接；禁止目录打包避免路径穿越/zip 炸弹与大目录同步阻塞，完全覆盖画板 01/03/06 文件传输边界。**按推荐项开工，待确认** |
| 4 | 文件名 Unicode NFC/NFD 冲突检测依赖 | **新增直接依赖 `unicode-normalization`（MIT OR Apache-2.0）** | 手写简化 ASCII 折叠 | research/04 § 4.4 明确要求处理大小写与 Unicode NFC/NFD 冲突（NTFS ↔ APFS 典型安全坑），`unicode-normalization` 轻小、纯安全 Rust、许可证完全兼容。**按推荐项开工，待确认** |
| 5 | `ws pair open --ttl <sec>` 服务端入口 | **同时支持 `ws-daemon pair open --ttl <sec>` 与 `ws-cli`（Unix 侧经 `ws.sock` UDS 调用 `trust.pair_open`），Windows 侧 `ws.exe pair open` 继续返回 `not_supported`** | 仅 `ws-daemon pair open` | 画板 07 与 04 § 1.3 展示的命令均为 `ws pair open --ttl 120`；两端同构让服务端直接复制命令即可用，同时严守「配对窗口仅限服务端本机 UDS」安全边界。**按推荐项开工，待确认** |
| 6 | 策略编辑器 `policy.put` 与 `display_sleep` 授权策略 | **`policy.put` 支持增/改规则、校验并原子写盘热生效；凡含 `display_sleep` 且 `enabled = true` 的规则，保存前必须与 `policy.set_enabled` 同样实时校验全部目标 `allow_remote_display_sleep = true`，未授权允许保存为禁用态（`enabled = false`），绝不代改远端配置** | 未授权时连禁用态也不允许保存 | 既保证用户可编辑草稿规则，又死守 02 § 3.3 / 4.1 物理安全红线。**按推荐项开工，待确认** |

### 新增直接依赖清单（规则 1）

| Crate | 许可证 | 用途与理由 | 归属 Crate |
|---|---|---|---|
| `socket2` | `MIT OR Apache-2.0` | mDNS 服务端在 `ws-daemon` 平台层绑定 / 加入组播；核心客户端 legacy 查询使用 Tokio UDP | `ws-core` / `ws-daemon`（服务端仅 macOS / Linux） |
| `curve25519-dalek` | `BSD-3-Clause` | RFC 9807 CPace-Ristretto255-SHA512 群运算与哈希到曲线，支持纯安全 API | `ws-core` |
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
  - `cpace.rs`：RFC 9807 CPace-Ristretto255-SHA512、8 位 Crockford/无歧义 base32 配对码（`XXXX-XXXX`）、双向 MAC 密钥确认、配对窗口状态机（单窗口、TTL、3 次失败锁死）；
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

（待批次 6 独立只读审查后逐轮回填）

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
- **待现场批次（需真人在双机桌面前完成，不把未做当通过）**：
  - Win ↔ Mac 桌面资源管理器 / Finder 原生 `CF_HDROP` / `public.file-url` 真实文件复制粘贴、大文件断点续传中断恢复、`Zone.Identifier` / `com.apple.quarantine` 实机右键/属性检查及真机锁屏清空验证；
  - 真实桌面 `ws-ui.exe` 画板 07/08 交互点击与跨机 CPace 完整 UI 联调体验确认。
