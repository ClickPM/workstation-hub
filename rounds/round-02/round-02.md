# Round 02 — `ws-daemon`（macOS / Linux）

> 状态：进行中（2026-12-01 开工：平台层 + Sunshine 托管；网络层与 RPC 分发待 R1 接口稳定）　里程碑：M1-②　分支：`round-02`（独立 worktree，由 T3 建立，路径 `/Users/clcik/.t3/worktrees/workstation-hub/t3-ca76dcd3-acc091e8214e0e87`）　基线：`round-01` 骨架提交 = `82f40f5`；R1 合并 `main` 后改为合入 `main`

## 角色（由所有者指定；空着就先问，不自选）

- 总监督：Claude（T3 主会话）/ Claude Opus 5.5（所有者指定 2026-12-01）：派发任务、判定审查结论、异常兜底；不写产品代码。
- 开发者（主会话）：Devin Fusion（Claude Opus 5.5 + SWE-2.1）/ `thought_level = xhigh`，经 T3 `delegate_task` 派发（所有者指定 2026-12-01）
- 审查者：Codex CLI / `gpt-6.2-sol`，`model_reasoning_effort = xhigh`，`codex exec -s read-only`（所有者指定 2026-12-01）
- **额度受限时的替换**（所有者预先指定 2026-12-01）：任一方因额度受限无法继续，替换为 Antigravity（`agy`）/ `gemini-4-neon`、`high`。两方同时落到 Gemini → 停下等所有者。

## 目标

`ws-daemon` 在 Mac mini 与 Arch 130 上以当前用户运行，只监听显式地址，经 `ws-core` 的 mTLS 控制连接提供 02 § 1.3 中服务端的 RPC 与事件（剪贴板除外，属 R5）。具体要求：
- 托管官方预发布版 Sunshine，强制安全配置；
- 按 E5 的「地址唯一匹配」完成 `pairing_id` 配对；
- Mac 用进程内 IOAVService 做 DDC，Linux 用 libddcutil；
- 采集目标默认物理屏，虚拟屏按需（D1 改裁）；
- 两台机器空闲 RSS ≤ 30 MB。

## 前置

- Phase 0′：E2、E3、E5、E9、E13 已出结论（R0，2026-12-01）。实现以各记录「结论」段和已回改的 02 / research/03 / research/04 为准。
- **与 R1 并行**：
  - 从 R1 的骨架提交分出，先做平台层（`src/platform/{macos,linux}/`）与 Sunshine 托管；
  - 等 `ws-core` 的服务端接口稳定（总监督通知）后，再接网络层与 RPC 分发；
  - R1 合并 `main` 后把 `main` 合进本分支（所有者已授权），本轮审查范围为 `main...HEAD`。
- **单写者**：本轮不改 `crates/ws-proto/`、`crates/ws-core/`。需要它们的改动时报总监督，由 R1 开发者实现；R1 已合并后改动在本分支进行，并按规则 4 先改 02。
- 机器：Mac mini M4（本机，macOS 27.2.1）、Arch 130（SSH `130`，GNOME + GDM，kernel 7.3.6）。Mac↔Arch 经 `bridge0`：Mac `10.0.0.2` / `192.168.100.169`，Arch `10.0.0.3` / `192.168.100.130`。
- 上游：Sunshine `v2026.1128.53041`（两台都已装；Mac 的 Sunshine 所有者未在使用，可随意改配置、重置凭据）。

## 裁定门

| # | 问题 | 推荐 | 备选 | 状态 |
|---|---|---|---|---|
| 1 | 开发者 / 审查者 | —（所有者指定） | — | 已裁定（2026-12-01），见「角色」 |
| 2 | `custom_hook` 的服务端定义（02 只有 `policies.toml` 一侧，`daemon.toml` 里没有 hook 名到命令的映射） | **本轮只实现 `at_most_once` 落账框架；`custom_hook` 一律返回 `unknown_hook`；hook 定义记 BACKLOG 待所有者裁定**（M1 只要求 3 条核心规则，都不含 hook） | 本轮在 02 `daemon.toml` 新增 `[hooks]` 并实现 | 按推荐开工，待确认 |
| 3 | 信任库格式与路径（04 § 1 第 5 步只说「`0600` 信任库」） | **先在 02 § 3.4 补上**：路径与 `daemon.toml` 同目录，TOML，条目为 `{ spki_sha256, label, added_at }`；只有一个写者（运行中的 daemon；daemon 未运行时由 CLI 子命令持锁、用「临时文件 + rename」写）；然后实现 | 二进制格式 / 交 R3 决定 | 按推荐开工，待确认；02 § 3.4 已补（`c17ffc4`），实现随网络层 |
| 4 | Linux 的 DDC 绑定 | **在 `src/platform/linux/` 自写 libddcutil 最小 FFI**（`unsafe` 在平台层，带 `// SAFETY:`；libddcutil 为 GPL-2.0-or-later，可与 GPL-3.0-or-later 组合） | 引第三方 `ddcutil-sys` 类 crate（需逐个查许可证与维护状态） | 按推荐开工，待确认 |
| 5 | Linux 显示电源 | **zbus 调 `org.gnome.Mutter.DisplayConfig` 的 `PowerSaveMode`** | `xset` / `wlr-randr`（Arch 是 GNOME Wayland，不适用） | 按推荐开工，待确认 |

