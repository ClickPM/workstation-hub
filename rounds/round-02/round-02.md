# Round 02 — `ws-daemon`（macOS / Linux）

> 状态：已完成（2026-12-01，审查收口，经 PR #2 `--merge` 合入 `main`）　里程碑：M1-②　分支：`round-02`（独立 worktree，由 T3 建立，路径 `/Users/clcik/.t3/worktrees/workstation-hub/t3-ca76dcd3-acc091e8214e0e87`）　基线：`round-01` 骨架提交 = `82f40f5`；2026-12-01 已合入 `main` `cc0b18c`（合入提交 `ace818d`），审查范围 `main...HEAD`

## 角色（由所有者指定；空着就先问，不自选）

- 总监督：Claude（T3 主会话）/ Claude Opus 5.5（所有者指定 2026-12-01）：派发任务、判定审查结论、异常兜底；不写产品代码。
- 开发者（主会话）：Devin Fusion（Claude Opus 5.5 + SWE-2.1）/ `thought_level = xhigh`，经 T3 `delegate_task` 派发（所有者指定 2026-12-01）
- 审查者：Codex CLI / `gpt-6.2-sol`，`model_reasoning_effort = xhigh`，`codex exec -s read-only`（所有者指定 2026-12-01）
- **额度受限时的替换**（所有者预先指定 2026-12-01）：任一方因额度受限无法继续，替换为 Antigravity（`agy`）/ `gemini-4-neon`、`high`。两方同时落到 Gemini → 停下等所有者。
- **执行器替换记录**：2026-12-01 19:07，开发者 Devin Fusion 在派发第八批（审查第 2 轮整改）时失败，没有产生任何提交，worktree 干净。原文：「Your weekly usage quota has been exhausted. … visit https://app.devin.ai/settings/usage to purchase on-demand usage or turn on auto-reload.」按上条预先指定的规则，属于额度受限，开发者改为 Antigravity / `gemini-4-neon`、`thought_level = high`，在同一线程、同一 worktree 继续。审查者仍是 Codex `gpt-6.2-sol`，没有出现两方同为 Gemini 的情况。

## 目标

`ws-daemon` 在 Mac mini 与 Arch 130 上以当前用户运行，只监听显式地址，经 `ws-core` 的 mTLS 控制连接提供 02 § 1.3 中服务端的 RPC 与事件（剪贴板除外，属 R5）。具体要求：
- 托管官方预发布版 Sunshine，强制安全配置；
- 按 E5 的「地址唯一匹配」完成 `pairing_id` 配对；
- Mac 用进程内 IOAVService 做 DDC，Linux 用 libddcutil；
- 采集目标默认物理屏，虚拟屏按需（D1 改裁）；
- 两台机器空闲 RSS ≤ 30 MB（macOS ≤ 80 MB，见裁定门 #6）。

## 前置

- Phase 0′：E2、E3、E5、E9、E13 已出结论（R0，2026-12-01）。实现以各记录「结论」段和已回改的 02 / research/03 / research/04 为准。
- **与 R1 并行**：
  - 从 R1 的骨架提交分出，先做平台层（`src/platform/{macos,linux}/`）与 Sunshine 托管；
  - 等 `ws-core` 的服务端接口稳定（总监督通知）后，再接网络层与 RPC 分发；
  - R1 合并 `main` 后把 `main` 合进本分支（所有者已授权），本轮审查范围为 `main...HEAD`。
- **单写者**：本轮不改 `crates/ws-proto/`、`crates/ws-core/`。需要它们的改动时报总监督，由 R1 开发者实现；R1 已合并后改动在本分支进行，并按规则 4 先改 02。**2026-12-01 起解除**：R1 已以 `cc0b18c` 合入 `main`，第六批起 `crates/ws-proto/`、`crates/ws-core/`、02 的改动都在本分支做，按规则 4 先改 02。
- 机器：Mac mini M4（本机，macOS 27.2.1）、Arch 130（SSH `130`，GNOME + GDM，kernel 7.3.6）。Mac↔Arch 经 `bridge0`：Mac `10.0.0.2` / `192.168.100.169`，Arch `10.0.0.3` / `192.168.100.130`。
- 上游：Sunshine `v2026.1128.53041`（两台都已装；Mac 的 Sunshine 所有者未在使用，可随意改配置、重置凭据）。
- **R1-B 对 02 的契约改动**（规则 4 要求两张卡都记；R1 提交 `fff2e50`、`e8cd7ac`，经 `d11ce00` 合入本分支，以下按合入后的 02 原文核对）：
  - **§ 1.1**：
    - 帧上限写死为 1 MiB（1,048,576 字节）：长度为 0 或超限时读完 4 字节头就拒绝，不读 body、不按声明长度分配；CBOR 嵌套深度上限 32，不支持 indefinite 长度，截断与超深在类型化解码前拒绝。
    - 新增「CBOR 编码约定」：map key 为文本、等于 snake_case 字段名；方法名 / 事件名 / 枚举值 / 错误码都编码为文本；`Option` 为 `None` 时不写 key；128 位 id（`request_id` / `session_id` / `instance_id` / `offer_id`）为定长 byte string，长度不符即解码错误；`edid_hash` 是文本，格式由 R2 定义（本分支 02 § 3.2「`edid_hash` 定义」）；解码不按对端声明长度预分配。
    - 新增「顶层 `type` 判别」：Stream 0 为 `client_hello` / `server_hello` / `hello_reject` / `request` / `response`，Stream 1 为 `event` / `state_snapshot`，Stream 2 为 `presence_lease`；未知 `type` 映射为 `Unknown`。
  - **§ 1.2**：版本协商规则——双方兼容当且仅当各自 `api_revision ≥ 对方 api_min_revision`，协商结果取两者 `api_revision` 的较小值；不兼容时服务端以 `hello_reject { code: "version_incompatible", api_revision, api_min_revision, message }` 代替 `server_hello` 并关闭连接，`message` 写清双方区间与该升级哪一侧。
  - **§ 1.3 / § 1.4**：`request_id` 与 `delivery` 移进信封，`display.set_vcp`、`display.ensure_capture_target`、`policy.exec_action`、`sunshine.pair_begin` 的参数不再含它们；`policy.exec_action` 改为 `{ action, hook_name? }`；`state.snapshot` 改名 `state_snapshot`。
  - **新增 § 1.5 载荷字段**：
    - `request` 信封为 `request_id` / `delivery`（缺省 `at_least_once`）/ `method` / `params`；`response` 信封为 `request_id` / `method`，`result` 与 `error { code, message }` 恰有一个。
    - 15 个方法的 params / result 表；`display.set_vcp` 的 `expected_owner` 为必填（`e8cd7ac`）。
    - 事件 payload 为 `event { seq, event, data }`（`event` 不带 `event.` 前缀）。
    - 控制连接 `state_snapshot { seq, state }` 的 `state` 为不透明 CBOR，内容由 R2 定义并回填。
    - `presence_lease { ttl_ms }`。
  - **新增 § 1.6 错误码目录**（20 个）：`pinned_key_mismatch`、`snapshot_required`、`unknown_outcome`、`blocked_by_dependency`、`not_reachable_from_here`、`unknown_hook`、`version_incompatible`、`frame_too_large`、`cas_mismatch`、`cooldown_active`、`unknown_method`、`invalid_params`、`not_supported`、`local_only`、`pair_no_pending_session`、`pair_ambiguous`、`pin_rejected`、`ticket_expired`、`timeout`、`internal`。
  - **§ 3 开头**：配置文件拒绝未知字段与未知枚举值（与线协议相反）。除 `daemon.toml` 的 `[network]` 外，省略的节取保守缺省。新增校验清单：各类 id / priority 唯一；`via_host` 存在、不指向自己且无环；`ssh_bootstrap_target` 不以 `-` 开头；socket 地址端口非 0 且不得为未指定地址；`listen` 非空无重复；Sunshine enforce 三项精确等于安全值；`admin_url` 为回环 HTTPS；`custom_hook` 必须 `at_most_once`。
  - **§ 4.1 `ws-local`**：
    - 帧上限同为 1 MiB；顶层 `type` 为 `local_hello` / `request` / `response` / `state_snapshot` / `state_delta` / `resync_required`。
    - `request` / `response` 信封与控制连接相同，本地方法的 `params` / `result` 为不透明 CBOR。
    - `state_snapshot` 的五个状态节在 R3 定义前不透明。
    - `state_delta { seq, ops }` 的每条 op 为 `{ topic, op: upsert|remove, key, value? }`。
- **R1-C 对 02 的契约改动**（R1 提交 `4b9281c` → `01b4559`，经 `2327048` 合入本分支；02 共 +12 / −4 行，以下按合入后的 02 原文核对）：
  - **§ 1.1 新增「流的逻辑编号」**：
    - Stream 0 = 客户端发起的第一条双向流；Stream 1 = 服务端发出 `server_hello` 后打开的第一条单向流；Stream 2 = 客户端发起的第一条单向流（仅 Active，承载 `presence_lease`）。
    - Stream 0 第一帧必须是 `client_hello`，服务端回 `server_hello` 或 `hello_reject`（随后关闭）；Hello 之前收到其他帧，或控制连接出现多余的流，即关闭连接。
  - **§ 1.4 会话恢复与快照**：
    - `session_id` 只对同一已认证 `host_id` 有效。没有 `resume`，或会话未知 / 过期 / 属于别的 `host_id` → 新建会话，`resume_result = snapshot_required`，并先推 `state_snapshot`。
    - `resume` 有效且缺失区间 `(last_event_seq, 当前 seq]` 为空或全在重放环内 → `replayed`，按序补发；否则（含 `last_event_seq > 当前 seq`）→ `snapshot_required` + `state_snapshot`。`state_snapshot.seq` 为推送时的当前 seq，之后只发更大的 seq。
    - 只有首条连接可以不带 `resume` 发 Hello；同一 Channel 的其他连接拿到 `session_id` 后再 Hello。**Standby 也完成 Hello 并挂接同一会话**：事件发往全部挂接连接，客户端按 seq 去重；RPC（`session.ping` 除外）与 `presence_lease` 只走 Active。
  - **§ 1.4 去重与切换**：
    - 去重缓存按会话隔离。重复 `request_id` 若原请求仍在执行，等待同一结果、不再执行；同一 `request_id` 换 method → `invalid_params`。处理器执行不随连接断开而取消。
    - Active **失效**导致的切换：`at_least_once` 在途请求用原 `request_id` 在新 Active 重发；`at_most_once` 在途请求本地立即以 `unknown_outcome` 结束，不重发。**升档**（原 Active 仍健康、转为 Standby）时，已发出的请求继续在原连接上等响应。
  - **§ 1.3 / § 1.5 新增 `session.ping`**：`{}` → `{}`，由 `ws-core` 框架直接应答，不进去重缓存、不交给业务处理器；用于升档探测和被提升的 Standby 作 Active 后的保活。
  - **§ 2.2 存活判定与升档**：
    - 数据源是该连接 UDP socket 最后一次收到数据报的时刻（任何包，含 ACK），`now − last_rx ≥ liveness_timeout_ms` 即降档。连接建立时记下出口网卡；之后出口变为 `not_reachable_from_here`，或出口网卡变化，都按「出口网卡下线」立即降档。
    - Standby 槽位 = 已连接的、优先级最高的非 Active 端点；更高优先级端点恢复后接替低优先级的 Standby，后者关闭。
    - 只有 Standby 优先级高于 Active 时，才每 `probe_interval_ms` 发 `session.ping` 探测，单次超时同为 `probe_interval_ms`。连续 K 次成功、且距上次切换（含首次进入 Active）≥ `promote_cooldown_s` 才升档，任一次失败计数清零。
    - **探测串行**：上一次探测完成（成功或超时）后再隔 `probe_interval` 发下一次，同一时刻至多一个在途。失效降档不受 K 与冷却限制。
  - **§ 2.3 参数表新增 5 行**：`connect_stagger_ms = 250`（并发握手错峰）、`connect_timeout_ms = 3000`（单次连接 / Hello 超时）、`backoff_initial_ms` / `backoff_max_ms` = `1000` / `30000`（每次连接失败翻倍，Hello 成功后复位）、`max_idle_timeout_ms = 15000`（传输层兜底，Active / Standby 相同）、`rpc_timeout_ms = 10000`（RPC 响应超时）。
  - **同批 `ws-proto` 随附改动**（与 02 § 1.5 对齐，未改 02）：`HostInfoResult` 补 `os` / `arch` / `hostname`；`HostPrivacyStatusResult` 的 key 改为 `mac` / `linux`；`NetworkInterfaceInfo.addresses` 改为 `addrs`；`clipboard.pull` 结果的 `ttl_s` 改为 `expires_in_s`。对应「需要 R1 改动」第 1、2、14 条的一部分，见该段开头的核对说明。`ws-daemon` 跟进 `addrs` 的改动是单独提交 `a2902eb`。

## 裁定门

| # | 问题 | 推荐 | 备选 | 状态 |
|---|---|---|---|---|
| 1 | 开发者 / 审查者 | —（所有者指定） | — | 已裁定（2026-12-01），见「角色」 |
| 2 | `custom_hook` 的服务端定义（02 只有 `policies.toml` 一侧，`daemon.toml` 里没有 hook 名到命令的映射） | **本轮只实现 `at_most_once` 落账框架；`custom_hook` 一律返回 `unknown_hook`；hook 定义记 BACKLOG 待所有者裁定**（M1 只要求 3 条核心规则，都不含 hook） | 本轮在 02 `daemon.toml` 新增 `[hooks]` 并实现 | 按推荐开工，待确认 |
| 3 | 信任库格式与路径（04 § 1 第 5 步只说「`0600` 信任库」） | **先在 02 § 3.4 补上**：路径与 `daemon.toml` 同目录，TOML，条目为 `{ spki_sha256, label, added_at }`；只有一个写者（运行中的 daemon；daemon 未运行时由 CLI 子命令持锁、用「临时文件 + rename」写）；然后实现 | 二进制格式 / 交 R3 决定 | 按推荐开工，待确认；02 § 3.4 已补（`c17ffc4`），实现随网络层 |
| 4 | Linux 的 DDC 绑定 | **在 `src/platform/linux/` 自写 libddcutil 最小 FFI**（`unsafe` 在平台层，带 `// SAFETY:`；libddcutil 为 GPL-2.0-or-later，可与 GPL-3.0-or-later 组合） | 引第三方 `ddcutil-sys` 类 crate（需逐个查许可证与维护状态） | 按推荐开工，待确认 |
| 5 | Linux 显示电源 | **zbus 调 `org.gnome.Mutter.DisplayConfig` 的 `PowerSaveMode`** | `xset` / `wlr-randr`（Arch 是 GNOME Wayland，不适用） | 按推荐开工，待确认 |
| 6 | 验收 14 在 Mac 上达不到：只要跑 `NSApplication` 运行循环，`ps -o rss` 就不会低于约 59.8 MB（AppKit 初始化约 53 MB，`ws-daemon` 自身约 2.6 MB）；只建 `NSApplication`、不跑运行循环也有 33.6 MB，且收不到重配置回调。在现有机制内降不到 30 MB，归因见「本轮实测 · 第四批」（2026-12-01 发现） | **无推荐**，需所有者三选一 | ① 把虚拟屏连同重配置回调拆到独立的 AppKit 辅助进程，主 daemon 不加载 AppKit（改架构，需改 01 / research/03）；② 去掉重配置回调，改为 RPC 时刷新显示器清单，与 Linux 相同（`event.display_changed` 不再即时推送，与卡上「回调注册在 AppKit 运行循环」冲突）；③ 改 macOS 上的口径，例如改用 physical footprint（实测 8.6 MB），或给 Mac 另定预算（改规则 12） | 已裁定（所有者 2026-12-01）：选 ③，macOS `ws-daemon` 空闲 RSS 预算改为 ≤ 80 MB，仍以 `ps -o rss` 计；AGENTS.md 规则 12 与 01 § 4.4 已同步 |
| 7 | Linux 上 Sunshine 的「官方构建」怎么校验：卡上只给了 mac 的 `spctl` Team ID；Arch 的 `pacman -Q` 只有包名和版本，预发布版也不在官方仓库里（R2 审查第 1 轮第 2 条，2026-12-01 发现） | **维持现状**：照实上报 `origin_verified: false`，安装校验仍放行；伪造同名包需要本机写权限，本身已越过信任边界 | 来源无法验证就拒绝托管（Arch 上 Sunshine 托管整体不可用）；或者核对 pacman 签名（`pacman -Qi` 的 Validated By），前提是 Sunshine 装自官方签名仓库 | 按推荐开工，待确认 |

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
| ~~`clap`~~ | — | 第三批没有加：子命令只有 `run`、`identity show`、`trust add-client`、`trust list`、`trust remove` 五个，手写解析（`src/cli.rs`），省掉一串传递依赖 |
| `ws-core`（path）、`minicbor 2.3.1`、`rand 0.10.4`、`tracing-subscriber 0.3.23` | GPL-3.0-or-later（本仓库）/ BlueOak-1.0.0 / MIT OR Apache-2.0 / MIT | 第三批：`ws-core` 服务端与客户端；`minicbor` 编 `state_snapshot.state` 与 UDS 信封（规则 1 清单内）；`rand` 生成 UDS 请求的 `request_id`；`tracing-subscriber` 把日志写到 stderr（fmt，不开 env-filter）。四个都已在 workspace 钉版、锁文件里已有，`Cargo.lock` 只多了 4 条依赖边，没有新包；`tokio` 加 `signal` feature（`signal-hook-registry` 已在锁文件里） |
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

