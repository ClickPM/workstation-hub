# Round 02 — `ws-daemon`（macOS / Linux）

> 状态：未开始　里程碑：M1-②　分支：`round-02`（独立 worktree，由 T3 建立，路径开工时填）　基线：`round-01` 骨架提交 = <开工时填>；R1 合并 `main` 后改为合入 `main`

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
| 3 | 信任库格式与路径（04 § 1 第 5 步只说「`0600` 信任库」） | **先在 02 § 3.4 补上**：路径与 `daemon.toml` 同目录，TOML，条目为 `{ spki_sha256, label, added_at }`；只有一个写者（运行中的 daemon；daemon 未运行时由 CLI 子命令持锁、用「临时文件 + rename」写）；然后实现 | 二进制格式 / 交 R3 决定 | 按推荐开工，待确认 |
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
| `clap` | MIT OR Apache-2.0 | 子命令解析 |
| `objc2` 系列（`objc2-foundation` / `objc2-app-kit` / `objc2-core-graphics` 等，按需） | MIT | CoreGraphics / AppKit / IOKit 绑定，只在 `platform/macos` 使用 |
| Sunshine 管理 API 的 HTTP 客户端（开发者选型，如 `reqwest` + `rustls`） | 以 `cargo deny` 通过为准 | 访问本机 `127.0.0.1:47990` 的管理 API |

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