## 交付物

**A. 跨平台部分**（`crates/ws-daemon/src/`）
- `daemon.toml` 加载与校验（类型来自 `ws-proto`）：`listen` 只接受显式地址，拒绝 `0.0.0.0` / `::`（规则 2）；路径若 02 / 04 未给出，先补 02。
- 子命令：
  - `ws-daemon run`；
  - `ws-daemon identity show`：密钥不存在时首次生成，私钥 `0600`；
  - `ws-daemon trust add-client --label <名称>`：SPKI 从 stdin 读入；
  - `ws-daemon trust list|remove`；
  - 语义见 04 § 1 第 5 步。
- 本地 UDS `0600`，路径见 02 § 4.1：只承载 `trust.list|remove`，**远端 QUIC 一律拒绝**特权操作（规则 7）。
- RPC（02 § 1.3）：
  - `host.info` / `host.privacy_status` / `host.network_interfaces`（含网桥成员）；
  - `display.list` / `display.read_vcp` / `display.set_vcp`（`expected_owner` CAS、`switch_cooldown_s` 冷却、幂等）/ `display.ensure_capture_target`（mac）；
  - `policy.report_master_state` + `PresenceLease`；
  - `policy.exec_action`：`display_wake` / `display_sleep` 受 `power.allow_remote_display_sleep` 约束；`custom_hook` 按裁定 2；
  - `sunshine.status` / `pair_begin` / `pair_cancel` / `end_session`。
- 事件：`event.display_changed` / `event.owner_changed` / `event.health_changed`，带 `seq`、可重放。
- Sunshine 托管：
  - 安装校验：mac 用 `spctl -a -vv` 核对 Team ID `F8XQ7XCN2R`，**不重签**；版本要符合 `release_channel = "prerelease"` 与 pins；
  - 强制 `origin_web_ui_allowed = pc`、`lan_encryption_mode = 2`、`wan_encryption_mode = 2`，写入幂等、能回滚（规则 9）；
  - `sunshine --creds` 设 32 字节随机管理员凭据，凭据文件 `0600`，不进日志（规则 8）；
  - 管理 API 客户端只连 `127.0.0.1:47990`；
  - `pair_begin` 按 02 / E5：恰好一个待配对会话的 `address` 属于发起方控制连接的对端地址才提交；失败、超时或取消时立即 `DELETE /api/pin`；`timeout_s` 覆盖 PIN 错误时的 `ping_timeout` 等待；
  - `/api/apps/close` **只**出现在 `end_session`（规则 2）。

**B. macOS 平台层**（`src/platform/macos/`，`unsafe` 带 `// SAFETY:`）
- IOAVService DDC：枚举时跳过没有 IORegistry 路径的显示器，不回退 `m1ddc`；读回可靠性按 02 的 `vcp_readback` 标注。
- 显示电源：`display_sleep` / `display_wake`；**不实现任何锁屏**（规则 2）。
- `CGVirtualDisplay` 按需虚拟屏，满足 research/03 § 2.1 的约束：
  - 用 UUID 识别同一块虚拟屏；
  - 只在创建时定模式；
  - 重配置回调注册在 AppKit 运行循环；
  - 不设为主显示器。
  - 每次创建后重写 `output_name`、重启 Sunshine，并从 Sunshine 日志确认它选中的就是该编号。
- `privacy_status`：
  - Sunshine 的屏幕录制、辅助功能、系统录音 TCC 状态；
  - 本进程的 `NSPasteboard.accessBehavior`。
- `extras/macos-bundle/`：
  - `Info.plist`（`WorkStationDaemon.app`）；
  - LaunchAgent 模板 `dev.workstationhub.daemon.plist`（`LimitLoadToSessionType=Aqua`、`RunAtLoad`、`KeepAlive`、`AssociatedBundleIdentifiers`）；
  - `rcodesign` 签名脚本。签名用的自签 P12 放在仓库外、权限 `0600`，**不入库**（规则 8）。

**C. Linux 平台层**（`src/platform/linux/`）
- libddcutil DDC（裁定 4）。
- 显示电源（裁定 5）。
- `privacy_status`：`i2c` 权限、`gsd-power` 挂起设置（用户与 `gdm` 两侧）、GDM 自动登录、Sunshine `setcap` 状态。
- `extras/linux/ws-daemon.service`（`systemd --user`）。

**新增直接依赖**（规则 1 清单之外的写明理由与许可证）：