| # | 检查 | 命令 / 期望 | 平台 | 最终状态与依据 |
|---|---|---|---|---|
| 1 | 门禁 | `scripts/validate.sh` 全绿；CI 三平台全绿 | Mac、Arch、CI | **通过**（第十四批 `ce6331a` Mac 381 / Arch 368 完整 `validate.sh` 7 步全过，2 个代码提交双机逐提交 fmt + clippy 全过，Windows 交叉检查通过；CI 待 push 后复核） |
| 2 | 只监听显式地址 | `listen` 含 `0.0.0.0` 时拒绝启动。正常启动后 `lsof -nP -iUDP:7443`（mac）和 `ss -ulpn`（linux）只显示配置的地址 | Mac、Arch | **通过**（第三批拒绝未指定地址；第五批、第十二批、第十三批 `lsof` / `ss` 均只绑定显式地址） |
| 3 | 身份与信任 | `identity show` 输出 SPKI 哈希，私钥 `0600`；`trust add-client` 后该客户端可以连接，`trust remove` 后被拒；经远端 QUIC 调信任操作被拒 | Mac、Arch | **通过**（第三批、第六批、第七批、第八批双向实测 + 第十三批 Mac 实测 `trust remove` 同步取消在途配对；远端 `trust.*` 回 `unknown_method`） |
| 4 | 跨机 RPC | Arch 上的测试客户端 → Mac 上的 daemon，以及 Mac → Arch：`host.info`、`host.network_interfaces`（Mac 列出 `bridge0` 成员）、`display.list`、`sunshine.status` 都返回正确内容；未信任的密钥连不上 | Mac ↔ Arch | **通过**（第三批、第六批、第七批四地址全覆盖 + 第十二批已安装服务双向四地址冒烟） |
| 5 | Mac DDC | `display.list` 列出 XMI27A1（`edid_hash`、`ddc_capable`）；`read_vcp 0x60` 返回值或按 `unreliable` 标注；`set_vcp` 的 CAS 不匹配被拒、冷却期内被拒、同一 `request_id` 只执行一次 | Mac | **通过**（第三批：列表 / 读 VCP / 同值写 / CAS / `request_id` 去重通过，冷却由 `tests/dispatch.rs::write_then_cooldown` 覆盖；2026-12-01 现场批次 #1 确认 Mac HDMI 读回 `0x60` 非当前源稳定报 `invalid DDC reply`，标注已改为 `active_only`） |
| 6 | 采集目标 | `ensure_capture_target virtual`：虚拟屏被创建且不是主显示器，`output_name` 已写入，Sunshine 已重启，日志确认选中该编号；再切回 `physical`：虚拟屏移除，`output_name` 清空。两个方向重复调用都幂等，并都发出 `event.display_changed` | Mac | **功能通过；（可选）画面目视确认待现场**（第三批、第六批、第七批、第九批、第十批、第十二批已安装服务 `virtual ×2 → physical ×2` + 第十三批 Mac 实测接管 `output_name = 3` → 虚拟屏 → 物理屏清键 → `rollback` 恢复原值；画面目视见「现场批次 #2」） |
| 7 | Sunshine 托管 | 强制项生效且重复执行无副作用；凭据文件 `0600`，`rg` 检查日志里没有凭据或 PIN；`sunshine.status` 返回版本、会话数、编码器、采集后端 | Mac、Arch | **通过**（第三批、第七批 F1/F1b、第八批 F8、第九批、第十二批、第十三批 + 第十四批补齐单次解析符号链接、冲突保留原值记录与 Mac 停止+缺凭据首启实测；两台凭据 `0600`，日志/证据凭据与 PIN 脱敏命中 0） |
| 8 | 配对 | 用 moonlight-qt 客户端发起配对，覆盖：正常、PIN 错误、超时、两个待配对会话时拒绝、取消。异常路径都会 `DELETE /api/pin`，`GET /api/pin` 里不留孤儿会话。另有单测在模拟 API 上覆盖同样分支 | Mac（单测三端） | **通过**（第三批、第六批、第七批 F2、第八批含 8b 末尾休眠窗口命中 `cleanup_count=1`、第九批 + 第十三批 Mac 实测发现阶段 `trust remove` 取消配对 `cleanup_count=1`、`GET /api/pin` = 0；双待配对拒绝与清理截止由 `sunshine/pairing.rs` 单测覆盖） |
| 9 | 电源与租约 | `allow_remote_display_sleep = false` 时 `display_sleep` 被拒；为 `true` 时熄屏，`display_wake` 能唤醒。租约 15 s 过期后发出 `event.health_changed` | Mac；Arch 只跑电源调用路径 | **通过**（第三批、第六批追加、第七批 F3/F4、第八批、第九批覆盖租约与 `allow_remote_display_sleep = false`；第十二批补齐 Mac 真机 `allow_remote_display_sleep = true` 熄屏 → 唤醒实测） |
| 10 | 重连重放 | 控制连接断开后带 `last_event_seq` 重连：先补发缺失事件，超出重放环时得到 `snapshot_required` | Mac ↔ Arch | **通过**（第三批、第六批双向实测 `Replayed` 与 126 s 后 `SnapshotRequired`） |
| 11 | Arch 自检 | `host.privacy_status` 的 i2c、`gsd-power`、GDM 自动登录、`setcap` 四项与 `getcap` / `gsettings` / GDM 配置的实际值一致；`display.list` 在当前拓扑下正常返回（Arch 未接外接显示器时为空列表，不报错） | Arch | **通过**（第一批 C-03、第二批、第六批、第八批、第九批） |
| 12 | 规则 2 自查 | `rg '/api/apps/close' crates/` 只命中 `end_session`；`rg -i 'lock' crates/ws-daemon` 里没有锁屏实现 | — | **通过**（第一批至第十三批反复核对，`/api/apps/close` 仅命中 `crates/ws-daemon/src/sunshine/session.rs:7`，无锁屏实现） |
| 13 | 服务形态 | Mac：`rcodesign` 签名的 `WorkStationDaemon.app` 作为 Aqua LaunchAgent 运行，`launchctl print gui/$UID/dev.workstationhub.daemon` 显示运行中。Arch：`systemctl --user status ws-daemon` 为 active | Mac、Arch | **通过**（第五批首次安装 + 第十二批 `0c5a9a9` + 第十三批 `1aeaf55` + 第十四批用 `ce6331a` 重装升级，两台均正常运行且保留上一版便于回滚） |
| 14 | 资源预算（规则 12） | 带一条控制连接空闲 10 min 后 RSS ≤ 30 MB（macOS ≤ 80 MB，见裁定门 #6）（`ps -o rss`），两台都测；空闲时没有高频轮询（用 `sample` 或 `perf top` 抽查） | Mac、Arch | **通过**（第四批 625 s 空闲实测：Arch VmRSS 10,416 KB ≤ 30 MB、0 上下文切换；Mac `ps rss` 63,008 KB ≤ 80 MB、physical footprint 8,577 KB，`sample` 无忙轮询；按裁定门 #6 判通过） |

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
  - **第 1 轮**（2026-12-01，`--scope branch --base origin/main`，范围 `origin/main...6db05d0`，60 个文件 +16279 行；产物 `.review/runs/20261201-164924-25575-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 24（high 20 / P2 4 / P3 0）`。
    判定：采纳 19 条，其中 4 条由 high 降为 P2；不采纳 2 条；部分采纳 1 条；改记待所有者裁定 1 条；1 条只改 02 措辞，并记 BACKLOG。
    1. [high] `enforce()` 改写了 `sunshine.conf`，但运行中的 Sunshine 没有重载，可能继续按旧的加密档位运行（`run.rs:114`）→ 采纳 → `enforce` 有改动时，重启 Sunshine，并确认三项强制值已生效，之后才开启 Sunshine 托管能力。
    2. [high] Arch 上的安装校验在 `origin_verified: false` 时仍返回 Ok（`platform/linux/sunshine.rs:55`）→ **改记待所有者裁定**（裁定门 #7）。Linux 上「怎样才算官方构建」卡上没有定义：pacman 只有包名和版本，预发布版也不在 Arch 官方仓库里。改成「无法验证就拒绝」，Arch 上的托管会整体失效，这属于设计决定。另外，伪造同名包需要本机写权限，本身已越过信任边界。本轮维持现状（照实上报 `origin_verified: false`）。
    3. [high] Sunshine 管理 TLS 不检查锚定证书的有效期；换私钥的测试分支无条件返回 false（`sunshine/tls.rs:44`）→ **部分采纳**。
       - **有效期检查：不采纳，前提不成立。** 身份靠的是与本机 `cacert.pem` 逐字节一致的 DER，加上 `verify_tls13_signature` / `verify_tls12_signature` 校验握手签名，对端必须持有该证书的私钥（代码已调用，已核实）。过期与否不影响真实性；若加上有效期检查，Sunshine 自签证书到期后管理功能会整体中断，而 Sunshine 未必会自动换证。下轮附注「已核实前提不成立，勿重复报，除非给出反例」。
       - **测试：采纳，按 P2 处理。** 换私钥用例要断言实际握手失败（`BadSignature` 或等价错误），不能无条件返回 false。
    4. [high] 省略 `[sunshine]` 或 `manage = false`、以及安装校验失败时，macOS 仍会创建 `CaptureController`，远端调用 `display.ensure_capture_target` 照样能改写 `sunshine.conf` 并重启 Sunshine（`run.rs:155`）→ 采纳 → 只有托管已开启且安装校验通过时才启用采集控制，否则返回 `not_supported`，并同步 capability。
    5. [high] macOS 启动清理会把用户自己选的物理副屏 `output_name` 当成残留的虚拟屏编号删掉（`run.rs:122`）→ 采纳（规则 9）→ 只清理本项目写入、且已失效的值（写入时在状态目录记下来源）。
    6. [high] 回滚会覆盖接管之后用户自己改过的条目（`sunshine/conf.rs:361`）→ 采纳（规则 9）→ 只有当前值仍等于 daemon 写入的值时才恢复或移除；值已被用户改过的，保留当前值并报告冲突。
    7. [high→P2] 信任库 `rename` 成功后目录 `sync_all()` 失败，导致磁盘与内存不一致（`fsutil.rs:53`）→ 采纳，降为 P2：只有本地目录 fsync 失败才会触发，属于极少见的异常路径 → 区分「替换前失败」和「替换后持久化失败」；后者照常同步内存、TLS 信任库并断开连接，同时报告持久化错误。
    8. [high→P2] UDS 启动时不论 `ws.sock` 路径上是什么都删除（`local.rs:123`）→ 采纳，降为 P2：路径在本服务权限为 0700 的状态目录里 → 只删属于当前用户的 socket；其他类型的文件保留，并让启动报错。
    9. [high→P2] `sign.sh` 在新包验证前就删掉旧的 `WorkStationDaemon.app`（`sign.sh:90`）→ 采纳，降为 P2：这是开发脚本，任务卡里的安装步骤本来就先在临时目录打包 → 在临时目录完成打包、签名和验证后，再替换目标。
    10. [high] `pair_begin` 可能在截止时间之后才开始 POST PIN（`sunshine/pairing.rs:294`）→ 采纳 → 轮询等待和 GET 共用同一个发现截止时间，POST 前再复核一次。
    11. [high] 在发现阶段取消，Sunshine 里已存在的匹配会话不会被 DELETE（`sunshine/pairing.rs:297`）→ 采纳（验收 8「异常路径不留孤儿会话」）→ 这个取消分支做一次有界的发现，对确认匹配的会话发送 DELETE，并回报清理结果。
    12. [high] 并发的续租、到期、撤销会让过期的 `health_changed` 排在最新事件之后（`service.rs:381`）→ 采纳 → 健康状态的变更和事件发布放进同一个串行区。
    13. [high] 租约表到 64 项会淘汰仍然有效的租约，而且上限可以被突破（`service.rs:556`）→ **不采纳，前提不成立**。租约表以受信主机的 `host_id` 为键，`f8fa282` 起续租前还要复核信任，所以表的大小不超过信任库条目数；信任库只能由所有者在本机经 UDS 或 CLI 修改，正常只有 2–3 台主控，不可能到 64 台。下轮附注同上。
    14. [high] 采集 RPC 返回的旧结果会覆盖较新的目标快照（`service.rs:729`）→ 采纳 → 采集切换与「已确认状态」的更新共用同一个串行区；切换失败、实际目标已变化时，让快照失效。
    15. [high] 启动后、DDC 枚举完成前，首份显示器快照是空的，填充后也不补发 `display_changed`（`run.rs:214`）→ 采纳 → 先建立显示器基线，再开始接受 QUIC 连接；macOS 的订阅要覆盖初扫期间发生的变化。
    16. [high] macOS 的 `display_wake` 在异步任务里 `thread::sleep(2s)`，阻塞 Tokio 工作线程（`service.rs:47`）→ 采纳 → 改用 `spawn_blocking`。
    17. [high] `host.info` / `sunshine.status` 在工作线程上整读 Sunshine 日志并复制（`sunshine/mod.rs:266`）→ 采纳（规则 12、阻塞 I/O）→ 只读有字节上限的末尾片段，并移出工作线程；读不到就返回未知。
    18. [high] Sunshine 返回 `{"status":false}` 时，`end_session` 仍报告成功（`service.rs:786`）→ 采纳 → `false` 映射为 RPC 错误。
    19. [high→P2] UDS 回复写入没有超时，不读回复的本地客户端可以占满连接配额（`local.rs:219`）→ 采纳，降为 P2：UDS 权限 0600，只有本机同一用户能连 → 回复写入加超时，超时就关闭连接。
    20. [high] 会话数来自日志，静默回收的会话仍会被计为活跃（`sunshine/log.rs:124`；E4 已记录这个现象）→ **审查越界，代码不改**。审查本身也说修法属于设计层面：要找到会话数的可信来源。R2 里没有任何决策依赖这个值，它只用于显示。本轮只在 02 § 1.5 补一句：`sessions` 是从日志推导的值，可能滞后。可信来源记 BACKLOG。
    21. [P2] `IOPMAssertionRelease` 的 FFI 声明漏了 `IOReturn` 返回值（`platform/macos/power.rs:34`）→ 采纳 → 改为 `i32`，检查返回值并传播错误。
    22. [P2] 目标机实测有缺口：Mac 熄屏到唤醒、Arch 真实 DDC、Mac 上的撤销信任复测（任务卡）→ 部分采纳：
       - Mac 熄屏按 §4 C 放在 R2 最后做；
       - Mac 撤销信任的复测，本批在 Mac 上补；
       - Arch 没有外接显示器，真实 DDC 测不了，验收 11 只要求空列表，这部分不改。
    23. [P2] UDS 在分类方法之前先解析参数，错误码与 02 § 4.1 的方法分类不符（`local.rs:282`）→ 采纳 → 先分类方法，只对实际处理的方法解码参数。
    24. [P2] UDS 协议测试把「超时仍未关闭」也算通过（`local.rs:508`）→ 采纳 → 改为断言在期限内读到 EOF 或连接关闭错误。
  - **第 2 轮**（2026-12-01，`--scope branch --base origin/main`，范围 `origin/main...7e6eedb`；产物 `.review/runs/20261201-184905-98470-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 16（high 11 / P2 5 / P3 0）`。
    判定：15 条采纳，其中 5 条由 high 降为 P2；第 16 条已排入计划。没有与第 1 轮来回翻转的条目。第 3、4、5、6、9 条分别是第 1 轮 #11、#10、#14、#6、#16 没堵全的同类问题，所以本批要求按这几类做一次同类自查。
    1. [high] 退出时先放开了信任库的单写者锁，在途的 UDS 写入随后仍可能 `rename`，把 CLI 刚做的撤销覆盖掉；旧 UDS 的 `Drop` 也可能删掉下一个实例刚绑定的 socket（`run.rs:302`）→ 采纳（撤销被覆盖，等于信任边界失效）→ 先停止接收本地请求，等已接收的写入和 socket 清理都结束，再释放 `TrustLock`。
    2. [high→P2] `trust remove` 之后，迟到的 `report_master_state` 仍能把主控状态写回去（`service.rs:842`）→ 采纳，降为 P2：后果只是同一 SPKI 被重新加回信任后，在它下一次上报之前，快照里会显示一个旧状态 → 主控状态的写入和撤销清理用同一把锁，写入时在锁内复核信任。
    3. [high] 配对发现阶段正常到期时，若 Moonlight 恰好在最后一段轮询休眠里创建了会话，这个会话不会被清理（`pairing.rs:296`）→ 采纳（验收 8 不留孤儿会话）→ 零匹配到期的分支也走已有的有界 `discovery_cleanup`，错误码仍返回 `pair_no_pending_session`。
    4. [high→P2] 新建 TCP 连接和 TLS 握手跨过发现截止时间时，PIN 的 POST 仍会发出（`api.rs:149`）→ 采纳，降为 P2：能配上的只有按地址唯一匹配、并且输入了正确 PIN 的那台主机，后果是这次配对在客户端已经超时之后才完成 → 把发现截止时间传进提交路径，在发出请求前再核对一次。
    5. [high→P2] 首次请求 `ensure_capture_target physical` 时，若配置本来就无需改动，会跳过读回直接记为已确认；物理屏也没有保存确认过的编号（`capture.rs:190`）→ 采纳，降为 P2：要先有用户在 Sunshine 运行期间手动改磁盘配置才会触发 → 首次请求时读回并保存 Sunshine 实际选中的 `display_id`，RPC 和快照都用这个值。
    6. [high→P2] 回滚和启动清理只核对了同名键的第一个值，却会删除所有同名行（`conf.rs:385`）→ 采纳，降为 P2：前提是用户手工写了重复的键 → 只删除自己能确认拥有的那一行。
    7. [high] 原子写入时，`create_new` 因临时路径已存在而失败，错误分支仍会删除这个本次并未创建的文件（`fsutil.rs:67`）→ 采纳（规则 9）→ 只有 `create_new` 成功后才负责清理。
    8. [high] 启动标记落在日志末尾 1 MiB 之外时，「读不到」被当成「值不符」，daemon 启动就会重启 Sunshine，打断正在进行的串流（`sunshine/mod.rs:276`）→ 采纳 → 区分「确认不符」和「无法确认」；配置没改、又读不到启动日志时，按「托管未确认」处理，不重启。
    9. [high] macOS 上 `host.info` 同步等待 `sw_vers`，Linux 上 `host.privacy_status` 同步调用 `gsettings` 和读文件，都会阻塞 Tokio 工作线程（`rpc/host.rs:16`）→ 采纳（第 1 轮 #16 同类）→ 改到 `spawn_blocking` 里执行。
    10. [high] macOS 重启 Sunshine 时只用 `kill(pid, 0)` 判断进程是否还活着，PID 被复用后，`SIGKILL` 可能误杀别的进程（`platform/macos/sunshine.rs:142`）→ 采纳（规则 9）→ 每次发送信号前都核对进程身份（可执行文件路径与启动时间），身份变了就视为原进程已退出。
    11. [high→P2] daemon 自己加的 `admin_url` 校验比 02 和 `ws-proto` 严，`manage = false` 时也会因此拒绝启动（`config.rs:78`）→ 采纳，降为 P2 → `manage = false` 时不检查 `admin_url`；02 § 3 写明本轮只支持固定端点 `https://127.0.0.1:47990`，并让 `ws-proto` 的校验与之一致。
    12. [P2] 读日志末尾时，`read_to_end` 会把定位之后新追加的字节也读进来，实际没有 1 MiB 上限（`sunshine/log.rs:56`）→ 采纳 → 改用 `take(LOG_READ_CAP)`。
    13. [P2] Linux 上不支持的 VCP 码被报成 `internal`（`platform/linux/ddc.rs:246`）→ 采纳 → libddcutil 明确表示「不支持该 VCP」的状态，映射到 `DdcError::UnsupportedVcp`。
    14. [P2] 文件上没有 `security.capability` 属性（`ENODATA`）时，`sunshine_setcap` 被省略，没有报 `false`（`rpc/host.rs:131`）→ 采纳 → `ENODATA` 映射为 `false`，其他错误仍按未知处理。
    15. [P2] UDS 关闭测试仍把收到非法响应帧也算作「已关闭」（`local.rs:540`）→ 采纳 → 直接在 socket 上断言读到 EOF 或连接被重置，收到任何字节都算失败。
    16. [P2] Mac 真机还没有「远程熄屏 → 唤醒」的实测记录（任务卡）→ 已在计划内：按 §4 C，这一项放在 R2 的最后做，不放进本批。
  - **第 3 轮**（2026-12-01，`--scope since --base 7e6eedb`，范围 `7e6eedb..e20fb8b`，22 个文件；产物 `.review/runs/20261201-200319-38857-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 11（high 7 / P2 4 / P3 0）`。
    **数量在收敛**（24 → 16 → 11），但 PID 复用、配置行归属、配对清理、PIN 截止、主控状态写回这几处已连续三轮被报。按防循环规则，这一轮只采纳会造成实际后果、且能最小修复的条目；只在理论窗口里成立、或者不改变有效配置的条目，不再追。
    判定：采纳 7 条（其中 4 条由 high 降为 P2，另有 1 条只补实测）；不采纳 3 条；记 BACKLOG 1 条。
    1. [high] macOS 上核验进程身份和 `kill` 是两次调用，中间的窗口里 PID 仍可能被复用（`platform/macos/sunshine.rs:91`）→ **不采纳**。
       - **前提**：窗口是一次 `proc_pidinfo` 到 `kill` 之间的微秒级间隔；macOS 按顺序分配 PID，要在这么短的时间里绕回原号，需要先分配掉约 10 万个 PID，实际不可能发生。
       - **修法不存在**：审查建议的「按进程实例投递信号」在 macOS 上没有对应接口（macOS 没有 pidfd）。
       - **防循环**：这一处已是连续第二轮被报（第 2 轮 #10）。下轮附注「已核实前提不成立，勿重复报，除非给出反例」。
    2. [high→P2] 等待 API 初始化（读凭据和证书）期间收到的 `pair_cancel` 会丢失（`service.rs:523`）→ **采纳，降为 P2**：窗口只有毫秒级的读盘时间，是第八批把 API 初始化改成异步后引入的。修法：先登记在途请求，再开始等待；进入发现阶段前复核一次取消状态。
    3. [high] 首次确认物理屏时，日志里缺少确认依据（返回 `None`）也会重启 Sunshine，打断正在进行的串流（`capture.rs:228`）→ **采纳**：与第 2 轮 #8 是同一类问题，属于「无法确认」被当成了「确认不符」。修法：配置没有改动时，只有日志明确显示选中的是别的屏幕才重启；缺少依据时返回「未确认」，留给下一次请求再确认。
    4. [high] 日志里有版本标记、但缺少某一条强制项记录时，`live_enforced()` 返回 `Some(false)`，导致 Sunshine 被重启（`sunshine/mod.rs:322`）→ **采纳**：同属上面那一类。修法：只有读到与强制值明确不同的运行值时才返回 `Some(false)`；缺项一律返回 `None`。
    5. [high] 用户在 daemon 写入的行前面又加了一行同值的 `output_name`，清理时会删掉用户那一行（`conf.rs:386`、`conf.rs:454`）→ **不采纳**。
       - **有效配置不变**：删掉的行和留下的行值完全相同，Sunshine 读到的配置没有变化，丢失的只是用户那行的注释。
       - **前提极窄**：要求用户手工写一行与 daemon 写入值相同的重复项。
       - **防循环**：配置行归属已连续三轮被报（第 1 轮 #6、第 2 轮 #6）。下轮附注同上。
    6. [high→P2] 新加的发现阶段清理只有补查的 `GET` 有 3 s 时限，之后每个 `DELETE` 最长 15 s、串行执行（`pairing.rs:455`、`pairing.rs:503`）→ **采纳，降为 P2**：只有 Sunshine 管理 API 自己卡住时才会触发；而且按地址唯一匹配后，需要清理的会话通常只有一条。修法：补查和所有 `DELETE` 共用一个清理截止时间，时间用完就结束，并报告还有会话未确认清理。
    7. [high→P2] `spawn_blocking` 里的 `gsettings` 和 `sw_vers` 子进程没有执行期限，卡住时 daemon 无法退出（`rpc/host.rs:202`、`platform/linux/privacy.rs:172`）→ **采纳，降为 P2**：前提是系统工具本身挂住。修法：子进程设执行期限，超时就终止并回收，对应字段按未知处理。
    8. [P2] PIN 的截止检查做在请求交给 hyper 之前，没有覆盖到实际开始写出的那一刻（`api.rs:145`）→ **不采纳**。
       - **窗口可忽略**：握手完成后，请求入队到首次写出只隔同一连接上的一次轮询，是微秒级。
       - **后果已判过**：第 2 轮 #4 已将「配对在客户端超时后才完成」定为 P2，而且能配上的只有按地址唯一匹配、PIN 也正确的那台主机。
       - **防循环**：PIN 截止已连续三轮被报（第 1 轮 #10、第 2 轮 #4）。
    9. [P2] 同一 SPKI 被撤销后又重新加回信任，旧连接上迟到的上报仍能写回主控状态（`service.rs:886`）→ **记 BACKLOG，本轮不改**。前提是撤销和重新加信任都发生在一个 RPC 处理器的生命周期之内；后果只是在主控下次上报之前，快照里显示一个旧状态。这一处已连续两轮被报（第 2 轮 #2）。
    10. [P2] `end_session` 收到空响应体时仍报成功（`session.rs:13`）→ **采纳** → 空响应体按「缺少确认字段」处理，补一条断言。
    11. [P2] 本批改过的三条 Mac 路径还缺现场记录：首次物理屏确认、清理陈旧的 `output_name`、Sunshine 的终止和重启（任务卡）→ **采纳** → 在 Mac 上补测这三条，记录采集编号、配置是否保留、重启前后的进程状态。
  - **第 4 轮**（2026-12-01，`--scope since --base e20fb8b`，`e20fb8b..a547b38`；产物 `.review/runs/20261201-202748-48713-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 7（high 3 / P2 4 / P3 0）`。审查静态复核确认第 3 轮 #4、#6、#11 已落实。
    判定：采纳 5 条（1 条 high，4 条 P2，均为最小修改）；不采纳 2 条，其中 1 条记 BACKLOG。前三条都在配对初始化、探针超时、采集确认这几处，已经连续三到四轮被报。
    1. [high] API 初始化卡住时，`pair_cancel` 无法释放全局配对槽位（`service.rs:552`）→ **不采纳**。
       - **前提**：卡住的前提是读本机状态目录里几百字节的凭据和证书时文件系统挂死。真到了那一步，信任库、日志、Sunshine 配置的读写也都卡住了，daemon 整体已经不可用，单独给这一步加截止时间改变不了结果。
       - **防循环**：「先占槽位、再初始化」正是第 3 轮 #2 要求的改法，本条和它互为正反面。
    2. [high] 探针被 kill 之后的 `wait()` 和读管道仍可能无限等待，挡住 daemon 退出（`platform/mod.rs:149`）→ **不采纳，记 BACKLOG**。前提是 `gsettings` 或 `sw_vers` 进程处在不可中断的系统调用里（例如文件系统挂死），或者它的后代进程一直持有管道。按审查给的修法，需要并发读管道再加非阻塞回收，属于新机制。这一处已连续三轮被报（第 2 轮 #9、第 3 轮 #7）。
    3. [high] 物理屏确认用的是「本次启动以来第一个不同的屏幕编号」，E2 记录过 Sunshine 先试 `11`、随后成功切回 `3` 的情况，这样会误判并重启 Sunshine，打断已经恢复的串流（`capture.rs:244`、`sunshine/log.rs:249`）→ **采纳**。有 R0 的实测记录作依据（`rounds/round-00/E2-virtual-display.md:101`），后果是串流中断。修法：只按最近一次有效选择判断；最近选择无法确认时，走现有的 `Unknown` 路径。
    4. [P2] 两项 `gsettings` 探针里只要有一项超时，挂起状态就被报成 `false`（`platform/linux/privacy.rs:176`）→ 采纳 → 任一已知值启用了挂起就报 `true`，两项都确认是 `nothing` 才报 `false`，其余情况省略该字段。
    5. [P2] 初始化期间被取消、API 初始化又失败时，返回里没有「清理未确认」的提示（`service.rs:555`）→ 采纳 → 错误码仍是 `pair_cancelled`，复用现有的清理提示文案。
    6. [P2] 清理超时日志里的 `unconfirmed` 计数漏掉了前面删除失败的条目（`pairing.rs:575`）→ 采纳 → 改为「匹配总数 − 已确认删除数」。
    7. [P2] `end_session` 收到空响应时，错误文案写成「Sunshine 返回了 status: false」（`session.rs:13`、`service.rs:96`）→ 采纳 → 文案改为「Sunshine 未确认串流会话已结束」。
  - **第 5 轮**（2026-12-01，`--scope since --base a547b38`，`a547b38..04a2bc5`；产物 `.review/runs/20261201-204203-54790-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 2（high 2 / P2 0 / P3 0）`。审查确认第 4 轮 #4–#7 没有缺陷。两条都落在「从 Sunshine 日志推断采集屏」这一个函数里，这是该处连续第五轮被报（第 1 轮 #14、第 2 轮 #5、第 3 轮 #3、第 4 轮 #3）。判定：不采纳 1 条；采纳 1 条，降为 P2；这一处的启发式本身记 BACKLOG。
    1. [high] 最近一次选择指向一块不在枚举列表里、或随后报了 `Video setup failed.` 的副屏时，首次物理屏确认仍会重启 Sunshine，「可能打断正在恢复的串流」（`log.rs:265`）→ **不采纳，前提不成立**。如果 Sunshine 之后恢复到了物理屏，日志里会有一条更新的选择记录（E2 实测，`rounds/round-00/E2-virtual-display.md:101` 起），那时最近一次选择就是主屏，不会走到重启。审查描述的情况是「最近一次选择失败、之后没有新的选择」，此时 Sunshine 并没有在采集目标屏，不存在可打断的串流，而且配置里已经没有 `output_name`，重启正是让它回到物理屏的正确动作。下轮附注「已核实前提不成立，勿重复报，除非给出反例」。
    2. [high→P2] 同一块屏「选择 → 失败 → 再次选择」，重试结果还没写进日志时，就被判为确认成功（`log.rs:274`）→ **采纳，降为 P2**。后果是重试结果出来之前的短窗口里，状态显示「已确认」，不打断串流，也不丢数据。修法（最小、偏保守）：最近一次选择之后的日志为空，且同一块屏之前那次选择后面跟着失败时，返回「未确认」，不重启。
    - **记 BACKLOG**：「按 Sunshine 日志推断当前采集屏」本质上是启发式，Sunshine 没有给出可信来源，日志格式和重试顺序都可能变。后续轮次若再报这一处的日志边界情况，按防循环规则记 BACKLOG，不在 R2 内继续追。
  - **第 6 轮**（2026-12-01，`--scope since --base 04a2bc5`，`04a2bc5..ff439b0`；产物 `.review/runs/20261201-205143-58313-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 0`。审查确认第 5 轮 #2 已整改：同一块屏捕获失败后又被选中、而最新一次选择之后还没有日志时，返回「未确认」，状态 `Unknown`，重启次数为 0；两项单测覆盖了这个序列，也覆盖了补上成功日志后直接确认的对照情形。
  - **PR 自动审查**（2026-12-01，Devin Review 在 PR #2 `c6e0b96` 上自动发了 6 条评论；它不是所有者指定的审查者，但结论照样逐条判定）：采纳 4 条，不采纳 2 条。
    1. [high] 用户在 Sunshine 里已选定副屏（如 `output_name = 5`），远程切到虚拟屏再切回物理屏后，这一行就没了；来源记录只存了 daemon 写入的编号，回滚找不回原值（`sunshine/conf.rs:438`）→ **采纳**（规则 9：对第三方配置的写入要能回滚）。修法：第一次接管 `output_name` 前，把原来那一行（或「原本没有这一行」）原子地存进来源记录；物理模式仍然不写这个键（线协议语义不变），但回滚时恢复原值，接管之后用户自己改过的值予以保留。
    2. [P2] `sunshine.conf` 是符号链接时，强制写入和采集切换会把链接本身替换成普通文件（`sunshine/conf.rs:360`）→ **采纳**（规则 9）。修法：读写入口统一先解析出真实目标，在目标所在目录做原子替换，链接保持不变；强制配置、采集切换、回滚三条路径都要覆盖。
    3. [P2] 首次托管时如果还没有凭据，`ensure_admin_credentials` 执行 `--creds` 之后会重启 Sunshine，把用户主动停掉的 Sunshine 拉起来（`sunshine/mod.rs:278`）→ **采纳**，与 BACKLOG「不主动启动用户关掉的 Sunshine」的取向一致。修法：生成或写入凭据之前先确认 Sunshine 在运行；没在运行就返回 `SunshineUnavailable`，不启动也不重启。
    4. [high] 撤销一个正在配对的主控端时，`TrustManager::remove` 只断开了它的连接，在途配对并未取消，仍可能完成（`service.rs:328`）→ **采纳**：已撤销信任的主机还能完成配对，越过了信任边界。修法：`trust remove` 时一并取消该 `host_id` 的在途配对（复用 `pair_cancel` 的路径）。
    5. [中] 轮换凭据时，新管理密码出现在 `sunshine --creds` 子进程的命令行参数里，本机其他用户可能从进程参数里看到（`sunshine/creds.rs:189`）→ **不采纳**。Sunshine 设置凭据只提供命令行参数这一个接口（上游限制）；要绕开它就得直接改写 `sunshine_state.json` 的哈希和盐，等于改动 Sunshine 的内部状态格式。子进程只存活毫秒级，两台目标机都是所有者的单用户机器。
    6. [中] Sunshine 管理连接接受过期的锚定证书（`sunshine/tls.rs`）→ **不采纳**，R2 审查第 1 轮 #3 已经核实过前提不成立：身份由逐字节锚定 DER 和握手签名校验来保证，加上有效期检查反而会在证书到期后让管理功能整体中断。
  - **第 7 轮**（2026-12-01，`--scope since --base 0c5a9a9`，范围 `0c5a9a9..b9b5581`，审查对象是 PR 自动审查 4 条的整改；产物 `.review/runs/20261201-214201-82586-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 6（high 4 / P2 2 / P3 0）`。
    判定：采纳 3 条（其中 2 条由 high 降为 P2，另 1 条为补测）；不采纳 1 条；按防循环规则记 BACKLOG 2 条，其中 1 条同时转为待所有者裁定。
    1. [high] PIN 的 POST 已送达 Sunshine、daemon 还没收到响应时撤销信任，配对仍可能已经完成，`DELETE /api/pin` 删不掉已配对的客户端（`service.rs:332`、`pairing.rs:442`）→ **不采纳，记 BACKLOG，并转为待所有者裁定**。
       - 审查自己也认为这条只能靠设计层面解决。
       - 本质问题是「撤销 ws 信任时，要不要连带取消 Sunshine 里的配对」，契约里没有定义：如果配对在撤销前 1 ms 刚完成，结果完全相同，而 `trust remove` 本来就不会删除已有的 Sunshine 客户端。
       - 第十三批已经覆盖到 PIN 发出之前；PIN 发出之后的毫秒级窗口，归入上面这个设计问题一并处理。
    2. [high→P2] `sunshine.conf` 的链接在读取和写入之间被改指，基于旧目标生成的内容会写进新目标（`conf.rs:346`、`conf.rs:355`）→ **采纳，降为 P2**。前提是用户恰好在 daemon 两次系统调用之间改指链接。修法很小：每次修改只解析一次目标，读、存原值、原子替换都用同一个路径。
    3. [high] 有多行 `output_name` 时，切到物理屏会全部删掉，回滚只能恢复第一行（`capture.rs:304`、`conf.rs:570`）→ **不采纳，防循环**。重复的同名键已在第 2 轮 #6、第 3 轮 #5 判过：前提是用户手写重复键，而 Sunshine 本身只认其中一行。
    4. [high→P2] 切回物理屏时，配置已经清掉这个键、来源记录还没更新，进程恰好在这两次写入之间退出，回滚会误判为冲突并删掉保存原值的记录（`capture.rs:305`、`conf.rs:471`）→ **采纳，降为 P2**。前提是进程刚好在两次写入之间被杀。修法偏保守：回滚判为冲突时，保留原值记录，不删除。
    5. [P2] 探针判定 Sunshine 在运行之后、`--creds` 完成之前，用户把 Sunshine 停了，重启仍会把它拉起来（`sunshine/mod.rs:273` 等）→ **记 BACKLOG，防循环**。这和 BACKLOG P1「不主动启动用户关掉的 Sunshine」是同一件事，这里只是检查和动作之间的竞态窗口。
    6. [P2] Sunshine 已停止、本地又没有托管凭据时的首次托管路径，缺少目标机实测（任务卡）→ **采纳，只在 Mac 上补测**。Arch 不补：那里的 `sunshine_state.json` 存着已配对的客户端，为补这个测删凭据、触发轮换的代价不划算，以单测加 Linux 探针的代码审查为准。
  - **第 8 轮**（2026-12-01，`--scope since --base b9b5581`，`b9b5581..e4f7a45`；产物 `.review/runs/20261201-215722-88883-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 3（high 3 / P2 0 / P3 0）`。**三条都不采纳，按防循环规则记入 BACKLOG。** 三条都落在「改写 `sunshine.conf` 与 `output_name` 回滚记录」这一处，这是该处连续第三轮被报（PR 自动审查 #1/#2 → 第 7 轮 #2/#4 → 本轮），而且每一轮的发现都是由上一轮的整改引出的。
    1. [high] 回滚判为冲突时保留了原值记录，之后再次接管会沿用这条旧记录，下一次回滚就会用旧原值覆盖用户后来改的值（`conf.rs:518`）→ **不采纳，属于来回翻转**：保留记录正是第 7 轮 #4 要求的改法，本条把它推了回去。触发它需要「接管 → 用户手改 → 手动回滚 → 再接管 → 再回滚」这一整串操作，其中回滚是卸载时才手动执行的操作。
    2. [high] daemon 读完普通文件、还没写回的这几毫秒里，用户把 `sunshine.conf` 换成了符号链接，原子替换会把这个新链接覆盖掉（`conf.rs:364`）→ **不采纳**。前提是用户恰好在 daemon 两次系统调用之间替换文件。符号链接问题已经修过两轮（PR 自动审查 #2、第 7 轮 #2）。
    3. [high] 写来源记录并落盘的这段时间里，用户保存了 `sunshine.conf` 的其他修改，随后的写入会用旧快照覆盖掉（`conf.rs:583`）→ **不采纳，审查越界**。任何「读取 → 修改 → 写回」的操作，碰上另一个程序或用户同时在编辑同一个文件，都有这个窗口。Sunshine 和普通编辑器之间没有可用的文件锁约定，要彻底消除只能另设一套并发协议，超出了契约范围。
    - **记 BACKLOG**：「`sunshine.conf` 与并发编辑者之间没有锁约定；`output_name` 回滚记录的生命周期（冲突后是保留还是重建基线）」，一并留给后续设计。