| 依赖 | 许可证 | 理由 |
|---|---|---|
| `clap` | MIT OR Apache-2.0 | 子命令解析（随 `run / identity / trust` 子命令落地，本批未加） |
| `objc2` 系列：`objc2 0.6.5`、`objc2-foundation` / `objc2-app-kit` / `objc2-core-foundation` / `objc2-core-graphics 0.3.2`、`dispatch2 0.3.1` | MIT / Zlib OR Apache-2.0 OR MIT | CoreGraphics / AppKit 绑定与主线程派发，只在 `platform/macos` 使用（`cfg(target_os = "macos")` 依赖） |
| Sunshine 管理 API 的 HTTP 客户端：`hyper 1.12`（client + http1）、`hyper-util 0.1.21`、`http-body-util 0.1.5`、`bytes 1.12.1`、`tokio-rustls 0.26.6`（`ring`，关默认 feature）、`rustls-pki-types 1.16` | MIT / MIT OR Apache-2.0 | 访问本机 `127.0.0.1:47990`；没用 `reqwest`，直接用 hyper http1 便于挂锚定证书的 rustls 校验器、每次请求独立连接、超时即断开 |
| `serde_json 1.0.154` | MIT OR Apache-2.0 | Sunshine 管理 API 的 JSON |
| `sha2 0.11.1` | MIT OR Apache-2.0 | `pairing_id` 日志标签、`edid_hash` |
| `thiserror 2.0.21` | MIT OR Apache-2.0 | 错误类型（与 R1 相同） |
| `tracing 0.1.44` | MIT | 日志（与 R1 相同；只记标签 / 长度，规则 8） |
| `libc 0.2.191` | MIT OR Apache-2.0 | `getuid` / `proc_pidpath` / `kill` / `dlopen` / `getxattr` / `access`，只在 `platform/` |
| 仅 dev：`rcgen 0.14.10`（`ring`，关默认 feature）、`tempfile 3.27` | MIT OR Apache-2.0 | 锚定证书校验器与模拟 HTTPS 服务端测试、临时目录 |

规则 1 清单内已用：`tokio 1.54.1`、`rustls 0.23.46`（`ring`）、`serde` + `toml 1.2.1`、`zbus 5.19.0`（只 linux，`tokio` feature；没选 6.x：新大版本、11 月内连发 4 版）。libddcutil 运行期 `dlopen("libddcutil.so.5")`，不链接，Mac / Windows / CI 构建不受影响。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | 门禁 | `scripts/validate.sh` 全绿；CI 三平台全绿 | Mac、Arch、CI |
| 2 | 只监听显式地址 | `listen` 含 `0.0.0.0` 时拒绝启动。正常启动后 `lsof -nP -iUDP:7443`（mac）和 `ss -ulpn`（linux）只显示配置的地址 | Mac、Arch |
| 3 | 身份与信任 | `identity show` 输出 SPKI 哈希，私钥 `0600`；`trust add-client` 后该客户端可以连接，`trust remove` 后被拒；经远端 QUIC 调信任操作被拒 | Mac、Arch |
| 4 | 跨机 RPC | Arch 上的测试客户端 → Mac 上的 daemon，以及 Mac → Arch：`host.info`、`host.network_interfaces`（Mac 列出 `bridge0` 成员）、`display.list`、`sunshine.status` 都返回正确内容；未信任的密钥连不上 | Mac ↔ Arch |
| 5 | Mac DDC | `display.list` 列出 XMI27A1（`edid_hash`、`ddc_capable`）；`read_vcp 0x60` 返回值或按 `unreliable` 标注；`set_vcp` 的 CAS 不匹配被拒、冷却期内被拒、同一 `request_id` 只执行一次 | Mac |
| 6 | 采集目标 | `ensure_capture_target virtual`：虚拟屏被创建且不是主显示器，`output_name` 已写入，Sunshine 已重启，日志确认选中该编号；再切回 `physical`：虚拟屏移除，`output_name` 清空。两个方向重复调用都幂等，并都发出 `event.display_changed` | Mac |
| 7 | Sunshine 托管 | 强制项生效且重复执行无副作用；凭据文件 `0600`，`rg` 检查日志里没有凭据或 PIN；`sunshine.status` 返回版本、会话数、编码器、采集后端 | Mac、Arch |
| 8 | 配对 | 用 moonlight-qt 客户端发起配对，覆盖：正常、PIN 错误、超时、两个待配对会话时拒绝、取消。异常路径都会 `DELETE /api/pin`，`GET /api/pin` 里不留孤儿会话。另有单测在模拟 API 上覆盖同样分支 | Mac（单测三端） |
| 9 | 电源与租约 | `allow_remote_display_sleep = false` 时 `display_sleep` 被拒；为 `true` 时熄屏，`display_wake` 能唤醒。租约 15 s 过期后发出 `event.health_changed` | Mac；Arch 只跑电源调用路径 |
| 10 | 重连重放 | 控制连接断开后带 `last_event_seq` 重连：先补发缺失事件，超出重放环时得到 `snapshot_required` | Mac ↔ Arch |
| 11 | Arch 自检 | `host.privacy_status` 的 i2c、`gsd-power`、GDM 自动登录、`setcap` 四项与 `getcap` / `gsettings` / GDM 配置的实际值一致；`display.list` 在当前拓扑下正常返回（Arch 未接外接显示器时为空列表，不报错） | Arch |
| 12 | 规则 2 自查 | `rg '/api/apps/close' crates/` 只命中 `end_session`；`rg -i 'lock' crates/ws-daemon` 里没有锁屏实现 | — |
| 13 | 服务形态 | Mac：`rcodesign` 签名的 `WorkStationDaemon.app` 作为 Aqua LaunchAgent 运行，`launchctl print gui/$UID/dev.workstationhub.daemon` 显示运行中。Arch：`systemctl --user status ws-daemon` 为 active | Mac、Arch |
| 14 | 资源预算（规则 12） | 带一条控制连接空闲 10 min 后 RSS ≤ 30 MB（`ps -o rss`），两台都测；空闲时没有高频轮询（用 `sample` 或 `perf top` 抽查） | Mac、Arch |

## 禁止