- 结论：**收口**（2026-12-01）。PR 自动审查的 4 条采纳项已整改并经第 7 轮复审；第 7 轮采纳的 2 条 P2 已整改，第 8 轮复审只报了同一处连续出现的并发和翻转边界，按防循环规则不采纳并记 BACKLOG（理由见上）。审查合计：Codex 8 轮，findings 依次为 24 → 16 → 11 → 7 → 2 → 0 → 6 → 3；另有 PR 自动审查 6 条。下面的原收口记录仍然有效：
  - **审查经过**：共 6 轮，findings 依次为 24 → 16 → 11 → 7 → 2 → 0；R1 合入 `main` 之后才开始审查，范围是 `origin/main...HEAD`。
  - **复审**：采纳的条目都先写了修复前失败的测试，并经下一轮复审。
  - **未采纳的条目**：不采纳、判为越界、改记裁定门 #7 的，都写了理由；防循环停下的几处，以及启发式依赖（会话数、采集屏）都记进了 BACKLOG。
  - **验收**：1–14 全部通过，其中 14 的 Mac 按裁定门 #6 计。验收 5 的后半（非当前源时 `0x60` 的读回）和验收 6 的画面目视确认（可选）待现场。
  - **执行器**：开发者自第八批起由 Devin 换成 Antigravity `gemini-4-neon`，原因是额度用完，详见「角色」段。

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-02/BLOCKED.md`，停下呼人。禁止放宽验收标准自我通过。

## 实现取舍（总监督已接受）

- **Arch 的 `host.network_interfaces` 会列出 docker 网桥（`docker0`、`br-*`）及其 veth**：服务端如实列出全部接口（只去掉回环与只有链路本地地址的接口），由主控端按 `kind` 筛选（`bridge` / `virtual` 不作为候选端点）。总监督 2026-12-01 接受。
- **`display.set_vcp` 的冷却按显示器计、对所有 VCP 码生效**，不只针对 `0x60`。服务端不知道哪个码用于切输入，按显示器统一冷却偏保守：亮度等非切换写入也会触发 4 s 冷却。总监督 2026-12-01 接受。
- **`policy.exec_action` 的 `display_wake` 不受 `allow_remote_display_sleep` 约束**，只有 `display_sleep` 在该项为 `false` 时返回 `not_supported`。理由：配置项名只说 sleep，验收 9 只要求 `display_sleep` 被拒，唤醒没有安全成本，主控端解锁时必须能唤醒。交付物 A 原文写两者都受约束，按推荐执行，待所有者确认。总监督 2026-12-01 采纳。

## 需要 R1 改动（单写者）

对照合入后（`d11ce00`，R1 头 `e8cd7ac`）的 `ws-proto` 实际类型逐字段核对。本分支不改 `crates/ws-proto/`、`crates/ws-core/` 与 02 § 1。下面只列真缺的项；R1 改好之前，`ws-daemon` 先用 `src/rpc/types.rs` 里形状相同的内部类型。

总监督 2026-12-01 判定：14 条全部交给 R1 实现（02 也由 R1 改，含 § 3.4「信任库」那一句改为拒绝未知字段）；第 14 条以 02 为准改代码（`addrs` / `expires_in_s` 不变，`kind` 改为枚举）。合入 `01b4559` 后核对：第 1 条已满足；第 2 条的 key 已改为 `mac` / `linux`，`ArchPrivacyStatus` 未改名（不影响线格式）；第 14 条的 `addrs`、`expires_in_s` 已按 02 改，`kind` 枚举与 § 1.1 的指向还没改。其余各条未变。

**第六批核对（合入 `cc0b18c` 后）**：第 1–14 条 R1 全部落地（R1 任务卡「交付物 D」对照表）。`ws-daemon` 在 `107719d`（类型）与 `4a247ce`（`ws-local` 信封）换用正式类型，`src/rpc/types.rs` 与 `src/rpc/wire.rs` 已删。第 15–22 条由本分支完成，见下文与「本轮实测 · 第六批」。

1. **`wire::rpc::HostInfoResult` 缺 `os`、`arch`、`hostname`**：02 § 1.5 已写 `{ os, os_version, arch, hostname, sunshine }`，代码只有 `os_version` 与 `sunshine?`。
   - **期望形状**：req `os: String`、`os_version: String`、`arch: String`、`hostname: String`，opt `sunshine`。
   - **02 § 1.5 建议补一句**：「`os` 取 `macos` / `linux`，`arch` 取 Rust `std::env::consts::ARCH`（如 `aarch64` / `x86_64`）」。
2. **`wire::rpc::HostPrivacyStatusResult` 的 key 与 02 不一致**：代码用 `macos` / `arch`，02 § 1.5 是 `mac?` / `linux?`。
   - **期望**：key 改为 `mac` / `linux`，02 不动。`ArchPrivacyStatus` 建议同时改名为 `LinuxPrivacyStatus`。
3. **`MacPrivacyStatus` 三项 Sunshine 权限是 `Option<bool>`，表达不了 Sunshine `/api/permissions` 的四种状态**：Mac 实测系统录音为 `on_use`。
   - **期望**：新增 `wire_enum! PermissionStatus { Granted = "granted", Denied = "denied", NotDetermined = "not_determined", OnUse = "on_use" }`；`sunshine_screen_recording` / `sunshine_accessibility` / `sunshine_system_audio` 改为 `Option<PermissionStatus>`；`clipboard_access_policy: Option<String>` 不变。
   - **02 § 1.5 建议文字**：「mac 三项权限取 `granted | denied | not_determined | on_use`（来自 Sunshine `/api/permissions`；`on_use` 表示首次使用时才由系统询问）；`clipboard_access_policy` 取 `default | ask | always_allow | always_deny`（本进程 `NSPasteboard.accessBehavior`）」。
4. **`ArchPrivacyStatus.gsd_power_suspend_enabled` 只有一个布尔值，验收 11 要用户与 `gdm` 两侧分开报**：
   - **期望**：改为 `gsd_power_suspend_user: Option<bool>` 与 `gsd_power_suspend_gdm: Option<bool>`。
   - **02 § 1.5 建议文字**：
     - 「`gsd_power_suspend_user` / `gsd_power_suspend_gdm`：该侧 `org.gnome.settings-daemon.plugins.power` 的 `sleep-inactive-ac-type` 或 `sleep-inactive-battery-type` 任一不为 `nothing` 即为 true」；
     - 「`i2c_permission`：当前进程能以读写打开至少一个 `/dev/i2c-*`（组成员或 uaccess ACL 均可）」；
     - 「`sunshine_setcap`：Sunshine 可执行文件的 permitted 集合含 `cap_sys_admin`」。
5. **`wire::rpc::DisplayInfo` 的 `edid_hash` / `uuid` / `connector` 是必填，`is_virtual` 的语义与 02 不一致**（`event::DisplayChanged.displays` 用同一类型，也受影响）：
   - `edid_hash`：本项目的虚拟屏没有 EDID（02 § 3.2「没有 `edid_hash` 的显示器」），改为 `Option<EdidHash>`。
   - `uuid`：Linux DRM 没有显示器 UUID，改为 `Option<String>`。
   - `connector`：macOS 只在 `IODisplayIsHDMISink` 时能确定是 `HDMI`，改为 `Option<String>`。
   - `is_virtual`：代码注释是「本项目创建的虚拟屏」，02 § 1.3 是「是否为虚拟屏」。建议采用代码的含义；`ws-daemon` 不列出别的虚拟屏（AirPlay / 随航：无 EDID、无 DDC，与 owner 推导无关）。
   - **02 建议**：§ 1.5 改为 `{ displays: [{ edid_hash?, uuid?, connector?, hpd, ddc_capable, is_virtual }] }`；§ 1.3 `display.list` 行改为「……是否为本项目创建的虚拟屏（其他虚拟屏不列出）」。
6. **`SetVcpParams.expected_owner: String` 没有定义格式与比较对象**：类型形状不变，缺的是 02 文字。
   - **02 § 1.3 `display.set_vcp` 行建议补**：「`expected_owner` 为客户端推导出的当前视频源主机的 `host_id`（64 位小写十六进制，规则 4）；服务端只在它等于本机 `host_id` 时继续，否则返回 `cas_mismatch`，不碰总线」。
   - 本机读回能否作为额外证据，等现场批次的 Mac `0x60` 读回结果出来再定。
7. **`switch_cooldown_s` 在服务端拿不到**：它只在 `displays.toml`（每台显示器一个值）里，`daemon.toml` 和 `SetVcpParams` 都没有。`ws-daemon` 暂用固定 4 s（02 § 3.2 示例值，research/04 § 1.3 第 7 条）。
   - **期望**：`SetVcpParams` 加 opt `switch_cooldown_s: Option<u32>`，客户端从对应 monitor 带上；省略时服务端用 4。
   - **02 建议**：§ 1.5 改为 `{ edid_hash, code, value, expected_owner, switch_cooldown_s? }`；§ 1.3 补「冷却时长取请求里的 `switch_cooldown_s`，省略为 4 s」。
8. **`wire::rpc::SunshineStatus` 的 `version` / `encoder` / `capture_backend` 是必填**：Sunshine 没运行或日志读不到时这几项未知，而 `CaptureBackend::Unknown` 编码会报错（`wire_enum!` 不编码 `Unknown`）。
   - **期望**：`version: Option<String>`、`encoder: Option<String>`、`capture_backend: Option<CaptureBackend>`；枚举补 `nvfbc`、`wlr`、`x11`（Sunshine 的 Linux 采集方式；Arch 当前为 KMS）。
   - **02 § 1.5 建议**：`{ version?, running, sessions, encoder?, capture_backend?: avfoundation|sck|kms|nvfbc|wlr|x11 }`，并补一句「`running` 表示管理 API 可达；`encoder` 是当前一次启动日志里探测到的编码器，多个用 `, ` 连接」。
9. **`PairCancelParams { pairing_id }` 改为空参数**（总监督已采纳「取消当前在途配对」）。`pairing_id` 从不离开 daemon（规则 8），`PairingId` 可以不再出现在线协议里。
   - **02 建议**：§ 1.3 `sunshine.pair_cancel` 行改为「取消本控制连接当前在途的 `pair_begin`，由它负责 `DELETE /api/pin` 清理；没有在途配对时直接成功」；§ 1.5 params 改为 `{}`。
10. **`pair_begin` 有两种结果没有错误码**：被 `pair_cancel` 取消，以及已有另一个在途配对。
    - **期望**：`ErrorCode` 加 `pair_cancelled`、`pair_busy`，02 § 1.6 加对应两行。
    - `pair_begin` 接 RPC 时 R1 若还没改，`ws-daemon` 先映射到 `internal`，在 `message` 里写明原因。
11. **`config::daemon::VirtualDisplay` 缺 `hidpi`**（总监督已同意列入）。
    - **期望**：`hidpi: bool`，缺省 `true`。
    - **02 § 3.4 示例建议**：改为 `virtual = { width = 2880, height = 1800, hz = 120, hidpi = true }`，注释补「HiDPI 时 width / height 是像素，点数取一半，所以两者必须是偶数」。
    - 在此之前，`ws-daemon` 固定按 HiDPI 处理，并要求宽高为偶数。
12. **`local::LocalMethod` 缺 `trust.add_client`**：02 § 4.1 自 `c17ffc4` 起已有。期望加 `TrustAddClient = "trust.add_client"`，02 不动。
13. **`ws-proto` 没有 `trust.toml` 的配置类型；另外 02 § 3.4 与 § 3 开头互相矛盾**：
    - **期望类型**：`config::trust::TrustStore { clients: Vec<TrustedClient> }`，`TrustedClient { spki_sha256: String, label: String, added_at: toml datetime }`；校验 `spki_sha256` 为 64 位小写十六进制且文件内唯一。
    - **矛盾**：§ 3.4「信任库」段（R2 `c17ffc4` 写的）说「未知 key 忽略」，§ 3 开头（R1 `fff2e50`）说配置文件拒绝未知字段。建议 `trust.toml` 遵从 § 3 开头，同样拒绝未知字段；§ 3.4 那一句由 R2 改，等总监督点头后单独提交。
14. **02 与代码只差命名或文字的地方**（R1 二选一对齐即可）：
    - `host.network_interfaces`：02 写 `addrs`，代码是 `addresses`。
    - `kind` 没有定义取值。`ws-daemon` 输出的是 `bridge | wired | wifi | usb_ethernet | thunderbolt | virtual | other`，建议写进 02 § 1.5（代码可以保持 `String`，也可以改为 `wire_enum!`）。
    - § 1.1「`edid_hash` 具体格式由 R2 定义并回填本文」改为指向 § 3.2「`edid_hash` 定义」。
    - 顺带发现（不属 R2）：`clipboard.pull` 的结果字段，02 写 `expires_in_s`，代码是 `ttl_s`。

第三批（接 `ws-core` `01b4559`）新增。总监督 2026-12-01 判定：第 15–22 条不再交给 R1；R1 合并 `main`、单写者限制解除后，按「R1 已合并后改动在本分支进行，并按规则 4 先改 02」由 R2 在本分支实现（另行派发）；第 22 条属 E5「按地址唯一匹配」的范围，届时补进 02，不算新设计。

**第六批结论**：第 15–19、22 条写进 02（`d4cadc8`）；第 16 条另把 UDS 换成 `LocalRequest` / `LocalResponse`（`4a247ce`）；第 20 条改为 `shutdown(&self)`（`71c8ffb`）；第 21 条 R1 已修，划掉。逐条见「本轮实测 · 第六批」。

15. **控制连接 `state_snapshot.state` 的内容**（02 § 1.5 写「内容由 R2 定义并回填本文」；本批 02 只由 R1 改，所以由 R2 定义、R1 回填）：
    - **现用形状**（CBOR map，文本 key；`ws-daemon` 用 minicbor 手写编码，见 `src/service.rs` `encode_snapshot`）：`{ displays: [DisplayInfo …], health: { status: healthy|degraded, message? }, lease: "none"|"active"|"expired", master_state?: awake|idle|sleeping|lid_closed, capture_target?: { target: physical|virtual, display_id } }`。
    - **语义**：只读服务端缓存，不做 DDC / Sunshine I/O（快照在事件流开始前生成）；`displays` 与 `display.list` 同线格式；`lease` 与 `master_state` 指本连接对端 host；`capture_target` 只在 mac、且本进程确认过采集目标后出现。
    - **02 § 1.5 建议文字**：把「`state` 是不透明 CBOR，内容由 R2 定义并回填本文」改为上述形状加一句语义说明。是否在 `ws-proto` 里给它定类型，由 R1 定。
16. **ws-local `trust.*` 的 params / result**（02 § 4.1 只说本地方法的 params / result 不透明）：
    - **现用形状**：`trust.list` `{}` → `{ clients: [{ spki_sha256, label, added_at }] }`（`added_at` 为 RFC 3339 文本）；`trust.add_client` `{ spki_sha256, label }` → `{ created: bool }`；`trust.remove` `{ spki_sha256 }` → `{ removed: bool }`；`trust.pair_open` 本轮返回 `not_supported`；目录内其他方法返回 `not_supported`，目录外返回 `unknown_method`。
    - **02 § 4.1 建议**：在「方法 · 信任」后补这三行。R1 加上 `TrustAddClient`（第 12 条）后，`ws-daemon` 换回 `LocalRequest` / `LocalResponse`。
17. **`event.health_changed` 与 `event.owner_changed` 何时发**（02 § 1.3 / § 1.5 只给了载荷）：
    - `health_changed` 表示 daemon 的整体健康：任一已认证 host 的 `presence_lease` 过期，即 `degraded`（`message = "presence lease expired"`）；全部恢复即 `healthy`（`"presence lease renewed"`）。只在整体状态翻转时发。
    - `owner_changed`：服务端推导不了 owner（Mac 读回为 `unreliable`）。只在某 `edid_hash` 出现、消失、HPD 变化，或本机实际写了 `0x60` 时发 `{ edid_hash }`，省略 `owner` 表示「请主控端重新推导」。
    - **02 § 1.3 事件行建议**补上这两条。
18. **`policy.exec_action` 的门禁与错误码**：
    - **实现**：`display_sleep` 需要 `power.allow_remote_display_sleep = true`，否则返回 `not_supported`、不碰电源；`display_wake` 始终允许。理由：唤醒没有安全成本，解锁 / 到位时主控端必须能唤醒（01 § 三「非锁屏策略」）；02 § 3.2 示例也只在 `display_sleep` 上注明这个开关。本卡「交付物 A」写的是「`display_wake` / `display_sleep` 受 `power.allow_remote_display_sleep` 约束」，**这一条待总监督确认**。
    - **错误码**：目录里没有「被配置禁用」，暂用 `not_supported`。是否新增（如 `action_disabled`）由 R1 定。
    - **02 § 1.3 `policy.exec_action` 行建议补**：「`display_sleep` 仅当服务端 `allow_remote_display_sleep = true` 时执行，否则 `not_supported`；`display_wake` 不受该开关约束」。
19. **服务端身份私钥的文件名**：02 § 3.4 与 01 § 五第 6 条只给了目录。`ws-daemon` 用 `identity.pem`（PKCS#8 PEM，`0600`，经 `Identity::load_or_create`）。**02 § 3.4 建议**在「信任库」段前补一句：「本机身份私钥 `identity.pem`，与 `daemon.toml` 同目录，`0600`」。
20. **`ws-core` 的 `ServerHandle` 所有权**：`ServerHandle` 不能 `Clone`，`shutdown(self)` 要拿走所有权，而处理器运行期又要调 `publish` / `peer_addrs` / `disconnect_peer`。`ws-daemon` 只好包一层 `Arc`，退出时 `Arc::try_unwrap`：在途处理器持有临时 clone 时重试 20 × 50 ms，仍失败才退回逐个 `close_listener`。**期望**：`shutdown(&self)`，或让 `ServerHandle: Clone`。
21. ~~**`ws-core` 客户端在同一连接上重复 `request_id`**~~（R1 已修：`CallError::DuplicateRequestId`，R1 审查第 2 轮 #5）：`ControlClient::send_request` 的在途表以 `request_id` 为键，同一连接上并发发相同 id 时后者覆盖前者，前一个调用永远等不到响应。channel 只在新 Active 上重发，产品路径不受影响。**期望**：id 已在途时 `send_request` 直接报错。`wsc_dev dup` 因此只做顺序重发；并发去重由 `tests/dispatch.rs` 用同一会话的第二条连接覆盖。
22. **多网卡时 `sunshine.pair_begin` 的地址匹配会落空**（02 § 1.3 / E5 的设计问题，不只是类型）：
    - **现象**：moonlight-qt 6.2.0 第一次 `pair 10.0.0.2` 之后，记住了 Sunshine 自报的 `192.168.100.169`，之后的配对都走 LAN，Sunshine 待配对会话的 `address` 是 Arch 的 `192.168.100.130`。测试客户端的控制连接只走 `10.0.0.3`，所以 `pair_begin` 一直返回 `pair_no_pending_session`。同一 host 再开一条走 LAN 的控制连接后，`peer_addrs` 含两个地址，才匹配上。
    - **影响**：产品里 Windows agent 有 Active + Standby 两条连接时能覆盖两个网段，只有一条时同样会失败。
    - **建议**（交 R1 / R3 定）：02 § 1.3 补一句「匹配的是该 host 全部已认证控制连接（Active 与 Standby）的对端地址；主控端发起配对前，须保证 moonlight 实际使用的目标地址所在网段上有一条已认证连接，或让 moonlight 固定使用 Active 端点地址」。

第一批回报的需求中下列已满足，划掉：
- ~~错误码 `pair_no_pending_session` / `pair_ambiguous` / `pin_rejected` / `timeout` / `unknown_hook`~~：`ErrorCode` 已有。
- ~~DDC 错误码~~：映射到现有的 `invalid_params`（找不到 / 一个 `edid_hash` 对应多台）、`not_supported`（不支持 DDC / 不支持该 VCP / DDC 不可用）、`internal`（应答无效 / I/O），不需要新码。
- ~~`display.read_vcp` 的 `{ value, max }`、`display.ensure_capture_target` 的 `{ target, display_id }`、`policy.exec_action` 的 `hook_name?`~~：已有。
- ~~`sunshine.pair_begin` 的 `{ pin, client_name, timeout_s ≤ 30 }`、PIN 的 `Debug` 打码~~：已有。
- ~~`edid_hash` 用文本类型~~：`EdidHash`（`e8cd7ac`）。
- ~~`daemon.toml`：拒绝未指定地址、端口非 0、`listen` 非空无重复、enforce 三项、`admin_url` 回环 HTTPS、未知字段~~：已有。`ws-daemon` 在此之上另加本地规则：只接受 `https://127.0.0.1:47990`；Team ID 与发布通道必须等于 pins；Linux 拒绝 `[display] virtual` 与 `clipboard.enabled = true`。
- ~~`host.network_interfaces` 的形状 `{ name, kind, addresses, bridge_members, listening? }`~~：可用，只差命名（第 14 条）。
- ~~隐私状态里的 `clipboard_access_policy`、`i2c_permission`、`gdm_autologin_enabled`、`sunshine_setcap`~~：布尔或文本即可表达，只差 02 的语义文字（第 3、4 条）。
- ~~RPC handler 拿对端 `host_id` 与对端 socket 地址；Mac 主线程跑 AppKit~~：属 `ws-core` 服务端接口要求，总监督已转 R1，不在 `ws-proto`。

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

### 2026-12-01 · 第二批：合入 R1 `ws-proto`、缺口清单、`daemon.toml`、与传输无关的 RPC 业务逻辑（不依赖 `ws-core`）

提交：
- `d11ce00`：合入 R1 `e8cd7ac`；
- `a7203cc`：`docs(02)` `edid_hash` 定义；
- `3d290a6`：`docs(02)` `daemon.toml` 路径；
- `c4cc0ef`：`daemon.toml` 加载与校验；
- `5e50e32`：RPC 处理器。

**合入 R1 `ws-proto`（`git merge e8cd7ac`）**
- `Cargo.lock` 内容冲突：取本分支版本后，`cargo check --workspace --locked` 报锁文件需要更新（缺 `minicbor`，`toml` 要从 1.2.1 升到 workspace 钉的 `=1.2.2`）。改跑不加 `--locked` 的 `cargo check --workspace` 做最小重解析，结果只多了 `minicbor 2.3.1`、`toml 1.2.1 → 1.2.2`，其余锁定版本不变，没有跑 `cargo update`。之后 `cargo check --workspace --locked --all-targets` 通过。
- `rounds/BACKLOG.md` 没有文本冲突，但有语义冲突：两边各加一条（R1 的 P4 LICENSE、R2 的 P2 `custom_hook`），并且都把合计从 8 改成 9，自动合并后留下 9。按各档条数 1+1+1+3+4 改为 10，在合入提交里一并修正。
- 02 自动合并（R1 改 § 1、§ 3 开头、§ 4.1；R2 改 § 3.4、§ 4.1 的 trust 方法），没有冲突标记。R1-B 的契约改动已登记在「前置」。合并后发现 § 3.4「信任库」段与 § 3 开头在「未知 key 是否拒绝」上矛盾，记入「需要 R1 改动」第 13 条。

**契约（规则 4）**
- 02 § 3.2 新增「`edid_hash` 定义」（`a7203cc`），即第一批暂定的算法。总监督已采纳；「跨主机一致」写明是假设，待 R3 在 Windows / USB‑C 侧核对。
- 02 § 3.4 标题补上 `daemon.toml` 路径（`3d290a6`），与同节信任库段的「与 `daemon.toml` 同目录」一致，并写明文件缺失或校验失败时拒绝启动。

**`daemon.toml`（交付物 A 第 1 条，`src/config.rs`）**
- 先用 `DaemonConfig::from_toml_str` 解析与校验，再跑 `ws-daemon` 自己的规则：
  - `listen` 再查一遍未指定地址（含 `::ffff:0.0.0.0`）；
  - `admin_url` 只接受 `https://127.0.0.1:47990`；
  - `expected_team_id` 与 `release_channel` 必须等于 pins；
  - mac 虚拟屏宽、高、刷新率非 0，宽高为偶数；
  - Linux 拒绝 `[display] virtual` 与 `clipboard.enabled = true`。
- 单测 10 个：
  - 拒绝 `0.0.0.0` / `::`（缺端口，解析失败）和 `0.0.0.0:7443` / `[::]:7443` / `[::ffff:0.0.0.0]:7443`；
  - 直接构造结构体，验证自有防线；
  - 接受 `10.0.0.2:7443` + `192.168.100.169:7443` 与 `[fd00::2]:7443`；
  - 未知节、未知键、未知枚举都被拒；
  - 02 § 3.4 示例逐字（与文档逐字节比对一致）在 mac 通过、在 Linux 被拒；
  - 文件缺失；临时文件加载。
- Mac 真机 `wsd_dev config check`：02 示例 → `ok: true`；`listen = ["0.0.0.0:7443"]` → `ok: false`，报 `invalid config at network.listen[0]: unspecified address is not allowed`。

**RPC 业务逻辑（`src/rpc/`，不接 `ws-core`）**
- `display.set_vcp` 依次做五步，后一步的前提是前一步通过：
  1. `edid_hash` 格式；
  2. CAS：`expected_owner` 必须等于本机 `host_id`；
  3. 冷却：按显示器计，默认 4 s；
  4. 读回：已是目标值时直接成功，不写、也不启动冷却；
  5. 写入。

  读回不可靠（不支持该 VCP / 应答无效 / I/O 错误）时照常写入，不阻塞切换。整个调用持一把锁，串行完成。`request_id` 去重属 `ws-core` 框架，这里不重复实现。
- 单测（假 DDC + 假时钟）：CAS 不匹配时 0 读 0 写；第一次切换后 3.9 s 再切被拒（`cooldown_active`，不多写），4 s 放行；同值时 0 写且不启动冷却（紧接着写不同值仍成功）；读回无效仍写；不支持 DDC 时报 `not_supported` 且 0 写；`edid_hash` 非法时不碰总线；`list` 过滤别的虚拟屏并映射可选字段。
- 内部类型的形状与「需要 R1 改动」的期望形状一致；`host.network_interfaces` 与 `display.read_vcp` 直接用 `ws-proto` 类型。
- `ws-daemon` 单测：Mac 67 → 95，Arch 64 → 89（Linux 不跑 mac 专属测试，反之亦然），全过。

**真机输出**（打码：Wi‑Fi 共享网段地址写成 `10.10.x.x`；全文 Mac `/tmp/ws-r2-evidence/R2B2-mac-rpc.txt`、Arch `~/ws-r2-evidence/R2B2-arch-rpc.txt`）
- Mac `wsd_dev rpc net 10.0.0.2:7443 192.168.100.169:7443`：

  ```text
  bridge0      bridge        10.0.0.2/24 192.168.100.169/24 fe80::…/64   members [en0 en2 en3 en4 en7]  listening true
  en0          wired         —                                                                       listening false
  en1          wifi          10.10.x.x/21 fe80::…/64                                                 listening false
  en2/en3/en4  thunderbolt   —                                                                       listening false
  en7          usb_ethernet  —                                                                       listening false
  ```

- Mac `wsd_dev rpc display-list`：

  ```text
  edid_hash xmi27a1-9a5e19b758511d6b  uuid C3744EFA-E4AB-4CEA-A860-2B75E3B13CC1  connector HDMI  hpd true  ddc_capable true  is_virtual false
  ```

- Mac 其余：
  - `rpc read-vcp … 0x10` → `value 76 max 100`（只读）；
  - `rpc host-info` → `macos` / `macOS 27.2.1 (26B131)` / `aarch64` / Sunshine `2026.1128.53041` running、SCK；
  - `rpc privacy` → 屏幕录制 Granted、辅助功能 Granted、系统录音 OnUse、`clipboard_access_policy = always_allow`。
- Arch `wsd_dev rpc net 10.0.0.3:7443 192.168.100.130:7443`：

  ```text
  enp0s20f0u1  usb_ethernet  10.0.0.3/24 192.168.100.130/24 fe80::…/64   listening true
  wlp3s0       wifi          10.10.x.x/21 …                              listening false
  docker0 / br-×4  bridge    172.17–21.0.1/16，成员为 11 个 veth（kind virtual，各自也有条目）   listening false
  ```

- Arch `wsd_dev rpc display-list` → `displays: []`，不报错（没有外接显示器）。
- Arch 其余：
  - `rpc host-info` → `linux` / `Arch Linux (kernel 7.3.6-arch1-2)` / `x86_64` / Sunshine running、KMS、vaapi；
  - `rpc privacy` → `i2c_permission` true、`gsd_power_suspend_user` true（battery = suspend）、`gsd_power_suspend_gdm` false、`gdm_autologin_enabled` true、`sunshine_setcap` true，与第一批 C-03 的实际值一致。
- 本批没有任何 DDC 写入、熄屏、Sunshine 配置或凭据改动。

**验收 1（门禁）**
- Mac、Arch 各加锁跑一次 `scripts/validate.sh`，7 步全过（Mac `/tmp/ws-r2-evidence/R2B2-mac-validate.txt`、Arch `~/ws-r2-evidence/R2B2-arch-validate.txt`），两台都不用等锁。
- 跑完门禁后我又做了三处只涉及文本的微改（示例用法字符串的换行写法、一条注释、删掉测试里的残留语句），随后补跑：Mac `cargo fmt --check`、`cargo clippy -p ws-daemon --all-targets --locked -D warnings`、`cargo test -p ws-daemon --locked`（95）；Arch 同步后 clippy 与 test（89）；`cargo check -p ws-daemon --target x86_64-pc-windows-msvc`，全部通过。
- 规则 2 自查：`/api/apps/close` 仍只在 `sunshine/session.rs`，没有新增锁屏代码。

**踩的坑**
- 只写 `path` 的依赖会被 `deny.toml` 的 `wildcards = "deny"` 当成通配版本，`ws-proto` 依赖必须同时写 `version = "0.1.0"`。
- macOS 上 `sockaddr_in.sin_addr.s_addr` 是网络字节序，算 IPv4 前缀长度前要先 `u32::from_be`。第一次真机输出是 `10.0.0.2/0`，修正后两台的 /24、/16 都对了。单测覆盖不到，靠真机才发现。

**偏离**
- `host.network_interfaces` 纳入接口的规则：非 loopback、且至少有一个非链路本地地址的接口，再加上这些网桥的全部成员。因此 Arch 上 docker 网桥和它们的 veth 成员都会列出（kind 分别为 `bridge` / `virtual`），由主控端按 kind 筛选。02 只说「只作为提示」，没有规定过滤规则。
- `set_vcp` 的冷却按显示器计、对所有 VCP 码生效，不只限 `0x60`：服务端不知道哪个码是输入切换（`vcp_code` 在 `displays.toml`）。

本批没有新增现场项。

### 2026-12-01 · 第三批：合入 R1 `ws-core`，接网络层、RPC 分发、事件、`identity` / `trust` 子命令与本地 UDS

提交：
- `2327048`：合入 R1 `01b4559`；
- `a2902eb`：`ws-daemon` 跟进 R1 的 `addresses` → `addrs` 改名；
- `7ab2947`：任务卡登记 R1-C 的 02 改动与「实现取舍」；
- `8652201`：`ws-daemon run`、RPC 分发、事件，以及 `identity` / `trust` 子命令与本地 UDS。

本批没改 02、`crates/ws-proto/`、`crates/ws-core/`。

**合入 R1 `ws-core`（`git merge 01b4559`）**
- 只有 `Cargo.lock` 冲突。取本分支版本后，`cargo check --workspace --locked` 报锁文件需要更新；改跑不加 `--locked` 的 `cargo check --workspace` 做最小重解析，只新增 quinn 0.11.12 等 18 个包。与 R1 锁文件的唯一版本差异是 `bytes`：保持本分支的 1.12.1（R1 侧为 1.12.2）。没有跑 `cargo update`。
- 合入后 `ws-daemon` 编译失败一处：R1 把 `NetworkInterfaceInfo.addresses` 改成了 `addrs`（缺口清单第 14 条的一部分）。改名在 `a2902eb` 单独提交，合入提交保持 git 的原样结果。
- 02 自动合并，没有冲突（R1-C 改 § 1.1、§ 1.3–§ 1.5、§ 2.2–§ 2.3）。R1-C 的改动已登记在「前置」。

**实现（`8652201`，`crates/ws-daemon/`）**
- **`ws-daemon run`**（`src/run.rs`）按以下顺序启动：
  1. 状态目录 `0700`；
  2. `daemon.toml`：失败则 exit 2，此前不绑定任何东西；
  3. `trust.toml.lock` 排他锁，拿不到就报「already running」、exit 1；
  4. `Identity::load_or_create(identity.pem)`；
  5. `trust.toml`：拒绝未知字段，校验失败就拒绝启动；
  6. Sunshine 托管：verify → enforce → 凭据，失败只告警；mac 上若 `output_name` 是上一进程留下的，清回物理屏；
  7. 绑定 UDS：失败就拒绝启动，因为 daemon 持锁期间 CLI 只能走 UDS；
  8. `ws_core::server::serve`，只监听 `daemon.toml` 里的显式地址；
  9. SIGINT / SIGTERM 时优雅关闭，并删除 socket 文件。

  tokio 用 2 个 worker 线程。mac 上 `run` 跑在 `mainloop::run_app` 里：AppKit 主循环占主线程，tokio 在工作线程。日志写 stderr，级别由 `WS_DAEMON_LOG` 控制。
- **`ServiceHandler`**（`src/service.rs`）把请求分发给第二批的处理函数，另加：
  - `policy.report_master_state`：按 host 记最近状态；`unknown` 返回 `invalid_params`。
  - 租约：按 host 记录。整体健康翻转时才 `publish` `health_changed`。
  - `policy.exec_action`：`display_sleep` 受 `allow_remote_display_sleep` 约束，`display_wake` 始终允许（缺口清单第 18 条，待确认），`custom_hook` 一律返回 `unknown_hook`。
  - `sunshine.pair_begin`：用 `peer_addrs(host_id)` ∪ `remote_addr` 的地址集合匹配。`pair_cancel` 只取消本会话在途的配对，没有或属于别人时按无操作成功。`end_session` 直接调用。
  - `display.ensure_capture_target`：mac 经 `on_main` 派到主线程，Linux 返回 `not_supported`。
  - 每次调用记一行 `rpc` 日志（方法、对端前 8 位、连接号、结果码、耗时），不记参数。
- **事件**全部走 `publish`：
  - `display_changed`：显示器缓存变化时发。mac 由 CG 重配置回调驱动，去抖 500 ms，没有轮询；Linux 本轮没有热插拔源，只在 `display.list` 时刷新。
  - `owner_changed`：语义见缺口清单第 17 条。
  - `health_changed`：见第 17 条。
  - `state_snapshot` 只读缓存，形状见第 15 条。
- **线协议映射**（`src/rpc/wire.rs`）：内部类型到 `ws-proto` 类型的有损规则，每条标注了缺口编号。
  - 第 3 条：权限 `on_use` 映射为省略。
  - 第 4 条：`gsd_power_suspend` 取用户侧与 gdm 侧的「或」。
  - 第 5 条：没有 `edid_hash` 的条目（本项目的虚拟屏）不上线；`uuid` / `connector` 缺失时为空串。
  - 第 8 条：Sunshine 状态缺字段时，`host.info` 省略 `sunshine`，`sunshine.status` 报 `internal`。
- **`identity` / `trust` 子命令与本地 UDS**（`src/cli.rs`、`src/trust.rs`、`src/local.rs`）：
  - `identity show`：输出 `spki_sha256 <hex>` 和路径。
  - `trust add-client --label` 从 stdin 读 SPKI；另有 `trust list` / `trust remove`。
  - 拿到锁时直接写文件（同目录临时文件 + fsync + rename，先改副本、校验、落盘，最后才替换内存值）；锁被 daemon 持有时走 UDS。`trust remove` 写完文件后，从 TLS 信任库移除并立即 `disconnect_peer`。
  - UDS `0600`，校验对端 uid，首帧必须是 `LocalHello`，并发上限 8，只承载 `trust.*`。信封线形与 `LocalRequest` / `LocalResponse` 相同（缺口清单第 12、16 条）。
  - 远端 QUIC 上的 `trust.*` 由 `ws-core` 框架返回 `unknown_method`。
- **开发工具**：
  - `examples/wsc_dev.rs`：控制连接测试客户端，按步骤顺序执行，后台打印 Stream 1，支持 `--resume`、租约步骤、同 id 重发和 `raw:<method>`。
  - `wsd_dev sunshine clients` / `unpair <前缀>`。
- **测试**：
  - `tests/dispatch.rs` 有 12 个回环集成测试：真 `serve`、真 `connect_control`，假 DDC 与假电源，覆盖 CAS、冷却、同值写、同 `request_id`（顺序 + 同会话并发）、未信任、`trust remove` 断连、远端 `trust.*`、`exec_action`、租约事件、重连重放（补发严格为 `last_seq+1 ..= 当前`）、`display_changed`、快照形状。
  - 单测：`ws-daemon` lib Mac 95 → 117，Arch 89 → 111，加集成 12，全过。

**测试环境**：两台真实状态目录各写一份 `daemon.toml`：
- Mac `listen = ["10.0.0.2:7443", "192.168.100.169:7443"]`、`[display] virtual = { width = 2880, height = 1800, hz = 60 }`；
- Arch `listen = ["10.0.0.3:7443", "192.168.100.130:7443"]`；
- 两台都是 `allow_remote_display_sleep = false`，都用 release 版 `ws-daemon`。

测试客户端密钥放在仓库外的 `~/.cache/ws-dev/r2b3/`。端口锁按「先 Mac 后 Arch」分三段拿，每段都在 35 min 内。证据：Mac `/tmp/ws-r2b3/acc-*`，Arch `~/ws-r2b3/acc-*`。

**验收结果**（`host_id` / SPKI / `session_id` 只留前 8 位）
- **1 门禁：通过。**
  - Mac 加锁全量 `scripts/validate.sh` 7 步全过；Arch 同步后同样 7 步全过。
  - `cargo check -p ws-daemon --target x86_64-pc-windows-msvc` 两台都通过（ws-core 只在 unix 依赖里，Windows 图里没有 ring）。
- **2 只监听显式地址：通过。**
  - `listen = ["0.0.0.0:7443"]` 与 `["[::]:7443"]` 两台都 exit 2，报 `invalid config at network.listen[0]: unspecified address is not allowed`，没有绑定。
  - 正常启动后，Mac `lsof -nP -iUDP:7443` 只有 `10.0.0.2:7443`、`192.168.100.169:7443`；Arch `ss -ulpn` 只有 `10.0.0.3:7443`、`192.168.100.130:7443`。
- **3 身份与信任：通过（两个方向）。**
  - `identity show`：Mac `2e0961ab…`、Arch `3a88d73f…`。`identity.pem` 600、状态目录 700、`ws.sock` 600。
  - daemon 运行时 `trust list` / `add-client` / `remove` 都经 UDS，`add-client` 打印 `created true`。
  - 临时密钥：加入前连接被拒（`PinnedKeyMismatch`）；加入后能连；带着 `events:30` 时 `trust remove`，daemon 日志里 `trust remove spki=4442597a` 之后 0.04 ms 就是 `peer disconnected`，客户端随即报连接关闭。之后重连被拒。
  - `raw:trust.add_client` / `raw:trust.remove` / `raw:trust.list` 经 QUIC 都返回 `unknown_method`。
- **4 跨机 RPC：通过。**
  - Arch → Mac（`10.0.0.2` 与 `192.168.100.169` 各一次）与 Mac → Arch（`10.0.0.3` 与 `192.168.100.130` 各一次），`host.info`、`host.network_interfaces`、`host.privacy_status`、`display.list`、`sunshine.status` 都正确。
  - Mac 的 `bridge0` 带 `10.0.0.2/24`、`192.168.100.169/24`，成员 `[en0, en2, en3, en4, en7]`，`listening: true`。
  - Arch 的 `enp0s20f0u1` 带两个 /24；docker 网桥与 veth 照样列出（见「实现取舍」）。
  - Mac `display.list` 为 `xmi27a1-9a5e19b758511d6b` / HDMI / hpd / ddc；Arch 为 `[]`（没有外接显示器）。
  - Mac `sunshine.status`：`2026.1128.53041`、running、0 会话、`h264_vt` / `hevc_vt`、SCK。Arch：同版本、`h264_vaapi` / `hevc_vaapi`、KMS。
  - 未信任密钥两个方向都 `PinnedKeyMismatch`。
- **5 Mac DDC（经 RPC，客户端在 Arch）：通过；冷却部分见下。**
  - `read_vcp 0x60` = 17（HDMI，max 22），`0x10` = 76。
  - 同值写 `0x10:76`、`0x60:17` 都返回 ok，daemon 日志为 `set_vcp already at target: no bus write, no cooldown`。
  - `expected_owner` 填 Arch 客户端的 hex 时返回 `cas_mismatch`。
  - 同一 `request_id` 连发 3 次，响应相同。该连接断开时的统计从 `requests 14 / dedup 0 / exec 11` 变为 `17 / 2 / 12`，即收到 3 次、去重命中 2 次、只执行 1 次。
  - **`cooldown_active` 在真机上测不出来**：只许同值写，而同值写不写总线、也不启动冷却。冷却由 `tests/dispatch.rs::write_then_cooldown`（真传输 + 假 DDC）覆盖。
- **6 采集目标（经 RPC，同一连接 `virtual` ×2 → `physical` ×2）：通过。**
  - 共跑了两轮。第一轮只按规定顺序连调，四次耗时 1642 / 30 / 1554 / 21 ms，虚拟屏编号 45。第二轮在每步之间停下来检查状态，虚拟屏编号 47。虚拟屏每次重建都会拿到新的 `CGDirectDisplayID`。
  - 第一次 `virtual`：返回 `{ virtual, "47" }`；`output_name = 47`；Sunshine 重启（pid 55794 → 57041）；Sunshine 日志为 `Configuring selected display (47) to stream`。
  - 第二次 `virtual`：同一编号，Sunshine 没有重启。
  - 第一次 `physical`：虚拟屏移除、`output_name` 清空，返回 `{ physical, "3" }`。第二次是无操作。
  - 主显示器编号前后都是 `3`。`CaptureController` 在虚拟屏变成主显示器时会报错并移除它，本次没有触发。
  - `display_changed` 发了两条，第一次 `virtual` 后（seq 1）和第一次 `physical` 后（seq 2）各一条，重复调用没有再发。两条的线上内容相同，都只有物理屏：虚拟屏没有 `edid_hash`，按第 5 条不上线。
  - 测后只剩 Mi Monitor；`sunshine.conf` 的 sha256 与测前一致（`09ce4e90…`）。
- **7 Sunshine 托管：通过。**
  - `sunshine.status` 两台见第 4 项。
  - 两台 `manage = true` 启动时 enforce 与凭据都没有写入：Arch 的 `sunshine.conf` / `sunshine_state.json` sha256 测前测后不变。
  - Sunshine 管理密码（读进 shell 变量，不回显）与本批所有测试 PIN，在两台全部 daemon 日志和 `wsc_dev` 输出里 `grep -c` 都为 0。
- **8 配对（Arch moonlight-qt 6.2.0 → Mac Sunshine，`pair_begin` 经 `10.0.0.2`）：通过，另有两个发现。**
  - 超时：`pair_begin` `timeout_s = 5`、不起 moonlight，5.09 s 后返回 `pair_no_pending_session`。
  - 有会话之前取消：1.0 s 时 `pair_cancel`，begin 返回 `internal` 「pairing cancelled」（缺口清单第 10 条）。
  - PIN 错误：10.01 s 后返回 `pin_rejected`（等的是 Sunshine 的 `ping_timeout`），moonlight 失败。
  - POST 期间取消：`pair_cancel` 在提交 PIN 后 3 s 送达（日志里它的 `rpc … outcome=ok` 就在这一刻），begin 却在 10.01 s 才返回「pairing cancelled」，且 `cleanup DELETE returned false`。推断：daemon 在 3 s 时就停止等待并发出 DELETE（结果是 Cancelled 而不是 `pin_rejected`，可以说明这一点），但 Sunshine 管理 API 把 DELETE 排在挂起的 POST 之后处理；POST 等满 `ping_timeout` 时，会话已被错误 PIN 消耗，所以 DELETE 返回 false。结果无害：之后没有待配对会话。
  - 正常：两边同一 PIN，`pair_begin` 在 19 ms 内成功，Sunshine 客户端数 1 → 2（新增 `ws-r2b3`）。
  - 每种情况结束后 `GET /api/pin` 都没有待配对会话。
  - 「两个待配对会话时拒绝」只用单测（`sunshine/pairing.rs`）覆盖。
  - **发现 1（多网卡下的地址匹配）**：见缺口清单第 22 条。
  - **发现 2**：moonlight 在配对过程中被杀，Sunshine 的待配对会话不会消失，要等它 5 分钟过期，或由下一次 `pair_begin` 失败时清理。
- **9 电源与租约：本批范围内通过（真机熄屏不在本批）。**
  - 两台 `exec:display_sleep` 都返回 `not_supported`（`allow_remote_display_sleep = false`），没有调用电源后端。
  - `exec:display_wake` 返回 ok：显示器本来就亮着，只验证调用路径，Arch 走 Mutter。
  - `exec:custom_hook:x` 返回 `unknown_hook`。
  - 两个方向：`lease:15000` 之后约 15 s 收到 `health_changed { degraded, "presence lease expired" }`；新连接的快照是 `health=degraded lease=expired`，续租后收到 `health_changed { healthy, "presence lease renewed" }`。
- **10 重连重放：通过（两个方向）。**
  - 客户端 A 收到 seq 1、2 后断开。同 host 的另一会话 B 续租、再让租约过期，往 A 的会话里写入 2 条事件。A 带 `last_event_seq = 2` 重连，得到 `resume=Replayed`，按序收到 seq 3、4。
  - 之后 A 再断开，B 又产生 2 条事件，等 125 s（重放环保留 120 s）后 A 重连，得到 `resume=SnapshotRequired`，并收到 `state_snapshot seq=6`（`health=degraded lease=expired`）。
- **14 资源预算：Arch 通过；Mac 按字面不通过，待裁定口径。**
  - 测法：两台 release daemon 同时运行，Arch 客户端连 Mac、Mac 客户端连 Arch，都只空闲、不发租约，实测窗口 625 s。所测 pid 已确认是 `ws-daemon` 本身，不是 `timeout` 包装进程。
  - Arch：`ps rss` / VmRSS 从 8396 KB 涨到 10440 KB（VmHWM 同为 10440），3 个线程。`perf stat` 30 s 内 task-clock 3.35 ms、上下文切换 0；`/proc` 的自愿 / 非自愿切换 60 s 内都是 +0。
  - Mac：
    - `ps rss` 前后都是 62816 KB，超过 30720 KB；physical footprint 前后都是 8433 KB（峰值 8433）；6 个线程。
    - `sample` 10 s：全部线程停在 kevent / mach_msg / psynch / workq 等待上。`top` 的 csw 约 0.57 次/s，与 QUIC 1 s keep-alive 同量级。
    - 差额来自共享库：`vmmap --summary` 里常驻主要是 dyld shared cache 的系统框架页（`__TEXT` 502.3M、`__OBJC_RO` 62.6M、`__LINKEDIT` 56.6M 等，「ReadOnly portion of Libraries」常驻 559.0M），本进程写过的内存（Writable regions resident）只有 6097K。`ps rss` 把进程碰过的共享框架页都算进去，AppKit 主循环（`NSApplication`）加载了大量框架。
  - **需要总监督 / 所有者裁定**：规则 12 与验收 14 的「RSS」在 macOS 上取 `ps -o rss`，还是取 physical footprint（Activity Monitor「内存」列用的口径）。若坚持 `ps rss`，Mac 侧要重新设计主线程方案，比如不用 `NSApplication`、改用 CFRunLoop，并要先验证 CG 重配置回调与 `CGVirtualDisplay` 在 CFRunLoop 下能否工作，那就是新的实验。
- **11、12** 沿用第一批结论。本批 `/api/apps/close` 仍只出现在 `sunshine/session.rs`，没有锁屏代码。
- **13**（服务安装）与 **9** 的真机熄屏 / 唤醒不在本批。

**Sunshine 改动与回滚**
- **Mac**：
  - 验收 6 重启 Sunshine 若干次，`output_name` 最终清空，`sunshine.conf` 与测前逐字节一致。
  - 验收 8 新增客户端 `ws-r2b3`，已用 `cargo run -p ws-daemon --example wsd_dev -- sunshine unpair C36DC3C7`（`POST /api/clients/unpair`）删除，返回 `status: true`，客户端数回到 1（剩原有的 `ROG`）。
  - 以后要手动删除测试配对：`wsd_dev sunshine clients` 查前缀，再 `wsd_dev sunshine unpair <前缀>`；或在 Sunshine Web UI 的客户端列表里删。
- **Arch Sunshine**：没有任何改动（sha256 不变）。
- **Arch moonlight**：配对前备份了 `~/.config/Moonlight Game Streaming Project/Moonlight.conf`，测后已还原。moonlight-qt 只把日志写到 stdout，没有持久日志文件。抓下来的 moonlight 输出里含配对交换的 `salt` / challenge（足以离线穷举 4 位 PIN），已改写为脱敏摘要；对两台证据目录 `grep -rlE 'salt=|clientchallenge=|serverchallengeresp=|clientpairingsecret='` 无输出。

**留在机器上的文件与清理命令**
- 两台状态目录（mac `~/Library/Application Support/WorkstationHub/`，Arch `~/.config/workstation-hub/`）新增：
  - `daemon.toml`、`identity.pem`（0600）：保留给验收 13；
  - `trust.toml`：测试条目已全部 `trust remove`，现为空；
  - `trust.toml.lock`。
- 清理命令：
  - mac：`rm ~/Library/Application\ Support/WorkstationHub/{daemon.toml,identity.pem,trust.toml,trust.toml.lock}`；
  - Arch：`rm ~/.config/workstation-hub/{daemon.toml,identity.pem,trust.toml,trust.toml.lock}`。
  - 两台原有的 `sunshine-admin.cred` 不要删。
- 测试客户端密钥：两台 `rm -rf ~/.cache/ws-dev/r2b3`。证据目录：Mac `rm -rf /tmp/ws-r2b3`，Arch `rm -rf ~/ws-r2b3`。
- 两台没有残留的 `ws-daemon` / `wsc_dev` / `wsd_dev` 进程，端口锁与测试锁都已释放。

**踩的坑**
- 用 `timeout` 起后台 daemon 时，`$!` 拿到的是 `timeout` 的 pid。第一次测 RSS 量到的是包装进程（Arch 1824 KB、1 个线程），要用 `pgrep -P <timeout pid>` 取真正的 daemon pid。
- macOS 的 `ps -o rss` 会算上 dyld shared cache 里被碰过的系统框架页，带 AppKit 的进程因此虚高几倍；进程自己的物理开销要看 `vmmap` / `footprint` 的 physical footprint。
- `ws-core` 的 `ControlClient` 在同一连接上并发发相同 `request_id` 会挂住前一个调用（缺口清单第 21 条）。
- Sunshine 管理 API 处理 `POST /api/pin` 时，后续请求（包括 DELETE）要排队，等满 `ping_timeout`。
- moonlight-qt 会改用 Sunshine 自报的地址，`moonlight pair <ip>` 里的 IP 只在第一次生效（缺口清单第 22 条）。

**偏离与待确认**
- `display_wake` 不受 `allow_remote_display_sleep` 约束（任务卡「交付物 A」写的是两者都受约束），理由见缺口清单第 18 条，待总监督确认。
- `pair_cancel` 按「本会话」判定在途配对归属，而不是按单条连接：降档后的新 Active 属于同一会话，也能取消。
- `clap` 没有加（见依赖表）。
- 验收 5 的冷却只能由集成测试覆盖；验收 14 的 Mac 口径待裁定。

本批没有新增现场项。

### 2026-12-01 · 第四批：验收 14 Mac RSS 第 1 次针对性整改（归因；机制内没有可做的修复）

总监督对第三批的判定：验收 14 Mac 按卡上口径（`ps -o rss`）判为**未通过**，本批做第 1 次针对性整改；反证是 R0 E2 spike「同样跑 AppKit `NSApplication` 运行循环，空闲 RSS 13 MB」（`rounds/round-00/E2-virtual-display.md` 第 63 行）。`display_wake` 的取舍已记入「实现取舍」；缺口清单第 15–22 条改由 R2 在 R1 合并 `main` 后实现（见该段）。

**本批没有改产品代码**：归因结果是剩余部分都在 `NSApplication` 及其运行循环内部，机制内找不到能动的杠杆（见下），不做无效改动。因此验收 6 不需要复测（代码与第三批验收 6 通过时相同）；对照实验里插桩版 HEAD 的运行循环在创建 / 移除虚拟屏时三次都收到 4 次非 begin 重配置回调。两台 `validate.sh` 全量没有重跑（只改了任务卡，跑了 `--quick`）。

**测法**
- release `ws-daemon`（HEAD `79b9e9d`），真实状态目录里沿用第三批的 `daemon.toml`（Mac 两个显式地址、`[display] virtual`、`manage = true`）。
- 归因用临时插桩（不入库，补丁留在 `/tmp/ws-r2b4/scratch-rss-instrumentation.diff`，已 `git checkout` 还原）：在启动序列每一步之后让进程自己跑一次 `/bin/ps -o rss= -p <pid>`；用环境变量让 worker 线程推迟 10 s 再启动 tokio，主线程的 AppKit 初始化与 Rust 启动不重叠。所有数字都是 `ps -o rss`，单位 KB。
- `vmmap` 的局限：dyld shared cache 区域的 RESIDENT 是这些页在全系统的驻留量（同一进程的 `__TEXT` RESIDENT 747 MB，而 `ps rss` 只有 63 MB），不是本进程页表里的页，所以**拿不到「每个映像在本进程里驻留多少」**。下面改为按启动阶段计增量，并用 `sample`（1 ms 间隔）的调用树确认每个阶段在初始化哪些系统组件。

**归因（Mac，按启动阶段，`ps -o rss`）**

| 阶段 | 增量 | 累计 | 内容（来自 `sample` 调用树） |
|---|---|---|---|
| 进入 `main` | — | 6,880 | dyld 装载链接的框架闭包：AppKit、Foundation、CoreGraphics、CoreFoundation、IOKit、ColorSync、libobjc、libiconv |
| 日志初始化、进入 `run_app` | +380 | 7,260 | |
| `NSApplication::sharedApplication` | +23,320 | 30,580 | AppKit 初始化，连接 WindowServer（SkyLight）、LaunchServices 登记 |
| `setActivationPolicy` + 注册 CG 回调 + `finishLaunching` | +500 | 31,100 | |
| 运行循环第一轮：`-[NSApplication updateWindows]` → `+[NSTextInputContext initialize]` | +24,700 | 55,800 | `+[NSWritingToolsCoordinator addObserverForEnhancedSiriAvailabilityDidChangeUsingBlock:]` → `WritingToolsUILibraryCore` dlopen；ViewBridge（`NSRemoteView`） |
| 第一次 `nextEventMatchingMask` | +3,400 | 59,200 | HIToolbox：TSM 键盘输入源缓存、LaunchServices 数据库、AppleEvents、CFPasteboard |
| 进入 `run` | +600 | 59,800 | |
| `ws-daemon` 自己的启动 | +2,600 | 62,400 | tokio 2 worker +130；`daemon.toml` +300；身份 +420；信任库 +50；Sunshine 校验 / enforce（`plutil` / `spctl` 是子进程）+50；Sunshine 管理凭据（rustls + hyper HTTPS）+1,060；`serve`（两个 quinn 端点）+350；UDS 0；DDC 初次枚举 +140 |
| 空闲 15 s | ~0 | 62,500 | |

`NSTextInputContext` 与 `nextEventMatchingMask` 两行是把运行循环第一轮拆开测的：在 `run` 之前依次手动调 `NSTextInputContext` 的 `class`（触发 `+initialize`）、`updateWindows`、一次 `nextEventMatchingMask:untilDate:distantPast`。

**E2 spike 对照（同口径，今天在同一台 Mac 实测）**
- 入库的 spike（`main.swift`，`NSApplication.shared` + `.prohibited` + `run`）：在 `.app` 里从终端启动 61,872 → 61,728 KB；用 `open -g -n` 经 LaunchServices 启动 61,504 → 59,232 KB；physical footprint 9,329 KB。与 daemon（62.5 MB / 8.4 MB）同一量级，daemon 多出来的约 2.6 MB 就是上表最后一行。
- 把同一份 `main.swift` 最后 5 行换成 `CFRunLoopRun()`（即第一版，不建 `NSApplication`）：12,624 → 13,152 KB，footprint 5,184 KB；创建 / 移除虚拟屏收到 0 次重配置回调。
- R0 的 13 MB 出自 `rounds/round-00/data/e2-phase1-2026-12-01.txt` 的「check f: spike RSS after idle」（pid 89410，13024 KB）。这一段在「follow-up (v2 AppKit spike …)」（pid 93138）之前，量的是第一版（只有 CFRunLoop）；第二版 AppKit spike 在 R0 没有测过 RSS。E2 记录第 63 行紧接在 AppKit 那句后面，读起来像是 AppKit 版的数字。**这条反证不成立**：同口径下 AppKit spike 也是约 60 MB。

**排查清单**
- **激活策略**：实际生效的是 `Prohibited`（`activationPolicy()` 读回为 Prohibited；裸可执行文件缺省就是它，所以 `setActivationPolicy` 返回 NO，属无操作）。改为 `Accessory`：62,464 KB，无差别。
- **bundle 与 Info.plist**：把同一二进制放进 `extras/macos-bundle/Info.plist` 的 `.app`（`LSUIElement`）：63,328 KB；改为 `LSBackgroundOnly`：63,232 KB。都无差别。
- **菜单 / nib / 字体 / CoreUI**：裸二进制没有 `NSMainNibFile`，`sample` 里没有 NSMenu / nib / 字体加载帧；`vmmap` 的 mapped file 只有 CoreUI 外观资产（`SystemAppearance.car`、`Aqua.car`、`VibrantLight.car`、`FauxVibrantLight.car`）、键盘布局、ICU 数据、LaunchServices 数据库，合计驻留 3.5 MB，都是 AppKit / HIToolbox 初始化自己映射的。
- **Writing Tools**：系统字符串里与之相关的开关只找到 `NSAllowsWritingTools`；进程内 `registerDefaults` 设为 NO 后为 62,448 KB，无差别。没有再往私有开关里找（不属于最小修复）。
- **启动时预先 touch 的内存**：Rust 侧合计 2.6 MB（见上表）。启动时不读 Sunshine 日志（只在重启 Sunshine 后读当前一次启动的日志）；栈常驻 320 KB；malloc 常驻约 4.8 MB，都在 physical footprint 8.6 MB 之内。
- **链接的框架**（`otool -L`）：CoreFoundation、IOKit、ColorSync（`CGDisplayCreateUUIDFromDisplayID`）、AppKit、Foundation、CoreGraphics、libobjc、libiconv、libSystem，都有用到；CoreDisplay 只在 DDC 路径 dlopen。`objc2-app-kit` 的 `NSRunningApplication` feature 代码里没用到，但它只影响编译期绑定，对 RSS 没有影响。

**机制外的对照（不采用，只供裁定）**
- `sharedApplication` + `finishLaunching` 之后改跑 `CFRunLoopRun()`（不跑 `NSApplication.run`）：33,584 KB，但创建 / 移除虚拟屏时收到 0 次重配置回调；同一测法下插桩版 HEAD（跑 `NSApplication.run`）三次都收到 4 次。所以 E2「只有 CFRunLoop 时收不到回调」的结论成立，而且这个变体也超过 30 MB。
- 完全不建 `NSApplication`（E2 第一版）：13 MB，`CGVirtualDisplay` 能创建，但收不到回调。

**验收 14 复测（第 1 次针对性整改；HEAD 代码；与第三批同法）**
- 两台 release daemon 同时运行，Arch 客户端连 Mac、Mac 客户端连 Arch，只空闲；实测窗口 625 s，两条连接全程未断。
- **Mac：未通过。** `ps rss` t0 62,992 KB → t+10 min 63,008 KB（> 30,720）；physical footprint 8,817 → 8,577 KB（峰值 8,881）；6 个线程。`sample` 5 s：全部线程停在 `__psynch_cvwait` / `mach_msg2_trap` / `__workq_kernreturn` / `kevent`。
- `vmmap --summary`（t+10 min）摘录：
  ```text
  Physical footprint:         8577K
  Physical footprint (peak):  8881K
  ReadOnly portion of Libraries: Total=2.9G resident=961.9M(32%)
  Writable regions: Total=118.0M written=6241K(5%) resident=6305K(5%)
  Malloc Small 20.7M / resident 4240K · Malloc Tiny 4096K / 272K · Stack 15.2M / 320K · mapped file 65.0M / 3504K
  ```
  （第一版 spike 的「ReadOnly portion of Libraries」Total 是 1.9G，AppKit 版与 daemon 是 2.9G，多出来的就是 AppKit 的框架闭包。）
- **Arch：通过。** VmRSS 8,368 → 10,416 KB（VmHWM 10,416），3 个线程。
- 清理：两边测试信任条目已 `trust remove`（`trust list` 为空），daemon 与客户端都已退出，端口锁已释放。证据：Mac `/tmp/ws-r2b4/`（`acc14*.txt`、`exp-*.log`、`e2/`），Arch `~/ws-r2b4/`。

**结论与剩余来源**
- 验收 14 第 1 次针对性整改：**Mac 未通过，Arch 通过。**
- **按裁定门 #6 重判（所有者 2026-12-01；不重测）**：macOS `ws-daemon` 的预算改为 ≤ 80 MB（81,920 KB），仍以 `ps -o rss` 计。本批 t+10 min 实测 63,008 KB（约 61.5 MiB），不超过 81,920 KB，验收 14 Mac 判为**通过**。Arch 仍按 30 MB，10,416 KB，通过。
- Mac 启动完成时 62.4 MB（t+10 min 为 63.0 MB），按阶段：dyld 框架闭包 6.9、日志初始化 0.4、`sharedApplication` 23.3、`finishLaunching` 等 0.5、`NSTextInputContext` 初始化（Writing Tools / ViewBridge）24.7、HIToolbox 首次取事件 3.4、进入运行循环 0.6、`ws-daemon` 自身 2.6（单位 MB）。除 `ws-daemon` 自身外基本是系统框架的只读页；进程自己写过的内存（Writable regions resident）只有 6.3 MB。
- **现有机制内没有找到改法**：只要跑 `NSApplication.run`，RSS 下限约 59.8 MB；把 Rust 侧全部去掉也不到 30 MB 的一半。要降到 30 MB 以下，只能让 `ws-daemon` 进程不建 `NSApplication`，那是机制改动，需要裁定（例如：把重配置回调连同虚拟屏放进独立的 AppKit 辅助进程；或去掉回调，像 Linux 一样在 RPC 时刷新；或由所有者裁定 macOS 的 RSS 口径）。按「失败处理」，第 2 次整改仍不过就写 `BLOCKED.md`。

### 2026-12-01 · 第五批：验收 13 服务形态（两台安装并保留运行）

总监督对第四批的判定：归因结论接受；「E2 spike 13 MB」反证撤回（那个数量的是只有 CFRunLoop 的第一版）；验收 14 Mac 不做第 2 次整改，已在「裁定门」第 6 行等所有者三选一，裁定前记为「未通过」；E2 记录第 63 行的歧义由总监督在早报里提给所有者。

**提交与所装版本**
- `ded78db round-02: acceptance 13 - bundle Info.plist NSLocalNetworkUsageDescription`：`extras/macos-bundle/Info.plist` 加 `NSLocalNetworkUsageDescription`。理由：Apple TN3179 说明 macOS 15 起本地网络隐私对 launchd **agent** 不豁免（豁免的是 launchd daemon、root、从终端 / SSH 启动的命令行工具），而 QUIC 服务端回包是「向本地网络地址发 UDP 单播」，属于需要授权的操作；系统若弹窗，要有一句说明。前几批 daemon 都是从 shell 启动的，本地网络授权算在启动它的终端或应用头上，所以没有暴露过这个问题。
- **两台所装二进制都对应 `ded78db`**（`ws-daemon` 代码自 `8652201` 起未变）。R2 收尾时用最终提交按下面「升级」步骤重装一次。
- 门禁：两台在 `ded78db` 上加测试锁跑完整 `scripts/validate.sh`，都是 7 步全过（RC 0）。

**Mac 安装命令**（持 `~/.ws-dev-7443.lock`；按 04 § 1 第 3、4 步，签名材料已在 `~/.config/workstation-hub-dev/signing/`）
```sh
cargo build -p ws-daemon --release --locked
STAGE=$(mktemp -d "$HOME/Library/Caches/ws-install.XXXXXX")                 # 0700
extras/macos-bundle/sign.sh target/release/ws-daemon "$STAGE"
codesign --verify --strict --verbose=2 "$STAGE/WorkStationDaemon.app"
mv "$STAGE/WorkStationDaemon.app" ~/Applications/WorkStationDaemon.app && rmdir "$STAGE"   # 原来没有旧版本，无 .bak
mkdir -p -m 700 ~/Library/Logs/WorkstationHub
sed "s|__HOME__|$HOME|g" extras/macos-bundle/dev.workstationhub.daemon.plist > ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
chmod 644 ~/Library/LaunchAgents/dev.workstationhub.daemon.plist && plutil -lint ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
launchctl bootstrap gui/$UID ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
```
- 签名：`Identifier=dev.workstationhub.daemon`，`flags=0x10000(runtime)`，`TeamIdentifier=not set`（自签），`designated => identifier "dev.workstationhub.daemon" and certificate leaf = H"75b58a98…"`。指定要求绑定叶证书，以后用同一个 P12 重签，TCC / 本地网络等按代码签名记的授权都能保留。
- 已装 `Contents/MacOS/ws-daemon` sha256 `83824fd7…`，与 staging 一致。
- `launchctl print gui/$UID/dev.workstationhub.daemon` 摘录：
  ```text
  path = /Users/clcik/Library/LaunchAgents/dev.workstationhub.daemon.plist
  state = running
  program = /Users/clcik/Applications/WorkStationDaemon.app/Contents/MacOS/ws-daemon
  domain = gui/501 [100021]
  runs = 1
  pid = 95538
  last exit code = (never exited)
  spawn type = daemon (3)
  properties = keepalive | runatload | inferred program
  ```
- `ps`：ppid 1，用户 `clcik`。`lsof -iUDP`：只有 `10.0.0.2:7443`、`192.168.100.169:7443`。`ws.sock` 为 `srw-------`。日志 `~/Library/Logs/WorkstationHub/ws-daemon.log` 只有 `uds bound` 和 `listening listen=[10.0.0.2:7443, 192.168.100.169:7443]` 两行；对凭据 / PIN / password 的 grep 为 0 条。

**Arch 安装命令**（持 `~/.ws-dev-7443.lock`；先设 `XDG_RUNTIME_DIR=/run/user/$(id -u)`、`DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus`；在 `~/ws-dev/round-02`，即本 worktree 的 rsync 副本）
```sh
cargo build -p ws-daemon --release --locked
V=0.1.0-ded78db
install -d -m 700 ~/.local/lib/workstation-hub ~/.local/lib/workstation-hub/$V
install -m 755 target/release/ws-daemon ~/.local/lib/workstation-hub/$V/ws-daemon
ln -s "$V" ~/.local/lib/workstation-hub/current.new && mv -T ~/.local/lib/workstation-hub/current.new ~/.local/lib/workstation-hub/current
install -D -m 644 extras/linux/ws-daemon.service ~/.config/systemd/user/ws-daemon.service
systemd-analyze --user verify ~/.config/systemd/user/ws-daemon.service
systemctl --user daemon-reload && systemctl --user enable --now ws-daemon
```
- 已装二进制 sha256 `bf4262b2…`，与构建产物一致；`current -> 0.1.0-ded78db`。
- `Linger=yes` 是原有设置，本批没有执行 `loginctl enable-linger`。
- `systemctl --user status ws-daemon` 摘录：
  ```text
  ● ws-daemon.service - Workstation Hub daemon (ws-daemon)
       Loaded: loaded (/home/chenkun/.config/systemd/user/ws-daemon.service; enabled; preset: enabled)
       Active: active (running) since Wed 2026-12-02 03:22:48 CST
     Main PID: 654619 (ws-daemon)
       CGroup: /user.slice/user-1000.slice/user@1000.service/app.slice/ws-daemon.service
               └─654619 /home/chenkun/.local/lib/workstation-hub/current/ws-daemon run
  ```
- `ss -ulpn`：只有 `10.0.0.3:7443`、`192.168.100.130:7443`。`$XDG_RUNTIME_DIR/workstation-hub/ws.sock` 为 `srw-------`。journal 只有启动、`uds bound`、`listening` 三行；敏感信息 grep 为 0 条。`NRestarts=0`。

**冒烟测试**（对已安装的服务；测试客户端密钥在两台的 `~/.cache/ws-dev/r2b5/`）
- 两台 `identity show` 与第三批相同：Mac `2e0961ab…`，Arch `3a88d73f…`。
- 两个方向的 `trust add-client` 都经已安装 daemon 的 UDS 完成（`created true`）；测后 `trust remove` 都是 `removed true`，两台 `trust list` 为空。

| 方向 | 地址 | `host.info` | `display.list` |
|---|---|---|---|
| Mac → Arch | `10.0.0.3:7443`、`192.168.100.130:7443` | 通过：`linux` / `Arch Linux (kernel 7.3.6-arch1-2)` / `x86_64`；Sunshine `2026.1128.53041` running，vaapi，Kms | 通过：空列表 |
| Arch → Mac | `10.0.0.2:7443`、`192.168.100.169:7443` | 通过：`macos` / `macOS 27.2.1 (26B131)` / `aarch64`；Sunshine `2026.1128.53041` running，videotoolbox，Sck | 通过：`xmi27a1-9a5e19b758511d6b`，HDMI，hpd，ddc_capable，非虚拟 |

- 四次连接都在约 1 s 内完成，都是 `resume=SnapshotRequired`（新会话）。

**验收 13：通过（Mac、Arch）。** 冒烟测试前后服务都没有重启：Mac pid 95538、`runs = 1`；Arch pid 654619、`NRestarts=0`。

**观察**
- **本地网络隐私没有触发**：Arch → Mac 一次就通了，`log show` 里没有 `nehelper` 或 local network 相关的记录，也没有弹窗。原因未查明，TN3179 写的是 agent 不豁免；`launchctl print` 里这个 job 的 `spawn type = daemon (3)` 可能有关，未验证。所以 `ded78db` 加的说明目前没有用上，留着备用：若以后换了网卡或系统版本后弹出「本地网络」授权，按 § 4 A 记入现场批次，由所有者在 Mac 前允许。
- **启动时 `tccd` 记了一条 AppleEvents 记录**：`Prompting policy for hardened runtime; service: kTCCServiceAppleEvents requires entitlement com.apple.security.automation.apple-events but it is missing`，触发方是 `appleeventsd`。时间点是进程启动（AppKit 初始化），没有弹窗。`ws-daemon` 不发 AppleEvents（重启 Sunshine 用 `SIGTERM` + `/usr/bin/open`），不影响功能，也没有加 entitlement。另有 `linkd` 的 `Unable to get teamId`（自签没有 Team ID），属于 App Intents 噪声。
- **服务形态下还没有走过的路径**：`display.ensure_capture_target` 重启 Sunshine（`/usr/bin/open` 由 launchd 进程派生）只在 shell 启动的 daemon 上验收过（验收 6）。R2 收尾重装后建议在服务形态下补测一次（按下面的 7443 规定，直接对已安装的服务测，不用停服务）。
- 两台的 Sunshine 配置没有被改动：Mac `sunshine.conf` sha256 前缀 `09ce4e90`，与第三批一致；Arch `sunshine.conf`、`sunshine_state.json` 的修改时间都早于安装。

**新规定：7443 归已安装的服务所有**（总监督 2026-12-01）
- 从本批起，两台机器的 7443 由已安装的服务占用。只是对服务发 RPC 的测试，直接连已安装的服务即可。
- 需要在 7443 上起测试 daemon 时，按以下顺序：
  1. 拿 `~/.ws-dev-7443.lock`；
  2. 停服务：Mac 用 `launchctl bootout gui/$UID/dev.workstationhub.daemon`（`KeepAlive` 会把 kill 掉的进程拉起来，所以不能用 kill）；Arch 用 `systemctl --user stop ws-daemon`；
  3. 测试。测试 daemon 与服务共用状态目录、`trust.toml.lock` 和 `ws.sock`，不能和服务同时运行；
  4. 重新加载服务并确认在运行：Mac 用 `launchctl bootstrap gui/$UID ~/Library/LaunchAgents/dev.workstationhub.daemon.plist`，再看 `launchctl print gui/$UID/dev.workstationhub.daemon` 里有 `state = running`；Arch 用 `systemctl --user start ws-daemon`，再看 `systemctl --user is-active ws-daemon` 返回 `active`；
  5. 释放锁。

**升级（R2 收尾用最终提交重装时）**
- Mac：
  1. 按上面的命令构建、签名到 staging；
  2. `launchctl bootout gui/$UID/dev.workstationhub.daemon`；
  3. 旧版本改名为 `~/Applications/WorkStationDaemon.app.bak`；
  4. 把新的 `.app` `mv` 到原位；
  5. `launchctl bootstrap gui/$UID ~/Library/LaunchAgents/dev.workstationhub.daemon.plist`；
  6. 确认 `state = running`；`.bak` 按 04 § 1 第 3 步保留。
- Arch：
  1. 装到新的 `~/.local/lib/workstation-hub/0.1.0-<短哈希>/`；
  2. 用同样的 `ln -s` + `mv -T` 切换 `current`；
  3. `systemctl --user restart ws-daemon`；
  4. 确认 `active`；旧版本目录留作回滚，确认无误后再删。

**卸载命令**
- Mac：
  ```sh
  launchctl bootout gui/$UID/dev.workstationhub.daemon
  rm ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
  rm -rf ~/Applications/WorkStationDaemon.app
  rm -rf ~/Library/Logs/WorkstationHub          # 可选：日志
  ```
- Arch（先设 `XDG_RUNTIME_DIR`、`DBUS_SESSION_BUS_ADDRESS`）：
  ```sh
  systemctl --user disable --now ws-daemon
  rm ~/.config/systemd/user/ws-daemon.service
  systemctl --user daemon-reload
  rm -rf ~/.local/lib/workstation-hub
  ```
  `Linger=yes` 是原有设置，卸载时不要关。
- 状态目录不随卸载删除。要彻底清理，按第三批「留在机器上的文件与清理命令」删 `daemon.toml`、`identity.pem`、`trust.toml`、`trust.toml.lock`。`sunshine-admin.cred` 不要删；Mac 状态目录里旧仓库的 `mac-lock-*` 不要动。

**状态目录文件清单**（安装并测完后）
- Mac `~/Library/Application Support/WorkstationHub/`（0700）：`daemon.toml`、`identity.pem`、`sunshine-admin.cred`、`trust.toml`（空）、`trust.toml.lock`，均为 0600；`ws.sock` 为 `srw-------`，服务运行时才有。旧仓库的 `mac-lock-guard`、`mac-lock-helper.sh`、`mac-lock-source.sha256`、`mac-lock-state/`、`.mac-lock-build.*` 不属于本项目，未动。
- Arch `~/.config/workstation-hub/`（0700）：`daemon.toml`、`identity.pem`、`sunshine-admin.cred`、`trust.toml`（空）、`trust.toml.lock`，均为 0600；`ws.sock` 在 `$XDG_RUNTIME_DIR/workstation-hub/`。
- 服务安装产物：
  - Mac：`~/Applications/WorkStationDaemon.app`（`Contents/{Info.plist,MacOS/ws-daemon,_CodeSignature}`）、`~/Library/LaunchAgents/dev.workstationhub.daemon.plist`、`~/Library/Logs/WorkstationHub/ws-daemon.log`；
  - Arch：`~/.local/lib/workstation-hub/{0.1.0-ded78db/ws-daemon,current}`、`~/.config/systemd/user/ws-daemon.service`，以及 `default.target.wants/` 下的符号链接。