- 默认继承：不加画板没有的界面功能（规则 3）；不越过运行单元边界（规则 2）；不在上游源码里改代码（规则 5）；不在 Phase 0′ 结论前写依赖它的产品代码（规则 11）。
- 不做剪贴板（R5）、mDNS / CPace（R6）、SSH 引导的主控侧与 `install.sh`（R3）。
- 不监听 `0.0.0.0`，不实现自动锁屏，切流路径不调用 `/api/apps/close`（规则 2）。
- 不重签 `Sunshine.app`，不装非官方构建（规则 5）。
- 不改 `crates/ws-proto/`、`crates/ws-core/`（见「前置 · 单写者」）。

## 代码审查

- 审查器与模型：Codex CLI / `gpt-6.2-sol` xhigh（所有者指定 2026-12-01）
- 发起方式：`scripts/review.sh --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'`
- 审查范围与基准提交：R1 合并、`main` 合入本分支之后才发起。前两轮 `--scope branch`（`main...HEAD`）；第 3 轮起 `--scope since --base <上一轮已审提交>`
- 第 N 轮 findings：
- 结论：

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-02/BLOCKED.md`，停下呼人。禁止放宽验收标准自我通过。

## 本轮实测

<!-- 完成后回填：实际数字（含资源预算，规则 12）、踩的坑、与设计 / 计划的偏离及原因；平台相关改动附目标机命令与输出（规则 10）。 -->

### 2026-12-01 · 第一批：平台层 + Sunshine 托管（网络层 / RPC / `daemon.toml` / 子命令待 R1 接口）

提交（`82f40f5..HEAD`，未推送）：

```text
c17ffc4 docs(02): trust store format (R2 ruling 3)
25a184b round-02: A sunshine management - install check, enforced config, admin creds, pinned admin API, pairing
bf1d28b round-02: A sunshine management - review fixes
c0fed85 round-02: B macOS platform - IOAVService DDC, display power, virtual display capture target, privacy status, bundle
dc5566a round-02: B macOS platform - review fixes
f264cbb round-02: C linux platform - libddcutil DDC, Mutter display power, privacy status, systemd unit
f133374 round-02: B/C platform - review fixes
```

本批没写：`daemon.toml` 加载、`ws-daemon run / identity / trust` 子命令、UDS、QUIC 服务端与 RPC 分发、事件（依赖 R1 的 `ws-proto` / `ws-core`）；`custom_hook` 的 `unknown_hook` 返回随 RPC 落地（裁定 2 的 hook 定义已记 [BACKLOG](../BACKLOG.md) P2）。

**契约（规则 4）**
- `c17ffc4`：02 § 3.4 补信任库 `trust.toml`（裁定 3：与 `daemon.toml` 同目录、TOML `[[clients]] { spki_sha256, label, added_at }`、单一写者 = 运行中的 daemon 持 `trust.toml.lock` 排他 flock，daemon 不在时 CLI 拿到锁直接写，一律临时文件 + fsync + rename）；§ 4.1 的 `trust.*` 补 `add_client`（daemon 运行时 `trust add-client` 经 UDS 交给 daemon 写）。另写明 `trust remove` 后立即断开该客户端已有连接。实现随网络层。
- **02 没有定义 `edid_hash` 的算法**（只有示例 `xmi27a1-…`）。本批暂定 `<PNP 三字母小写><产品码 4 位 hex>-<SHA-256(EDID[8..18]) 前 16 位 hex>`，Mac 实测 XMI27A1 = `xmi27a1-9a5e19b758511d6b`。只散列身份字段（厂商 / 产品 / 序列号 / 周 / 年），是因为 XMI27A1 不同输入口的完整 EDID 不同（E9）；身份字段跨主机一致是**假设**，要等 Windows 侧读到 USB‑C 口 EDID 后核对，再由 02 定稿（agent 必须同算法）。

**验收 1（门禁）**：Mac、Arch `scripts/validate.sh`（加锁）7 步全过，日志 Mac `/tmp/ws-r2-evidence/Z-mac-validate.txt`、Arch `~/ws-r2-evidence/Z-arch-validate.txt`；`ws-daemon` 单测 Mac 67、Arch 64 个全过。`cargo check -p ws-daemon --target x86_64-pc-windows-msvc` 通过（Windows 上 `ws-daemon` 只编出打印「unsupported」的 main，依赖全部 `cfg(any(macos, linux))`）。`cargo deny check` 通过（只有传递依赖的重复版本 warning）。CI 三平台待推送后看。

#### A · Sunshine 托管（验收 7；验收 8 单测部分）

- **安装校验**（不重签，代码里没有任何 `codesign --sign`）：
  - Mac：`CFBundleIdentifier = dev.lizardbyte.app.Sunshine`、`CFBundleShortVersionString = 2026.1128.53041`；`spctl -a -vv` → `accepted` / `source=Notarized Developer ID` / `origin=… (F8XQ7XCN2R)`，Team ID 取自 `pins/upstream.json`。
  - Arch：`pacman -Q sunshine` → `2026.1128.53041-1`；包是 `pacman -U` 装的 GitHub 预发布包（`Packager: Unknown Packager`、`Validated By: None`），来源无法在本机验证，报告里标 `origin_verified: false`。
  - 版本规则：`release_channel` 目前只认 `prerelease`；安装版本 ≥ pins 即通过。
- **强制项**（`origin_web_ui_allowed = pc`、`lan/wan_encryption_mode = 2`）：两台现有配置已满足，`enforce` 不写任何东西（sha256 与 mtime 不变，不生成记录）。
  - Mac 扰动复测（开发者 + 我各跑一遍）：去掉 `wan_encryption_mode`、把 `origin_web_ui_allowed` 改成 `pc # note` → `enforce` 改两项（`pc # note` 在 Sunshine 的解析里是 `"pc "`，会被 Sunshine 当作非法值丢弃，所以必须重写）→ 再 `enforce` 无变化 → `rollback` 后 sha256 与扰动后**逐字节相同**、记录文件删除 → 恢复原文件，sha256 `09ce4e90…ea3c` 与开测前相同。证据 `/tmp/ws-r2-evidence/A-mac-02-enforce-rollback.txt`、`A-lead-rollback-recheck.txt`。
  - 回滚记录：`<状态目录>/sunshine-enforce-original.toml`（0600），只在首次改某一项时记下原始整行；写记录先于写 conf。conf 解析与 Sunshine 一致：同名 key 第一个生效、`#` 起注释、`=` 后的前导空白跳过但尾部空白保留、`key =` 空值不算条目、多行 `[...]` 列表；未改动的行按原字节输出（含 CRLF、无结尾换行）。