**清理**：测试信任条目已删；没有残留的 `wsc_dev`；端口锁和测试锁都已释放；两台服务保留运行。测试客户端密钥在两台的 `~/.cache/ws-dev/r2b5/`，可以 `rm -rf`。证据：Mac `/tmp/ws-r2b5/`，Arch `~/ws-r2b5/`。

本批没有新增现场项。

### 2026-12-01 · 第六批：合入 `main`（`cc0b18c`）、适配 R1 接口、缺口清单第 15–22 条

提交（未 push）：
- `ace818d` round-02: merge main (cc0b18c)
- `107719d` round-02: adapt to ws-proto / ws-core after R1 merge (gap 1-14)
- `d4cadc8` docs(02): gap 15-22（契约先行，规则 4；12 增 / 5 删）
- `4a247ce` round-02: gap 16 - ws-local on ws-proto LocalRequest / LocalResponse
- `71c8ffb` round-02: gap 20 - ServerHandle::shutdown(&self)
- `acd722c` round-02: review fixes - stale comments, pair_open / unknown_method messages
- 本提交：任务卡

**逐提交门禁**
- `107719d`、`4a247ce`、`71c8ffb`、`acd722c` 四个代码提交两台都跑了 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`，全过：
  - Mac 逐个检出后跑，证据 `/tmp/ws-r2b6/per-commit.txt`；
  - Arch 的检出没有可用的 `.git`，改用 `git archive` 导出每个提交的树再跑，证据 `/tmp/ws-r2b6/arch/per-commit-linux.txt`。Linux 专属代码只在这一步编译。
- `d4cadc8` 只改 02。
- **例外**：合入提交 `ace818d` 按 git 原样提交，`ws-daemon` 在它上面编译不过（R1 的接口变化），与 `2327048` 的先例相同，适配在 `107719d`。

**合入 `main`（`git merge cc0b18c`）**：冲突两处，`Cargo.lock` 没有冲突，没有跑 `cargo update`，`ROUNDS.md` 未改。
1. **02 § 3.4「信任库」两段：取 `main`。**
   - 未知 key：由「忽略」改为「拒绝」，顶层与 `[[clients]]` 内都适用；重复 `spki_sha256`、`added_at` 不带时区，都让整个文件校验失败。
   - `trust remove` 断连：补上「含已完成 TLS 握手、尚未完成 Hello 的连接：挂接会话前再查一次信任库」。
2. **`rounds/BACKLOG.md` 档位表：两边条目全部保留。**
   - 本分支的 P2 `custom_hook` 1 条；`main` 的 P4 1 条、P5 6 条。
   - 按实际条目重算：P0 1 / P1 1 / P2 1 / P4 4 / P5 10，共 17 条。`main` 侧写的是 16，本分支侧写的是 10。
   - 开头「当前 N 条未关闭项」同步为 17。

**R1 收口对 02 的契约改动**（R1 提交 `054a67a` … `43863e4`，经 `ace818d` 合入；规则 4 要求两张卡都记，以下按合入后的 02 核对）
- **§ 1.1**：
  - 发送方出帧前做与接收方相同的结构校验（顶层 map、定长、深度），不合法时在本端返回编码错误；
  - Stream 0 / 1 异常结束（EOF、流复位、帧格式或信封解码错误）视为该控制连接失效，发现的一方关闭整条连接；
  - `edid_hash` 改为指向 § 3.2。
- **§ 1.2**：`hello_reject` 送达后（最长等 Hello 超时），服务端主动关闭连接。
- **§ 1.3 / § 1.5**：
  - 写入缺口清单第 1–14 条的字段与取值：`os` / `arch`、`PermissionStatus`、`gsd_power_suspend_user|gdm`、`InterfaceKind`、`DisplayInfo` 三项可选、`expected_owner` 语义、`switch_cooldown_s?`、`SunshineStatus` 三项可选与 `nvfbc|wlr|x11`、`pair_cancel {}` 按 `host_id` 取消、`pair_busy` / `pair_cancelled`；
  - 信封错误（任一顶层键重复，含未知键；`delivery` 类型错）关连接，`params` 不合法只回 `invalid_params`；
  - 响应编码不合法、成功结果的类型与 `method` 不符或超过 1 MiB 时，改回同 `request_id` 的 `internal`。
- **§ 1.4**：
  - 同一 Channel 的其他连接要等首份 `state_snapshot`（基线）送达后才 Hello；
  - 客户端已放弃的连接尝试，即使随后握手成功，也不采用它拿到的 `session_id`。
- **§ 1.6**：新增 `pair_cancelled`、`pair_busy`；`cas_mismatch` 改为「不等于本机 `host_id`」。
- **§ 2.2**：
  - 没有可接任的 Standby 时回到 Connecting，立即连其余端点；
  - Standby 接任时，存活窗口从接任时刻起算，并立即发一次 `session.ping`；
  - 只换了出口网卡的端点立即重连。
- **§ 3 / § 3.4**：
  - 省略字段的缺省（`switch_cooldown_s = 4`、`hidpi = true`）；
  - `admin_url` 拒绝 userinfo；
  - `hidpi = true` 时宽高须为偶数；
  - `trust.toml` 的校验项；
  - `virtual` 示例加 `hidpi`；
  - 信任库两条见上。

**接口适配**（`107719d`、`4a247ce`；对照 R1 任务卡「交付物 D」与各轮整改的「对外 API 变化」）

| R1 变化 | `ws-daemon` 改法 |
|---|---|
| 临时类型 → 正式类型 | 删除 `src/rpc/types.rs`、`src/rpc/wire.rs`，直接用 `HostInfoResult`、`MacPrivacyStatus` + `PermissionStatus`、`LinuxPrivacyStatus`、`DisplayInfo`、`SunshineStatus`、`InterfaceKind`（平台层的接口分类直接返回枚举）。原有的有损映射全部去掉：`on_use` 上线；`gsd_power_suspend_user` / `_gdm` 分开报；`sunshine.status` 字段未知时省略，不再报 `internal`；`host.info` 总带 `sunshine`；日志里的 NvFBC / Wayland / X11 映射为 `nvfbc` / `wlr` / `x11` |
| `DisplayInfo` 三项可选 | 没有 `edid_hash` 的项不再丢弃：本项目的虚拟屏以 `is_virtual = true`、省略 `edid_hash` 的形式出现在 `display.list`、`display_changed` 与快照里；其他虚拟屏照旧不列 |
| `SetVcpParams.switch_cooldown_s` | 删掉固定的 4 s。冷却时长取本次请求的 `effective_switch_cooldown_s()`（省略为 4），与该显示器上次写入的时刻比较。没有按写入时的时长存「截止时刻」，所以一次请求带了超大的值，也只影响它自己 |
| `PairCancelParams {}`、`pair_busy` / `pair_cancelled` | 在途配对的发起方 `host_id` 改由 `PairingCoordinator` 记录，与忙标记在同一把锁里：`pair_begin(owner, …)`；`pair_cancel(&owner)` 只取消同一 `host_id` 的在途配对，不要求同一连接或会话。删除 `DaemonService.pairing_owner`：它原来与协调器的忙标记分属两把锁，同一 host 的第二个 `pair_begin` 可能在前一个的守卫清除前开始，以无主状态运行，取消不了。错误码 `Busy` → `pair_busy`、`Cancelled` → `pair_cancelled` |
| `on_lease_expired` 改为配对语义 | 租约表为每个 host 记最近续租的 `session_id`：`on_lease` 覆盖会话并置为未过期；`on_lease_expired` 只在会话一致时生效，旧会话的到期回调忽略 |
| 撤销信任的顺序 | 保持「写文件 → `ws_core::tls::TrustStore::remove` → `disconnect_peer`」，与 R1 契约一致，没改 |
| `config::trust::TrustFile` | `trust.toml` 读写改用 ws-proto 类型（`from_toml_str` / `to_toml_string`），`spki_sha256` 为 `SpkiSha256`。`ws-daemon` 自己的 label 规则保留（去首尾空白后非空、≤ 128 字节、无控制字符）。两台现有的空 `trust.toml` 照常加载 |
| `VirtualDisplay.hidpi` | `virtual_display_spec` 取 `v.hidpi`。删掉 `ws-daemon` 自己的偶数检查，ws-proto 在 `hidpi = true` 时校验 |
| `LocalMethod::TrustAddClient`、`LocalRequest.delivery` | UDS 改用 `LocalMessage` / `LocalRequest` / `LocalResponse`（`4a247ce`，第 16 条）。`delivery` 接受但忽略。内部信封删掉 |
| `CallError::DuplicateRequestId`、`LinkKind::Other` | `ws-daemon` 里没有对它们的穷尽匹配，不需要补分支 |
| `ServerHandle::shutdown` | 见第 20 条 |

测试：`ws-daemon` 单测 118 + `tests/dispatch.rs` 12。新增的测试：
- 冷却取本次请求的值：省略时 3 s 拒、4 s 放行；`Some(1)` 1 s 放行；`Some(0)` 不冷却。
- 协调器：A 在途时 `pair_cancel(B)` 返回 false，A 继续；`pair_cancel(A)` 让 A 以 `Cancelled` 结束；第二个 `pair_begin` 不论来自同一 host 还是别的 host，都得到 `Busy`。
- 租约状态机：续租 S1、续租 S2，再让 S1 到期 → 不发布、条目不标过期；S2 到期 → `degraded`。
- 错误码映射：`Busy` / `Cancelled`。
- ws-proto：`local_response_unknown_method_roundtrips`。
- ws-core：`shutdown_through_arc_releases_listener`。

**缺口清单第 15–22 条**（02 先行，`d4cadc8`）

| # | 02 改动 | 代码 |
|---|---|---|
| 15 `state_snapshot.state` | § 1.5：`{ displays, health: { status, message? }, lease: none\|active\|expired, master_state?, capture_target?: { target, display_id } }`。它是服务端缓存的只读视图，生成时不做 DDC / Sunshine I/O；`displays` 与 `display.list` 同形；`lease` / `master_state` 指本连接对端主控端；`capture_target` 只在 mac、确认过采集目标后出现 | 不变：形状本来就是这样。快照只有 `ws-daemon` 一个生产者，主控端解码在 R3，所以没有在 ws-proto 里定类型 |
| 16 ws-local `trust.*` | § 4.1 写明三个方法的 params / result，以及 `spki_sha256` / `label` 的校验。`trust.pair_open` 在 R6 前返回 `not_supported`。daemon 只实现 `trust.*`：目录内的其他方法返回 `not_supported`；目录外的方法返回 `unknown_method`，response 的 `method` 写 `unknown` | `4a247ce`：ws-proto `LocalResponse` 把 `LocalMethod::Unknown` 编码为文本 `unknown`，与控制连接的 `Response` 相同；`ws-daemon` 的 UDS 换用正式信封，按 `LocalMethod` 分发 |
| 17 事件何时发 | § 1.3 事件行：`owner_changed` 只在某 `edid_hash` 出现、消失、HPD 变化，或本机实际写了 `0x60` 时发；`health_changed` 是整体健康，任一主控端的租约过期即 `degraded`，以该主控端最近续租的会话为准，只在整体状态翻转时发 | 不变（租约的会话区分见上表） |
| 18 `policy.exec_action` | § 1.3：`display_sleep` 受 `allow_remote_display_sleep` 约束，否则返回 `not_supported`；`display_wake` 不受约束（待所有者确认，见「实现取舍」）。§ 1.6 `not_supported` 补为「……，或服务端不支持 / 未启用该操作（如平台不支持、显示器不支持 DDC 或该 VCP 码、`display_sleep` 被 `allow_remote_display_sleep = false` 关闭）」 | 不变 |
| 19 `identity.pem` | § 3.4「信任库」前补一段：与 `daemon.toml` 同目录，Ed25519 PKCS#8 PEM，`0600`；首次由 `run` 或 `identity show` 生成，已存在时不覆盖 | 不变 |
| 20 `ServerHandle` 所有权 | 不涉及 02（Rust API） | `71c8ffb`：选 `shutdown(&self)`。原函数体本来就只经 `&self` 访问（全在锁后），所以只改签名；让 `ServerHandle: Clone` 还得把任务表包进 `Arc`，改动更大。新增 ws-core 测试：另一个 `Arc` clone 存活时经 `&self` 关闭，同一地址 1 s 内能重新 `serve`。`ws-daemon` 删掉 `Arc::try_unwrap` 的 20 × 50 ms 重试和 `close_listener` 回退 |
| 21 | — | R1 已修，划掉 |
| 22 多网卡时的地址匹配 | § 1.3 `pair_begin` 行：匹配范围是同一 `host_id` 全部已认证控制连接（Active 与 Standby，不限于发起本次调用的那条）的对端地址；只比较 IP，IPv4 映射地址按 IPv4 比较 | 不变：`peer_addrs` 本来就覆盖该 host 全部会话里的全部已挂接连接，Standby 完成 Hello 后挂接同一会话。主控端怎样保证 moonlight 所用网段上有一条已认证连接，属 R3，并见 BACKLOG P0「moonlight-qt 不一定走 agent 选定的端点」 |

第 18 条为什么不新增错误码：
- `ws-daemon` 从第一批起就用 `not_supported` 表示「本机做不了」：DDC 不可用、Linux 没有虚拟采集目标、剪贴板未实现。
- 主控端对这几类的处理相同：不重试，显示 message。
- 新增一个码只是目录里多一项，没有对应的不同客户端动作。

**验收重测**
- 测试条件：
  - HEAD `acd722c`，release 构建；
  - 测试 daemon 用两台真实的状态目录和现有的 `daemon.toml`。
- 7443 按第五批的规定操作：拿锁 → 停服务 → 测试 → 恢复服务并确认运行 → 释放锁；分段进行，每段 ≤ 35 min。
- 证据：Mac `/tmp/ws-r2b6/`，Arch `~/ws-r2b6/`。`host_id` / SPKI / `session_id` 只留前 8 位。
- **1 门禁：通过。**
  - Mac、Arch 都加锁跑了完整 `scripts/validate.sh`，7 步全过，证据 `Z-mac-validate.txt` / `Z-arch-validate.txt`。
  - 测试数：Mac 310、Arch 304，差额是 macOS 专有测试。ws-proto 64；ws-core 各测试二进制 3 / 29 / 1 / 45 / 25 / 12；ws-daemon 118 + 12。
  - `cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 两台都通过。
  - 逐提交门禁见上。CI 待推送后看。
- **3 身份与信任：通过（两台）。**
  - `identity show`：Mac `2e0961ab`、Arch `3a88d73f`，与第三批相同。权限：`identity.pem` 600、状态目录 700、`ws.sock` 600。
  - 测试 daemon 运行时经 UDS 操作：`trust add-client` 打印 `created true`；`trust list` 格式不变（64 位十六进制 SPKI、RFC 3339 `added_at`）；`trust remove` 打印 `removed true`。
  - 加入前连接被拒（`PinnedKeyMismatch`），加入后能连。带着 `events:N` 时 `trust remove`，连接立即断开；之后重连被拒。
  - 经远端 QUIC 调 `trust.add_client` / `trust.remove` / `trust.list`，两个方向都返回 `unknown_method`。
- **4 跨机 RPC：通过（两个方向、四个地址）。**
  - `host.network_interfaces`：`kind` 按枚举解码；Mac `bridge0` 成员 `[en0, en2, en3, en4, en7]`，`listening: true`。
  - `host.privacy_status`：
    - Mac 的 `sunshine_system_audio` 现在以 `on_use` 上线，以前是省略；
    - Arch 的 `gsd_power_suspend_user` / `gsd_power_suspend_gdm` 分开报，与只读 `gsettings` / dconf 的结果一致。
  - `sunshine.status` 两台都成功：Mac 是 SCK + `h264_vt` / `hevc_vt`，Arch 是 KMS + vaapi。`host.info` 都带 `sunshine`。
  - `display.list`：Mac XMI27A1 HDMI，hpd 与 ddc 都为 true，`uuid` / `connector` 照常给出；Arch 为 `[]`。
  - 未信任的密钥两个方向都被拒。
- **6（抽查，因为 `107719d` 改了虚拟屏的列出方式）：通过。**
  - `capture:virtual` 返回 `{ virtual, "58" }`；`display.list` 与 `display_changed` 里都多了一项 `is_virtual: true`、没有 `edid_hash` 的虚拟屏，排在物理屏旁边。
  - `capture:physical` 返回 `{ physical, "3" }`；虚拟屏移除，列表回到只有物理屏，并发了 `display_changed`。
  - 主显示器编号前后不变；`sunshine.conf` sha256 与测前一致（`09ce4e90…`）。
- **8 配对（Arch moonlight-qt 6.2.0 → Mac Sunshine）：通过，新错误码在真机上确认，全程没有出现 `internal`。**
  - 正常：两边同一 PIN（`moonlight pair <host> --pin`，`QT_QPA_PLATFORM=offscreen`），`pair_begin` 成功，Sunshine 客户端 1 → 2。测试客户端随后 `wsd_dev sunshine unpair`，只剩 `ROG`。
  - 没有待配对会话时取消：约 1 s 时 `pair_cancel`，`pair_begin` 随即返回 `pair_cancelled`。
  - moonlight 有待配对会话、`pair_begin` 用错误 PIN，3 s 时取消：约 10 s 返回 `pair_cancelled`。Sunshine 把 DELETE 排在挂起的 POST 之后处理，与第三批相同；moonlight 报 PIN 错误。
  - 跨连接取消：A 发起 `pair_begin`，同一密钥的另一条控制连接（另一个会话）发 `pair_cancel`，A 约 2 s 返回 `pair_cancelled`。
  - 不同主控端：第二把密钥 K2 的 `pair_cancel` 返回成功但不影响 K1；K1 在途时 K2 发 `pair_begin` 得到 `pair_busy`；K1 由自己取消，得到 `pair_cancelled`。
  - 每种情况结束后 `GET /api/pin` 都没有孤儿会话。
- **9 租约部分：通过（两个方向）。真机熄屏不在本批。**
  - `lease:15000` 停止续租后约 15 s 收到 `degraded`（"presence lease expired"）；这时新连接的快照是 `health=degraded lease=expired`；续租后收到 `healthy`（"presence lease renewed"）。
  - 旧会话到期（新增），在新起的测试 daemon 上测：
    - A 用 K1、会话 S1，只发一次 `lease:3000`；约 1 s 后 B 用同一密钥、会话 S2，每约 1 s 续一次 `lease:3000`，共 20 次。
    - Mac→Arch：A 的租约在约 3 s 时到期，期间没有任何 `health_changed`；约 10 s 时第三条连接的快照为 `health=healthy lease=active`；B 停止续租后 3.00 s 才收到唯一一条 `degraded`。Arch→Mac 结果相同。
    - 对照：同一场景跑在仍是 `ded78db` 的已安装 Mac 服务上（租约表只按 host 记）。A 到期那一刻（约 3 s）就发了 `degraded`，B 下一次续租（46 ms 后）又发 `healthy`，这正是旧缺陷的表现，说明这个测试能抓到回归。测试密钥经 UDS 加入，测后删除；服务没有停。
  - `exec:display_sleep` 返回 `not_supported`（`allow_remote_display_sleep = false`）；`exec:display_wake` 返回 ok，只验证调用路径。两个方向相同。
- **10 重连重放：通过（两个方向）。**
  - 在新起的测试 daemon 上测，一把密钥，全程只有 SA、SB 两个会话。
  - A（SA）收到 seq 1 后断开。B 产生 2 条事件后，A 带 `(SA, 1)` 重连，得到 `Replayed`，会话还是 SA，收到的恰好是 seq 2、3。
  - A 再断开。B 立即再产生 2 条事件，之后 126 s 没有事件、也没有新连接。A 带 `(SA, 3)` 重连，得到 `SnapshotRequired`：会话仍是 SA（Arch→Mac `2e92723d`、Mac→Arch `a3669899`），`state_snapshot.seq = 5`，即当前 seq。快照的键为 `displays` / `health` / `lease`，与 § 1.5 一致。
  - 第一次测得不对，已重做：
    - 等待期间不停地新开同一密钥的连接，制造了约 13 个会话，超过 `max_sessions_per_peer = 4`，A 的会话被淘汰。重连拿到的是新会话、`seq = 0`，测到的是「会话未知」，不是「缺失区间超出重放环」。
    - 等待期间如果没有新事件，缺失区间为空，结果是 `Replayed`。这符合 § 1.4「缺失区间为空 → replayed」；重放环不会在空闲时自己过期。
- **未重测**：
  - 2、5、7、11、12：本批代码改动不涉及它们的判定路径。冷却时长的来源改了，由单测与 `write_then_cooldown` 覆盖；11 的隐私字段已在 4 里与 `gsettings` 核对。
  - 13：服务没有重装。
  - 14：待裁定。

**发现（本批未改，待总监督定）**
1. **撤销某个主控端的信任后，它的租约条目不会清除。**（总监督判为本轮修，已修，见下一节「第六批追加」）
   - `health` 是「任一主控端过期即 `degraded`」。被移除的主控端如果最后的状态是过期，daemon 会一直报 `degraded`，直到它再续租（已不可能）或 daemon 重启。整体状态不再翻转，所以其他主控端的到期与恢复也都不发 `health_changed`。
   - 实测：验收 8 的第二把密钥 K2 撤销信任后，它留下的过期条目让 Mac 测试 daemon 的整体健康一直停在 `degraded`，K1 之后的续租和到期都没有发 `health_changed`；K2 续租一次后恢复。
   - 产品里通常只有一台主控端，但换主控机、撤销旧机时就会碰上。
   - 最小修法：`trust remove` 成功后，同时删掉该 `host_id` 的租约与 `master_state` 条目；若删除后整体恢复，发一条 `healthy`。
2. 已由验收 10 的重做说明：重放环只按条数和事件年龄淘汰，空闲时没有新事件就不会出现 `snapshot_required`。符合 02，不是缺陷。

**Sunshine 改动与回滚**
- **Mac**：
  - 验收 6 切换虚拟屏 / 物理屏时按设计重启了 Sunshine，`output_name` 最终清空，`sunshine.conf` 与测前一致。
  - 验收 8 早期试探时 moonlight 留下一个待配对会话，用 `wsd_dev sunshine restart` 清掉（只是重启，没有重签）。
  - 测试客户端已 `unpair`，客户端只剩 `ROG`。
- **Arch Sunshine**：没有改动，`sunshine.conf` / `sunshine_state.json` 的修改时间早于本轮。
- **Arch moonlight**：配对前备份 `Moonlight.conf`，测后已还原。
- **脱敏**：两台证据目录里搜所用的 PIN、凭据、`salt=`、`clientchallenge=`、`serverchallengeresp=`、`clientpairingsecret=`，命中都是 0。PIN 经环境变量交给 `wsc_dev`。

**结束状态**
- 服务：
  - Mac LaunchAgent `state = running`（pid 84605，`last exit code = (never exited)`）；
  - Arch `active (running)`（Main PID 834633，`NRestarts=0`），只监听 `10.0.0.3:7443`、`192.168.100.130:7443`。
- 已安装的二进制没换，仍是 `ded78db`（Mac `83824fd7…`、Arch `bf4262b2…`）。R2 收尾时用最终提交重装。
- 两台经已安装服务的 UDS 查 `trust list` 都为空；测试密钥 K1、K2 都已删除。
- 没有残留的测试 daemon、`wsc_dev`、`wsd_dev`、moonlight 进程，没有残留虚拟屏；端口锁与测试锁都已释放。
- 测试客户端密钥在两台的 `~/.cache/ws-dev/r2b6/`，清理用 `rm -rf ~/.cache/ws-dev/r2b6`。证据目录：Mac `rm -rf /tmp/ws-r2b6`，Arch `rm -rf ~/ws-r2b6`。

**偏离与待确认**
- 合入提交 `ace818d` 不满足「每个提交单独过 clippy」，原因见上（先例 `2327048`）。
- 第 18 条：`display_wake` 不受开关约束已写进 02，仍待所有者确认；`not_supported` 的语义描述做了扩写。
- 第 15 条：没有在 ws-proto 里给快照定类型。
- 第 16 条：ws-local 对 `LocalMethod::Unknown` 回 `method = "unknown"`，属于对 ws-proto 的小改（`4a247ce`），02 § 4.1 在 `d4cadc8` 里先写明。

本批没有新增现场项。

### 2026-12-01 · 第六批追加：`trust remove` 后健康状态卡在 `degraded`

总监督对第六批的判定：
- 合入提交 `ace818d` 不能单独编译，接受（合入提交保持 git 原样的结果）。
- 第 18 条沿用 `not_supported` 并扩写语义，采纳。
- 「撤销信任后整体健康状态一直停在 `degraded`」判为本轮修：这是 R2 自己代码里的真缺陷，后果是 `health_changed` 从此不再发出，且有最小修法。

提交（未 push）：
- `b82698e` docs(02)：§ 1.3 事件行补一句：撤销某主控端的信任时移除它的租约与主控状态记录，此后它的续租与到期都不再计入；移除后整体恢复即发 `healthy`（`message = "presence lease removed"`）。规则 4，契约先行，单独提交。
- `f8fa282` round-02: trust remove clears lease state (health stuck degraded)：只改 `crates/ws-daemon/`（`service.rs`、`tests/dispatch.rs`）。

**改法**（不引入新机制）
- 租约表与主控状态表从 `DaemonService` 移到 `PeerStates`，由 `TrustManager` 创建，`DaemonService` 经 `trust.peer_states()` 共用。`TrustManager::new` 的签名不变。
- `TrustManager::remove` 的顺序不变（写文件 → `TrustStore::remove` → `disconnect_peer`）。删除成功后再调用 `PeerStates::forget`：移除该 `host_id` 的租约与主控状态。只有被移除的条目已过期、且剩余条目里没有过期的，才在释放锁后 `publish` 一条 `healthy`（"presence lease removed"）。这个判断写成纯函数 `lease_forget_locked`。
- 竞态护栏：`lease_renew` 持有租约锁时先查该主机是否仍在 TLS 信任库里，不在就不插入。
  - 锁的顺序：续租路径先取租约锁、再取 TLS 信任库锁；撤销路径先取 TLS 信任库锁并释放、再取租约锁。两条路径没有反向嵌套。
  - 撤销路径先从 TLS 信任库删除，再清租约记录，所以不论两条路径怎样交错，被撤销的主机最后都不会留下租约条目。
  - 到期回调找不到条目时本来就忽略，所以不用改。

**测试**（先写测试，修复前失败）
- 集成测试 `tests/dispatch.rs::trust_remove_clears_lease_and_restores_health`，用真 `serve`：
  1. A、B 都受信并续租，B 用 300 ms 短租后停止续租，A 的事件流上收到 `degraded`。
  2. `trust remove` B 后 2 s 内收到 `healthy`，message 为 "presence lease removed"。
  3. 再对 B 直接调用迟到的 `on_lease` / `on_lease_expired`，500 ms 内没有 `health_changed`。
  4. A 自己短租到期仍收到 `degraded`，续租后收到 `healthy`。
- **修复前**：在只加了测试、没有修复的树上运行，失败。时间是 2026-12-01 15:13，在 Mac 上，在下文的环境阻塞出现之前。证据 `/tmp/ws-r2b6/fix-health-prefix.txt`：
  ```text
  assertion `left == right` failed: trust remove must restore health
    left: None
   right: Some("presence lease removed")
  ```
- 修复后在 Arch 上通过（约 1.2 s）。
- 单测 4 个：`lease_forget_only_expired_recovers`、`lease_forget_active_entry_no_flip`、`lease_forget_other_expired_no_flip`、`lease_forget_unknown_host_none`。

**门禁**
- **Arch**：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 都通过。加锁跑完整 `scripts/validate.sh`，7 步全过、309 个测试，证据 `~/ws-r2b6/Z-arch-validate-fix.txt`。
- **Mac：受阻（环境问题，见下）**。
  - `cargo fmt --check` 能跑，结果通过；`cargo clippy` 与 `cargo test` 卡在内核里，300 s 超时（rc 124）。
  - `f8fa282` 的 Mac 原生 clippy 与 Mac 完整 `validate.sh` 还没跑。
  - 在 Arch 上用 `--target aarch64-apple-darwin` 做交叉 clippy 也不行：`ring` 的构建脚本需要 macOS 的 C 编译器和 SDK。
  - 本次改动没有碰 `cfg(target_os = "macos")` 下的代码。

**验收 9 补测「撤销后恢复 healthy」（一个方向：Mac 客户端 → Arch daemon）**
- 方向取 Arch daemon，是因为 Mac 无法编译 HEAD。测试 daemon 用 Arch 上 HEAD 的 release 构建，每次都新起进程。Mac 客户端用当天早先编好的 `wsc_dev`，客户端代码这次没改。
- 7443 只用到 Arch 一侧：拿锁 → `systemctl --user stop` → 测试 → `start` 并确认 → 释放锁。证据 `/tmp/ws-r2b6/fix-health-field.txt`，Arch daemon 日志 `~/ws-r2b6/fixfield-daemon2.log`。
- 测试密钥 K1 = `de4987cc`，K2 = `6185e98c`，都经 Arch 的 UDS 加入信任。

  | 时刻（Mac 本地） | 事件 |
  |---|---|
  | 16:14:54.001 | K2 发一次 `lease:3000`，连接保持，不再续租 |
  | 16:14:57.004 | K1 收到 `degraded`（"presence lease expired"），距 K2 续租 3.00 s |
  | 16:15:04.16 | Arch 上 `ws-daemon trust remove <K2>`（经 UDS）返回 `removed true`；同一毫秒 K1 收到 `healthy`（"presence lease removed"），K2 的连接被断开 |
  | 16:15:17–18 | K1 最后一次续租 |
  | 16:15:20.054 | K1 收到 `degraded`，距它最后一次续租 3.0 s |
  | 16:15:24.246 | K1 续租；1 ms 后收到 `healthy`（"presence lease renewed"） |

- 结论：通过。
- 第一次运行无效、已作废：K2 连上后 1 ms 就断开，租约还没登记，什么都没测到。第二次让 K2 保持连接、只是不续租，与集成测试一致。
- 测后两把测试密钥都已 `trust remove`，经已安装服务的 UDS 查 `trust list` 为空。

**环境阻塞：Mac 文件系统挂起（不是代码问题；本批未做任何系统操作）**
- 现象：
  - 约 15:13 起，SMB 自动挂载 `smb://Click@10.0.0.1/D`（挂在 `/Users/clcik/WinD`）挂死。`mount_url`、`NetAuthSysAgent`、`fseventsd`、`diskarbitrationd`、`loginwindow` 等进入不可中断状态。
  - `df`、`mount`、`lsof`、`sample` 都会挂住。`cargo` 一编译就卡在内核里，即使是新建的空项目也一样；`cargo metadata`、`cargo fmt` 能跑。
  - 截至 16:40 左右，处于不可中断状态的进程从 11 个降到 1 个（`NetAuthSysAgent`），但编译仍会卡住：当时在 Mac 上跑 `cargo clippy --workspace --all-targets` 仍是 300 s 超时。
- 原因：大概率是本轮自己的一次 `find /` 下到了 `~/WinD`（Windows 机上很大的 `.pnpm-store` 目录），触发了自动挂载。以后不在 Mac 上做全盘遍历。
- 已安装的 Mac 服务没受影响：`state = running`，pid 84605，`last exit code = (never exited)`。
- 没有 unmount、没有强制操作、没有重启（§4 B）。是否强制卸载 `~/WinD`、检查 10.0.0.1 的共享，或者在方便时重启，由所有者决定。
- 恢复后要补跑：
  - Mac 加锁跑完整 `scripts/validate.sh`，输出到 `/tmp/ws-r2b6/Z-mac-validate-fix.txt`；
  - `f8fa282` 的 Mac 原生 `cargo clippy --workspace --all-targets --locked -- -D warnings`。

**结束状态**
- 服务：
  - Arch `active (running)`（Main PID 893953，`NRestarts=0`）；
  - Mac LaunchAgent 运行中（pid 84605）。
- 两台已安装的二进制没换（`ded78db`）。
- 两台 `trust list` 都为空。
- 没有残留的测试 daemon 和 `wsc_dev` 进程，测试锁与端口锁都已释放。Mac 上的测试客户端密钥（`/tmp/fhk*.pem`）已删除。
- 这次补测不涉及 PIN 和凭据，证据脱敏检查命中 0。

### 2026-12-01 · 第七批：审查第 1 轮整改

范围：按「代码审查 · 第 1 轮」的判定修采纳条目。第 2 条（裁定门 #7，维持现状）、第 13 条（不采纳）、第 3 条的有效期检查都没做。起点 `1f406e4`，未 push。证据：Mac `/tmp/ws-r2b7/`，Arch `~/ws-r2b7/`。

**`f8fa282` 的 Mac 门禁补跑**（上一批被 SMB 挂载卡住）：`git diff f8fa282 1f406e4 -- crates Cargo.toml Cargo.lock` 为空，所以在 `1f406e4` 上跑。
- Mac 原生 `cargo clippy --workspace --all-targets --locked -- -D warnings` 通过（`A-mac-clippy-f8fa282.txt`）。
- Mac 加锁跑完整 `scripts/validate.sh`，7 步全过、315 个测试（`A-mac-validate-f8fa282.txt`）。