- **管理凭据**：32 字节随机（`/dev/urandom` → 64 位 hex），用户名 `ws-admin`，存 ws 自己的状态目录 `sunshine-admin.cred`（Mac `~/Library/Application Support/WorkstationHub/`，Arch `~/.config/workstation-hub/`；文件 0600、目录 0700，拒绝符号链接 / 他人属主 / 权限过宽）。流程：先原子写凭据文件 → `sunshine --creds` → 重启 Sunshine → 用新凭据访问 API 验证。两台首次 `rotated: true`、再次 `rotated: false`。Arch 已配对客户端数轮换前后都是 1。
  - 日志无凭据：在子 shell 里读出新密码只打印计数，`grep -c -F` 两台全部 `sunshine.log*` 与全部证据文件 → 0（`A-mac-05-secret-grep.txt`、Arch `A-arch-04-secret-grep.txt`）。Sunshine 只记请求头且 `Authorization` 已打码、不记请求体，PIN 只在请求体里。
  - 残余风险：Sunshine 只能从 argv 接收凭据，`--creds` 子进程运行期间密码对同机用户的 `ps` 可见（单用户机器，记录不处理）。
- **管理 API 客户端**：只连 `127.0.0.1:47990`（`admin_url` 校验只接受这一个值）。Sunshine 管理证书是自签、**没有任何扩展（无 SAN）** 的 RSA 证书，webpki 的名称校验过不去；不全局关闭校验，而是把握手证书与本机 `~/.config/sunshine/credentials/cacert.pem` **逐字节比对**（实测服务端证书与该文件 sha256 指纹一致），签名仍由 `verify_tls12/13_signature` + ring 算法表验证；每次构造客户端重新读文件，Sunshine 重新生成证书后自动跟上。每个请求一条新连接，超时或取消即断开（有测试）。
- **状态**：Mac 版本 2026.1128.53041、API 正常、强制项文件 + 运行中都生效、会话 0、编码器 `h264_vt` / `hevc_vt [videotoolbox]`、采集后端 SCK；Arch 同版本、编码器 `h264_vaapi` / `hevc_vaapi`、采集后端 KMS。会话数、编码器、采集后端都是解析当前一次启动的 `sunshine.log` 得到（Sunshine 没有对应 API）。
- **`/api/permissions`（只读）**：Mac `screen_recording` granted、`input` granted、`system_audio` on_use；Arch `input` granted。
- **验收 8 单测**（`sunshine::pairing`，模拟 API + 暂停时钟）：正常（轮询几次后出现会话 → 提交成功，不 DELETE）、PIN 错误（POST 10 s 后返回 false → DELETE 一次）、超时无会话（不 POST 不 DELETE）、POST 挂住（到 POST 截止时间后 DELETE）、同一来源两个待配对会话（两个都 DELETE、不 POST）、只有别的地址的会话（不碰）、轮询中取消、POST 中取消（DELETE）、v4-mapped 地址匹配、参数校验、`Busy`、DELETE 失败上报、future 被丢弃后不会卡在 `Busy`；每个错误路径都断言模拟 API 里不留该来源的孤儿会话。`timeout_s ≤ 30`，PIN 提交阶段另给 `ping_timeout + 2 s` 的余量（`max(总截止, 提交时刻 + ping_timeout + 2 s)`），保证 PIN 错误不被误报成超时。真机 moonlight-qt 配对等接 RPC 后做。
- **Arch 上的改动与回滚**（备份：`~/ws-dev-backup/sunshine-20261201-195900`、`~/ws-dev-backup/sunshine_state.json.pre-r2-creds-20261201-212908`；`sunshine.conf` 未改，sha256 `131fab4c…4edc`；`sunshine_state.json` 只被 `sunshine --creds` 改了用户名 / salt / 哈希，已配对客户端保留）：
  ```sh
  # 回滚管理凭据到 R0 的 ws-admin.cred，并删除本轮凭据文件
  read -r u p < ~/.config/sunshine/ws-admin.cred
  /usr/bin/sunshine --creds "$u" "$p" >/dev/null 2>&1
  XDG_RUNTIME_DIR=/run/user/$(id -u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u)/bus \
    systemctl --user restart app-dev.lizardbyte.app.Sunshine.service
  rm ~/.config/workstation-hub/sunshine-admin.cred
  ```
  Mac 同样轮换了管理凭据（所有者允许），R0 的 `~/.config/sunshine/ws-admin.cred` 两台都保留未动。

#### B · macOS 平台层（验收 5、6）

- **DDC（验收 5）**：进程内 IOAVService（`dlopen` 取 `CoreDisplay_DisplayCreateInfoDictionary` 与 `IOAVService*` 私有符号）。没有 `IODisplayLocation`（IORegistry 路径）的显示器直接标为不支持 DDC、不碰 IORegistry——这正是 E2 里 `m1ddc` 崩溃的那一步；外接 `DCPAVServiceProxy` 与 framebuffer 按 IORegistry 遍历顺序配对后，再用 EDID 的厂商 / 产品 / 序列号与 CoreDisplay 核对，不一致时退回唯一身份匹配；内置（Embedded）代理不用。DDC/CI 应答校验长度、操作码、VCP 码与校验和，读最多重试 3 次，所有 I2C 事务串行且间隔 ≥ 50 ms。
  ```text
  cg:3 edid_hash=xmi27a1-9a5e19b758511d6b uuid=C3744EFA-E4AB-4CEA-A860-2B75E3B13CC1
       name=Mi Monitor connector=HDMI hpd=true main=true virtual=false ddc_capable=true
  read 0x60 → value=17 max=22（HDMI = Mac 当前是视频源；该输入 vcp_readback 仍按 02 § 3.2 标 unreliable）
  read 0x10 → value=76 max=100
  rewrite-same 0x10 → before 76/100, after 76/100, unchanged
  rewrite-same 0x60 → 在访问总线前拒绝（harness 白名单只有 0x10 / 0x12）
  ```
  - 观察：带应答校验后，Mac 是当前源时 `0x60` 读回正确且校验和有效（E13 用 `m1ddc` 得到的是随机值）。Mac **不是**当前源时读回是否稳定失败（即能否改标 `active_only`）要实切输入，放进现场批次。
  - CAS / 冷却 / `request_id` 幂等属于 RPC 层，接网络层时测。
- **虚拟屏（验收 6）**：私有 `CGVirtualDisplay`（objc2 运行期调用，先核对类与 selector；运行期类型编码已核对：`initWithWidth:height:refreshRate:` 是 `I I d`）。只在 AppKit 主线程创建 / 释放；重配置回调注册在 `NSApplication` 运行循环里；创建时一次给定模式，之后从不调用 `applySettings`。`capture-cycle`（2880×1800@60 HiDPI，`/tmp/ws-r2-evidence/B-07-capture-cycle-hidpi.txt`）：
  ```text
  main_before=3 → virtual id=44（每次重建编号都变；UUID 7BCB7FCC-C973-49BA-9285-AAEC6BC34809 跨重建不变，与 E2 一致）
  virtual: 不是主显示器、CGMainDisplayID 不变；mode 1440x900pt / 2880x1800px；system_profiler「UI Looks like 1440 x 900 @ 60.00Hz」
           output_name 写入 → Sunshine 重启 → 新日志里每条 Configuring selected display 都是该编号、显示器列表含该编号、无采集失败行 → 确认通过（约 1.6 s）
  ddc list（虚拟屏存在时）：不崩溃；虚拟屏 ddc_capable=false「no IORegistry path」；XMI27A1 仍可 DDC
  第二次 virtual：同一编号，不重建、不写 conf、不重启
  physical：虚拟屏移除（已离线）、output_name 清空 → 重启 → 确认选中主显示器（约 1.3 s）；第二次 physical 无操作
  重配置回调 generation 0 → 4；conf sha256 与开测前一致
  ```
  事后独立核对：`system_profiler` 只剩 Mi Monitor、`sunshine.conf` 没有 `output_name`、Sunshine 在跑、无残留测试进程（`B-03`、`Z-final-state-mac.txt`）。`event.display_changed` 接 RPC 时发。
  - 确认失败不会被下一次「同方向调用」当成幂等成功：控制器记录 `Unknown / Confirmed / Dirty`，失败后下一次一定重启并重新确认。
- **`privacy_status`**：屏幕录制 Granted、辅助功能（Sunshine 的 `input`，即 `CGPreflightPostEventAccess`）Granted、系统录音 OnUse（Sunshine 无法预检，首次使用时才知道）、本进程 `NSPasteboard.accessBehavior` = AlwaysAllow。只读：不调 `/api/permissions/request`、不碰 TCC 数据库（本机 TCC 库无完全磁盘访问权限读不了，私有 `TCCAccessCopyInformation*` 无 entitlement 返回空，所以 Sunshine 的 TCC 状态取自 Sunshine 自己的 `/api/permissions`）。
- **显示电源**：`display_sleep` = `pmset displaysleepnow`，`display_wake` = `IOPMAssertionDeclareUserActivity` 保持约 2 s 后释放；本批**没有调用**（验收 9 排在 R2 最后，等总监督通知）。没有任何锁屏实现。
- **`extras/macos-bundle/`**：`Info.plist`（`dev.workstationhub.daemon` / `WorkStationDaemon`，`LSUIElement`）、LaunchAgent 模板 `dev.workstationhub.daemon.plist`（`LimitLoadToSessionType=Aqua`、`RunAtLoad`、`KeepAlive`、`AssociatedBundleIdentifiers`，`__HOME__` 安装时替换）、`sign.sh`。两个 plist `plutil -lint` 通过。`sign.sh init` 在 `~/.config/workstation-hub-dev/signing/`（0700）生成自签身份 `ws-dev.p12` + `ws-dev.p12.pass`（0600，密码不打印，拒绝仓库内目录）；`sign.sh <ws-daemon> <out>` 用 rcodesign 签名，指定要求绑定叶证书：`designated => identifier "dev.workstationhub.daemon" and certificate leaf = H"75b58a98…5b19"`，hardened runtime。release 构建签到 `/tmp/ws-r2-bundle/WorkStationDaemon.app`，`codesign -dv` / `-d -r-` 只做展示。**没有安装 LaunchAgent**（验收 13 在后面）。