**提交**（02 先行，按条目单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `2763aee` | 02 | 契约：Sunshine 托管生效条件与来源记录；`pair_begin` 发现阶段的截止与清理；`end_session` 被拒时报错；快照 `displays` / `capture_target` 何时省略；`sessions` 是日志推导值、可能滞后（第 20 条）；`trust.toml` 替换后持久化失败；UDS 陈旧 socket 与 10 s 写超时 |
| `6567e7f` | #17 | Sunshine 日志有界读取，移出 Tokio 工作线程 |
| `2321a60` | #1 #4 | 重启并读回强制配置；只有托管生效才提供采集控制 |
| `e310283` | #5 | 只清理本项目写入、已失效的 `output_name` |
| `f608982` | #14 | 快照的 `capture_target` 改读采集控制器的已确认状态 |
| `ab8430c` | #15 | 显示器基线先于 QUIC accept；基线失败时快照省略 `displays` |
| `d20a430` | #6 | 回滚保留用户改过的条目并报告冲突 |
| `f6f0d5a` | #7 | `trust.toml` 已替换、未持久化时，内存与 TLS 信任库照常同步 |
| `e6aac15` | #12 | 健康状态的计算与发布放进租约锁 |
| `71a0645` | #8 #19 #23 #24 | UDS：只删本用户的陈旧 socket；响应写超时；先分类方法再解参数；关闭断言收紧 |
| `88a774f` | #10 #11 | `pair_begin` 发现阶段的截止与清理 |
| `de0b358` | #16 #21 | 显示电源调用移出运行时线程；检查 `IOPMAssertionRelease` 返回值 |
| `203ef24` | #18 | `end_session` 被 Sunshine 拒绝时报错 |
| `43c66ab` | #7 | 审查跟进：`TrustManager` 改用普通 `match`，补 `remove` 路径测试，删未用的访问器 |
| `7e34823` | #3 | TLS 换私钥用例断言真实的握手失败 |
| `bdc5e22` | #9 | `sign.sh` 在临时目录打包、校验通过后才替换 |
| `5e6bfd8` | #4 | `wsc_dev` 打印 ServerHello 的 capabilities（现场核对用） |

- 每个提交都单独过了门禁：Mac `cargo fmt --check` + `cargo clippy --workspace --all-targets --locked -D warnings`，Arch 用该提交导出的代码树跑同样的 clippy，全部 rc 0（`gates.txt`）。
  - 导出树解包时用 `tar -m`，保证每个提交都真的重新检查了 `ws-daemon`。第一次没加，`git archive` 保留的修改时间早于上次构建，cargo 判为无需重编、等于没查，已作废重跑。
- 序列整理过一次：初版里有几处修正落在后面的提交（C2–C4 在 Linux 上 `managed` 未使用，C7 的 `err_expect`，C8 遗留的 `publish_health`），单独编译不过。已把这些修正挪回所属的提交，整理前后的最终代码树逐字节相同（`git diff r2b7-pre-squash HEAD` 为空；备份分支 `r2b7-pre-squash` 留在本地，可删）。

**逐条：改法 / 测试 / 修复前是否失败**
- **#1 托管生效**：新增 `Sunshine::ensure_managed`：校验安装 → `enforce` → 确保管理凭据 → 读本次启动日志里三项的取值。`sunshine.conf` 有改动、或运行中取值不符，且凭据没有轮换（轮换时本来就重启过）时，重启 Sunshine。最后经管理 API `GET /api/config` 与本次启动日志读回三项，都符合才算托管生效；否则返回 `EnforceUnconfirmed`，daemon 照常启动，但不提供采集控制。
  - 测试：`needs_restart_decision_table`、`enforced_mismatches_reports_wrong_and_missing`。
  - 修复前：失败。辅助函数先按旧逻辑实现（从不重启、从不确认），`assertion failed: needs_restart(true, false, true)`；`left: [] right: ["origin_web_ui_allowed"]`。
  - 实机见 F1。
- **#3 TLS 测试**（只改测试）：服务端出示被固定的证书，但用另一把私钥签 CertificateVerify（自定义 `ResolvesServerCert`，绕过 rustls 的私钥匹配检查）。
  - 测试 `pinned_cert_with_other_private_key_fails_signature` 断言客户端得到 `InvalidCertificate(BadSignature)`；`different_cert_fails_even_with_same_subject` 改为断言 `InvalidCertificate(ApplicationVerificationFailure)`。旧的无条件 `return false` 分支已删。
  - 修复前：旧测试在这一分支无条件返回 false，抓不到问题，没有可失败的对象。改做变异检验：让 `verify_tls13_signature` 直接返回 `assertion()`，新测试失败（`left: None right: Some(InvalidCertificate(BadSignature))`），还原后通过（`prefix-c13-mutation.txt`）。
- **#4 采集控制**：只有 `manage = true` 且托管生效时，才创建（唯一的一个）`CaptureController`，并在 ServerHello 里声明 `VirtualDisplay`；否则 `display.ensure_capture_target` 返回 `not_supported`。启动清理复用同一个控制器。
  - 测试：`ensure_capture_target_without_controller_is_not_supported`（macOS）。
  - 修复前：旧代码在 macOS 上无条件创建控制器，这一路径到不了 `not_supported`。
  - 实机见 F1b。
- **#5 `output_name` 来源记录**：写虚拟屏编号之前，先把值记到状态目录的 `sunshine-output-name-owned.toml`（`0600`）；切回物理屏后删除该记录。启动时只有「当前值 = 记录值，且该编号的显示器不在线」才清理；记录与当前值不符时只删记录，不动 conf。
  - 测试：`stale_owned_output_name_decision_table`、`output_name_record_roundtrip`。
  - 修复前：失败。判定函数先按旧规则实现（只要有值就清），`assertion failed: !stale_owned_output_name(Some("5"), None, offline)`。
- **#6 回滚冲突**：`rollback` 只恢复当前值仍等于强制值的条目；用户改过（含删掉）的条目保留当前值，记进 `RollbackOutcome.conflicts` 并告警。`wsd_dev sunshine rollback` 会打印冲突。
  - 测试：`rollback_keeps_user_edit_when_original_absent` / `_present`。
  - 修复前：失败。`user edit must be kept, got: x = 1`；`got: lan_encryption_mode = 1`。
- **#7 替换后持久化失败**：`fsutil::atomic_replace` 区分 `NotReplaced`（rename 之前失败）和 `NotDurable`（rename 之后目录 fsync 失败）。遇到 `NotDurable` 时，`TrustStore` 的内存按新内容更新；`TrustManager::add_client` / `remove` 照常同步 TLS 信任库、断连并清理租约，再把 `TrustError::NotDurable` 报给调用方。UDS 回 `internal`（`local.rs:354`、`local.rs:372`），CLI 的文件路径打印错误并返回 1（`cli.rs:209` 等处）。
  - 测试：`not_durable_trust_write_keeps_memory_and_tls_in_sync`、`not_durable_trust_remove_keeps_memory_and_tls_in_sync`。做法是把目录设为 `0o300`：临时文件能建、能 rename，打开目录做 fsync 时得到 EACCES，两台都实测如此。
  - 修复前：失败。`tls trust must be updated on NotDurable`。
- **#8 陈旧 socket**：先 `symlink_metadata` 检查：不存在就直接绑定；是 socket 且属主为当前用户才删；其他情况（普通文件、目录、符号链接、别人的 socket）拒绝启动，什么都不删。
  - 测试：`bind_stale_socket_rules`。
  - 修复前：失败。`assertion failed: UdsServer::bind(&regular).is_err()`。
  - 实机：F6 里 SIGKILL 后重启，残留的本用户 socket 被正常替换。
- **#9 `sign.sh`**：目标已存在时，必须是 `CFBundleIdentifier = dev.workstationhub.daemon` 的 bundle，否则拒绝。新包在输出目录内的 `mktemp -d` 里打包、签名、`rcodesign verify`，都通过后才把旧包移开、新包就位。就位失败时由 EXIT trap 放回旧包；临时目录总会清理。
  - 实机 F5（只在 `/tmp` 下，没有碰 `~/Applications`）：
    - (a) 旧脚本，模拟签名失败：原有的包被删掉，留下一个未签名的半成品（`rcodesign verify` rc 1）和残留的 `ws-dev-requirement.bin`。这就是修复前的失败。
    - (b) 新脚本，同样的失败：原包逐字节不变，没有临时文件残留。
    - (c) 新脚本走成功路径：替换成功，`rcodesign verify` rc 0。
    - (d) 目标 bundle 的标识是别的：拒绝替换，目标不动。
  - 证据 `F5-signsh.txt`。
- **#10 发现阶段截止**：轮询（含进行中的 `GET`，用 `timeout_at`）以 `timeout_s` 为截止；轮询间隔的睡眠也不超过截止。找到唯一匹配时，如果已过截止就 `DELETE` 并返回 `timeout`，不再 POST。没有匹配直到截止时仍是 `pair_no_pending_session`。
  - 测试：`discovery_get_past_deadline_times_out_and_cleans_up`（暂停时钟，超时 1 s，`GET` 要 1.5 s）。
  - 修复前：失败，而且是真的配上了：`unwrap_err() on an Ok value: PairSuccess { …, elapsed: 11.5s }`。
- **#11 发现阶段取消**：发现阶段被取消或到截止时，再做一次有界（3 s）的 `GET /api/pin`，把属于发起方的会话全部 `DELETE`，并在日志里记下分支和清理数。
  - 测试：`discovery_cancel_cleans_up_matching_session`。
  - 修复前：失败。`cancel during discovery must delete the matching session, got NotNeeded`。
  - 原有测试 `cancel_during_slow_pending_list_returns_promptly` 的模拟延迟改为 200 ms，断言取消在 400 ms 内返回（一次有界补查加余量）。
  - 实机见 F2。
- **#12 健康事件顺序**：`PeerStates` 新增 `renew` / `expire` / `forget`，在持有租约锁期间完成计算和 `publish`（`publish` 只取 ws-core 的 `sessions` 锁并做 `try_send`，不 await）。
  - 锁的顺序：租约锁 → `sessions`，租约锁 → TLS 信任库锁。核对过 ws-core `server.rs`：`on_lease`、`on_lease_expired`、`state_snapshot`、`on_connected` / `on_disconnected` 都不在持有 `sessions` 时调用，也没有路径先取 TLS 锁再取租约锁。
  - 测试：`renew_` / `expire_` / `forget_publishes_under_lease_lock`，在发布回调里断言 `leases.try_lock()` 失败。
  - 修复前：失败。这三个方法先按旧语义实现（释放锁后再发布），`publish must run while the leases lock is held` ×3。
- **#14 快照采集目标**：删掉 `DaemonService::capture_target`，快照改读 `CaptureController::confirmed()`。确认状态本来就在 `op` 锁内写，所以切换与已确认状态共用一个串行区。`ensure` 失败后状态为 Dirty，快照省略 `capture_target`。
  - 测试：`failed_ensure_invalidates_confirmed_state`。
  - 修复前：没有可失败的对象。旧代码里这个字段只在成功时写（`let state = result?;` 之后），失败时旧值原样保留；旧代码也没有确认状态的读取接口。竞态本身要靠主线程 run loop 交错才能复现，单测做不到。
- **#15 显示器基线**：`display_cache` 改为 `Option`，`None` 表示还没有基线。初扫失败时告警，快照省略 `displays`；之后第一次刷新成功照常发 `display_changed`（从 `None` 变为空列表也发）。没有基线且刷新失败时，`display.list` 回 `internal`。
  - `run.rs`：先初扫，再 `serve()`。macOS 先订阅、再初扫，监听循环不再丢掉当前值，初扫期间的变化会补一次刷新。
  - 测试：`displays_omitted_until_first_successful_enumeration`；测试夹具改为先初扫再 `serve`；`snapshot_shape` 断言首份快照含 1 块显示器。
  - 修复前：失败。`failed baseline must omit displays, got keys ["displays", "health", "lease"]`。
  - macOS 订阅覆盖初扫期间的变化，只能靠真实的 CG 回调验证，没写单测。
- **#16 #21 显示电源**：`MacPower` 的 `display_wake` / `display_sleep` 改用 `spawn_blocking`。`IOPMAssertionRelease` 按 SDK 声明为返回 `i32`，非零时返回 `PowerError::ReleaseAssertion`。
  - 没写单测：单测会真的调用 IOKit 的电源断言。
  - 实机见 F4（修复前后对照）。
- **#17 日志读取**：`log::read_current_run` 只读日志末尾不超过 1 MiB（`LOG_READ_CAP`）。被截断、且末尾这段里看不到 `Sunshine version:` 时，按「当前一次启动未知」处理。`status()` 与 `restart_and_wait` 的读取和解析都放进 `spawn_blocking`。
  - 测试：`read_current_run_*` 4 个。
  - 修复前：失败。辅助函数先按旧语义实现（整文件读），`read_current_run_truncated_without_marker_is_none` 得到 `Some(..)`，期望 `None`。
- **#18 `end_session`**：Sunshine 回 `status: false` 时返回 `internal`（"Sunshine did not end the session (status: false)"）。
  - 测试：`end_session_status_false_is_error`，测的是映射函数。不用假 API 是因为它要绑 47990，而 Mac 上真 Sunshine 就在用这个端口。
  - 修复前：失败。`status false must be an RPC error: SunshineEndSession(EndSessionResult)`。
- **#19 UDS 写超时**：每条响应的写入限时 10 s（单测里是 2 s），超时即关闭连接、释放名额。
  - 测试：`stuck_readers_release_connection_slots`。8 个客户端各起一个写任务，持续流水线发请求、从不读，让服务端的响应写入真正阻塞（Linux 的 UDS 缓冲比 macOS 大得多，只发一个请求在 Linux 上阻塞不住）。第 9 个连接必须在写超时之后得到服务。
  - 修复前：两台都失败（临时去掉写超时）：`stuck readers must be closed within WRITE_TIMEOUT so slots are released`（`prefix-c9-19-mac.txt`、`~/ws-r2b7/prefix-c9-19-arch.txt`）。修复后两台都通过。
- **#20**：只改了 02 § 1.5 的措辞（`2763aee`），代码不动。
- **#21**：见 #16。
- **#22**：Mac 侧「撤销信任 → 恢复 healthy」已补测，见 F3。
- **#23 先分类再解参数**：只有实际处理的方法才解码参数（`trust.list` 仍校验参数形状）。目录内未实现的方法回 `not_supported`，目录外的回 `unknown_method`，两者都不看参数。
  - 测试：`method_first_dispatch_ignores_params_for_unknown_and_unimplemented`，覆盖 `hosts.list` 与 `trust.pair_open` 带数组参数 → `not_supported`，`bogus.method` 带数组参数 → `unknown_method`、响应 `method = unknown`。
  - 修复前：失败（`prefix-c9-23-unknown.txt`）。两种情况都得到 `InvalidParams`，期望分别是 `NotSupported` 和 `UnknownMethod`。
- **#24 关闭断言**：两个非法帧用例只认期限内读到 EOF 或读错误，超时算失败。
  - 修复前：这是测试本身的强度问题，旧断言在服务端不关连接时也会通过。改做变异检验：让服务端收到非法帧后不关连接，新断言失败（`non-request frame must close the connection`），旧断言会因为接受超时而通过（`prefix-c9-24-mutation.txt`）。

**门禁（`5e6bfd8`）**：两台都加锁跑完整 `scripts/validate.sh`，7 步全过。
- Mac：340 个测试（`Z-mac-validate.txt`）。
- Arch：331 个测试（`~/ws-r2b7/Z-arch-validate.txt`），差额是 macOS 专有测试。

**现场测试**（HEAD release 构建；7443 按「归已安装的服务所有」的步骤处理：先拿 Mac 的锁、再拿 Arch 的锁，停服务，测完恢复）
- **F1（#1，Mac）：通过**（`F1-enforce.txt`）。
  - Sunshine 运行中，把 conf 改成 `lan_encryption_mode = 0` 后启动测试 daemon。
  - 约 2 s 内：conf 改回 2，Sunshine 被重启（pid 73485 → 90185，日志 inode 变化），新一轮日志里三项都是强制值，日志出现「sunshine managed: enforce confirmed live」。
  - `wsd_dev sunshine status`：`api_ok: true`、`conf_enforced: true`、`live_enforced: Some(true)`。
  - 第二次启动时没有需要改的：conf 的 mtime 和 sha 不变，Sunshine 的 pid 和日志 inode 不变。
  - F1 新建的强制项回滚记录已删除（测前不存在）；`sunshine.conf` 与测前逐字节一致。
- **F1b（#4，Mac）：通过**（`F1b-manage-false.txt`）。
  - 临时把 `daemon.toml` 改为 `manage = false`：ServerHello 的 capabilities 为 `[Ddc, PowerDisplay, Sunshine]`，没有 `VirtualDisplay`。
  - `capture:virtual` → `not_supported`；`sunshine.conf` 的 sha 和 Sunshine 的 pid 都没变。
  - `daemon.toml` 已按字节还原。
- **F2（#11 + 验收 8 抽测，Arch moonlight-qt → Mac Sunshine，经 `192.168.100.169`）：通过**（`F2-pairing.txt`）。
  - 无待配对会话、`timeout_s = 3` → `pair_no_pending_session`。
  - 正常配对成功，客户端数 1 → 2；测试客户端已 unpair，只剩 `ROG`。
  - 发现阶段取消：moonlight 先挂起一个待配对会话，`pair_begin` 后 0 ms 发 `pair_cancel`，返回 `pair_cancelled`。daemon 日志 `pairing discovery cleanup branch="cancelled" cleanup_count=1`，之后 `GET /api/pin` 为 0。
  - 各用例结束后都没有残留的待配对会话；`Moonlight.conf` 已还原。
- **F3（#22 + 验收 9，Mac 测试 daemon，Arch 客户端 A、B）：通过**（`F3-lease-mac.txt`）。

  | 时刻（Arch 本地） | 事件 |
  |---|---|
  | 10:37:45.455 | B 续租一次（3 s），之后不再续租 |
  | 10:37:48.456 | 收到 `degraded`，距 B 续租 3.00 s |
  | 10:37:54.338 | Mac 上 `trust remove` B；同一毫秒收到 `healthy`（"presence lease removed"），B 的连接被断开 |
  | 之后 | B 的迟到回调没有产生任何事件 |
  | 10:38:10.486 | A 最后一次续租 3 s 后收到 `degraded` |
  | 10:38:15.457 | A 续租，收到 `healthy`（"presence lease renewed"） |

  - `display_sleep` → `not_supported`；`display_wake` → ok。
  - Arch daemon 方向（Mac 客户端）：K2 停止续租 3.0 s 后收到 `degraded`，再续租收到 `healthy`；`display_sleep` → `not_supported`（`acc3-4-9-mac-to-arch.txt`）。
- **F4（#16，Mac）：通过**（`F4-wake-stall.txt`）。两条连接同时发 `display_wake`，0.4 s 后发一次探测（新连接加 3 次 `policy.report_master_state`），记总耗时：

  | 目标 | 基线 | 并发唤醒期间 |
  |---|---|---|
  | 已安装的旧服务（`ded78db`，修复前） | 9–24 ms | **1634–1689 ms**（被两次 2 s 阻塞卡住） |
  | 测试 daemon（HEAD） | 9–11 ms | **10 ms** |

  - 探测密钥经旧服务自己的 CLI 加入信任，测后已移除。
- **F5（#9）**：见 #9。
- **验收 3（双向）：通过。**
  - 未受信的密钥被拒（`PinnedKeyMismatch`）。
  - `trust add-client` 后可以连接。
  - `trust remove` 立即断开现有连接：Mac daemon 2.9 s 时、Arch daemon 3.2 s 时（都是测试里发起撤销的时刻），之后重连被拒。
  - 经远端调 `trust.*` → `unknown_method`。
- **验收 4（双向，各两个地址）：通过。**
  - `host.info`、`host.network_interfaces`（Mac 列出 `bridge0` 成员 en0/en2/en3/en4/en7）、`display.list`（Mac 列出 XMI27A1；Arch 为空列表）、`sunshine.status`（含 `sessions: 0`）都正确，Arch 另测了 `host.privacy_status`。
  - 首份快照是在基线建立之后发的：Mac 为 `displays=1`。
- **验收 6（Mac）：通过**（`acc6-capture.txt`、`acc6-crash.txt`、`acc6-user-output-name.txt`）。
  - 切到 virtual：返回 `display_id = 59`（主显示器是 3），收到 `display_changed`，`output_name = 59`，来源记录内容为 `"59"`、权限 `0600`；重复调用幂等。
  - 切回 physical：收到 `display_changed`，`output_name` 和来源记录都已删除；重复调用幂等。
  - 切到 virtual（60）后 SIGKILL 测试 daemon，再重启：日志「cleared stale owned output_name from previous process」，`output_name` 与记录都已清除，Sunshine 日志选中显示器 3；残留的 `ws.sock` 被正常替换。
  - 手工写 `output_name = 3`（没有来源记录）后重启：日志「left untouched」，值保留。测后 conf 已按字节还原。
  - 虚拟屏没有设为主显示器，测完已移除（`system_profiler` 里没有 virtual）。
- **验收 7：通过。**
  - 强制配置幂等（F1 第二次启动）。
  - 两台凭据文件都是 `0600`。
  - 在 Mac 测试 daemon 日志和证据里，凭据值命中 0，PIN 字样命中 0；配对握手内容（`salt=` 等）在两台证据文件里命中 0（只有导出的源码树里有这些字符串）。
  - `sunshine.status` 返回版本、会话数、编码器、采集后端。

**结束状态**
- 两台的测试 daemon 都已停止。已安装服务恢复运行：
  - Mac `state = running`，pid 96280，只监听 `10.0.0.2` / `192.168.100.169:7443`；
  - Arch `active`，Main PID 1016615，`NRestarts=0`，只监听 `10.0.0.3` / `192.168.100.130:7443`。
- 装的仍是 `ded78db`，没有重装。
- 文件与测前逐字节一致（sha256 对比，`restore.txt`）：
  - Mac：`sunshine.conf`、`daemon.toml`、`trust.toml`；
  - Arch：`sunshine.conf`、`Moonlight.conf`、`daemon.toml`、`trust.toml`。
- Mac 没有残留的来源记录或强制项回滚记录。Arch 的 Sunshine 没有重启，`sunshine_state.json` 未动。
- 两台 `trust list` 为空；测试配对已删；没有残留的 `wsc_dev` / `wsd_dev` / moonlight 进程；端口锁与测试锁都已释放。

**偏离、遗留与待现场**
- **偏离 1**：第 7 条的审查跟进（`TrustManager` 改写、`remove` 路径测试）单独成了一个提交 `43c66ab`，没有并进 `f6f0d5a`。原因是那段代码之后被 `e6aac15` 改过，折回去会和后者冲突。
- **偏离 2**：新增 `5e6bfd8`，只改开发客户端 `wsc_dev`，用于现场核对 capabilities。
- **已知限制（#1）**：daemon 启动时如果 Sunshine 没在运行，确保凭据这一步会失败，托管不生效、采集控制关闭，直到下次 daemon 启动。为了不擅自拉起用户关掉的 Sunshine，这里没加自动启动或重试，请所有者决定是否记入 BACKLOG。
- **待现场**：没有新增。仍是 Mac `0x60` 读回和虚拟屏画面目视确认；验收 9 的真机熄屏排在 R2 最后。
- **失败项**：没有。

### 2026-12-01 · 第八批：审查第 2 轮整改

范围：按「代码审查 · 第 2 轮」的判定修第 1–15 条，并按五类在 `ws-daemon` 内做同类自查。第 16 条（Mac 真机熄屏 → 唤醒）按计划留到 R2 最后，本批不做。起点 `b205647`，未 push。证据：Mac `/tmp/ws-r2b8/`，Arch `~/ws-r2b8/`。