#### C · Linux 平台层（验收 11；验收 9 只跑调用路径）

- **DDC**：先扫 `/sys/class/drm/card*-*`，只看 `connected` 的外接连接器（排除 eDP / LVDS / DSI）；**没有外接连接器时直接返回空列表，不加载 libddcutil**。有外接时 `dlopen("libddcutil.so.5")`（结构体按 ABI 5 转录，大小 / 偏移与 Arch 上用真头文件编出的 C 探针一致并写成编译期断言），按 EDID 匹配（退路：连接器 `ddc` 链接的 i2c 总线号），写入用 `ddca_set_non_table_vcp_value2`（不做写后校验）。连接器集合变化时 `ddca_redetect_displays`，枚举到读写全程持同一把锁，`DDCA_Display_Ref` 不跨锁使用。Arch 当前拓扑：
  ```text
  ddc list → count 0，libddcutil 未加载
  ddc probe-lib（开发 harness，只跑一次验证 FFI）→ version 3.0.2，有效显示器 0
  ```
- **显示电源**：zbus → `org.gnome.Mutter.DisplayConfig` 的 `PowerSaveMode`（关属性缓存）。Arch 只读：`On(0)`，与 `busctl --user get-property … PowerSaveMode` → `i 0` 一致；写入路径（熄屏 3 / 唤醒 0）由 p2p zbus 模拟对象测试覆盖。**没有在 Arch 上写过**（E9：会让 KMS 停帧）。
- **`privacy_status`**（全部只读，无 sudo）与实际值对照（`~/ws-r2-evidence/C-03-privacy.txt`）：

  | 项 | `privacy_status` | 实际值 |
  |---|---|---|
  | i2c | 设备节点 i2c-0..16；可读写 i2c-4..15；`i2c` 组存在，用户不在组里（组库 / 进程组都是 false） | `id` 无 i2c 组；`getent group i2c` → `i2c:x:954:`；`getfacl /dev/i2c-4` → `user:chenkun:rw-` |
  | `gsd-power`（用户） | ac `nothing`、battery `suspend` | `gsettings get …` → `'nothing'` / `'suspend'` |
  | `gsd-power`（gdm） | ac `nothing`、battery `nothing`，来源 `/etc/dconf/db/gdm.d/90-ws-no-suspend` | 该 keyfile 两键都是 `'nothing'`；`/etc/dconf/profile/gdm` 含 `system-db:gdm`；gdm 自己的用户库不存在 |
  | GDM 自动登录 | enabled，用户 `chenkun`，是当前用户 | `/etc/gdm/custom.conf`：`AutomaticLoginEnable=True`、`AutomaticLogin=chenkun` |
  | Sunshine `setcap` | permitted `cap_sys_admin,cap_sys_nice`，非 effective | `getcap` → `cap_sys_admin,cap_sys_nice=p` |

  - i2c 的实际权限来自 ddcutil 包自带的 udev 规则（`/usr/lib/udev/rules.d/60-ddcutil-i2c.rules`：显示类 PCI 设备 `ATTRS{class}=="0x03*"` 下的 `i2c-dev` 打 `uaccess`）给活跃 seat 用户加的 ACL（`+`），不是组成员。research/04 § 1.2 已写「`uaccess` 只对活跃 seat 生效」：GDM 自动登录在 seat0 时可用，无会话 / 唤醒竞态时可能拿不到，所以 `privacy_status` 同时报告组成员与实际可访问的节点。
  - 用户侧 `sleep-inactive-battery-type = 'suspend'`（AC 侧是 `nothing`）。这台常年插电，按现状记录，不改（任务约束：不改 gsettings 电源项）。
- **`extras/linux/ws-daemon.service`**（`systemd --user`，`ExecStart=%h/.local/lib/workstation-hub/current/ws-daemon run`、`WantedBy=default.target`、`NoNewPrivileges`、`UMask=0077`）：未安装。`systemd-analyze --user verify` 能解析，只报 `ExecStart` 的程序还不存在（安装路径按 04 § 1.1，安装后再验）。

#### 验收 12（规则 2 自查）

本机没有 `rg`，用等价的 `grep -rn` / `grep -rni`（`/tmp/ws-r2-evidence/Z-rule2-greps.txt`）：`/api/apps/close` 只命中 `crates/ws-daemon/src/sunshine/session.rs:7`（`end_session` 函数体内的常量）；`lock` 92 处逐条标注，全是 mutex / `OnceLock` / `block_on`·`spawn_blocking` / EDID·PEM 的 block / 能力名 `cap_ipc_lock` 等 / 只读报告 dconf `locks/` 目录，没有锁屏实现。

#### 资源预算（规则 12）

本批没有常驻后台任务，也没有空闲轮询：配对期间每 250 ms 查一次 `GET /api/pin`（只在 `pair_begin` 的 ≤ 30 s + 提交余量内）；重启 Sunshine 后每 500 ms 看一次日志（≤ 30 s）；虚拟屏创建 / 移除后每 25 ms 查在线状态（≤ 2 s）；显示器重配置靠 CG 回调（事件驱动）；通道只有一个 `watch`（只存最新 generation）和一次性 oneshot。RSS 要等 `ws-daemon run` 落地后按验收 14 实测。

#### 踩的坑

- 运行任何 `sunshine` 命令行（包括 `--version`、`--creds`）都会轮转 `sunshine.log`；Sunshine 托管里只在紧接着要重启时才调用，状态解析一律读当前一次启动的日志。
- Sunshine 配置解析：同名 key **第一个**生效；`#` 之前的尾部空格会保留在值里（`origin_web_ui_allowed = pc # x` 实际是 `"pc "`，会被当作非法值）。
- `CGVirtualDisplay` 的 HiDPI：macOS 按物理尺寸算出的 DPI 决定是否给 Retina 模式。固定 597 mm 时 2880×1800 只有「看起来 2880×1800」；改为按 220 ppi 算毫米数后才是「看起来 1440×900」。另外只给一个 2880×1800 模式时系统会选成 1440×900 的低分辨率模式，要同时给出半分辨率模式（主模式在前）。两者都只在创建时设定，不违反 research/03 § 2.1「运行中不切模式」。
- 重启后 `open` 拉起 Sunshine.app 偶发 `-600`（LaunchServices 还没注销旧进程），改为 `open -g <app>` 并重试最多 5 次、间隔 200 ms 后正常。
- Sunshine 管理证书无 SAN（见上），不能用 webpki 名称校验。
- Arch 的 `ddc probe-lib`：用户经 uaccess ACL 能访问 i2c-4..15，所以这一次开发探针确实让 libddcutil 的检测探测了这些总线（只读 EDID / DDC 应答检查，0 个有效显示器；与 E13 的 `ddcutil detect` 同类）。产品路径在没有外接连接器时不加载 libddcutil。
- Mac 上没有 `rg`。

#### 与任务卡 / 计划的偏离

- Sunshine 管理凭据存 ws 自己的状态目录（01 § 五第 6 条），没沿用 R0 放在 `~/.config/sunshine/ws-admin.cred` 的位置；R0 的文件保留。
- HTTP 客户端没用 `reqwest`，直接用 hyper http1 + tokio-rustls（理由见依赖表）。
- 02 § 4.1 `trust.*` 补了 `add_client`，§ 3.4 写明 `trust remove` 立即断开已有连接（单一写者裁定的直接推论）。
- 虚拟屏创建时给两个模式（见「踩的坑」）。
- 开发验收用 `crates/ws-daemon/examples/wsd_dev.rs`（只做安全操作：DDC 写只允许 0x10 / 0x12 原值重写，没有熄屏 / 唤醒命令），不进 `ws-daemon` 二进制。

#### 未做 / 待后续（不需要人在场）

- 接网络层后：验收 2、3、4、8（真机 moonlight-qt 配对）、9 的租约部分、10、14；验收 5 的 CAS / 冷却 / 幂等与验收 6 的 `event.display_changed`。
- 验收 9 的 Mac 真机熄屏 / 唤醒：按总监督安排放在 R2 最后。
- 验收 13：LaunchAgent / `systemd --user` 单元的安装与运行。

## 现场批次（待所有者就绪）

1. **Mac 读回 `0x60` 的可靠性（验收 5 后半，决定 Mac HDMI 输入的 `vcp_readback`）**
   - 前提：所有者在工位，ROG 经 USB‑C 接着 XMI27A1；Mac 当前是视频源。
   - 步骤：
     1. Mac：`cargo run -p ws-daemon --example wsd_dev -- ddc read xmi27a1-9a5e19b758511d6b 0x60` → 预期 `value=17 max=22`。
     2. 所有者用显示器 OSD 切到 USB‑C（不要用 Mac 写 0x60：切走后 Mac 无法再切回）。
     3. Mac 连续执行第 1 步的命令 5 次，记录每次是报错还是返回值。
     4. 所有者用 OSD 切回 HDMI；Mac 再读一次 → 预期 17。
   - 判定：非当前源时稳定报错 → Mac 这一路可改标 `active_only`（改 02 § 3.2 示例与 displays.toml 约定，规则 4）；返回值或时好时坏 → 维持 `unreliable`。
   - 需要所有者做的：两次 OSD 切换，并确认画面在预期的输入上。
2. **（可选）虚拟屏串流画面的目视确认（验收 6 的观感部分）**
   - 前提：有一台 moonlight 客户端能看画面（ROG）。
   - 步骤：Mac 运行 `wsd_dev capture-cycle` 的虚拟屏阶段时用 moonlight 连 Mac，确认画面是一块 1440×900（HiDPI）的空桌面；结束后确认回到物理屏。
   - 需要所有者做的：看画面并确认。