**提交**（02 先行，按条目与自查类别单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `f14b886` | 02 (#11) | 契约：`sunshine.manage = true` 时 `admin_url` 须为固定端点 `https://127.0.0.1:47990`（末尾 `/` 可选）；`manage = false` 时不校验 |
| `64386f0` | #11 | 对齐 `ws-proto` 与 `ws-daemon` 的 `admin_url` 校验，`manage = false` 时放行 |
| `3bf7437` | #1 | UDS 关闭先停 listener、清理 socket 并排空在途请求，再释放 `TrustLock` |
| `b49db41` | #2 | `report_master_state` 在锁内复核信任，阻止已撤销对端迟到写回 |
| `ecfc2b3` | #7 | `atomic_replace` 仅在 `create_new` 成功后才在错误分支删除临时文件 |
| `a7698b3` | #15 | UDS 关闭测试改为直接读取原始字节断言 EOF / 连接重置 |
| `5e285d6` | #3 | 配对发现阶段零匹配到期退出时执行有界 `discovery_cleanup` |
| `78a3dfb` | #4 | `submit_pin` 将发现截止时间覆盖到 TCP / TLS / HTTP 握手与发出请求前 |
| `a394b2e` | #5 | 首次 `ensure_capture_target physical` 确认实际采集屏并保存确认后的 `display_id` |
| `e34354e` | #6 | 回滚与 macOS 启动清理只删除确认由本项目写入的那一行 |
| `7c76b75` | #8 | 启动日志不可读时（`live_enforced = None`）不重启 Sunshine，按托管未确认处理 |
| `eaa83fc` | #12 | `read_tail_capped` 改用 `Read::take(LOG_READ_CAP)` 封顶读取字节数 |
| `090aad8` | #10 | macOS 终止 Sunshine 前经 `proc_pidinfo` + `proc_pidpath` 核对路径与启动时间 |
| `313e2cf` | #9 | `host.info` 与 Linux `host.privacy_status` 阻塞探测移入 `spawn_blocking` |
| `d8dbef4` | #13 | Linux `libddcutil` 不支持的 VCP 状态码映射为 `DdcError::UnsupportedVcp` |
| `17d3fd8` | #14 | Linux `getxattr` 返回 `ENODATA` 映射为 `sunshine_setcap = Some(false)` |
| `5b628fd` | 自查 · 类 1 | 配对发现阶段 `pending_pairings` 返回 API 错误时执行 `discovery_cleanup`；提交前复核取消状态 |
| `5449139` | 自查 · 类 3 | 异步 Sunshine / capture / trust 处理器中的同步文件读写移入 `spawn_blocking` |
| `2f2a493` | 自查 · 类 5 | 小日志文件缺启动标记返回 `None`；`end_session` 缺布尔 `status` 不判成功；GDM 配置非 `NotFound` 读错误返回 `None` |

- **逐提交门禁**：18 个代码提交（`64386f0`..`2f2a493`）均在 Mac 与 Arch 分别通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`（Arch 通过 `git archive` + `tar -m` 解包逐个检查），全部 18/18 rc 0（Mac `per-commit-mac.txt`、Arch `per-commit-arch.txt`）。`f14b886` 只改 02。

**逐条：改法 / 测试 / 修复前是否失败**
- **#1 UDS 退出顺序**：`UdsServer` 用 `JoinSet` 追踪已接受连接，idle 读帧响应 `stop` 通知；`run()` 退出时先停 listener、`cleanup()` 删除 socket，再等待全部在途请求完成；`run.rs` 先 `uds_task.await`、再 `server.shutdown().await`、最后 `drop(_lock)`。
  - 测试：`local::tests::shutdown_waits_for_inflight_trust_write_and_closes_idle`。
  - 修复前：失败（`UdsServer::run must not return before in-flight trust write finishes`）。
- **#2 `report_master_state` 复核信任**：`PeerStates` 新增 `set_master_state`，在持有 `master_states` 锁期间复核 `self.trust.is_trusted(host_id)`，拒绝已撤销对端的迟到写回。
  - 测试：集成测试 `tests/dispatch.rs::revoked_peer_late_report_master_state_does_not_repopulate`、单测 `service::tests::set_master_state_rechecks_trust_under_lock`。
  - 修复前：失败（`got keys ["displays", "health", "lease", "master_state"]`）。
- **#3 发现阶段零匹配到期清理**：`sunshine/pairing.rs` 两处零匹配到期退出分支改为调用有界 `discovery_cleanup`，仍返回 `PairError::NoMatchingSession`。
  - 测试：`sunshine::pairing::tests::zero_match_deadline_cleans_up_session_arriving_during_final_sleep`。
  - 修复前：失败（`got NotNeeded`）。
  - 实机见下验收 8b。
- **#4 提交 PIN 前执行发现截止**：`sunshine/api.rs` 与 `pairing.rs` 把发现截止 `deadline` 传入 `submit_pin`，`exchange_inner` 用 `timeout_at(deadline, ...)` 约束 TCP + TLS + HTTP/1 握手并在 `send_request` 前复核 `Instant::now() >= deadline`；请求发出后仍沿用响应宽限期；`ApiError::Timeout` 映射为 `PairError::Timeout` 并清理。
  - 测试：`submit_pin_enforces_send_deadline_before_http_send`、`submit_pin_send_deadline_timeout_maps_to_pair_timeout_and_deletes`。
  - 修复前：失败（`called Result::unwrap_err() on an Ok value: true`）。
- **#5 物理屏首次确认与保存 `display_id`**：`CaptureState.display_id` 改为非可选 `u32`；新增 `PhysicalConfirmAction` 判定，首次请求（`Unknown`）或主屏变更时先读运行日志确认 Sunshine 实际选中的屏，不符则重启并保存 `display_id`；`service.rs` 的快照与 RPC 直接用已确认的 `display_id`，不再现查 `CGMainDisplayID()`。
  - 测试：`capture::tests::physical_confirmation_decision`、`verify_or_restart_checks_live_log_before_confirming`、`service::tests::snapshot_uses_stored_confirmed_physical_display_id`。
  - 修复前：失败（`first physical request with Unknown state must not skip confirmation`）。
- **#6 只删确认拥有的配置行**：`sunshine/conf.rs` 新增 `remove_first` 与 `remove_owned_output_name`，`rollback` 改用 `remove_first`，macOS 启动清理改用 `remove_owned_output_name` + 清除来源记录 + 重启确认，保留用户手写的后续同名行。
  - 测试：`rollback_removes_only_first_owned_duplicate_line`、`remove_owned_output_name_preserves_subsequent_user_line`。
  - 修复前：失败（`user duplicate line must be preserved, got: x = 1`）。
- **#7 `atomic_replace` 临时文件清理归属**：仅在 `OpenOptions::create_new` 成功后标记 `created = true`，错误分支只在 `created` 为真时删除临时文件。
  - 测试：`fsutil::tests::atomic_replace_preserves_preexisting_temp_file`。
  - 修复前：失败（`pre-existing temp file must not be removed`）。
- **#8 启动日志不可读时不重启 Sunshine**：`sunshine/mod.rs` 的 `needs_restart` 第三参改为 `Option<bool>`，仅在 `Some(false)`（确认不符）或 `changed` 时重启；`None`（日志截断或无启动标记，无法确认）不重启，最终由确认步骤返回 `EnforceUnconfirmed`，关闭采集控制。
  - 测试：`needs_restart_decision_table`、`live_enforced_none_when_startup_marker_outside_window_does_not_restart`。
  - 修复前：失败（`unknown live_enforced must not trigger Sunshine restart`）。
  - 实机见下 F8。
- **#9 `host.info` 与 Linux 隐私探测移出工作线程**：`rpc/host.rs` 新增 `host_info_async` / `host_info_with` 与 Linux `linux_privacy_with`，全部经 `spawn_blocking` 执行；`service.rs` 的 `RpcCall::HostInfo` 改调 `host_info_async`。
  - 测试：`host_info_runs_probe_off_tokio_worker_thread`（双平台）、`linux_privacy_status_runs_probe_off_tokio_worker_thread`（Arch）。
  - 修复前：失败（`left: ThreadId(2), right: ThreadId(2)`）。
- **#10 macOS 终止进程前校验路径与启动时间**：`platform/macos/sunshine.rs` 通过 `proc_pidinfo(PROC_PIDTBSDINFO)` 读取启动时间（`pbi_start_tvsec` / `pbi_start_tvusec`），配合 `proc_pidpath` 前后复核启动时间构造 `ProcessIdentity`；拆出 `terminate_matching_processes`，在发 `SIGTERM`、存活轮询与发 `SIGKILL` 前均核对完整身份，身份变化即视为原进程已退出。
  - 测试：`pid_reused_before_sigterm_sends_no_signal`、`pid_reused_after_sigterm_sends_no_sigkill`、`same_process_past_deadline_receives_sigkill`、`process_identity_reads_current_process_stably`。
  - 修复前：失败（`assertion failed: !killed`）。
- **#11 `admin_url` 校验对齐**：先改 02 § 3（`f14b886`），再同步 `ws-proto/src/config/daemon.rs`、`ws-proto/tests/protocol.rs` 与 `ws-daemon/src/config.rs`：`manage = true` 时仅接受 `https://127.0.0.1:47990`（末尾 `/` 可选）；`manage = false` 时不校验 `admin_url`。
  - 测试：`ws-proto` 配置单测与集成测试、`ws-daemon::config::tests` 对应正负用例。
  - 修复前：失败（`ws-proto` 在 `manage = true` 时放行 `https://[::1]:47990`；`ws-daemon` 在 `manage = false` 时误拒 `https://[::1]:47990`）。
- **#12 日志末尾读取封顶**：`sunshine/log.rs` 拆出 `read_tail_capped`，改用 `reader.take(cap).read_to_end`。
  - 测试：`read_tail_capped_bounds_bytes_appended_after_seek`。
  - 修复前：失败（`read must not exceed cap 1024, got 3075`）。
- **#13 Linux 不支持的 VCP 码映射**：`platform/linux/ddc.rs` 将 `DDCRC_REPORTED_UNSUPPORTED`（`-3005`）与 `DDCRC_DETERMINED_UNSUPPORTED`（`-3012`）映射为 `DdcError::UnsupportedVcp`（对应线协议 `not_supported`）。
  - 测试：`platform::linux::ddc::tests::unsupported_vcp_status_codes_map_to_unsupported_vcp`（Arch）。
  - 修复前：失败（`left: Io("ddca_get_non_table_vcp_value: rc -3005"), right: UnsupportedVcp`）。
- **#14 Linux `getxattr` 的 `ENODATA` 映射**：`platform/linux/privacy.rs` 为 `SetcapStatus` 增加 `known: bool`，`getxattr` 返回 `< 0` 且 `errno == ENODATA` 时返回 `known: true, has_cap_sys_admin: false`，其余错误仍为 `known: false`；`rpc/host.rs` 用 `known.then_some(has_cap_sys_admin)`。
  - 测试：`platform::linux::privacy::tests::setcap_enodata_is_known_false_and_enoent_is_unknown`（Arch）。
  - 修复前：失败（`ENODATA on existing file must be known (cap absent)`）。
- **#15 UDS 关闭测试断言原始 EOF / 重置**：`local.rs` 直接调用 `stream.read(&mut byte)` 断言返回 `Ok(0)` 或 `ConnectionReset` / `BrokenPipe`，收到任意字节直接失败；新增 `close_check_rejects_invalid_frame_bytes` 验证对端发送 4 字节 0 长度非法帧但不关连接时新检查判失败。
  - 修复前：失败（旧 `read_frame_async` 把非法帧解包错误当成「已关闭」误判通过）。

**自查新增（按五类在 `ws-daemon` 内排查）**
1. **配对退出路径是否清理已出现的待配对会话（新增，`5b628fd`）**：`sunshine/pairing.rs` 发现阶段 `pending_pairings()` 返回 `Err(e)` 时原直接返回 `Cleanup::NotNeeded`；改为走有界 `discovery_cleanup`，并在 `matches.len() == 1` 后提交前复核 `*cancel_rx.borrow()`。
   - 测试：`discovery_api_error_runs_cleanup`。修复前失败（`got NotNeeded`）。
2. **配对截止时间是否覆盖到实际发出 HTTP 请求（无新增）**：逐处核对 `pairing.rs` 与 `api.rs`，发现循环、`GET /api/pin`、`submit_pin` 的连接/TLS/HTTP 握手与 `send_request` 前复核均已受 `deadline` 约束。
3. **异步处理器里的同步子进程、文件读取或 `sleep`（新增，`5449139`）**：`sunshine/mod.rs` 新增 `api_async()` 并将 `read_run` / `status` / `restart_and_wait_for` / `ensure_admin_credentials` / `ensure_managed` 中的同步配置/凭据/元数据 I/O 移入 `spawn_blocking`；`service.rs` 的 `handle_pair_begin`、`SunshineEndSession`、`TrustManager::add_client`/`remove` 的原子写+fsync、`capture.rs` 的 `conf::*` 及 `rpc/host.rs` macOS 隐私查询均改走 `spawn_blocking`。
   - 回归验证：全部既有 `sunshine` / `capture` / `service` / `dispatch` 单测与集成测试双平台通过（属于无外在语义变化的调度重构）。
4. **改写 Sunshine 配置时是否只动自己确认拥有的行（无新增）**：逐处核对 `conf.rs`、`capture.rs`、`run.rs`，`enforce`、`rollback` 与启动清理均已限定到确认拥有的首行或来源记录匹配的行。
5. **「无法确认」是否被当成「确认不符」或「确认相符」（新增，`2f2a493`）**：
   - `sunshine/log.rs`：`read_tail_capped` 对小于 1 MiB 但不含 `Sunshine version:` 标记的日志原返回 `Some(RunLog)` 导致 `live_enforced` 判 `Some(false)` 触发误重启，改为返回 `Ok(None)`；
   - `sunshine/session.rs`：JSON 缺少布尔 `status` 字段时原 `unwrap_or(true)` 误判成功，改为 `unwrap_or(false)`；
   - `platform/linux/privacy.rs` + `rpc/host.rs`：`GdmAutologin` 增加 `known: bool`，`/etc/gdm/custom.conf` 非 `NotFound` 的读取错误映射为 `None`（未知）而非 `Some(false)`。
   - 测试：`read_current_run_small_file_without_marker_is_none`、`missing_or_non_bool_status_is_not_confirmed_success`、`gdm_autologin_distinguishes_not_found_from_read_error`（Arch）。前两项修复前均失败，Linux 项在 Arch 通过。

**门禁（`2f2a493`）**
- 两台机器均持测试锁跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：362 个测试（`ws-daemon` 166 + 16；`Z-mac-validate.txt`）。
  - Arch：351 个测试（`ws-daemon` 156 + 15；`~/ws-r2b8/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。
- 规则 2 自查：`grep -rn "/api/apps/close" crates/` 仍仅命中 `crates/ws-daemon/src/sunshine/session.rs:7`。

**现场测试**（HEAD `2f2a493` release 构建；7443 按「归已安装服务所有」顺序操作，测完恢复服务）
- **F8（#8，Mac 实测）：通过**（`F8-summary.txt`、`F8-daemon-padded.log`、`F8-daemon-normal.log`）。
  - 测前 Sunshine PID `91706`。向 `~/.config/sunshine/sunshine.log` 追加填充至 `1,280,647` 字节（启动标记落在末尾 1 MiB 之外），启动测试 daemon：
  - daemon 告警 `sunshine manage chain failed; capture control unavailable error=enforced values not confirmed live: [...]`，正常监听；Sunshine PID 仍为 `91706`（未重启）；客户端看到 `capabilities=[Ddc, PowerDisplay, Sunshine]`（无 `VirtualDisplay`），`capture:virtual` 返回 `not_supported`。
  - 还原日志（5,647 字节）后重启测试 daemon：日志输出 `sunshine managed: enforce confirmed live`，Sunshine PID 仍为 `91706`。
- **验收 3（双向，含 #2 验证）：通过**（`live-part2.txt`）。
  - `identity show`：Mac `2e0961ab`、Arch `3a88d73f`；`identity.pem` 与 `sunshine-admin.cred` 均为 `0600`。
  - 双向未受信密钥被拒（`PinnedKeyMismatch`）；经 UDS `trust add-client` 后可连；远端 QUIC 调 `trust.*` 均返回 `unknown_method`；`trust remove` 立即断开活跃连接（Arch 1673 ms、Mac 4392 ms），之后重连被拒；重加信任后快照不含已撤销前的旧 `master_state`。
- **验收 7（双向）：通过**（`live-part2.txt`）。
  - Mac `sunshine.status` 为 SCK + `videotoolbox`，Arch 为 KMS + `vaapi`；Arch `host.privacy_status` 报 `sunshine_setcap: Some(true)`、`gdm_autologin_enabled: Some(true)`；两台 Sunshine PID 全程不变（Mac `91706`、Arch `346540`）。
- **验收 8（Arch moonlight-qt 6.2.0 → Mac Sunshine，经 `192.168.100.169`）：通过**（`live-part2.txt`、`acc8bc.txt`、`acc8b-exact.txt`）。
  - 8a（空发现到期，`timeout_s = 2`）：返回 `pair_no_pending_session`，日志 `pairing discovery cleanup branch="no matching session at deadline" cleanup_count=0`，`GET /api/pin` 为 0。
  - 8b（发现到期时 Moonlight 恰在末尾休眠窗口建出会话，`delay = 1.60 s`）：2006 ms 返回 `pair_no_pending_session`，日志 `pairing discovery cleanup branch="no matching session at deadline" cleanup_count=1`，`GET /api/pin` 为 0（无孤儿会话）。
  - 8c（发现阶段取消，`cancel` 延迟 300 ms）：返回 `pair_cancelled`，日志 `pairing discovery cleanup branch="cancelled" cleanup_count=0`，`GET /api/pin` 为 0。
  - 8d（错误 PIN）：10010 ms 返回 `pin_rejected`，`GET /api/pin` 为 0。
  - 8e（正常配对）：19 ms 成功，Sunshine 客户端 1 → 2，随后 `unpair` 还原只剩 `ROG`，`GET /api/pin` 为 0。
- **验收 9（双向，不含 Mac 真机熄屏）：通过**（`live-part2.txt`）。
  - 双向 `display_sleep` 返回 `not_supported`，`display_wake` 返回 ok。
  - Mac → Arch：`lease:3000` 到期收到 `degraded`，续租收到 `healthy`。
  - Arch → Mac：KA2 `lease:3000` 到期收到 `degraded`，`trust remove` KA2 后 KA1 立即收到 `healthy`（"presence lease removed"）。

**结束状态与脱敏检查**
- 两台已安装服务已恢复运行（安装二进制仍为 `ded78db`，未重装）：
  - Mac LaunchAgent `state = running`，pid `37197`，`runs = 1`，只监听 `10.0.0.2:7443` / `192.168.100.169:7443`；
  - Arch `ws-daemon.service` `active (running)`，Main PID `1080722`，`NRestarts=0`，只监听 `10.0.0.3:7443` / `192.168.100.130:7443`。
- 全部基线文件 sha256 与测前逐字节一致（`final-verify.txt`）：Mac `sunshine.conf` / `daemon.toml` / `trust.toml`；Arch `sunshine.conf` / `daemon.toml` / `trust.toml` / `Moonlight.conf`。
- 两台 `trust list` 为空；无残留来源记录或强制项回滚记录；Mac Sunshine 客户端仅剩 `ROG`、`GET /api/pin` 为 0；Arch `sunshine_state.json` 未动；无残留测试进程；端口锁与测试锁均已释放。
- 脱敏检查（规则 8）：两台证据目录（Mac `/tmp/ws-r2b8/`、Arch `~/ws-r2b8/`）及 Mac 服务日志中，Sunshine 管理凭据值、所用测试 PIN、配对握手字段（`salt=` / `clientchallenge=` 等）命中均为 0。

**偏离、失败项与待现场**
- **偏离**：无。
- **失败项**：无。
- **待现场**：无新增。仍是 Mac `0x60` 读回、虚拟屏画面目视确认，以及第 16 条（验收 9 Mac 真机熄屏 → 唤醒，排在 R2 最后）。

### 2026-12-01 · 第九批：审查第 3 轮整改

范围：按「代码审查 · 第 3 轮」的判定修第 2、3、4、6、7、10 条，并补第 11 条 Mac 三条路径现场实测。第 1、5、8 条不采纳，第 9 条已记 BACKLOG，均未动；本批不做同类自查。起点 `2dde5b8`，未 push。证据：Mac `/tmp/ws-r2b9/`，Arch `~/ws-r2b9/`。

**提交**（按条目单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `d33367d` | #10 | `sunshine/session.rs` 空响应体不再判成功，按缺少确认字段返回 `Ok(false)` |
| `07719c9` | #4 | `sunshine/mod.rs` 抽 `run_live_enforced`：仅读到明确不同值才返回 `Some(false)`，缺项返回 `None` 不触发重启 |
| `9dcdb39` | #3 | `capture.rs` 首次物理屏确认缺日志依据时不重启 Sunshine，返回 `Unconfirmed` 并保持 `Unknown` 留待重试 |
| `cf28ebe` | #2 | `PairingCoordinator` 拆 `reserve` / `run_reserved`：`handle_pair_begin` 先占在途槽位再等待 API 初始化，进发现循环前复核取消 |
| `834c3cc` | #6 | `discovery_cleanup` 的补查 GET 与全部 DELETE 共享同一个 3 s 总截止时间，超时立即结束并明确报告会话未确认清理 |
| `1b1b315` | #7 | `platform/mod.rs` 新增 `run_command_with_timeout`（2 s，超时 kill 并 wait 回收），接入 macOS `sw_vers` 与 Linux `gsettings`，超时按未知处理 |

- **逐提交门禁**：6 个代码提交（`d33367d`..`1b1b315`）均在 Mac 与 Arch 分别单独通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`（Arch 通过 `git archive` + `tar -m` 解包逐个检查，6/6 rc 0；Mac `per-commit-mac.txt`、Arch `per-commit-arch.txt`）。

**逐条：改法 / 测试 / 修复前是否失败**
- **#2 API 初始化期间不丢 `pair_cancel`**（`cf28ebe`，`sunshine/pairing.rs`、`service.rs`）：`PairingCoordinator` 新增 `reserve` / `run_reserved` 与 `PairSlot`，`handle_pair_begin` 先校验并登记在途槽位再等待 `api_async()`；API 初始化失败且已取消时返回 `pair_cancelled`，进入 `pair_inner` 发现循环前复核 `*cancel_rx.borrow()` 并执行有界 `discovery_cleanup`。
  - 测试：`service::tests::pair_cancel_during_api_init_cancels_pairing`。
  - 修复前：失败（`pair_cancel during API init must match the inflight pairing`）。
- **#3 首次物理屏确认缺日志依据不重启**（`9dcdb39`，`capture.rs`）：`confirm_physical_selection` 在 `VerifyOrRestart` 分支只有 `ConfirmError::OtherSelected(_)` 才重启 Sunshine；日志为 `None` 或缺少选中依据时不重启，返回 `CaptureError::Unconfirmed`，且 `ensure` 将状态置回 `ConfirmState::Unknown`（而非 `Dirty`），保证快照省略 `capture_target`、下次重试继续走 `VerifyOrRestart`。
  - 测试：`capture::tests::verify_or_restart_missing_log_returns_unconfirmed_without_restart`；真机见下 #11 路径 1B。
  - 修复前：失败（`called Result::unwrap_err() on an Ok value: ()`，触发了不必要的重启）。
- **#4 `live_enforced` 缺项返回 `None`**（`07719c9`，`sunshine/mod.rs`）：抽出 `run_live_enforced(run: &str) -> Option<bool>` 供 `live_enforced()` 与 `status()` 共用；仅在至少一项明确读到不符值时返回 `Some(false)`，三项全齐且相符返回 `Some(true)`，否则（缺项）返回 `None`，不触发重启，由最终双路读回决定托管是否生效。
  - 测试：`sunshine::tests::live_enforced_missing_key_returns_none_and_mismatch_returns_some_false`。
  - 修复前：失败（`left: Some(false), right: None`）。
- **#6 发现阶段清理共享总截止时间**（`834c3cc`，`sunshine/pairing.rs`、`service.rs`）：`discovery_cleanup` 在入口计算共享截止 `cleanup_deadline = Instant::now() + 3s`，补查 `GET` 与 `delete_all` 中每次 `DELETE` 共用 `timeout_at(cleanup_deadline, ...)`；耗尽即停止、告警未确认条数并返回 `Cleanup::Failed(ApiError::Timeout)`，`service.rs` 附带 `; cleanup timed out; pending sessions may remain unconfirmed`。
  - 测试：`sunshine::pairing::tests::discovery_cleanup_shares_single_deadline_across_get_and_deletes`。
  - 修复前：失败（`discovery_cleanup must respect shared 3s budget, took 7s`）。
- **#7 `sw_vers` / `gsettings` 探针子进程执行期限**（`1b1b315`，`platform/mod.rs`、`rpc/host.rs`、`platform/linux/privacy.rs`）：新增 `run_command_with_timeout`（`PROBE_COMMAND_TIMEOUT = 2s`，超时 `kill()` + `wait()` 回收，返回 `TimedOut`），接入 macOS `command_output`（`sw_vers`，超时返回 `None` → `os_version = "unknown"`）与 Linux `gsettings_value`（超时返回 `Err` → `gsd_power_suspend_user = None`）。
  - 测试：`platform::tests::run_command_with_timeout_kills_and_reaps_slow_child`（双平台）、`rpc::host::tests::command_output_timeout_returns_none`（Mac）、`platform::linux::privacy::tests::gsettings_timeout_returns_error_promptly`（Arch）。
  - 修复前：失败（`slow probe child must time out: Output { status: ExitStatus(unix_wait_status(0)), ... }`，等满 2.02 s）。
- **#10 `end_session` 空响应体不判成功**（`d33367d`，`sunshine/session.rs`）：`bytes.is_empty()` 由 `Ok(true)` 改为 `Ok(false)`。
  - 测试：`sunshine::session::tests::missing_or_non_bool_status_is_not_confirmed_success` 补 `b""` 断言。
  - 修复前：失败（`assertion failed: !parse_end_session_response(b"").unwrap()`）。

**门禁（`1b1b315`）**
- 两台机器均持测试锁跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：368 个测试（`ws-daemon` 172 + 16；`Z-mac-validate.txt`）。
  - Arch：356 个测试（`ws-daemon` 161 + 15；`~/ws-r2b9/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。
- 规则 2 自查：`grep -rn "/api/apps/close" crates/` 仍仅命中 `crates/ws-daemon/src/sunshine/session.rs:7`。

**第 11 条 Mac 三条路径实测**（HEAD `1b1b315` release 构建；持 `~/.ws-dev-7443.lock`；测前 `sunshine.conf` sha256 `09ce4e90…`；证据 `f11-mac.txt`）
1. **首次物理屏确认**
   - **情况 A（日志有依据）**：启动测试 daemon（`sunshine managed: enforce confirmed live`），执行 `wsc_dev --identity ~/.cache/ws-dev/r2b8/k1.pem --peer <mac_id> --addr 10.0.0.2:7443 capture:physical`：
     - 首次返回 `ok DisplayEnsureCaptureTarget(EnsureCaptureTargetResult { target: Physical, display_id: "3" })`（13 ms），Sunshine PID 保持 `91706` 未变；
     - 新连接快照包含 `capture_target`，第二次 `capture:physical` 幂等返回 `{ Physical, "3" }`（10 ms），PID 仍 `91706`，`sunshine.conf` sha256 仍 `09ce4e90…`。
   - **情况 B（日志无依据：启动标记滚出末尾 1 MiB）**：启动新测试 daemon（完成托管生效），随后向 `~/.config/sunshine/sunshine.log` 追加填充至 `1,279,733` 字节：
     - 第 1 次 `capture:physical` 返回 `error internal ensure capture target failed: Sunshine display selection unconfirmed: current Sunshine run log unavailable`（18 ms），Sunshine PID 保持 `91706`（未重启），快照不含 `capture_target`；
     - 第 2 次重试仍返回相同未确认错误（14 ms），Sunshine PID 保持 `91706`（验证保持 `Unknown` 未置 `Dirty`）；
     - 还原日志后第 3 次重试返回 `ok { target: Physical, display_id: "3" }`（12 ms），Sunshine PID 保持 `91706`，新连接快照出现 `capture_target`，`sunshine.conf` sha256 仍 `09ce4e90…`。
2. **清理陈旧的 `output_name`（虚拟屏开着强杀测试 daemon 再重启）**
   - 发 `capture:virtual` → 返回 `{ target: Virtual, display_id: "61" }`（1650 ms），Sunshine PID `91706 → 47046`，`sunshine.conf` 写入 `output_name = 61`，`sunshine-output-name-owned.toml` 权限 `0600`、内容 `output_name = "61"`；
   - `kill -9` 强杀测试 daemon 后 `output_name = 61` 与来源记录残留；
   - 重新启动测试 daemon → 日志输出 `cleared stale owned output_name from previous process`，Sunshine PID `47046 → 47080`，新日志确认 `Configuring selected display (3) to stream` 与 `Starting main loop`，`output_name` 行与来源记录均已删除，`sunshine.conf` sha256 回到 `09ce4e90…`（逐字节保留原有配置）。
3. **正常的 Sunshine 终止加重启**
   - 执行 `target/release/examples/wsd_dev sunshine restart`：耗时 `1153 ms`，Sunshine PID `47080 → 47117`；
   - `kill -0 47080` 确认旧进程已退出，`ps -p 47117` 确认新进程 `/Applications/Sunshine.app/Contents/MacOS/Sunshine` 运行中（ppid 1）；
   - `wsd_dev sunshine status` 返回 `api_ok: true`、`conf_enforced: true`、`live_enforced: Some(true)`、`output_name: None`、`capture_backend: Sck`；`sunshine.conf` sha256 仍为 `09ce4e90…`。

**Mac ↔ Arch 跨机抽测（验收 7、8、9，不含真机熄屏；证据 `cross-acc789.txt`）**
- **验收 7（双向）：通过。** Mac → Arch `host.info`、`host.privacy_status`（`gsd_power_suspend_user: Some(true)`、`gsd_power_suspend_gdm: Some(false)`、`gdm_autologin_enabled: Some(true)`、`sunshine_setcap: Some(true)`）、`sunshine.status`（KMS + `vaapi`）正常；Arch → Mac `host.info`（`macOS 27.2.1 (26B131)`）、`host.privacy_status`、`sunshine.status`（SCK + `videotoolbox`）正常；两台 Sunshine PID 全程不变（Mac `47117`、Arch `346540`）。
- **验收 8（Arch moonlight-qt 6.2.0 → Mac Sunshine，经 `192.168.100.169`）：通过。**
  - 空发现到期（`timeout_s = 2`）：2004 ms 返回 `pair_no_pending_session`（`cleanup_count=0`），`GET /api/pin` 为 0；
  - 取消（300 ms 收到 `pair_cancel`）：返回 `pair_cancelled`，`GET /api/pin` 为 0；
  - 正常配对：18 ms 成功，客户端 1 → 2，随后 `unpair` 还原只剩 `ROG`，`GET /api/pin` 为 0。
- **验收 9（双向，不含 Mac 真机熄屏）：通过。** 双向 `display_sleep` 返回 `not_supported`、`display_wake` 返回 ok；Mac → Arch `lease:3000` 到期收 `degraded`、续租收 `healthy`；Arch → Mac KA2 `lease:3000` 到期收 `degraded`，`trust remove` KA2 后 KA1 立即收 `healthy`（`"presence lease removed"`），KA2 连接立即断开（4078 ms）。

**结束状态与脱敏检查**
- 两台已安装服务已恢复运行（安装二进制仍为 `ded78db`，未重装）：
  - Mac LaunchAgent `state = running`，pid `47559`，`runs = 1`，只监听 `10.0.0.2:7443` / `192.168.100.169:7443`；
  - Arch `ws-daemon.service` `active (running)`，Main PID `1103615`，`NRestarts=0`，只监听 `10.0.0.3:7443` / `192.168.100.130:7443`。
- 全部基线文件 sha256 与测前逐字节一致：Mac `sunshine.conf`（`09ce4e90…`）/ `daemon.toml`（`c6254618…`）/ `trust.toml`（`1b08ab0c…`）；Arch `sunshine.conf`（`131fab4c…`）/ `daemon.toml`（`27954916…`）/ `trust.toml`（`1b08ab0c…`）/ `Moonlight.conf`（`2288784b…`）。
- 两台 `trust list` 为空；无残留来源记录或强制项回滚记录；Mac Sunshine 客户端仅剩 `ROG`、`GET /api/pin` 为 0；Arch `sunshine_state.json` 未动；端口锁与测试锁均已释放。
- 脱敏检查（规则 8）：Mac `/tmp/ws-r2b9/`、Mac 服务日志与 Arch `~/ws-r2b9/` 中，Sunshine 管理凭据值、所用测试 PIN、配对握手字段命中均为 0。

**失败项与待现场**
- **失败项**：无。
- **待现场**：无新增。仍是 Mac `0x60` 读回、虚拟屏画面目视确认，以及验收 9 Mac 真机熄屏 → 唤醒（排在 R2 最后）。

### 2026-12-01 · 第十批：审查第 4 轮整改

范围：按「代码审查 · 第 4 轮」的判定修第 3、4、5、6、7 条，并在 Mac 上用 release 构建实测第 3 条。第 1、2 条不采纳，未动；本批不做同类自查。起点 `d362292`，未 push。证据：Mac `/tmp/ws-r2b10/`，Arch `~/ws-r2b10/`。

**提交**（按条目单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `df6ad84` | #7 | `service.rs` `end_session_outcome` 错误文案改为 `"Sunshine did not confirm that the stream session ended"` |
| `05da069` | #5 | `service.rs` 初始化期间被取消且 API 初始化失败时保留 `pair_cancelled`，复用清理未确认提示 |
| `5cb0f65` | #6 | `sunshine/pairing.rs` 两个截止分支的 `unconfirmed` 均改为 `matches.len().saturating_sub(deleted)` |
| `ea17eee` | #4 | `rpc/host.rs` `gsd_suspend_enabled` 改为任一已知启用挂起报 `true`、两项均 `nothing` 才报 `false`、其余省略 |
| `34ea649` | #3 | `sunshine/log.rs` + `capture.rs` 物理屏确认只按最近一次有效选择判断，最近选择无法确认走现有 `Unknown` 路径不重启 |

- **逐提交门禁**：5 个代码提交（`df6ad84`..`34ea649`）均在 Mac 与 Arch 分别单独通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`（Arch 通过 `git archive` + `tar -m` 解包逐个检查，5/5 rc 0；Mac `per-commit-mac.txt`、Arch `per-commit-arch.txt`）。

**逐条：改法 / 测试 / 修复前是否失败**
- **#3 物理屏确认按最近一次有效选择判断**（`34ea649`，`sunshine/log.rs`、`capture.rs`）：新增 `last_selected_display` 取最近一次 `Configuring selected display (N) to stream` 及其后日志切片，`available_display_names` 取最后一次设备枚举列表；`confirm_selected_display` 仅当最近一次选择指向别的编号时返回 `OtherSelected(last_id)`，并只在该次选择之后的切片检查 `has_capture_failure`（捕获失败走现有 `Unknown` 路径返回未确认、不重启）。
  - 测试：`sunshine::log::tests::confirm_selected_display_uses_latest_selection`、`capture::tests::verify_or_restart_uses_latest_selection_and_skips_restart_on_e2_fallback`（按 `rounds/round-00/E2-virtual-display.md:101` 构造先选 `11` 后切回 `3` 的日志）。
  - 修复前：两项均失败（`left: Err(OtherSelected(11)), right: Ok(())`；`capture` 侧重启次数 `left: 1, right: 0`）。
- **#4 `gsd_power_suspend_user` 部分未知聚合**（`ea17eee`，`rpc/host.rs`）：`gsd_suspend_enabled` 改为 `(Some(v), _) | (_, Some(v)) if v != "nothing" => Some(true)`，`(Some("nothing"), Some("nothing")) => Some(false)`，其余返回 `None` 省略字段。
  - 测试：`rpc::host::tests::gsd_suspend_aggregation_handles_partial_unknown`（Arch 运行，覆盖 `(Some("nothing"), None)`、`(None, Some("nothing"))`、`(Some("suspend"), None)` 等全部组合）。
  - 修复前：失败（Arch：`left: Some(false), right: None`）。
- **#5 初始化期间取消且 API 初始化失败的清理提示**（`05da069`，`service.rs`）：`handle_pair_begin_with_api` 中 `init_api().await` 失败且 `slot.is_cancelled()` 时，复用清理未确认提示短语（`"pending sessions may remain unconfirmed"`）并打 `warn!`，错误码仍为 `pair_cancelled`。
  - 测试：`service::tests::pair_cancel_during_api_init_cancels_pairing` 新增 API 初始化失败分支断言。
  - 修复前：失败（`must report unconfirmed cleanup when API init fails after cancel, got: pairing cancelled`）。
- **#6 清理超时 `unconfirmed` 计数**（`5cb0f65`，`sunshine/pairing.rs`）：抽 `delete_all_report` 返回 `(Cleanup, usize)`，循环入口和 `timeout_at` 两个截止分支均改用 `matches.len().saturating_sub(deleted)`。
  - 测试：`sunshine::pairing::tests::delete_all_timeout_unconfirmed_counts_prior_failures`（覆盖两个截止分支前序 DELETE 返回 500 的场景）。
  - 修复前：失败（`left: 2, right: 3`）。
- **#7 `end_session` 未确认错误文案**（`df6ad84`，`service.rs`）：`end_session_outcome(false)` 文案由 `"Sunshine did not end the session (status: false)"` 改为 `"Sunshine did not confirm that the stream session ended"`。
  - 测试：`service::tests::end_session_status_false_is_error` 更新断言并明确禁止含 `"status: false"`。
  - 修复前：失败（`unexpected message: Sunshine did not end the session (status: false)`）。

**门禁（`34ea649`）**
- 两台机器均持测试锁跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：371 个测试（`ws-daemon` 175 + 16；`Z-mac-validate.txt`）。
  - Arch：359 个测试（`ws-daemon` 164 + 15；`~/ws-r2b10/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。
- 规则 2 自查：`grep -rn "/api/apps/close" crates/` 仍仅命中 `crates/ws-daemon/src/sunshine/session.rs:7`。

**第 3 条 Mac 真机实测**（HEAD `34ea649` release 构建；持 `~/.ws-dev-7443.lock`；证据 `f3-mac.txt`）
- 测前 `sunshine.conf` sha256 `09ce4e90…`，Sunshine PID `47117`。备份 `~/.config/sunshine/sunshine.log` 后追加 E2 演进记录：2 行 `Configuring selected display (11) to stream`，随后 `Configuring selected display (3) to stream` 与 `SCCapture stream configured: 3840x2160 @ 60 fps`。
- 启动测试 daemon（日志确认 `sunshine managed: enforce confirmed live`），首次调用 `wsc_dev --identity ~/.cache/ws-dev/r2b8/k1.pem --peer <mac_id> --addr 10.0.0.2:7443 capture:physical`：
  - 返回 `ok DisplayEnsureCaptureTarget(EnsureCaptureTargetResult { target: Physical, display_id: "3" })`（25 ms），**Sunshine PID 保持 `47117` 未变**；
  - 新连接快照包含 `capture_target`，`sunshine.conf` sha256 仍为 `09ce4e90…`。
- 测后已将 `sunshine.log` 按字节还原（sha256 与备份一致），测试信任已删除，Mac LaunchAgent 已恢复运行（pid `53844`，`state = running`），Arch `ws-daemon.service` 保持运行（Main PID `1103615`，`NRestarts=0`），端口锁与测试锁全释放，脱敏检查凭据命中 0。

**失败项与待现场**
- **失败项**：无。
- **待现场**：无新增。仍是 Mac `0x60` 读回、虚拟屏画面目视确认，以及验收 9 Mac 真机熄屏 → 唤醒（排在 R2 最后）。

### 2026-12-01 · 第十一批：审查第 5 轮整改

范围：只修「代码审查 · 第 5 轮」第 2 条（1 处 P2）。第 1 条不采纳未动；不做同类自查；未碰两台已安装服务，不需要真机实测。起点 `978afe4`，未 push。证据：Mac `/tmp/ws-r2b11/`，Arch `~/ws-r2b11/`。

**提交**
- `3397736` `round-02: review-5 #2 same-display retry after failure stays unconfirmed`（改 `crates/ws-daemon/src/sunshine/log.rs` 与 `crates/ws-daemon/src/capture.rs` 单测）。

**改法 / 测试 / 修复前是否失败**
- **改法**：`sunshine/log.rs` 的 `last_selected_display` 增加返回上一次选择的编号及两次选择之间的日志切片（`LastSelection`）；`confirm_selected_display` 新增判定：当最近一次选择之后的日志切片为空（`after.trim().is_empty()`）且同一块屏的前一次选择与本次选择之间出现捕获失败（`has_capture_failure`）时，返回 `Err(ConfirmError::CaptureFailed)`，由 `capture.rs` 的 `VerifyOrRestart` 沿现有 `Unknown` 路径返回未确认、不重启。其他情况行为不变。
- **测试**：
  - `sunshine::log::tests::same_display_retry_after_failure_stays_unconfirmed_until_result`（枚举 `3` → 选择 `3` → `Video setup failed.` → 再次选择 `3` 且无后续结果 → 断言 `Err(ConfirmError::CaptureFailed)`；对照：再次选择 `3` 后出现 `SCCapture stream configured: 3840x2160 @ 60 fps` → 断言 `Ok(())`）；
  - `capture::tests::verify_or_restart_same_display_retry_after_failure_does_not_confirm_or_restart`（同上序列断言返回 `Unconfirmed` + `ConfirmState::Unknown` 且重启次数 0；对照出现成功标记后确认且重启次数 0）。
- **修复前**：两项均失败（`log` 侧 `left: Ok(()), right: Err(CaptureFailed)`；`capture` 侧 `called Result::unwrap_err() on an Ok value: ()`）。

**门禁（`3397736`）**
- 提交单独通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`。
- 两台机器均持测试锁跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：373 个测试（`ws-daemon` 177 + 16；`Z-mac-validate.txt`）。
  - Arch：360 个测试（`ws-daemon` 165 + 15；`~/ws-r2b11/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。

### 2026-12-01 · 第十二批（R2 收尾）：重装服务、服务形态补测、跨机冒烟、Mac 真机熄屏 → 唤醒

范围：第 6 轮审查 0 findings 后执行收尾。本批未改任何产品代码（`crates/`、`extras/` 均未动），所装代码对应提交 `0c5a9a9`（与 `ff439b0` / `3397736` 代码完全一致）。证据：Mac `/tmp/ws-r2b12/`，Arch `~/ws-r2b12/`。

**1. 两台机器重装最终版服务（`0c5a9a9` release）**
- **Mac**（持 `~/.ws-dev-7443.lock`，按第五批升级步骤；证据 `upgrade-mac.txt`）：
  - 在临时目录用原自签 P12（`~/.config/workstation-hub-dev/signing/`）经 `extras/macos-bundle/sign.sh` 签名并 `codesign --verify --strict --verbose=2` 通过：`Identifier=dev.workstationhub.daemon`、`flags=0x10000(runtime)`、`designated => identifier "dev.workstationhub.daemon" and certificate leaf = H"75b58a98…"`、`CDHash=20ac4a30…`。
  - 旧版移至 `~/Applications/WorkStationDaemon.app.bak`（sha256 `83824fd7…`）留作回滚，新版就位后 `launchctl bootstrap` 重载 LaunchAgent（plist 未变）。
  - 二进制 sha256：未签名构建产物 `dcb57e882a98fbb0575664f6119a34899cd6c51e4260798f9770661390bf5ec0`，签名安装版 `828616e52812e5540b6d2b4fbae12d17268d4a1bb055c412f76cde12921e477f`。
  - 状态与监听：`launchctl print gui/$UID/dev.workstationhub.daemon` 为 `state = running`（重装时 pid `60112`，步骤 4 测后恢复为 pid `61240`，`runs = 1`，`last exit code = (never exited)`）；`lsof -nP -iUDP:7443` 仅监听 `10.0.0.2:7443`、`192.168.100.169:7443`；`ws.sock` 为 `srw-------`；日志输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。
- **Arch**（持 `~/.ws-dev-7443.lock`，按第五批升级步骤；证据 `upgrade-arch.txt`）：
  - 装入 `~/.local/lib/workstation-hub/0.1.0-0c5a9a9/ws-daemon`，`current` 原子切换指向 `0.1.0-0c5a9a9`，旧目录 `0.1.0-ded78db`（sha256 `bf4262b2…`）原样保留。
  - 二进制 sha256：`96f195b9d932780f99712d6225da035d3eaed01c08a56baa12f4ce934f79eae5`（与构建产物一致）。
  - 状态与监听：`systemctl --user status ws-daemon` 为 `active (running)`（Main PID `1131592`，`NRestarts=0`）；`ss -ulpn` 仅监听 `10.0.0.3:7443`、`192.168.100.130:7443`；`$XDG_RUNTIME_DIR/workstation-hub/ws.sock` 为 `srw-------`；journal 输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。

**2. Mac 已安装服务形态采集补测**（Arch 测试客户端 `ka1` → Mac 已安装服务 `192.168.100.169:7443`，经 UDS 加/删信任；证据 `service-capture-and-smoke.txt`）
- 测前 `sunshine.conf` sha256 `09ce4e90…`，Sunshine PID `47117`。
- `capture:virtual` #1：返回 `{ target: Virtual, display_id: "62" }`（1744 ms），发出 `event.display_changed`（含虚拟屏），Sunshine PID `47117 → 60635`，日志确认 `Configuring selected display (62) to stream`，`sunshine.conf` 写入 `output_name = 62`，来源记录 `sunshine-output-name-owned.toml` 为 `"62"`。
- `capture:virtual` #2（幂等）：返回 `{ Virtual, "62" }`（37 ms），Sunshine PID 保持 `60635`。
- `capture:physical` #1：返回 `{ target: Physical, display_id: "3" }`（1407 ms），发出 `event.display_changed`（仅剩物理屏），Sunshine PID `60635 → 60656`，日志确认 `Configuring selected display (3) to stream`，`output_name` 与来源记录均已清除。
- `capture:physical` #2（幂等）：返回 `{ Physical, "3" }`（28 ms），Sunshine PID 保持 `60656`。
- 测后：`sunshine.conf` sha256 回到 `09ce4e90…`（与测前逐字节一致）；`system_profiler SPDisplaysDataType` 无虚拟屏残留（0）；Mac LaunchAgent 全程未重启（pid `60112`，`runs = 1`）。

**3. 跨机冒烟（双向四地址，全部打到已安装服务；证据 `service-capture-and-smoke.txt`）**
- Arch → Mac（`10.0.0.2:7443` 与 `192.168.100.169:7443`）：`host.info`（`macOS 27.2.1 (26B131)` / `aarch64`）、`display.list`（`xmi27a1-9a5e19b758511d6b` HDMI）、`sunshine.status`（`2026.1128.53041` / `videotoolbox` / `Sck`）全过。
- Mac → Arch（`10.0.0.3:7443` 与 `192.168.100.130:7443`）：`host.info`（`Arch Linux (kernel 7.3.6-arch1-2)` / `x86_64`）、`display.list`（`[]`）、`sunshine.status`（`2026.1128.53041` / `vaapi` / `Kms`）全过。
- 测后两台经 UDS `trust remove` 清理测试客户端，两台 `trust list` 为空，服务均无重启。

**4. Mac 真机熄屏 → 唤醒（验收 9 最后剩余项；证据 `mac-sleep-wake.txt`）**
- 方式：持 `~/.ws-dev-7443.lock`，`launchctl bootout` 停掉已安装服务；在 `/tmp/ws-r2b12/fake-home/` 下建临时 `daemon.toml` 副本（`allow_remote_display_sleep = true`、`sunshine.manage = false`），以 `HOME=/tmp/ws-r2b12/fake-home target/release/ws-daemon run` 启动临时 daemon；**真实 `daemon.toml` 未改动**（测前测后 sha256 均为 `c6254618…`）。
- 两次调用返回（Arch `ka1` → Mac 临时 daemon `192.168.100.169:7443`）：
  - `policy.exec_action display_sleep` → `ok PolicyExecAction(ExecActionResult)`（35 ms）；
  - 等 3 s 后立刻调用 `policy.exec_action display_wake` → `ok PolicyExecAction(ExecActionResult)`（2002 ms）；未触发 `caffeinate` 兜底。
- 显示电源状态与锁屏状态对比：
  - `pmset -g log` 时间线清晰记录熄灭与点亮：
    - `20:57:32 Notification: Display is turned off`（`display_sleep` 触发后 0 s 内熄灭，未自动点亮）；
    - `20:57:36 Assertions: PID 61088(ws-daemon) Created UserIsActive "ws-daemon display_wake"` → `20:57:36 Notification: Display is turned on`（`display_wake` 立刻唤醒）；
    - `20:57:38 Assertions: PID 61088(ws-daemon) Released UserIsActive "ws-daemon display_wake"`（2 s 后正常释放断言）。
  - 注：Apple Silicon（M4）上 `pmset -g powerstate` / `ioreg` 中的 `IOMobileFramebufferShim` 驱动态三阶段均为 `1 USEABLE` / `CurrentPowerState = 1`，实际显示开关以 `pmset -g log` 的 `Display is turned off` / `Display is turned on` 为准（与 R0 E2 §④ 记录一致）。
  - 锁屏状态：测前无人值守桌面即处于锁屏（`IOConsoleLocked = true`、`CGSSessionScreenIsLocked = true`），测后保持不变，未阻塞后续命令，未新增现场项。
- 收尾：临时 daemon 已停止、`/tmp/ws-r2b12/fake-home` 已删；Mac 已安装服务已 `launchctl bootstrap` 恢复运行（pid `61240`，`state = running`），锁已释放，脱敏检查凭据命中 0。

### 2026-12-01 · 第十三批：PR 自动审查整改

范围：只修「代码审查 → PR 自动审查」采纳的第 1、2、3、4 条（2 high + 2 P2）；第 5、6 条不采纳，未动；不做同类自查。起点 `f9e6dfb`，未 push。证据：Mac `/tmp/ws-r2b13/`，Arch `~/ws-r2b13/`。

**提交**（按条目单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `102a9ff` | #4 | `service.rs`：`trust remove` 同步取消该 `host_id` 的在途配对（复用 `pair_cancel` 路径 + `reserve` 后信任复核竞态护栏） |
| `62c8e3a` | #3 | `sunshine/mod.rs`、`platform/{macos,linux}/sunshine.rs`：生成/写入管理凭据前先检查 Sunshine 运行态，未运行返回 `SunshineUnavailable` |
| `614cba0` | #2 | `sunshine/conf.rs`：读写入口先解析 `sunshine.conf` 符号链接，在真实目标目录原子替换并保留符号链接 |
| `1aeaf55` | #1 | `sunshine/conf.rs`、`capture.rs`：首次接管 `output_name` 前原子保存原值（存在或不存在）进来源记录，物理模式仍不写该键，回滚恢复原值并保留用户后续编辑 |

- **逐提交门禁**：4 个代码提交（`102a9ff`..`1aeaf55`）均在 Mac 与 Arch 分别单独通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`（Arch 通过 `git archive` + `tar -xm` 逐个解包检查，4/4 rc 0）。

**逐条：改法 / 测试 / 修复前是否失败**
- **#4（high）`trust remove` 取消在途配对**（`102a9ff`，`crates/ws-daemon/src/service.rs`）：`TrustManager` 新增 `pairing: StdMutex<Option<Arc<PairingCoordinator>>>` 及 `attach_pairing`，`DaemonService::new` 将 `PairingCoordinator` 包装为 `Arc` 并绑定到 `TrustManager`；`TrustManager::remove` 移除 TLS 信任后立即调用 `pairing.pair_cancel(&id)`（复用 3 s 有界清理与清理未确认提示）；`handle_pair_begin_with_api` 在 `reserve` 后立即复核 `self.trust.is_trusted(&peer.host_id)`，防 `remove` 先于 `reserve` 的竞态窗口。
  - 测试：`service::tests::trust_remove_cancels_inflight_pairing_during_discovery`（A 进入发现阶段后 `trust.remove` → 断言返回 `ErrorCode::PairCancelled`、未调 `submit_pin`、`cancel_pairing` 删除挂起会话 1 次）。
  - 修复前：失败（撤销 A 后配对仍提交 PIN 并返回 `Ok(SunshinePairBegin(PairBeginResult))`）。
- **#3（P2）写入管理凭据前检查 Sunshine 运行态**（`62c8e3a`，`crates/ws-daemon/src/sunshine/mod.rs`、`crates/ws-daemon/src/platform/{macos,linux}/sunshine.rs`）：`SunshineHost` 新增 `is_running(&self) -> bool`（默认 `true` 供纯单测假宿主复用）；`MacSunshineHost` 实现为 `!self.running_processes().is_empty()`，`LinuxSunshineHost` 实现为带 `PROBE_COMMAND_TIMEOUT` 上界的 `systemctl --user is-active --quiet <unit>`；`ensure_admin_credentials` 在生成凭据与落盘前经 `spawn_blocking` 检查，未运行时直接返回 `SunshineError::SunshineUnavailable`。
  - 测试：`sunshine::tests::ensure_admin_credentials_returns_unavailable_without_starting_stopped_sunshine`（缺凭据且 `is_running() == false` → 断言返回 `SunshineUnavailable`、未写 `cred_file`、`set_credentials` 与 `restart` 调用均为 0）。
  - 修复前：失败（写入了 `cred_file` 并调用 `set_credentials`，返回 `Host(Command("must not be called"))`）。
- **#2（P2）`sunshine.conf` 符号链接保护**（`614cba0`，`crates/ws-daemon/src/sunshine/conf.rs`）：新增 `resolve_conf_target`（普通文件/不存在原样返回；符号链接优先 `canonicalize`，悬空链接最多 16 跳 `read_link` 解析）与统一 `write_conf_atomic`（在真实目标目录保留原权限原子替换）；`SunshineConf::read`、`read_conf_or_empty`、`enforce`、`rollback`、`set_output_name`、`remove_owned_output_name` 全部切到该路径。
  - 测试：`sunshine::conf::tests::symlink_conf_preserved_across_enforce_output_name_and_rollback`（跨目录符号链接依次执行 `enforce` → `set_output_name(Some/None)` → `remove_owned_output_name` → `rollback`，断言全程保留符号链接、目标内容逐字节恢复且保留 `0640` 权限）。
  - 修复前：失败（`enforce` 后 `sunshine.conf must remain a symlink after enforce`）。
- **#1（high）首次接管 `output_name` 前保存原值并在回滚恢复**（`1aeaf55`，`crates/ws-daemon/src/sunshine/conf.rs`、`crates/ws-daemon/src/capture.rs`）：`sunshine-output-name-owned.toml` 升级为结构化 `OutputNameRecord { output_name: Option<String>, original: Option<OriginalValue> }`；`record_owned_output_name` 首次接管前原子捕获原有 `output_name` 行（或 `present = false`），二次接管不覆盖 `original`；`capture.rs::ensure_physical` 在清键前调 `snapshot_original_output_name_if_present` 覆盖直接切物理屏的路径；物理模式仍执行 `set_output_name(None)` 不写该键，`clear_owned_output_name` 若 `original.present == true` 则保留 `original` 仅置 `output_name = None`，否则删文件；`rollback` 校验当前 `output_name == output_rec.output_name`（用户接管后手改的值予以保留并报冲突），未改则按 `original` 恢复原行或删键，最后清掉记录文件。
  - 测试：`output_name_rollback_restores_original_value_after_virtual_and_physical`、`output_name_rollback_keeps_absent_when_originally_absent`、`output_name_rollback_keeps_user_edit_after_takeover`。
  - 修复前：3/3 全部失败（原值 `5` 回滚 `restored: []`；原本无值直接回滚 `restored: []`；用户编辑冲突 `conflicts: []`）。

**门禁（`1aeaf55`）**
- 两台机器均持 `~/.ws-dev-test.lock` 跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：379 个测试（`ws-daemon` 183 + 16；`/tmp/ws-r2b13/Z-mac-validate.txt`）。
  - Arch：366 个测试（`ws-daemon` 171 + 15；`~/ws-r2b13/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。
- 规则 2 自查：`grep -rn "/api/apps/close" crates/` 仍仅命中 `crates/ws-daemon/src/sunshine/session.rs:7`。

**Mac 真机实测（HEAD `1aeaf55` release 构建；持 `~/.ws-dev-7443.lock`；证据 `/tmp/ws-r2b13/daemon*.log`）**
1. **#1 `output_name` 原值保留与回滚**：
   - 备份 `sunshine.conf`（sha256 `09ce4e90…`）并手动追加 `output_name = 3` → 启动测试 daemon（pid `75181`，启动日志 `output_name not written by ws-daemon (or still online); left untouched`，未误删用户原值）；
   - `capture:virtual` → `{ target: Virtual, display_id: "63" }`（1694 ms），`sunshine.conf` 写入 `output_name = 63`，`sunshine-output-name-owned.toml` 写入 `output_name = "63"` 与 `[original] present = true / value = "3" / line = "output_name = 3"`；
   - `capture:physical` → `{ target: Physical, display_id: "3" }`（1662 ms），`sunshine.conf` 不含 `output_name` 键（物理模式不写该键），来源记录已清掉 `output_name` 字段并保留 `[original]`；
   - `target/release/examples/wsd_dev sunshine rollback` → `rollback: ok restored=1 conflicts=0`，`sunshine.conf` 恢复 `output_name = 3`，来源记录已删除；
   - 测后按字节还原 `sunshine.conf`，sha256 回到 `09ce4e90…`。
2. **#4 `trust remove` 取消发现阶段在途配对**：
   - 测前 `wsd_dev sunshine pending` 为 `count: 0`、`clients: 1 (ROG)`；Arch 测试客户端 `ka1` 向 Mac `192.168.100.169:7443` 发起 `pair-begin:arch-r2b13:15` 进入发现阶段，同时在 Arch 启动 `moonlight pair 192.168.100.169 --pin <PIN>`；
   - 在发现阶段窗口（连接后 +511 ms，`GET /api/pin` 刚出现 `count: 1`）从 Mac 本机执行 `ws-daemon trust remove <ka1>`：
     - daemon 日志依次输出 `trust remove spki=60a5207c` → `peer disconnected` → `pairing discovery cleanup branch="cancelled" cleanup_count=1` → `rpc method=sunshine.pair_begin peer=60a5207c connection_id=1 outcome=PairCancelled elapsed_ms=555`（全程未调用 `submit_pin`）；
     - 测后 `wsd_dev sunshine pending` 为 `count: 0`（无孤儿会话），`wsd_dev sunshine clients` 仍仅剩 `ROG`，日志 PIN 检索命中 0，Arch `Moonlight.conf` 已还原（sha256 `2288784b…`）。

**重装两台已安装服务（`1aeaf55` release）**
- **Mac**（持 `~/.ws-dev-7443.lock`，原自签 P12 经 `extras/macos-bundle/sign.sh` 签名并 `codesign --verify --strict --verbose=2` 通过：`Identifier=dev.workstationhub.daemon`、`flags=0x10000(runtime)`、`certificate leaf = H"75b58a98…"`、`CDHash=603927cb…`）：
  - 旧版 `0c5a9a9`（sha256 `828616e5…`）移至 `~/Applications/WorkStationDaemon.app.bak` 留作回滚；新版未签名构建产物 sha256 `006321be684f4eb71c510d49695e7b30420a7e082d68c67625fcbe3041e2b36f`，签名安装版 sha256 `2644eb03858e2afc50de4d89c005154b0977e8c21eae8ec37a8d26e6998f0dd2`。
  - `launchctl print gui/$UID/dev.workstationhub.daemon` 为 `state = running`（pid `76673`，`runs = 1`，`last exit code = (never exited)`）；`lsof -nP -iUDP:7443` 仅监听 `10.0.0.2:7443`、`192.168.100.169:7443`；`ws.sock` 为 `srw-------`；日志输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。
- **Arch**（持 `~/.ws-dev-7443.lock`）：
  - 装入 `~/.local/lib/workstation-hub/0.1.0-1aeaf55/ws-daemon`（目录 `0700`、二进制 `0755`），`current` 原子切换指向 `0.1.0-1aeaf55`，旧目录 `0.1.0-0c5a9a9`（sha256 `96f195b9…`）与 `0.1.0-ded78db` 保留。
  - 二进制 sha256：`2684e7a52581ce91c62b50fabd3c1f7f1ce0453719bc09c5175a6b487ba5b060`（与构建产物一致）。
  - `systemctl --user show ws-daemon` 为 `ActiveState=active` / `SubState=running`（Main PID `1168468`，`NRestarts=0`）；`ss -ulpn` 仅监听 `10.0.0.3:7443`、`192.168.100.130:7443`；`$XDG_RUNTIME_DIR/workstation-hub/ws.sock` 为 `srw-------`；journal 输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。
- **收尾核对**：两台 `trust list` 为空；全部基线文件 sha256 与测前逐字节一致（Mac `sunshine.conf` `09ce4e90…` / `daemon.toml` `c6254618…` / `trust.toml` `1b08ab0c…`；Arch `sunshine.conf` `131fab4c…` / `daemon.toml` `27954916…` / `trust.toml` `1b08ab0c…` / `Moonlight.conf` `2288784b…`）；无残留来源记录 / 强制回滚记录 / 虚拟屏；双机日志与证据脱敏命中均为 0。（注：本批误用普通文件锁并遗留 `~/.ws-dev-*.lock`，已由总监督清理，第十四批起全部改回约定目录锁 `mkdir`/`rmdir` + `trap EXIT`。）

### 2026-12-01 · 第十四批：审查第 7 轮整改

范围：只修「代码审查 · 第 7 轮」采纳的第 2、4、6 条（2 处 P2 + Mac 补测）；第 1、3、5 条未动；不做同类自查。起点 `9a388b7`，未 push。所有锁均使用约定目录锁（`mkdir` / `rmdir` + `trap EXIT`）。证据：Mac `/tmp/ws-r2b14/`，Arch `~/ws-r2b14/`。

**提交**（按条目单独提交）

| 提交 | 条目 | 内容 |
|---|---|---|
| `223c5b9` | #2 | `sunshine/conf.rs`、`capture.rs`：每次修改 `sunshine.conf` 只解析一次符号链接目标，读取、保存原值、原子替换共用同一路径 |
| `ce6331a` | #4 | `sunshine/conf.rs`：回滚判为 `output_name` 冲突时保留原值记录，不删除 |

- **逐提交门禁**：2 个代码提交（`223c5b9`、`ce6331a`）均在 Mac 与 Arch 分别单独通过 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`（Arch 经 `git archive | tar -xm` 逐个解包检查，2/2 rc 0）。

**逐条：改法 / 测试 / 修复前是否失败**
- **#2（P2）单次解析 `sunshine.conf` 目标路径**（`223c5b9`，`crates/ws-daemon/src/sunshine/conf.rs`、`crates/ws-daemon/src/capture.rs`）：抽 `read_target_or_empty` / `write_target_atomic` 直接操作已解析路径；`enforce`、`rollback`、`set_output_name`、`remove_owned_output_name` 及新增供 `capture.rs` 调用的 `apply_virtual_output_name` / `apply_physical_output_name` 均只在入口调用一次 `resolve_conf_target`，读取、保存原值、原子写回共用同一个 `target`；并为内部 `*_with_hook` 提供写入前注入点。
  - 测试：`sunshine::conf::tests::symlink_retarget_between_read_and_write_does_not_overwrite_new_target`（在读完 A、写盘前将符号链接改指 B，覆盖 `enforce`、`set_output_name`、`remove_owned_output_name`、`apply_virtual_output_name`、`apply_physical_output_name`、`rollback`，断言新目标 B 字节完全未变、更新落回 A）。
  - 修复前：失败（`enforce must not overwrite retargeted symlink destination B`，B 被基于 A 生成的配置覆盖）。
- **#4（P2）回滚判为冲突时保留原值记录**（`ce6331a`，`crates/ws-daemon/src/sunshine/conf.rs`）：`rollback_with_hook` 记录 `output_name_conflict`，仅在 `!output_name_conflict` 时删除 `paths.output_name_record`；同步更新既有 `output_name_rollback_keeps_user_edit_after_takeover` 断言冲突时保留记录。
  - 测试：`sunshine::conf::tests::output_name_rollback_keeps_record_on_conflict_after_partial_physical_switch`（原有 `output_name = 5   # side` → 切虚拟屏 `62` → 模拟配置已清键但来源记录仍是 `62` 时执行 `rollback` → 断言 `conflicts == ["output_name"]`、`output_name_record` 仍在且原值 `5` 完整可读）。
  - 修复前：失败（`output_name rollback record must be preserved on conflict`）。
- **#6（P2）Mac 补测：Sunshine 已停止且本地缺托管凭据时的首次托管**（只在 Mac 上测，未在 Arch 上测；HEAD `ce6331a` release 构建；持目录锁 `~/.ws-dev-7443.lock`；证据 `/tmp/ws-r2b14/test6-daemon.log`）：
  - 测前备份 `sunshine-admin.cred`（sha256 `1b25e963…`）移至 `/tmp/ws-r2b14/sunshine-admin.cred.bak`，确认原路径不存在；`SIGTERM` 停止 Sunshine（pid `76299` → `<none>`）；
  - `target/release/examples/wsd_dev sunshine ensure-creds` → `rc=1 out=error: Sunshine admin API unavailable`（`SunshineUnavailable`）；
  - 启动测试 `target/release/ws-daemon run` → 日志输出 `WARN ws_daemon::run: sunshine manage chain failed; capture control unavailable error=Sunshine admin API unavailable`；
  - 断言全过：未生成 `sunshine-admin.cred`（`cred_file_exists_after_test: false`），Sunshine 仍停止（`sunshine_pids_after_test: <none>`）；
  - 测后恢复 `sunshine-admin.cred`（sha256 `1b25e963…`、权限 `0600`），`/usr/bin/open -g /Applications/Sunshine.app` 重启 Sunshine（pid `88139`，`wsd_dev sunshine status` 确认 `api_ok: true`、`conf_enforced: true`、`live_enforced: Some(true)`），加载重装版 `ce6331a` LaunchAgent 日志确认 `INFO ws_daemon::run: sunshine managed: enforce confirmed live`。

**门禁（`ce6331a`）**
- 两台机器均持目录锁 `~/.ws-dev-test.lock` 跑完整 `scripts/validate.sh`，7 步全过：
  - Mac：381 个测试（`ws-daemon` 185 + 16；`/tmp/ws-r2b14/Z-mac-validate.txt`）。
  - Arch：368 个测试（`ws-daemon` 173 + 15；`~/ws-r2b14/Z-arch-validate.txt`），差额为 macOS 专有测试。
- Windows 交叉检查：`cargo check -p ws-daemon --target x86_64-pc-windows-msvc --locked` 通过。

**重装两台已安装服务（`ce6331a` release）**
- **Mac**（持目录锁 `~/.ws-dev-7443.lock`，原自签 P12 经 `extras/macos-bundle/sign.sh` 签名并 `codesign --verify --strict --verbose=2` 通过：`Identifier=dev.workstationhub.daemon`、`flags=0x10000(runtime)`、`CDHash=53167488…`）：
  - 旧版 `1aeaf55`（sha256 `2644eb03…`）移至 `~/Applications/WorkStationDaemon.app.bak`；新版未签名产物 sha256 `2602591ec27e0357a75cb2fdc95d1baa2653fc28799b2875a2f6fd063758b782`，签名安装版 sha256 `2b28008a2ab8e4d245726fb2e72d6f3c55348e5209c6fed0687af1bba8f31df4`。
  - `launchctl print gui/$UID/dev.workstationhub.daemon` 为 `state = running`（pid `88158`，`runs = 1`，`last exit code = (never exited)`）；`lsof -nP -iUDP:7443` 仅监听 `10.0.0.2:7443`、`192.168.100.169:7443`；`ws.sock` 为 `srw-------`；日志输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。
- **Arch**（持目录锁 `~/.ws-dev-7443.lock`）：
  - 装入 `~/.local/lib/workstation-hub/0.1.0-ce6331a/ws-daemon`（目录 `0700`、二进制 `0755`），`current` 原子切换指向 `0.1.0-ce6331a`，旧目录 `0.1.0-1aeaf55`（sha256 `2684e7a5…`）、`0.1.0-0c5a9a9`、`0.1.0-ded78db` 保留。
  - 二进制 sha256：`1fadeb6c03d57f2336c311b13c3b227ea4c14a040aa59727c213d500cf4e83cd`（与构建产物一致）。
  - `systemctl --user show ws-daemon` 为 `ActiveState=active` / `SubState=running`（Main PID `1193738`，`NRestarts=0`）；`ss -ulpn` 仅监听 `10.0.0.3:7443`、`192.168.100.130:7443`；`$XDG_RUNTIME_DIR/workstation-hub/ws.sock` 为 `srw-------`；journal 输出 `sunshine managed: enforce confirmed live`，凭据检索命中 0。
- **收尾与锁核对**：两台 `trust list` 为空；全部基线文件 sha256 与测前一致；双机日志与证据脱敏命中均为 0；两台 `ls -d ~/.ws-dev-*.lock` 均无匹配（Mac `no matches found`，Arch `No such file or directory`），零锁残留。

### 现场批次 · 2026-12-01 所有者在场

R2 以 `--merge` 合入 `main`（合并提交 `5061cb5`）后，所有者在工位完成验收 5 后半实测（由总监督在 Mac 上执行 `target/release/examples/wsd_dev`，代码为 `f14728d`）：
- **Mac 是当前源（HDMI）**：`ddc read xmi27a1-9a5e19b758511d6b 0x60` 连续两次返回 `value: 17 max: 22`，`0x10` 读到 `76`。
- **OSD 切到 USB‑C（ROG）后**（22:36–22:37）：连续读 `0x60` 7 次，全部返回 `error: invalid DDC reply`（`rc=1`），无一次返回错误值。
- **OSD 切回 HDMI 后**（22:38）：`0x60` 两次均返回 `17`，`0x10` 返回 `76`。
- **结论与落地**：符合 02 对 `active_only` 的定义（本机是当前源时可靠，读失败即可判定本机不是当前源；R0 E13 用 `m1ddc` 读到随机值系未校验应答所致）。已在分支 `round-02-readback` 按规则 4 同步更新 02 契约（`bc5d03f`）与 `ws-daemon` 平台标注及单测（`c1c1071`），验收 5 改为**通过**。

**留在机器上的东西及卸载 / 回滚命令**
- **Mac（Mac mini M4）**：
  - 已安装服务（保留运行，`ce6331a`，pid `88158`）：`~/Applications/WorkStationDaemon.app`（备份旧版 `~/Applications/WorkStationDaemon.app.bak`，对应 `1aeaf55`）、`~/Library/LaunchAgents/dev.workstationhub.daemon.plist`、`~/Library/Logs/WorkstationHub/ws-daemon.log`。
  - 状态目录（`~/Library/Application Support/WorkstationHub/`，`0700`）：`daemon.toml`、`identity.pem`（`0600`）、`sunshine-admin.cred`（`0600`，保留不要删）、`trust.toml`（空）、`trust.toml.lock`、`ws.sock`（运行时 `srw-------`）。同目录旧仓库 `mac-lock-*` 未动。
  - 签名材料（仓库外）：`~/.config/workstation-hub-dev/signing/`（`0600`）。
  - 测试客户端密钥与证据目录：`~/.cache/ws-dev/r2b8/`、`/tmp/ws-r2b{8..14}/`（随时可 `rm -rf`）。
  - 回滚到上一版（`1aeaf55`）：
    ```sh
    launchctl bootout gui/$UID/dev.workstationhub.daemon
    mv ~/Applications/WorkStationDaemon.app ~/Applications/WorkStationDaemon.app.failed
    mv ~/Applications/WorkStationDaemon.app.bak ~/Applications/WorkStationDaemon.app
    launchctl bootstrap gui/$UID ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
    ```
  - 卸载服务：
    ```sh
    launchctl bootout gui/$UID/dev.workstationhub.daemon
    rm ~/Library/LaunchAgents/dev.workstationhub.daemon.plist
    rm -rf ~/Applications/WorkStationDaemon.app ~/Applications/WorkStationDaemon.app.bak ~/Library/Logs/WorkstationHub
    ```
- **Arch（Arch Linux 130）**：
  - 已安装服务（保留运行，`ce6331a`，Main PID `1193738`）：`~/.local/lib/workstation-hub/{0.1.0-ce6331a,0.1.0-1aeaf55,0.1.0-0c5a9a9,0.1.0-ded78db,current -> 0.1.0-ce6331a}`、`~/.config/systemd/user/ws-daemon.service`。
  - 状态目录（`~/.config/workstation-hub/`，`0700`）：`daemon.toml`、`identity.pem`（`0600`）、`sunshine-admin.cred`（`0600`，保留不要删）、`trust.toml`（空）、`trust.toml.lock`；运行期 socket `$XDG_RUNTIME_DIR/workstation-hub/ws.sock`（`srw-------`）。
  - 源码同步与证据目录：`~/ws-dev/`、`~/.cache/ws-dev/r2b8/`、`~/ws-r2b{8..14}/`（随时可 `rm -rf`）。
  - 回滚到上一版（`1aeaf55`，先设 `XDG_RUNTIME_DIR` 与 `DBUS_SESSION_BUS_ADDRESS`）：
    ```sh
    ln -s 0.1.0-1aeaf55 ~/.local/lib/workstation-hub/current.new
    mv -T ~/.local/lib/workstation-hub/current.new ~/.local/lib/workstation-hub/current
    systemctl --user restart ws-daemon
    ```
  - 卸载服务（不关原有 `Linger=yes`）：
    ```sh
    systemctl --user disable --now ws-daemon
    rm ~/.config/systemd/user/ws-daemon.service
    systemctl --user daemon-reload
    rm -rf ~/.local/lib/workstation-hub
    ```

## 现场批次（待所有者就绪，最终清单）

R2 全部 14 项验收中已完成 13 项完整通过及 1 项（验收 6）的功能通过；以下第 1 项已于 2026-12-01 完成，仅余第 2 项（可选目视确认）：

1. **Mac 读回 `0x60` 的可靠性（验收 5 后半，决定 Mac HDMI 输入的 `vcp_readback`）—— 已完成（2026-12-01）**
   - 实测（`target/release/examples/wsd_dev`，代码 `f14728d`）：
     1. Mac 为当前源（HDMI）：`ddc read xmi27a1-9a5e19b758511d6b 0x60` 连续两次 `value: 17 max: 22`，`0x10` 为 `76`。
     2. OSD 切到 USB‑C（ROG）后（22:36–22:37）：连读 7 次全部返回 `error: invalid DDC reply`（`rc=1`），无一次返回错误值。
     3. OSD 切回 HDMI（22:38）：`0x60` 两次均为 `17`，`0x10` 为 `76`。
   - 结论：Mac HDMI 这一路的 `vcp_readback` 改标为 **`active_only`**（`ws-daemon` 自实现 IOAVService 校验应答，非当前源稳定报错；区别于 R0 E13 中 `m1ddc` 返回随机值）。02 契约（`bc5d03f`）、`ws-daemon` 标注与单测（`c1c1071`）及验收表第 5 项均已同步。
2. **（可选）虚拟屏串流画面的目视确认（验收 6 的观感部分）**
   - 前提：有一台 moonlight 客户端能看画面（ROG）。
   - 步骤：Mac 运行 `wsd_dev capture-cycle` 的虚拟屏阶段时用 moonlight 连 Mac，确认画面是一块 1440×900（HiDPI）的空桌面；结束后确认回到物理屏。
   - 需要所有者做的：看画面并确认。

