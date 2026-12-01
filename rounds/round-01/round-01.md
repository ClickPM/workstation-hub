# Round 01 — 工程骨架 + `ws-proto` / `ws-core`

> 状态：已完成（2026-12-01，审查第 6 轮收口，经 PR #1 `--merge` 合入 `main`）　里程碑：M1-①　分支：`round-01`（独立 worktree，由 T3 建立，路径 `/Users/clcik/.t3/worktrees/workstation-hub/t3-dfb68cd0-45bc55f4e4bcb8ce`）　基线：`main` = `df6bcfb`　骨架提交（R2 分支点）= `82f40f5`（CI 三平台全绿于 `0c794d4`，2026-12-01）　PR：[#1](https://github.com/ClickPM/workstation-hub/pull/1)

## 角色（由所有者指定；空着就先问，不自选）

- 总监督：Claude（T3 主会话）/ Claude Opus 5.5（所有者指定 2026-12-01）：派发任务、判定审查结论、异常兜底；不写产品代码。
- 开发者（主会话）：Devin Fusion（Claude Opus 5.5 + SWE-2.1）/ `thought_level = xhigh`，经 T3 `delegate_task` 派发（所有者指定 2026-12-01）
- 审查者：Codex CLI / `gpt-6.2-sol`，`model_reasoning_effort = xhigh`，`codex exec -s read-only`（所有者指定 2026-12-01；只读由沙箱强制，模型独立于开发者）
- **额度受限时的替换**（所有者预先指定 2026-12-01）：开发者或审查者任一方因额度受限无法继续，替换为 Antigravity（`agy`）/ `gemini-4-neon`、`high`。两方同时落到 Gemini 时违反「审查模型独立于开发者」→ 停下等所有者。

## 目标

建起 Cargo workspace 与门禁（`validate.sh` + GitHub Actions + `cargo deny`），并按 02 § 一 / § 二实现 `ws-proto` 与 `ws-core`。验收以三项为准：
- `validate.sh` 与 CI 全绿；
- SPKI 校验器的负向测试全部拒绝；
- 故障注入下，Active 失效与 `via_host` 下线都在 ≤ 3 s 内降档到 Standby（E1 通过标准）。

## 前置

- Phase 0′：E1、E12、E15 已出结论（R0，2026-12-01）。spike 可参考，但**不拷贝进 `crates/`**（规则 11），尤其是 `rounds/round-00/spikes/e15-spki-verifier`、`e1-quic`。
- 机器：Mac mini（本机，主开发）、Arch 130（SSH `130`，Linux 构建、测试与跨机握手）。Windows 由 CI 的 Windows runner 构建。
- 上游钉版本（规则 5，本轮落 `pins/upstream.json`，取自 R0 实测）：
  - Rust `1.98.1`
  - Odin `dev-2026-11a`（`dev-2026-11-nightly:9a69916`）
  - `Capati/odin-imgui` `5402a80`（Dear ImGui 1.92.9b docking；完整提交号用 `git ls-remote` 解析后写入）
  - Sunshine `v2026.1128.53041`（官方预发布版，Team ID `F8XQ7XCN2R`）
  - moonlight-qt `v6.2.0`
  - V1 的 `moonlight-common-c` / FFmpeg 留空，V1 立项时补。
- **本轮是 R2 的上游**：骨架提交（交付物 A）一落地就通知总监督，R2 从这个提交分出。

## 裁定门

| # | 问题 | 推荐 | 备选 | 状态 |
|---|---|---|---|---|
| 1 | 开发者 / 审查者 | —（所有者指定） | — | 已裁定（2026-12-01），见「角色」 |
| 2 | rustls 加密后端 | **`ring`**（R0 spike 已用；许可证 Apache-2.0 AND ISC，过 `cargo deny`） | `aws-lc-rs`（`aws-lc-sys` 含 OpenSSL 许可证成分，与 GPL 兼容性存疑） | 按推荐开工，待确认 |
| 3 | 自签身份证书生成 | **`rcgen` 作为 `ws-core` 正式依赖**（MIT OR Apache-2.0；daemon / agent 首次启动都要生成 Ed25519 身份） | 只作 dev-dependency，身份证书另行手写 DER | 按推荐开工，待确认 |
| 4 | 一次性建好全部 crate 空壳 | **建**：`ws-daemon` / `ws-agent` / `ws-cli` 空 crate 与 workspace members 一次写全，避免并行轮次在 `Cargo.toml` 上反复冲突 | 各轮自建 | 按推荐开工，待确认 |
| 5 | 配置 Schema 类型放哪一轮 | **R1 在 `ws-proto` 里落 02 § 三全部 Schema 的类型 + 解析 + 校验**（01 § 3.1 布局：配置 Schema 归 `ws-proto`；R2 要 `daemon.toml`、R3 要 `hosts.toml`） | 各轮按需加 | 按推荐开工，待确认 |

## 交付物

**A. 骨架提交（先落地、先推送，供 R2 分支）**
- `Cargo.toml`（workspace；members 为 `crates/{ws-proto,ws-core,ws-daemon,ws-agent,ws-cli}`；`[profile.release] panic = "abort"`）、`Cargo.lock`
- `rust-toolchain.toml`（`1.98.1`，components `rustfmt` / `clippy`，targets `aarch64-apple-darwin` / `x86_64-unknown-linux-gnu` / `x86_64-pc-windows-msvc`）
- `.cargo/config.toml`：Windows MSVC 目标开 `+crt-static`
- `pins/upstream.json`：内容见「前置」
- `deny.toml`：许可证白名单与 GPL-3.0-or-later 兼容；`ring` 的 `Apache-2.0 AND ISC` 显式放行；禁 OpenSSL 许可证
- `scripts/validate.sh`，依次运行：
  - `cargo fmt --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `cargo deny check`
  - **`unsafe` 位置门**（规则 6：只允许出现在 `crates/ws-agent/src/win32/` 与 `crates/ws-daemon/src/platform/`）
  - **forbid 门**：`ws-proto` / `ws-core` / `ws-cli` 的 crate 根有 `#![forbid(unsafe_code)]`
  - **画板索引一致性**：`design/README.md` 列出的每个 `.dc.html` 都有同名 `.png`，反之亦然
  - `--quick` 只跑静态检查。
- `.github/workflows/ci.yml`：
  - Linux：fmt / clippy / test / deny / 位置门；
  - macOS（`aarch64-apple-darwin`）与 Windows（`x86_64-pc-windows-msvc`）：`cargo build --workspace`。
- `crates/{ws-daemon,ws-agent,ws-cli}`：空壳。`ws-cli` 带 `#![forbid(unsafe_code)]`；`ws-agent` 只在 Windows 编译出 `main`，其余平台编出空 `main`。
- `scripts/fetch-imgui.sh`：按 pins 把 `Capati/odin-imgui` 拉到 `client-odin/vendor/imgui/` 并校验提交号；`.gitignore` 加 `client-odin/vendor/imgui/`。
- `AGENTS.md`「本地开发」与「仓库结构」按落地情况改写（AGENTS 原文要求「落地后改写本段」）。

**B. `ws-proto`**（`#![forbid(unsafe_code)]`）
- 帧 `[u32 BE 长度][CBOR map]`（`minicbor`），控制连接单帧上限 1 MB；未知 key 忽略，未知枚举值映射为 `Unknown`。
- `ClientHello` / `ServerHello`：版本区间协商；不兼容时返回带升级提示的错误。
- 02 § 1.3 的全部 RPC 与事件类型：请求 / 响应 / 事件，含 `request_id`、`delivery`、`seq`。
- 02 § 4.1 `ws-local`：帧与 `LocalHello`、方法目录、`state.snapshot` / `state.delta` / `resync_required`。
- 02 § 三配置 Schema：`hosts.toml` / `displays.toml` / `policies.toml` / `daemon.toml` 的类型、解析与校验。`daemon.toml` 的 `listen` 拒绝 `0.0.0.0` / `::`（规则 2）。
- 错误码目录。

**C. `ws-core`**（`#![forbid(unsafe_code)]`）
- 身份：Ed25519 自签证书生成与加载，私钥文件 `0600`（规则 8）。`host_id = SHA-256(SPKI)` 只从已认证的对端证书推导（规则 4）。
- SPKI 校验器（客户端 / 服务端两侧）：先验有效期，再比对锚定 SPKI；`verify_tls13_signature` 委托 rustls；拒绝 TLS 1.2；**严禁** `HandshakeSignatureValid::assertion()` 直返（规则 7）。
- quinn 端点：ALPN `wsh/1`（控制）与 `wsh-data/1`（数据）。控制连接 Stream 0 / 1 / 2 的分工按 02 § 1.1；`keep_alive_interval = 1000ms`。
- 会话：128 位 `session_id`，断线后保留 10 min；事件重放环（1024 条 / 120 s），超出时返回 `snapshot_required`。
- RPC 去重缓存：4096 条 / 10 min；`at_least_once` / `at_most_once` 两类投递，后者先落账，响应丢失时返回 `unknown_outcome`。
- 信道管理（02 § 二）：
  - 错峰 250 ms 并发握手；
  - 双连接热备：Standby 每 5 s 保活；
  - 升档要求 K=3 次探测通过，且距上次切换 ≥ 8 s；
  - 降档条件：出口网卡下线、3 s 没收到任何包、`via_host` 下线（→ `blocked_by_dependency`）；
  - 切换时用原 `request_id` 重发未完成的 RPC；
  - 指数退避，上限 30 s；
  - `not_reachable_from_here` 直接跳过；
  - 出口网卡分类通过注入的 trait 完成（平台实现在 R3 `ws-agent/src/win32/`，本轮用测试替身）。
- `PresenceLease`：15 s / 3 s。
- 所有通道一律有界（规则 12）。

**新增直接依赖**（规则 1 清单之外的写明理由与许可证）：

| 依赖 | 许可证 | 理由 |
|---|---|---|
| `rcgen` | MIT OR Apache-2.0 | 生成 Ed25519 自签身份证书 |
| `x509-parser` | MIT OR Apache-2.0 | 从对端证书取 SPKI、有效期 |
| `sha2` | MIT OR Apache-2.0 | 计算 SPKI 指纹 |
| `thiserror` | MIT OR Apache-2.0 | 错误类型 |
| `tracing` / `tracing-subscriber` | MIT | 日志（规则 8：不记敏感内容） |
| `rand` | MIT OR Apache-2.0 | `session_id` / `request_id` |

另有只用于测试的 dev-dependency 若干，以 `cargo deny` 通过为准。

**D. R2 缺口清单 + 验收 9、11（R1-D，总监督 2026-12-01 派发）**
- 实现 R2 任务卡「需要 R1 改动（单写者）」14 条（02 契约先行，`054a67a` / `8c7de9e`）。
- 验收 9（跨机握手 Mac ↔ Arch）、验收 11（RSS）。
- AppKit 主线程确认（ws-core 非 runtime 线程可用性证据）。
- 固定端口测试改写为 OS 分配端口 + 同端口重绑。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | 本地门禁 | `scripts/validate.sh` 全绿，`--quick` 可用 | Mac、Arch |
| 2 | CI | PR 上 Linux / macOS / Windows 三个 job 全绿 | GitHub Actions |
| 3 | `unsafe` 门 | 在 `ws-core` 临时插一行 `unsafe {}`，`validate.sh` 失败；撤回后通过（记录命令与输出） | Mac |
| 4 | 帧与 Schema | 单测：未知 key 被忽略；未知枚举 → `Unknown`；超过 1 MB 的帧被拒；版本区间不兼容时报清晰错误；`daemon.toml` 的 `listen = ["0.0.0.0:7443"]` 被拒；02 § 三的示例配置逐份能解析 | Mac、Arch |
| 5 | 校验器负向测试 | 换密钥、SPKI 不同、过期、未生效、TLS 1.2 一律握手失败，并带 `pinned_key_mismatch` 或对应错误；正向路径通过；客户端、服务端两侧都覆盖 | Mac、Arch |
| 6 | 会话与幂等 | 重连带 `last_event_seq`：在环内补发缺失事件，超出范围返回 `snapshot_required`；重复 `request_id` 只执行一次并返回缓存结果；`at_most_once` 响应丢失时得到 `unknown_outcome`，且不会自动重试 | Mac、Arch |
| 7 | 故障注入降档（E1 通过标准） | 集成测试，≥ 3 个端点（多地址 / 多端口）。场景：Active 静默丢包、Active 端点关闭、`via_host` 依赖的主机下线。三种场景从故障发生到 Standby 升为 Active 都 **≤ 3 s**（测试里断言并打印实测值），切换期间在途 RPC 不重复执行 | Mac、Arch |
| 8 | 升档防抖 | 更高优先级端点间歇可达时，满足 K=3 且 ≥ 8 s 才升档；抖动期间不来回切 | Mac、Arch |
| 9 | 跨机握手 | `ws-core` 的 example：Mac 当服务端（监听 `10.0.0.2`），Arch 当客户端（`10.0.0.3`）；再反过来测一次。双向 mTLS + 锚定 SPKI + Hello 协商成功；换一把未锚定的密钥则失败。命令与输出记入本卡 | Mac ↔ Arch |
| 10 | 拉取 imgui | `scripts/fetch-imgui.sh` 拉到 pins 指定的提交；`git status` 不显示 `client-odin/vendor/imgui/` | Mac |
| 11 | 资源 | 跨机握手 example 空闲时 RSS 记入本卡（为 R2 / R3 的 ≤ 30 MB 预算提供基线） | Mac、Arch |

## 禁止

- 默认继承：不加画板没有的界面功能（规则 3）；不越过运行单元边界（规则 2）；不在上游源码里改代码（规则 5）；不在 Phase 0′ 结论前写依赖它的产品代码（规则 11）。
- 本轮不写任何平台代码：`ws-agent` / `ws-daemon` / `ws-cli` 只是空壳，`client-odin/` 只放 vendor 拉取位。
- 改契约（02）先改文档、同一提交或前序提交，并在本卡记一笔（规则 4）。
- 不把 R0 spike 原样拷进 `crates/`。

## 代码审查

- 审查器与模型：Codex CLI / `gpt-6.2-sol` xhigh（所有者指定 2026-12-01）
- 发起方式：`scripts/review.sh --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'`
- 审查范围与基准提交：前两轮 `--scope branch`（`main...HEAD`）；第 3 轮起 `--scope since --base <上一轮已审提交>`
- 第 N 轮 findings：
  - **第 1 轮**（2026-12-01，`--scope branch`，`main...e1f81f9`，55 个文件 / +13712 行；产物 `.review/runs/20261201-092919-42301-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 24（high 21 / P2 3 / P3 0）`。判定：采纳 23，不采纳 1。
    1. [high] 并发重复 RPC 时 `watch::Sender::send()` 无接收者丢结果，重复请求永久等待（`server.rs:932`）→ 采纳（tokio `send` 在无接收者时不写入值，前提成立）→ 改 `send_replace`，补并发复现测试。
    2. [high] `CallDone(Closed)` 先于 `ConnClosed` 到达时跳过重发与 `unknown_outcome`（`channel.rs:1085`）→ 采纳 → 连接类失败统一处理该连接的在途请求。
    3. [high] Standby 事件可先于首份快照交付，迟到快照被丢（`channel.rs:639`）→ 采纳 → 基线快照建立前不交付增量、不推进游标。
    4. [high] Stream 1 异常结束后信道仍报 Active，状态同步静默停止（`client.rs:497`）→ 采纳 → 视为控制连接失效，走现有切换 / 恢复。
    5. [high] 补建的 Standby 接任 Active 后被立即判超时（`channel.rs:1193`）→ 采纳 → 存活窗口从接任时刻起算，并立即发一次 Active 保活。
    6. [high] 出口切换后端点被标 `SkippedUnreachable`，无后续通知时永不重连（`channel.rs:1175`）→ 采纳 → 区分「出口变化」与「不可达」，仍可达的端点置回 `Idle` 立即重连。
    7. [high] 已到期但无人处理的截止时间让主循环空转（`channel.rs:1335`）→ 采纳（违反规则 12「空闲无高频轮询」）→ 移除无消费者的截止时间，`next_attempt` 只对可重试的 `Idle` 生效；补「空闲时定时器不空转」的测试。
    8. [high] RPC 超时 / 取消后发送任务与 `pending` 项残留累积（`channel.rs:1208`）→ 采纳 → 请求结束时取消对应发送任务，`send_request` 被取消时清理自己的等待项。
    9. [high] 连接总上限先查后加，并发握手可同时越过；数据连接 / 版本拒绝路径提前归还（`server.rs:1075`）→ 采纳 → 握手前原子预留名额，实际关闭时归还；控制与数据 ALPN 共用总上限。
    10. [high] 空闲控制流读帧前就占会话在途许可，响应写完前也不释放（`server.rs:719`）→ 采纳，按 P2 处理（缺省上限 32、每会话挂接连接数个位数，缺省参数下不会锁死；但许可语义错误，修法是挪动申请位置）→ 读完整帧后再申请执行许可，响应进入发送阶段即释放。
    11. [high] 重放环与去重缓存只按条数限，不按字节限，单会话可达约 88 MiB（`server.rs:349`）→ **审查越界，不采纳**：前提是单条事件约 900 KiB。R1–R4 的事件只有 `display_changed` / `owner_changed` / `health_changed`，全由本机 daemon 产生，单条 ≤ 约 4 KiB（几台显示器 × 每台 < 0.5 KiB），1024 条 × 4 KiB ≈ 4 MiB / 会话；去重缓存里最大的响应是 `host.network_interfaces`（Arch 含 docker veth 也只有几 KiB），4096 × 8 KiB ≈ 32 MiB 是上限而非常态，且条目 10 min 过期。字节预算是新机制，不在本轮做。唯一可能变大的是 R5 的 `clip_offer`（`entries[]` 随文件数增长）→ 记 BACKLOG P5，R5 时重估。
    12. [high] 多地址监听部分失败后残留已启动的 accept 任务（`server.rs:1064`）→ 采纳 → 先全部绑定成功再启动任务。
    13. [high] 握手通过但未挂接的连接可漏过 `trust remove` 的断开（`server.rs:580`）→ 采纳 → 挂接前在会话锁内复核信任，撤销与断开在同一锁序下进行。
    14. [high] 续租与到期回调竞态，误报已续租的主控离线（`server.rs:835`）→ 采纳 → 续租与到期在会话内串行，发到期通知前复核 deadline。
    15. [high] 并发 `load_or_create` 可覆盖刚落盘的私钥（`identity.rs:153`）→ 采纳（规则 9 不覆盖用户数据）→ 用不覆盖的原子发布（如 `hard_link` 失败即加载已有文件）。
    16. [high] `admin_url` 校验把 userinfo 里的回环地址当主机（`config/daemon.rs:203`）→ 采纳 → 按 URL 语法取实际 host / port，拒绝 userinfo。
    17. [high] `policies.toml` 的 `Action` 静默接受未知字段（`config/policies.rs:33`）→ 采纳（违反 02 § 3「配置拒绝未知字段」）→ `Action` 也拒绝未知字段，补测试。
    18. [high] `LocalRequest` 缺 `delivery`，`at_most_once` 被丢（`local.rs:190`）→ 采纳（02 § 4.1 要求与控制请求同信封）→ 补字段，复用线协议枚举与缺省规则。
    19. [high] 出帧不校验 `RawCbor`，可发出对端必拒的不定长 / 超深 CBOR（`frame.rs:143`）→ 采纳 → 出帧前复用入站的顶层 map、定长与深度校验。
    20. [high] 参数缺失 / 类型错误终止整条 RPC 流，调用方收不到 `invalid_params`（`server.rs:729`）→ 采纳（02 § 1.6）→ 保留已解析的 `request_id` 与方法，回 `invalid_params` 后继续读下一帧。
    21. [high] TLS 换钥负例未覆盖「锚定证书匹配但握手签名错误」（`tests/tls.rs:228`）→ 采纳（生产校验器已调用 `verify_tls13_signature`，缺的是能抓回归的测试）→ 客户端、服务端各补一个签名失败负例。
    22. [P2] 「响应丢失」测试在请求发出前就断链，允许假通过（`tests/failover.rs:445`）→ 采纳 → 确认进入 handler 后只断返回方向，断言 `UnknownOutcome` 且执行次数恰好 +1。
    23. [P2] `response_queue_per_connection` 配置未生效（`server.rs:73`）→ 采纳 → 删除该配置项并写明实际约束。
       - 整改时改判（2026-12-01）：第 10 条把执行许可提前到「响应进入发送阶段」释放后，等待写回的任务失去上限，删掉该项会违反规则 12「通道一律有界」。改为**让该项生效**，作为每连接发送阶段的上限（开发者提出，总监督采纳；测试 `response_send_queue_bounds_pending_writes`）。
    24. [P2] Windows 上 `--all-targets` 会编译仅 Unix 可用的 `handshake` 示例（`examples/handshake.rs:73`）→ 采纳 → 示例按平台条件编译，非 Unix 给可编译入口。
  - **第 2 轮**（2026-12-01，`--scope branch`，`main...912ef69`；产物 `.review/runs/20261201-105935-85243-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 19（high 15 / P2 4 / P3 0）`。判定：19 条全部采纳，其中第 10、15 条降为 P2。没有与第 1 轮来回翻转的条目；第 1 轮第 11 条没有被重复报告。多数是第 1 轮整改留下的缺口（第 1–6、8、11、12 条分别对应第 1 轮的 #3、#1、#8、#8、#21 同类、#10/#23、#13、#14、#20）。
    1. [high] 已废弃的握手仍会写入共享会话的 `session_id` / `baseline`，信道卡在「等待基线」（`channel.rs:500`）→ 采纳（第 1 轮 #3 整改引入）→ 只有当前有效的连接尝试才能写入会话。
    2. [high] 会话被淘汰后，重复 RPC 的等待任务永久挂起（`server.rs:1032`）→ 采纳 → 原请求始终完成它创建的 `Pending`，会话是否还在只决定是否写入去重缓存。
    3. [high] 信道调用被取消后，actor 仍保留并执行该请求，在途上限失效（`channel.rs:415`）→ 采纳 → 许可随请求持有到工作结束；派发前丢弃已取消、尚未发送的请求。
    4. [high] 已进入写队列、尚未写出的 RPC 超时后仍会发出（`client.rs:456`）→ 采纳 → writer 写帧前检查取消状态，跳过并释放许可。
    5. [high] 重用 `request_id` 时，旧调用的取消守卫会清掉新请求（`client.rs:618`）→ 采纳（与 R2 缺口清单第 21 条同一问题）→ 同 ID 在途时拒绝；守卫只动自己创建的条目。
    6. [high] 旧连接的响应背压占住会话执行许可，卡住同会话的新 Active（`server.rs:797`）→ 采纳 → 先取得本连接的发送容量，再申请会话执行许可；处理完成后立即归还执行许可。
    7. [high] 响应编码 / 写入失败被吞掉，客户端永久等待（`server.rs:804`）→ 采纳 → 编码失败改回可编码的 `internal`，写入失败关闭控制连接。
    8. [high] 撤销信任时，已完成 TLS、尚未 Hello 的连接没有立即断开（`server.rs:298`）→ 采纳（02 § 3.4 要求断开）→ 把这类连接纳入 `disconnect_peer` 的关闭范围。
    9. [high] 发出 `hello_reject` 后由对端决定何时释放连接名额（`server.rs:580`）→ 采纳（02 § 1.2 要求服务端关闭）→ 在有界时间内交付拒绝帧后由服务端主动关闭。
    10. [high→P2] `close_listener` 让仍在排空的连接提前退出计数（`server.rs:310`）→ 采纳，降为 P2（`ws-daemon` 只在退出流程里兜底调用 `close_listener`，正常运行时不会越过上限）→ 关闭中的端点继续计数，直到连接全部排空。
    11. [high] 会话被淘汰后，排队中的旧续租仍会发出 `on_lease`（`server.rs:870`）→ 采纳 → 续租、到期回调与会话删除使用同一串行约束，拿到锁后复核会话仍有效。
    12. [high] `peek_head` 的校验比正式解码宽，非法信封被当成参数错误（`rpc.rs:874`）→ 采纳（第 1 轮 #20 整改引入）→ 回退路径复用正式的信封校验，只对 `params` 放宽。
    13. [high] 网络通知通道关闭后主循环空转（`channel.rs:1532`）→ 采纳（规则 12）→ 收到关闭后停用该分支。
    14. [high] 私钥临时文件在写入或同步失败后残留（`identity.rs:156`）→ 采纳（规则 8、9）→ 临时文件创建后，所有退出路径都要清理。
    15. [high→P2] 零容量的队列 / 许可配置会导致 panic 或挂起（`server.rs:594`）→ 采纳，降为 P2（`ServerLimits` 不在 `daemon.toml` 里，只有代码写错才会触发）→ `serve()` 绑定前校验，非法值返回 `ServeError::Config`。
    16. [P2] `admin_url` 接受带方括号的 IPv4（`config/daemon.rs:211`）→ 采纳 → 方括号内只接受 IPv6 回环。
    17. [P2] 单段相对路径无法加载或创建身份（`identity.rs:117`）→ 采纳 → 空的父路径按 `.` 处理。
    18. [P2] Windows 下 `Path` 导入未使用，`-D warnings` 的 clippy 会失败（`identity.rs:6`）→ 采纳 → 导入加 `#[cfg(unix)]`。
    19. [P2] `LinkKind` 缺 02 § 2.1 的 `other`（`config/hosts.rs:87`）→ 采纳 → 补 `Other`。
  - **第 3 轮**（2026-12-01，`--scope since --base 912ef69`，`912ef69..d3573b5`，14 个文件，+1779/−182；产物 `.review/runs/20261201-120945-15862-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 9（high 7 / P2 2 / P3 0）`。
    判定：采纳 7 条（其中 5 条由 high 降为 P2），不采纳 1 条，降为 P3 记 BACKLOG 1 条。采纳后只剩 1 条 high（第 6 条）。数量在收敛（24 → 19 → 9），但取消、会话、租约、信封这几处已经连续三轮被报告，本轮按影响重新定级，不再把「有界的短暂延迟」「编程错误防御」算作 high。
    1. [high→P2] 发送配额耗尽时，已关闭的连接要等处理器返回才脱附，在这之前一直占着会话的连接槽（`server.rs:888`）→ 采纳，降为 P2。占用时长以处理器执行时长为限（处理器都有超时），之后自然释放，不会永久挂起 → 申请发送位和执行许可时，同时等待连接关闭。
    2. [high] 信道调用方取消后，写队列中的请求仍会发出并执行（`channel.rs:1201`）→ **不采纳：前提不成立**。丢弃 future 从来不保证请求不执行：取消发生在写出之后 1 µs，结果与此完全相同，调用方无法分辨，也就无从依赖。这条路径上没人观察结果，不存在「已告知失败却又执行」的问题（第 2 轮 #4 修的是超时后已经向调用方返回 `Timeout` 的情况，两者不同）。资源由第 2 轮 #3 的许可约束。下一轮附注「已核实前提不成立，勿重复报，除非给出反例」。
    3. [high→P2] 已作废的 Hello 迟到写入会话，让出口 B 上的有效连接进入至少 1 s 的退避（`channel.rs:1028`）→ 采纳，降为 P2。后果是一次有界的重连延迟，不会卡死，也不丢数据 → 等 actor 确认接纳该尝试后再发布会话状态。
    4. [high→P3] 会话删除和续租发布之间有窗口，已删除的会话仍可能多出一次 `on_lease`（`server.rs:972`）→ **降为 P3，记 BACKLOG，本轮不改**。第 2 轮整改后的回调是配对语义（每次 `on_lease` 之后，要么续租，要么恰好一次 `on_lease_expired`），审查也确认 watchdog 随后会补发到期回调，所以消费者的最终状态正确，只会多出一对短暂的 `on_lease`/`on_lease_expired`。这已是这一处连续第三轮被报告，修法要让删除路径也拿每会话锁，属于改锁顺序。
    5. [high→P2] 处理器返回的结果变体与方法不符时，客户端解码失败并关闭连接（`server.rs:439`）→ 采纳，降为 P2。前提是 `ws-daemon` 自己写错代码，属于编程错误防御；修法是出帧前核对变体与方法，不符就走现有的 `internal` 降级。
    6. [high] `peek_head` 在帧结构检查之前就用 `minicbor::skip` 遍历载荷，超深或不定长的载荷可以消耗解析栈（`rpc.rs:876`）→ 采纳，保持 high（对端虽然已认证，但不能让进程因此崩溃，且 `panic = "abort"`）→ 回退路径先做 `decode_payload` 的结构检查，再解析信封。
    7. [high→P2] 信封里重复的未知键不会被拒（`rpc.rs:984`）→ 采纳，降为 P2（违反 02 § 1.5「信封键重复即信封错误」，但不造成实际危害）→ 对全部顶层键检查唯一性。
    8. [P2] 在途配额满时，重复 ID 要等到许可才被检查（`client.rs:645`）→ 采纳 → 等待许可前先查一次，拿到许可后在插入锁内再复核一次。
    9. [P2] 新增的身份清理单测在 Windows 上 `--all-targets` 编译失败（`identity.rs:268`）→ 采纳 → 改为 `#[cfg(all(test, unix))]`。
  - **第 4 轮**（2026-12-01，`--scope since --base d3573b5`，`d3573b5..910e529`；产物 `.review/runs/20261201-125146-30833-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 3（high 1 / P2 2 / P3 0）`。审查确认第 3 轮的 7 条整改都覆盖了原场景。判定：不采纳 1 条（记 BACKLOG 供 R3 参考），采纳 2 条。
    1. [high] 请求信封的键去重用 `HashSet<&str>`，1 MiB 帧约 20 万个短键时每帧约 4.25 MiB，并发解码可能超出 80 MB 预算（`rpc.rs:960`）→ **不采纳**，理由有两条：
       - **算出来在预算内**：解码在读循环里同步进行，同时在解码的帧数以 tokio 工作线程数为上限，即本机核数（Mac 10、Arch 12），不是审查假设的 16。最坏情况下 Mac 10 × (1 + 4.25) ≈ 52.5 MiB，Arch 12 × 5.25 ≈ 63 MiB，再加上其余已挂接连接各自缓冲的 1 MiB 帧（每对端最多 4 会话 × 4 连接 = 16 条，即另外 4 MiB），约 67 MiB，低于 80 MB。
       - **不在威胁模型内**：能发这种帧的只有通过 mTLS 和 SPKI 锚定、已被信任的主控。可信主控本来就能直接 `display_sleep`、切输入，「可信对端恶意耗尽内存」不在本项目的威胁模型里。
       - **反复了**：要求对全部顶层键去重的正是第 3 轮 #7，本条是它的反面（去重本身占内存），按防循环规则处理，不再改。
       - **留给 R3**：R3 的 `ws-agent` 会跑在核数更多的 Windows 机器上，届时上界会按核数放大，已记 BACKLOG P5（最小修法：限制信封顶层键的个数）。
    2. [P2] 连接已关闭、读任务还没清表时，重复 ID 的提前检查返回 `DuplicateRequestId`，而不是 `Closed`（`client.rs:647`）→ 采纳（第 3 轮 #8 整改引入）→ 提前检查之前先看 `close_reason()`。
    3. [P2] 两个断线脱附测试可能在第二个请求还没被服务端读到时就断线，导致假通过（`tests/session.rs:1836`）→ 采纳 → 用 `server.stats().requests_received == 2` 代替固定等待。
  - **第 5 轮**（2026-12-01，`--scope since --base 910e529`，`910e529..7a5ecc8`，代码 2 个文件 +34/−10；产物 `.review/runs/20261201-130825-37509-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 2（high 0 / P2 2 / P3 0）`，并确认第 4 轮 #3 的整改有效。判定：两条都不在本轮修，记 BACKLOG。
    1. [P2] 两个同 ID 的调用都通过了提前查重，随后连接被并发关闭；读任务清表前，后拿到表锁的那个调用返回 `DuplicateRequestId`，而不是 `Closed`（`client.rs:646`）→ **记 BACKLOG，本轮不改**。它只影响错误分类：两种返回值都是本地失败，不会重发，也不会丢数据；而且只有调用方违规地并发复用同一 ID 才会触发。`send_request` 的错误分类在第 3 轮 #8、第 4 轮 #2 和本条连续三轮被报，按防循环规则停在这里。
    2. [P2] `closed_client_duplicate_id_returns_closed` 用 500 ms 超时，若实现回归成「先等许可」，读任务清表后仍能在时限内返回 `Closed`，测试会假通过（`tests/session.rs:1928`）→ **记 BACKLOG，本轮不改**。这是测试强度问题，修法是在 `close()` 后只 poll 一次、断言立即 `Ready(Err(Closed))`。产品代码由第 4 轮 #2 的整改和本轮审查共同确认正确。
  - **PR 自动审查**（2026-12-01，Devin Review 在 PR #1 `0b75153` 上自动发了 2 条评论；不是所有者指定的审查者，但结论照样逐条判定）：
    1. [high] Active 和 Standby 都经同一个 `via_host`，该主机下线时两者同时被移除；`fail_active` 之后 `rebuild_standby` 在没有 Active 时直接返回，从未保留过连接的第三个端点没有 `next_attempt`，`on_timer` 不会去连它，信道一直离线（`channel.rs:792`）→ **采纳**。总监督核对了代码：`rebuild_standby` 开头就是 `if self.active.is_none() { return; }`，而 `on_connected` 关掉不够优先的连接时不设 `next_attempt`，前提成立。这正是 E1 的场景（Mac 网桥下线），验收 7 的 `via_host` 用例没有覆盖「主备共用同一中转主机」的拓扑。最小修复：没有 Active 时，也给可达、未被阻断、且没有 `next_attempt` 的 Idle 端点安排立即重连，已有的退避时间保留；补一个三端点回归测试（A、B 经同一 `via_host`，C 独立；一次 `set_host_up(false)` 让主备同时失效，断言 C 接任并完成 RPC）。
    2. [中] 存活判定按 socket 收到的任意数据报计时，未经认证的数据报也算在内，伪造的流量能拖延 3 s 存活检查，切换只能等 QUIC 判定连接关闭（`client.rs:229`）→ **审查越界，本轮不采纳，记 BACKLOG**。存活数据源「socket 最后一次收到数据报」是 R1-C 写进 02 § 2.2 的设计；改成按已认证的包计时（例如 quinn 每连接的收包统计）要改 02 的数据源，属于机制改动。后果是切换退化到 QUIC 空闲超时，不会永久挂起；而且前提是攻击者在本机局域网里伪造对端地址和端口。
  - **第 6 轮**（2026-12-01，`--scope since --base 7a5ecc8`，范围 `7a5ecc8..80cdbb3`，代码只改了 `rebuild_standby`，另有 1 个回归测试和 02 § 2.2 一句；产物 `.review/runs/20261201-132928-45271-review.out.md`；审查前后 `git status --porcelain` 一致）：`findings: 2（high 0 / P2 2 / P3 0）`。审查静态追踪确认：双失效后 C 会被安排重连，已有的退避截止时间保留，建连中的端点被跳过，升档仍受探测门禁约束。
    1. [P2] 三端点回归测试在一种建连交错下（C 先因 `session baseline pending` 进入 1 s 退避）可能靠已排定的重试通过，无法证明整改生效（`tests/failover.rs:259`）→ **记 BACKLOG，本轮不改**。这是测试强度问题，产品代码的整改已由审查静态确认；修法见 BACKLOG。
    2. [P2] 02 § 2.2 状态图和新增的恢复规则冲突（第 159 行）→ 采纳 → `43863e4` 只改文档：进入 `Connecting` 的条件改为「Active 失效，且没有可接任的 Standby」，250 ms 错峰只用于初次建连。按 §5，纯文档改动不再复审。
- 结论：**收口**（2026-12-01）。PR 自动审查第 1 条整改后，第 6 轮复审 0 high，第 6 轮第 2 条只改了文档。以下原收口记录仍然有效，审查轮数改为 6 轮（findings 24 → 19 → 9 → 3 → 2 → 2，另有 PR 自动审查 2 条）：共审查 5 轮，findings 依次为 24 → 19 → 9 → 3 → 2，最新一轮 high 为 0。
  - 采纳并整改的条目，全部经过下一轮复审。
  - 不采纳的 4 条都写了理由：第 1 轮 #11、第 3 轮 #2、第 4 轮 #1 是前提不成立或审查越界；第 3 轮 #4 降为 P3。
  - 第 3 轮 #4、第 4 轮 #1、第 5 轮两条 P2，以及既有的 Windows `--all-targets` 问题，都已记入 BACKLOG。
  - 验收 1–11 全部通过，没有待现场项。

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-01/BLOCKED.md`，停下呼人。禁止放宽验收标准自我通过。

## 本轮实测

<!-- 完成后回填：实际数字（含资源预算，规则 12）、踩的坑、与设计 / 计划的偏离及原因；平台相关改动附目标机命令与输出（规则 10）。 -->

### 交付物 A（骨架提交，`82f40f5`）

- 环境：
  - Mac：macOS `27.2.1`；`rustc 1.98.1 (48a229cea 2026-09-01)`；`cargo-deny 0.22.2`。
  - Arch：kernel `7.3.6-arch1-2`；`rustc 1.98.1 (48a229cea 2026-09-01)`；`cargo-deny 0.22.2`；`grep (GNU grep) 3.12-modified`。
- 验收 1（本地门禁）：
  - Mac `scripts/validate.sh`：7 步全过（fmt / clippy / test / deny / unsafe 位置门 / forbid 门 / 画板索引）；`--quick` 4 步全过。
  - Arch `scripts/validate.sh`：7 步全过；`--quick` 4 步全过。完整模式摘要：

    ```text
    ==> [1/7] cargo fmt --check
    ==> [2/7] cargo clippy
    ==> [3/7] cargo test
    ==> [4/7] cargo deny check
    ==> [5/7] unsafe 位置门
    ==> [6/7] forbid(unsafe_code) 门
    ==> [7/7] 画板索引一致性
    validate: 全部 7 步通过
    ```

  - `cargo deny check` 在两机均有 `warning[license-exception-not-encountered]`：ring 尚未进依赖图，exit 0；B/C 引入 rustls + ring 后该 warning 应消失。输出尾部均为 `advisories ok, bans ok, licenses ok, sources ok`。
- 验收 3（`unsafe` 门，Mac）：
  - `crates/ws-core/src/lib.rs` 临时加 unsafe block 后，`scripts/validate.sh`：`rc=1`，clippy 步失败，关键行 ``error: usage of an `unsafe` block``、`validate: 第 2 步「cargo clippy」失败`。
  - 同一改动下 `scripts/validate.sh --quick`：`rc=1`，关键行 `crates/ws-core/src/lib.rs:5:     unsafe {}`、`validate: 第 2 步「unsafe 位置门」失败`。
  - `crates/ws-daemon/src/main.rs` 的 `main` 临时加 unsafe block 后，`scripts/validate.sh --quick`：`rc=1`，关键行 `crates/ws-daemon/src/main.rs:4:     unsafe {}`、`validate: 第 2 步「unsafe 位置门」失败`。
  - 两处均用 `git checkout -- <file>` 撤回；撤回后 `scripts/validate.sh --quick` `rc=0`，4 步全过。
- 门禁补充自测：
  - 误判检查：`// unsafe { x }` 与 `pub const S: &str = "unsafe fn";` 不触发位置门，`--quick` 通过。
  - 删除 `ws-cli` 的 `#![forbid(unsafe_code)]`：`--quick` `rc=1`，输出 `crates/ws-cli/src/main.rs 缺少 #![forbid(unsafe_code)]`。
  - 移走 `design/ws-ui-v2.1/Switcher.png`：`--quick` `rc=1`，输出缺少同名 PNG / README 链接的 PNG 不存在；移回后通过。
  - 移走 `design/README.md`：`--quick` `rc=1`，输出 `缺少 design/README.md`、`validate: 第 4 步「画板索引一致性」失败`；移回后通过。
- 验收 10（拉取 imgui，Mac）：

  ```text
  odin-imgui @ 5402a803e04966bbaf1c3a4632ed44e1a59f9af8 → client-odin/vendor/imgui
  git -C client-odin/vendor/imgui rev-parse HEAD
  5402a803e04966bbaf1c3a4632ed44e1a59f9af8
  git status --porcelain --ignored client-odin
  !! client-odin/
  ```

  普通 `git status --porcelain` 不含 `client-odin`。
- 验收 2：待 PR 上 CI。
- CI 钉版：`actions/checkout` `v7.0.1` @ `3d3c42e5aac5ba805825da76410c181273ba90b1`；`actions/cache` `v6.1.0` @ `55cc8345863c7cc4c66a329aec7e433d2d1c52a9`；`cargo-deny 0.22.2`。
- 与 brief / 任务卡的偏离和补充：
  - workspace clippy lint `undocumented_unsafe_blocks = "deny"`（落实规则 6 的 SAFETY 注释要求）。
  - `deny.toml [bans]` 禁 `aws-lc-rs` / `aws-lc-sys` / `openssl` / `openssl-sys`（裁定门 #2）。
  - clippy / test 命令带 `--locked`。
  - `cargo-deny 0.22.2` 的 `cargo deny init` 不接受路径参数；模板是在临时 Cargo 目录中生成查看的。
  - `allow-wildcard-paths` 暂未设置：骨架零依赖，尚没有 workspace 内 path 依赖触发 wildcard 误报。

### 交付物 B（`fff2e50`）

- 依赖（全部放入 workspace dependencies 并锁定；均为发布满 7 天的最新可用版本）：
  - `minicbor =2.3.1`，发布 `2026-10-18T13:18:53Z`，许可证 `BlueOak-1.0.0`。
  - `serde =1.0.229`，发布 `2026-07-18T23:05:13Z`，许可证 `MIT OR Apache-2.0`。
  - `toml =1.2.2`，锁定 `1.2.2+spec-1.1.0`，发布 `2026-11-21T04:25:29Z`，许可证 `MIT OR Apache-2.0`。
  - `thiserror =2.0.21`，发布 `2026-09-23T20:24:07Z`，许可证 `MIT OR Apache-2.0`。
  - `minicbor` 的 `BlueOak-1.0.0` 已加入 `deny.toml` allow，并注明「宽松许可证（含专利授权，OSI 认可），与 GPL-3.0-or-later 兼容；规则 1 已裁定 minicbor」。无其他传递依赖触发白名单扩展。
- 验收 1 / 4（本地门禁与帧 Schema）：Mac 与 Arch 的完整 `scripts/validate.sh` 均 7 步全过；两台运行时测试锁都立即获得，未等待。`cargo deny check` 仍只有 ring exception 尚未进入依赖图的 warning，exit 0，尾部均为 `advisories ok, bans ok, licenses ok, sources ok`。
  - Mac：`rustc 1.98.1 (48a229cea 2026-09-01)`；`cargo-deny 0.22.2`。
  - Arch：kernel `7.3.6-arch1-2`；`rustc 1.98.1 (48a229cea 2026-09-01)`；`cargo-deny 0.22.2`。
- 验收 4 测试（Mac / Arch 均 `27 passed; 0 failed`）：

  ```text
  config_rejects_unknown_fields
  custom_hook_requires_at_most_once
  daemon_enforce_values_are_mandatory
  daemon_listen_rejects_mapped_unspecified
  daemon_listen_rejects_unspecified_ipv4
  daemon_listen_rejects_unspecified_ipv6
  duplicate_key_is_error
  event_roundtrip_all_events
  frame_at_limit_ok
  frame_encode_rejects_oversize
  frame_over_limit_rejected_at_header
  hostile_array_length_does_not_preallocate
  hosts_ssh_target_rejects_leading_dash
  hosts_toml_roundtrip
  hosts_via_host_must_exist
  local_messages_roundtrip
  local_method_catalog_complete
  missing_required_key_is_error
  rpc_roundtrip_all_methods
  spec_example_daemon_parses
  spec_example_displays_parses
  spec_example_hosts_parses
  spec_example_policies_parses
  unknown_enum_value_maps_to_unknown
  unknown_keys_are_ignored
  version_incompatible_reports_upgrade_hint
  version_negotiates_min_revision
  ```

- 02 契约改动（规则 4，与代码同一提交 `fff2e50`）：
  - § 1.1：补充文本 key / 文本枚举、Option 省略、id/hash byte string、禁止按声明长度预分配、1 MiB 上限读头即拒、顶层 `type` 取值。
  - § 1.2：补充版本区间协商规则与 `hello_reject`。
  - § 1.3：澄清 `request_id` / `delivery` 是信封字段，不重复出现在 params。
  - 新增 § 1.5：列 RPC params/result、事件 payload 与 `presence_lease`。
  - 新增 § 1.6：列错误码目录。
  - § 三开头：补充配置拒绝未知字段、缺省值与校验规则清单。
  - § 4.1：补充 ws-local 信封、`type` 取值、snapshot 节暂为不透明 CBOR、delta op 形状。
- 偏离 / 最小补充：
  - `clipboard.pull` 的 result 在 02 原文只有“申请 ticket”的语义；最小补为 `{ ticket, expires_in_s }`。
  - `host.info`、`host.network_interfaces`、`health_changed` 的细字段在 02 原文不完整；按已有语义补最小结构。
  - `PresenceLease` 线上最小字段为 `{ ttl_ms }`；续租间隔仍由信道参数表控制。
  - ws-local 的 `display.*` 在实现中展开为 `display.list/read_vcp/set_vcp/ensure_capture_target`。
  - `Trigger` 只列 02/03 出现的 `master_usb_arrived`、`master_display_off`、`master_session_unlocked`、`master_session_locked`；`master_lost/returned` 目前只在 01/research 概念描述中出现，未加入配置枚举。
- 审查前自查整改：
  1. `edid_hash` 改为线上 / 配置共用的文本 newtype `EdidHash`；02 § 1.1 同步注明其格式由 R2 回填。
  2. `display.set_vcp` 的 `expected_owner` 改为必填 CAS owner；02 § 1.5 同步去掉可选标记，并新增缺失 key 解码测试。
  3. 控制连接新增 Stream 1 `state_snapshot { seq, state }`；02 § 1.1 / § 1.4 / § 1.5 同步，`state` 暂为 R2 定义的不透明 CBOR。
  4. `decode_payload` 在类型化解码前增加迭代式 CBOR well-formedness 预检：深度上限 32、拒绝 indefinite / 截断项；02 § 1.1 同步。

### 交付物 C（`4b9281c` → `59e7e10` 及本次收尾提交）

- 02 契约补充（规则 4，同提交）：Stream 0/1/2 逻辑编号与 Hello 前置约束；Standby 挂接同一会话、事件扇出全部连接、RPC/租约只走 Active；新增框架应答的 `session.ping`；会话恢复 / 重放 / 快照 / 去重缓存 / 在途请求失效与升档语义；存活判定、Standby 槽位、升档门禁；新增 `connect_stagger_ms=250`、`connect_timeout_ms=3000`、`backoff_initial_ms=1000`、`backoff_max_ms=30000`、`max_idle_timeout_ms=15000`、`rpc_timeout_ms=10000`；出口网卡变化 / 不可达立即降档；升档探测串行（上一次完成后隔 `probe_interval` 发下一次，同一时刻至多一个在途，§ 2.2）。
- 依赖（workspace 精确钉版，均为 brief 核实过发布满 7 天）：`tokio =1.54.1`（2026-10-21）、`quinn =0.11.12`（2026-09-14）、`rustls =0.23.46`（2026-10-14）、`rcgen =0.14.10`（2026-08-28）、`x509-parser =0.18.1`（2026-02-05）、`sha2 =0.11.1`（2026-11-17）、`tracing =0.1.44`、`tracing-subscriber =0.3.23`（dev）、`rand =0.10.4`（2026-11-15）；`ws-proto` path 依赖。rustls/quinn/rcgen 使用 ring，无 aws-lc / openssl。
- 整改后实现（第二、三提交）：client 每连接独立 quinn Endpoint + 包装 `AsyncUdpSocket` 在 `poll_recv` Ready(Ok(n>0)) 时记录 `last_rx`；Stream 0 写/读任务分离、按 `request_id` 分发 pending oneshot、在途上限 32、读侧结束即全量失败并拒绝之后的新插入；`connect_quic`/`hello` 两段式，Hello 串行化锁保证单会话，Hello 受 `connect_timeout` 约束；`PeerRejectedCertificate` 映射 `pinned_key_mismatch`；`max_idle_timeout` 走 `ConnectOptions`。channel 单 actor：`Actor` 结构收拢全部状态，失效切换（ConnClosed / 存活超时 / 出口与依赖变化）统一走 `Actor::fail_active`，升档统一走 `Actor::promote`；从未发出的请求（不论 delivery）保留等新 Active，只有失效连接上的 `at_most_once` 才 `UnknownOutcome`；无 Active 时允许采用新会话（`SharedSession.has_active`），服务端重启 / 会话过期后能重连并收快照；`NoRoute` 按端点状态区分 `BlockedByDependency` / `NotReachableFromHere`；升档探测串行（上一次完成后再隔 probe_interval 发下一次，同一时刻至多一个在途），升档证据由 SwitchRecord.probe_streak 携带；非更优 Idle 端点不周期重排，只在 Standby 槽位变化时触发；应用层 ping 只在 Standby 提升（建连 keep-alive 大于参数）时启动。server：过期/租约截止时刻驱动，`max_connections` 在线计数，每 peer 会话上限，每会话在途信号量背压，挂接 drop guard，处理器独立任务捕获 panic 不挂死 duplicate，`instance_id` 每 `serve()` 稳定，版本检查用 `negotiate` 文案，多余流即关闭，复用 `logic::EventRing`/`DedupCache`。
- ws-proto / 02 一致性修正：`HostInfoResult` 按 02 补齐 `os`/`arch`/`hostname` 等字段（§ 1.5 逐项对齐，清单见提交正文）。
- 实现测试（Mac）：`unit` 11、`tls` 21（新增 key-swap 双向、服务端证书有效期两项、`tls12_rejected_client_side`/`tls12_rejected_server_side` 真实内存握手负例、`server_verifier_mismatch_is_pinned_key_mismatch`、`asserting_verifier_would_accept_key_swap`、`unknown_alpn_rejected`、`version_incompatible_hello_reject`（断言文案含升级提示与双方区间）、`peer_rejected_certificate_maps_to_pinned_key_mismatch`）、`session` 16（新增 `connection_limit_uses_live_count`、`sessions_per_peer_bounded`、`instance_id_stable_across_connections`、`handler_panic_does_not_hang_duplicates`）、`failover` 16（新增 `slow_rpc_does_not_trigger_failover`、`concurrent_calls_on_one_connection`、`channel_uses_single_session`（300ms 代理延迟握手重叠）、`at_most_once_lost_response_yields_unknown_outcome_without_retry`、`events_in_order_across_failover`、`promotion_requires_k3_and_8s_and_no_flap`（probe_streak 证据断言）、`call_without_route_returns_no_route`（一测覆盖 NotReachableFromHere 与 BlockedByDependency 两种断言）、`reconnects_after_server_restart`、`reconnects_after_session_expired`）。`grep -R -n unbounded crates/` 无输出。 两机加锁验证（第四提交后）：Mac `validate.sh` 7 步全过 + failover 连跑 10/10 通过（silent_drop 2733–2743ms，promotion elapsed_since_last_switch 18771–18803ms，streak 均为 3）；Arch `validate.sh` 7 步全过 + failover 连跑 5/5 通过（silent_drop 2744–2760ms，promotion 18771–18800ms，streak 均为 3）。偶发失败根因有二，均已结构性修复：① 升档探测调度重叠（计时器分支与结果分支各自排下一次，超时的探测与下一次探测同时在途，恢复连通时几乎同时成功，streak 抖动期即可达 K=3）—— 改为探测串行：发出后不再排期，on_probe_result 里不论成功或超时都按完成时刻 + probe_interval 排下一次，并删除为此加过的静默清零与 100ms 延迟升档两处非 02 机制（02 § 2.2 已补「探测串行」一句）；② `reconnects_after_server_restart` 重绑竞态 —— shutdown 现 join 全部任务并显式清空会话连接（否则 lease watchdog 经 Shared 保活连接对象，socket 最长 lease TTL 才释放），测试侧用 ephemeral 范围外端口 + 重绑窗口阻断 client 流量 + 确认端口释放后一次 serve。
- Mac 加锁完整 `scripts/validate.sh`：锁立即获得，7 步全过。`cargo deny check`：`advisories ok, bans ok, licenses ok, sources ok`；ring exception-not-encountered warning 已消失（只剩重复版本类 warning）。
- example 本机冒烟（身份文件在仓库外 `~/.cache/ws-dev/r1c4/`，以下只保留前 8 位）：
  - `keygen` → server `7ab748c3…`、client `25eaf0ea…`；`serve --listen 127.0.0.1:17444` → `listening` + 每次 `connected peer=25eaf0ea …`
  - `--call host.info` → exit 0，`HostInfoResult { os: "macos", os_version: "macos", arch: "aarch64", hostname: "localhost", sunshine: None }`
  - `--call host.privacy_status` / `host.network_interfaces` / `display.list` / `sunshine.status` → exit 1，`call error code=NotSupported message=not supported`（示例 handler 除 `host.info` 外均 `not_supported`）
  - `--call bogus.method` → exit 2，打印用法（连接前校验，不发起握手）
  - 换未锚定密钥连接 → exit 1，`connect error code=PinnedKeyMismatch peer rejected our certificate`
  - client 退出前 `close()` 干净关闭（否则会话滞留服务端，快速连续重连会撞 `max_sessions_per_peer=4`）
- Windows 交叉检查：`cargo check -p ws-core --target x86_64-pc-windows-msvc` 在本机止于 ring C 编译链，`'assert.h' file not found`（macOS 无 MSVC 头文件/链接环境）；按 brief 记录，不算失败，留 CI 构建。
- 验收 9、11：见「交付物 D」。

### 交付物 D（R1-D：R2 缺口清单 + 验收 9、11）

1. **提交**：`054a67a`（cherry-pick R2 `c17ffc4`，让本分支 02 先有 trust.toml / `trust.add_client` 契约，规则 4）、`8c7de9e docs(02): R2 gap list contract changes`（02 契约先行）、`462f135`（D1 ws-proto，14 条 + ws-core 编译适配）、`9bde56c`（D1 ws-core，restart 测试改写 / 非 runtime 线程证据 / example stats）。未 push。

2. **14 条对照表**：

| # | 判定 | 改法 |
|---|---|---|
| 1 | 已有 | C 已补 `os` / `arch` / `hostname`；02 § 1.5 补取值 |
| 2 | 改名 | key 已在 C 改为 `mac` / `linux`，本次 `ArchPrivacyStatus` → `LinuxPrivacyStatus` |
| 3 | 改类型 | 新增 `PermissionStatus { granted, denied, not_determined, on_use }`，mac 三项 Sunshine 权限由 bool 改用它 |
| 4 | 改字段 | `gsd_power_suspend_user` / `gsd_power_suspend_gdm` 取代 `gsd_power_suspend_enabled` |
| 5 | 可选化 | `DisplayInfo` 的 `edid_hash` / `uuid` / `connector` 改为可选（`DisplayChanged` 同类型） |
| 6 | 02-only | `expected_owner` 的 CAS 语义定义：本机 `host_id`（64 位小写 hex）比较，不等返回 `cas_mismatch`、不碰总线（02 § 1.3）；ws-proto 类型不变 |
| 7 | 新增 | `SetVcpParams.switch_cooldown_s?`，`DEFAULT_SWITCH_COOLDOWN_S = 4`，`effective_switch_cooldown_s()`；`displays.toml` 缺省同为 4（02 § 3） |
| 8 | 可选化 | `SunshineStatus` 的 `version` / `encoder` / `capture_backend` 可选；`CaptureBackend` 补 `nvfbc` / `wlr` / `x11` |
| 9 | 收紧 | `PairCancelParams` 为空 params，删除 `PairingId`（规则 8：不出现在线协议）；02 § 1.3 |
| 10 | 新增 | `ErrorCode::PairCancelled` / `PairBusy`（02 § 1.6 错误码目录） |
| 11 | 新增 | `VirtualDisplay.hidpi`（缺省 true），hidpi 时宽高必须为偶数（02 § 3 `daemon.toml`） |
| 12 | 新增 | `LocalMethod::TrustAddClient`（02 § 4.1） |
| 13 | 新增 | `config::trust::{TrustFile, TrustedClient}`：拒绝未知字段、`spki_sha256` 文件内唯一、`added_at` 必须带时区（02 § 3.4「信任库」） |
| 14 | 改类型 | `addrs` / `expires_in_s` 已在 C 对齐，本次 `kind` → `InterfaceKind` 七值枚举（02 § 1.5），§ 1.1 指向 § 3.2「`edid_hash` 定义」 |

   另：每条带往返测试（ws-proto 52 项全过），新增可选字段另有「缺省按旧形状解码」测试；`SpkiSha256` 反序列化复用 `FromStr`；`RpcMethod` 文档注释归位。
   **`pair_cancel` 范围注记**：取消对象是「同一已认证 `host_id` 的在途 `pair_begin`」，不是「本控制连接」——信道切换后取消可能走另一条连接；R2 的 `PairingCoordinator` 必须记住发起方 `host_id`。

3. **验收 1（门禁）**：两机各自加锁跑完整 `scripts/validate.sh`，锁均立即获得（无等待、无 40 分钟残留）。
   - Mac（`/tmp/ws-r1d-evidence/Z-mac-validate.txt`）：7 步全过（fmt / clippy / test / deny / unsafe 位置门 / forbid 门 / 画板索引）。test：failover 16、session 17、tls 21、unit 11、ws-proto 52，全绿。
   - Arch（`~/ws-r1d-evidence/Z-arch-validate.txt`）：7 步全过，test 计数同上（failover 24.09s）。

4. **验收 9（跨机握手）**：身份文件在仓库外 `~/.cache/ws-dev/r1d/`（0600），release 构建 `target/release/examples/handshake`。7443 端口锁按 Mac → Arch 顺序立即获得；两方向完成后双向释放。
   - **方向 1**：Mac server（`cb917300…`）`serve --listen 10.0.0.2:7443 --trust c52a8924…(arch-client) --hold-secs 120`；Arch client（`c52a8924…`）`connect --addr 10.0.0.2:7443 --bind 10.0.0.3 --pin cb917300… --call host.info --hold-secs 30` → exit 0，`connected revision=1 min_revision=1 resume=SnapshotRequired session=67057c08`，`HostInfoResult { os: "macos", os_version: "macos", arch: "aarch64", hostname: "localhost", sunshine: None }`；服务端 `connected peer=c52a8924 addr=10.0.0.3:54227`。
     - N1（未锚定 client 密钥 `rogue`）→ exit 1 `connect error code=PinnedKeyMismatch peer rejected our certificate`；N2（错误 pin = Arch rogue id）→ exit 1 `connect error code=PinnedKeyMismatch pinned key mismatch: expected …, actual cb917300…`。
     - 服务端收尾 `stats connections_accepted=1 handshakes_rejected=2 live_connections=0 sessions=1`（两次负例各记一次 rejected）。
   - **方向 2**：Arch server（`64bf77ba…`）`serve --listen 10.0.0.3:7443 --trust ac07caf8…(mac-client)`；Mac client（`ac07caf8…`）`connect --addr 10.0.0.3:7443 --bind 10.0.0.2 --pin 64bf77ba… --call host.info --hold-secs 30` → exit 0，`connected revision=1 … session=7c141fee`，`HostInfoResult { os: "linux", os_version: "linux", arch: "x86_64", hostname: "localhost", sunshine: None }`；服务端 `connected peer=ac07caf8 addr=10.0.0.2:54358`。
     - N1（Mac rogue）→ exit 1 `PinnedKeyMismatch peer rejected our certificate`；N2（错误 pin = Mac rogue id）→ exit 1 `PinnedKeyMismatch pinned key mismatch`。
     - 服务端收尾 `stats connections_accepted=1 handshakes_rejected=2 live_connections=0 sessions=1`。
   - 清理确认：两方向结束后两机 `pgrep -fl 'examples/handshake'` 均为空；7443 端口锁与测试锁全部释放。证据文件：Mac `/tmp/ws-r1d-evidence/D2-1-mac-serve.txt`、`D2-2-mac-connect{,-N1,-N2}.txt`；Arch `~/ws-r1d-evidence/D2-1-arch-connect{,-N1,-N2}.txt`、`D2-2-arch-serve.txt`。

5. **验收 11（RSS）**：release 构建（`target/release/examples/handshake`），`ps -o rss=`（KiB），Arch 另取 `/proc/<pid>/status` 的 VmRSS / VmHWM。

| 机器 | 角色 | 状态 | RSS KiB | MiB | VmHWM KiB |
|---|---|---|---|---|---|
| Mac | server | idle 无 client | 3728 | 3.6 | — |
| Mac | server | 1 client 空闲 | 4640 | 4.5 | — |
| Mac | client | 连接后空闲 | 4560 | 4.5 | — |
| Arch | server | idle 无 client | 5784 | 5.6 | 5784 |
| Arch | server | 1 client 空闲 | 6264 | 6.1 | 6264 |
| Arch | client | 连接后空闲 | 6164 | 6.0 | 6164 |

   空闲 RSS 均在 4–7 MiB 量级，VmHWM 与 VmRSS 持平（无增长迹象）。

6. **AppKit 主线程确认**：ws-core 没有 `#[tokio::main]`、没有任何代码假定主线程；异步 API 与 `spawn_channel`（内部 `tokio::spawn`）必须在 tokio runtime 上下文内调用，但在哪个线程不限。`ServerHandle` 的同步方法（`publish` / `publish_to` / `peer_addrs` / `disconnect_peer` / `close_listener` / `stats` / `local_addrs`）与 `TrustStore` 可从无 runtime 的裸线程（如 AppKit 主线程）调用——证据 `server_handle_usable_from_non_runtime_thread`（`std::thread::scope` 内断言 `Handle::try_current().is_err()`，publish / peer_addrs / stats / trust insert+remove / disconnect_peer 全部生效，客户端在 Stream 1 收到事件、连接 2s 内关闭）。`ServerHandle` 不是 `Clone`，跨线程共享用 `Arc`；`shutdown(self)` 是异步的、必须在 runtime 上调用。`ServiceHandler` 回调跑在 tokio worker 线程，R2 若有 AppKit 操作需自行 hop 回主线程。

7. **固定端口测试改写**：`reconnects_after_server_restart` 改用 OS 分配端口 + 同端口重绑（5ms 轮询等待释放，截止 20s），删除 21000 段固定端口与 `high_free_ports`。同端口重绑成功即 shutdown 释放 socket 的证据（真实 daemon 重启就绑定 7443）。残余风险（注释写明）：释放出的端口在 ephemeral 范围内，测试进程内并发的 port-0 绑定理论上可能在 ≤5ms 窗口抢走它导致失败——属测试固有竞态，非产品缺陷。本地 10/10 + 两机门禁各一次全过。

8. **合并注记**：`round-02` 合并时 02 § 3.4「信任库」会在「未知 key …」一行冲突——取 round-01 的版本；§ 1.1 现指向 § 3.2「`edid_hash` 定义」，该节在 round-02 上。

### 审查第 1 轮整改（R1-E，23 条采纳项；#11 不采纳未做）

1. **提交**（未 push）：`a4a8b83 docs(02)`（契约先行，规则 4）→ `54f680a` #1 → `e0f0bcf` #9 #10 #12 #13 #14 #20 #23 → `2fa2aef` #15 → `24fee2d` #16–#19 → `b3b02c3` #21 → `dde0e7e` #24 → `9b446f4` #2–#8 → `b73b661` #22 → `5cdfbf3` #14 #21 测试加固 → `2041e73` #5 #6 测试修正。`b3b02c3` 单独检出时有一处 unused import 未过 clippy，`dde0e7e` 已修（正文注明；未改写历史）。
2. **02 改动**（`a4a8b83`）：§ 1.1 出帧前做与解码相同的校验（#19）、Stream 0 / 1 异常结束视为控制连接失效（#4）；§ 1.4 其他连接等首份快照（基线）送达后再 Hello、基线前不交付事件、首条连接在基线前失效则丢弃 `session_id` 重新 Hello（#3），升档后留在原连接上等待的请求在该连接关闭时按失效处理（#2）；§ 1.5 `params` 不合法回 `invalid_params` 并继续读 Stream 0（#20）；§ 2.2 接任 Active 的存活窗口从接任时刻起算并立即 ping（#5）、仅换出口网卡的可达端点立即重连（#6）；§ 3 `admin_url` 的 authority 不得含用户信息（#16）；§ 3.4 `trust remove` 覆盖尚未完成 Hello 的连接（#13）。#17 #18 原文已有要求，未改 02。
3. **逐条**（前置 / 后置输出在 Mac `/tmp/ws-r1e-evidence/<条目>-{prefix,postfix}*.txt`）：

| # | 改法 | 测试 | 修复前 |
|---|---|---|---|
| 1 | `Pending::{new, complete, wait}`，`complete` 用 `send_replace` | `server::tests::dedup_pending_complete_before_wait_is_visible`（先 complete 后 wait） | 失败（`wait` 挂死，1s 超时） |
| 2 | `fail_conn_inflight` / `dispatch_pending` 统一处理连接失效：at_most_once → `UnknownOutcome`，其余原 `request_id` 在当前 Active 重发；接入 fail_active、替换旧 Standby、非 Active 连接关闭、env 关闭；`on_call_done` 忽略本地失败；client 的 Stream 0 读 / 写任务退出即关连接 | `standby_inflight_resent_after_promoted_conn_closes`（at_least_once / at_most_once） | 失败（`Err(Closed)`） |
| 3 | `SharedSession.baseline`：基线前不发 resume Hello（退避重试）、排序器丢事件不推进序号；fail_active 在基线前清会话 | `standby_events_not_delivered_before_baseline_snapshot`、`first_conn_lost_before_baseline_gets_fresh_snapshot` | 均失败（首个交付是 `Event seq=1`；5s 内无快照） |
| 4 | client Stream 1 读 / 解码失败即关连接（消费端离去除外） | `stream1_failure_reconnects_and_resyncs` | 失败（5s 无快照） |
| 5 | `Actor.active_since`，存活判定与截止时刻用 `max(last_rx, active_since)`；Active ping 立即首发 | `promoted_standby_not_killed_by_stale_last_rx`（后建 Standby，5s keep-alive，静默 3.5s 后接任） | 失败（`stale_ms=3501 expired=true`，接任即被 Liveness 判死）。初版测试用了启动期 Standby（1s keep-alive），且回退不完整，曾误报「修复前通过」，已重写重测 |
| 6 | Active 仅换网卡名时保持 Connected，由 fail_active 置 Idle 立即重连；只有不可达 / 被阻断才跳过 | `egress_interface_change_reconnects_single_endpoint`（断言出现新切换） | 失败（5s 未重连） |
| 7 | 删除无消费者的 Standby `last_rx` 截止时刻；`next_attempt` 只对 Idle 生效，标记跳过时清除；定时器分支加 `trace!` | `idle_timer_does_not_spin`（两场景各数 3s 唤醒次数，上限 30） | 失败（3s 内 2357 次）；修复后 1 / 2 次 |
| 8 | `Inflight.task` 存 `AbortHandle`，请求结束即中止发送任务；client 许可移入 pending 条目，写入前取消即移除，写入后取消只丢弃等待端、许可随在途请求持有到响应或连接清理 | `timed_out_calls_are_not_sent_later`、`cancelled_send_request_keeps_permit_until_response` | 均失败（超时后仍发出，执行 40 次；第 33 个请求被发出） |
| 9 | 监听注册表与 accept 循环共享，锁内按 `Σ open_connections` 检查并同步 accept；控制路径全部退出点关连接 | `connection_cap_counts_full_quic_lifetime`、`connection_cap_includes_data_connections` | 均失败（16 个并发全部接受；数据连接在线时控制连接仍能连上） |
| 10 | 读完整帧后再申请执行许可，响应进入发送阶段即释放 | `idle_connection_does_not_starve_session_inflight` | 失败（第 2 次调用挂死） |
| 12 | 全部地址绑定成功后才启动任务，失败时关闭已建端点 | `serve_partial_bind_failure_releases_ports` | 失败（P1 未释放） |
| 13 | 挂接前在会话锁内复核信任库；`disconnect_peer` 在锁内关闭 | `untrusted_midhandshake_connection_is_closed` | 失败（撤销后 Hello 仍成功） |
| 14 | 每会话 `lease_serial`：续租与到期回调串行，到期前在锁内复核 deadline 与会话 | `lease_renewal_and_expiry_are_serialized` | 失败（最终状态 Expired）；加固后未修复版 5/5 失败、修复后 10/10 通过。该测试复现的是回调交叠（同一根因），审查所述「复核后到回调前」的窄窗口由同一把锁关闭，未单独复现 |
| 15 | 唯一临时名 + `hard_link` 不覆盖发布，`AlreadyExists` 时回到加载分支 | `identity_concurrent_create_same_host_id`（20 轮 × 8 线程） | 失败（共享临时名 `File exists`） |
| 16 | 按 URL 语法取 authority：拒绝 `@`、v6 括号后只许 `:port`、端口为 u16 数字、host 为回环 IP | `admin_url_rejects_userinfo_and_bad_host`、`admin_url_accepts_loopback_forms` | 失败（`https://127.0.0.1:47990@evil.example/` 被接受） |
| 17 | `Action` 加 `deny_unknown_fields` | `policies_action_rejects_unknown_fields` | 失败（拼错的键被接受）。其余 config struct 均已拒绝未知字段，剩余单元枚举不适用 |
| 18 | `LocalRequest.delivery`（复用 `Delivery`，总是编码，缺省 at_least_once，重复键报错） | `local_request_preserves_delivery` | 失败（往返后 delivery 丢失） |
| 19 | `encode_frame` 出帧前复用 well-formed / 定长 / 深度 / 顶层 map 校验 | `encode_frame_rejects_illformed_raw_cbor` | 失败（indefinite 与 40 层嵌套都能出帧） |
| 20 | `Request::peek_head` 取信封；类型化解码失败时回 `invalid_params` 并继续读，信封不可解析才关连接 | `malformed_params_rpc_returns_invalid_params`、`request_peek_head_extracts_envelope` | 失败（连接被终止，得到 `Closed`） |
| 21 | 只补测试：两侧「锚定证书通过、握手签名错误」负例，断言 `InvalidCertificate(BadSignature)` 且不是 pin 失败；两侧灵敏度对照（签名校验退化为断言时握手成功） | `tls13_signature_failure_{rejected,accepted_when_signature_check_asserted}_{client,server}_side` | 生产校验器本就正确，测试直接通过；临时把生产 `verify_tls13_signature` 改为断言通过时两个负例失败（`21-prefix.txt`），已还原 |
| 22 | 测试改为确认进入 handler 后只断回包方向，断言 `UnknownOutcome` 且执行恰好 +1 | `at_most_once_lost_response_yields_unknown_outcome_without_retry` | 通过（测试质量项，原产品行为正确） |
| 23 | **偏离裁定**：未删除 `response_queue_per_connection`，改为让它生效（每连接发送阶段信号量，拿到发送位后才释放执行许可）。理由：#10 把执行许可提前到发送阶段释放后，等待写回的任务没有其他上限，违反规则 12「通道一律有界」 | `response_send_queue_bounds_pending_writes`（裸 quinn 客户端 2 KiB 接收窗口、不读响应） | 通过（修复前许可持有到写完，同样有界；该测试守的是 #10 之后的上限） |
| 24 | `handshake` 示例按 `cfg(unix)` 编译，非 unix 给打印提示并退出 2 的入口 | 本机翻转 cfg 后 `cargo check --example handshake` 通过（`24-flipped-check.txt`），已还原；Windows 交叉检查仍受 ring / MSVC 头文件限制 | — |

4. **对外 API 变化**（R2 接线用）：
   - `ws_proto::local::LocalRequest` 新增 `delivery: Delivery`（构造处需补字段）。
   - 新增 `ws_proto::wire::rpc::Request::peek_head(&[u8]) -> Option<(RequestId, RpcMethod)>`。
   - `ServerLimits.response_queue_per_connection` 保留，语义改为每连接发送阶段上限；`max_inflight_per_session` 改为「读完帧到响应进入发送阶段」的执行许可。
   - 行为变化：`ServerHandle::disconnect_peer` 前须先 `TrustStore::remove`；`ServiceHandler` 的 `on_lease` / `on_lease_expired` 同一会话内不再交叠；丢弃 `ControlClient`（或其 Stream 0 / 1 异常结束）会关闭连接；信道的 Standby 等首份快照送达后才 Hello。
5. **验收 1（最终态 `2041e73`，两机加锁）**：Mac / Arch `scripts/validate.sh` 均 7 步全过，测试计数一致：ws-core lib 1、failover 24、session 26、tls 25、unit 12、ws-proto 58。failover 连跑 Mac 10/10、Arch 5/5 全绿，无偶发失败。日志 Mac `/tmp/ws-r1e-evidence/Z-mac-{validate,failover-x10}.txt`，Arch `~/ws-r1e-evidence/Z-arch-failover-x5.txt`。
6. **验收 5–8 实测（与交付物 C 对照）**：

| 项 | Mac | Arch | 交付物 C | 变化 |
|---|---|---|---|---|
| 7 静默丢包 `Liveness` | 2733–2744 ms（n=10） | 2744–2769 ms（n=5） | 2733–2743 / 2744–2760 ms | 持平（Arch 上限 +9 ms） |
| 7 端点关闭 `ConnectionLost` | 0–2 ms | 0–2 ms | 0 ms | 计时粒度内 |
| 7 `via_host` 下线 / 出口下线 | 0 ms | 0 ms | 0 ms | 无 |
| 8 升档 streak / 距上次切换 | 3 / 18798–18816 ms | 3 / 18794–18807 ms | 3 / 18771–18803 ms | 持平 |

   验收 5、6 的测试全部通过（计数见上）；新增测试见上表。
7. **待现场**：无。

### 审查第 2 轮整改（R1-F，19 条全部采纳；含同类自查）

1. **提交**（未 push）：`aa3a0aa docs(02)`（契约先行，规则 4）→ `64c4b86` #12 → `6622714` #16 #19 → `4047eb6` / `2f213b0` fmt 补折行 → `b50b080` #14 #17 #18 → `d8f9f4d` #2 #11 → `5d6c69b` #6 #7 → `4fc6d96` #8 #9 #10 #15 → `5ee004a` 自查 S2 S3 → `190b2bb` #4 #5 → `64a4636` #1 #3 #13 → `6934d17` 自查 S1。每个提交单独编译、`clippy --all-targets -D warnings` 干净；`6622714` 与 `4047eb6` 漏跑 `cargo fmt`，单独检出时 `fmt --check` 不过，后两个提交只补折行（未改写历史）。
2. **02 改动**（`aa3a0aa`）：§ 1.4 客户端已放弃的连接尝试即使随后握手成功，也不采用它拿到的 `session_id`（#1）；§ 1.2 服务端在 `hello_reject` 送达后（最长 Hello 超时）主动关闭连接（#9）；§ 1.5 信封键重复、`delivery` 类型错误属于信封错误（关连接），不是 `invalid_params`（#12）；响应编码不合法或超过 1 MiB 时改回同 `request_id` 的 `internal`，Stream 0 写入失败关连接（#7）。#8 的要求 02 § 3.4 已有，未改。
3. **逐条**（前置 / 后置输出在 Mac `/tmp/ws-r1f-evidence/{pre,post}-r2-*.txt`）：

| # | 改法 | 测试 | 修复前 |
|---|---|---|---|
| 1 | 丢弃握手成功但已作废的尝试时，若基线未齐且共享会话正是它拿到的 `session_id`，清空会话（基线前只有创建者能持有该会话，不需新字段）；作废分支与「不更优」分支都调用 | `abandoned_hello_does_not_wedge_session`（可控假服务端：Hello 挂起 → 出口断开 → 放行 → 出口恢复） | 失败（`second hello must arrive`：之后每次尝试都因 `session baseline pending` 在 Hello 前退出） |
| 2 | 原请求保留自己创建的 `Pending` 克隆并总是完成它；会话是否还在只决定是否写去重缓存 | `server::tests::dedup_waiter_completes_after_session_evicted`（等到 `dedup_hits ≥ 1` 再删会话） | 失败（重复请求 1s 超时） |
| 3 | 信道在途许可随 `CallJob` / `Inflight` 持有到条目移除；`on_call` 丢弃调用方已取消的 job；`dispatch_pending` 移除未发出且已取消的条目 | `cancelled_channel_calls_are_not_executed_later`（无路由时 40 次 20ms 超时调用，恢复后再发新调用） | 失败（恢复后执行 40 次） |
| 4 | client 写队列元素带 token；writer 写前在 pending 锁内核对 id + token 并置 `written`，排队期间取消的请求跳过、许可释放 | `queued_request_cancelled_before_write_is_not_sent`（假服务端 1024 B 流窗口不读，30 个请求中止最后 5 个） | 失败（被中止的请求仍写出） |
| 5 | 同 id 在途时 `send_request` 立即返回新增的 `CallError::DuplicateRequestId`；取消守卫按 id + token 只动自己的条目。与 R2 缺口清单第 21 条是同一问题，一并解决 | `duplicate_inflight_request_id_is_rejected` | 失败（第二次调用 1s 超时，第一次得到 `Closed`）。测试引用新变体，前置证据在只加变体声明、未改逻辑的树上测得 |
| 6 | 读循环先取每连接发送位，再取会话执行许可；处理完立即归还执行许可再写出 | `stalled_old_connection_does_not_starve_session_inflight`（执行上限 4、发送上限 2；旧连接 2 KiB 接收窗口、100 个请求不读） | 失败（同会话新连接调用 3s 超时） |
| 7 | 两条响应写出路径共用一个 helper：编码失败改回 `internal`（再失败关连接），写失败关连接 | `oversized_response_becomes_internal_error`、`response_write_failure_closes_connection` | 均失败（调用挂起；客户端停止接收后连接不关） |
| 8 | `pending_hello` 登记 TLS 完成、尚未挂接的控制连接，退出由守卫移除、挂接时在会话锁内移除；登记后立即复核信任；`disconnect_peer` 同时关闭两类连接（锁序 sessions → pending_hello） | `revoked_trust_closes_pending_hello_connection`（撤销后不发 Hello，1s 内必须关） | 失败（等到 5s Hello 超时） |
| 9 | 版本拒绝改为内联：写拒绝帧 → `finish` → 等 `stopped()`（对端确认收到），整体受 Hello 超时约束，随后服务端主动关闭 | `hello_reject_server_closes_connection`（客户端 200ms keep-alive、不主动关） | 失败（3s 内未关）。`version_incompatible_hello_reject` 连跑 20/20，客户端仍能先读到拒绝帧 |
| 10 | 注册表项加 `closed` 标记：关闭中的监听器上的连接排空前继续计入上限；accept 任务 `wait_idle` 后自行移除、释放 socket；`local_addrs` 不再列出关闭中的地址 | `closing_listener_connections_still_count_toward_cap`（L1 前置 250ms 单向延迟代理，上限 2） | 失败（排空期间经 L2 的第三条连接被接受）；修复后约 6s 内排空并释放 L1 端口 |
| 11 | 续租拿到串行锁后复核会话仍在，已删除则不发布；watchdog 改为配对语义：到期时不再查会话存活，发送端全部析构（会话删除）时，若最后一个租约未结清，补发恰好一次 `on_lease_expired`；`ServiceHandler::on_lease_expired` 文档同步 | `stale_lease_after_session_eviction_is_not_left_online`（到期回调阻塞期间续租排队，断开并由新会话淘汰旧会话后放行） | 失败（旧会话最终停在 Leased，再无到期回调） |
| 12 | 请求信封解析提取为 `decode_request_envelope`，`Request::decode` 与 `peek_head` 共用；`peek_head` 先经 `scan_type` 校验 `type` | `peek_head_rejects_invalid_envelope` | 失败（整数 `delivery`、重复 `request_id`、重复 `method` 都返回 Some） |
| 13 | 环境 watch 返回 Err 后用 `if env_open` 摘掉该 `select!` 分支；actor 每轮循环加 `trace!`（target `ws_core::channel::loop`） | `closed_env_watch_does_not_spin`（3s 唤醒上限 50） | 失败（3s 内 3,511,552 次） |
| 14 | 写入 / 落盘失败时删临时文件并返回原始错误；`#[cfg(test)]` 注入点 | `identity::tests::tmp_file_removed_when_write_fails` | 失败（目录残留临时私钥文件） |
| 15 | `serve()` 绑定前拒绝 `event_queue_per_connection` / `response_queue_per_connection` / `max_inflight_per_session` 为 0 或超过 `Semaphore::MAX_PERMITS` | `serve_rejects_zero_capacity_limits` | 失败（三项为 0 时 `serve` 均返回 Ok） |
| 16 | 方括号内只接受 IPv6 回环，无括号只接受 IPv4 回环 | `admin_url_rejects_bracketed_ipv4` | 失败（`https://[127.0.0.1]:47990` 被接受） |
| 17 | 空父路径按 `.` 处理，建目录判断与目录 fsync 共用 | `load_or_create_single_segment_relative_path`（独立测试进程 `tests/identity_cwd.rs`，因要改 cwd） | 失败（`Err`） |
| 18 | `use std::path::Path` 加 `#[cfg(unix)]` | Windows 交叉 clippy 受 ring / MSVC 头文件限制无法运行；改用翻转 cfg（`unix` → `not(unix)`）后跑 `clippy -p ws-core --lib -D warnings`，已还原 | 失败（`unused import: std::path::Path`）；修复后干净，翻转未暴露其他告警 |
| 19 | `LinkKind` 补 `Other`（`other`） | `link_kind_accepts_other` | 失败（`kind_hint = "other"` 解析报错） |

4. **同类自查**（`channel.rs` / `client.rs` / `server.rs` / `identity.rs` 按四类各过一遍）：
   - 取消安全：**S1** `ControlClient::send_lease` 在调用方 future 里直接写复用的 Stream 2；信道在升档 / 失效时 `abort` 租约任务，写到一半被取消会在 Stream 2 留下半帧，此后租约帧序错位、续租无声停止（服务端不接受第二条单向流，换流不可行）。改为写帧期间被取消即关闭整条连接；等锁或 `open_uni` 阶段取消不关。测试 `cancelled_lease_write_closes_connection`（假服务端 16 B 流窗口，租约帧约 35 B 写不全）：修复前失败（1s 内未关连接）。其余路径（Stream 0 写在独立任务里、spawn_call / probe / ping 的中止）无同类问题。
   - 淘汰之后的回调与等待者：除 #2 #11 外，**S3** `handle_connection` 在 `on_connected` 之后才查会话的执行许可，查不到就返回、不调用 `on_disconnected`（仅 shutdown 清空会话时可达）。改为在挂接块内一并取出，删除这条提前返回。窗口无法确定性触达，无测试。
   - 提前退出路径的资源释放：**S2** 服务端 `event_writer` 写失败或快照丢失后直接退出、不关连接，连接名额要等对端察觉才释放，也违反 02 § 1.1「发现的一方关闭整条连接」。改为所有退出路径都关闭连接。测试 `event_stream_failure_closes_connection`（首份快照不可编码，裸客户端不主动关）：修复前失败（2s 内未关）。`identity.rs` 除 #14 外无残留路径。
   - 已关闭通道在 `select!` 里空转：除 #13 外无同类（`lease_watchdog` 遇 Err 即返回，`expire_sessions` 用 `Notify`，其余为 `while let` 循环）。
   - 看过、判定不算缺陷：信道关停后，仍在错峰等待的建连任务最多再跑 `connect_timeout`，握手成功后因 actor 已退出而立即丢弃并关闭，不会串到新信道。
5. **对外 API 变化**（R2 接线用）：
   - `ws_core::client::CallError` 新增 `DuplicateRequestId`（`code()` 为 `invalid_params`，不属于本地连接失败）；穷尽匹配 `CallError` 的地方要补分支。
   - `ws_proto::config::hosts::LinkKind` 新增 `Other`（`other`）；穷尽匹配要补分支。
   - `ServiceHandler::on_lease_expired` 语义：租约到期，或租约有效期内所属会话被删除（淘汰 / 服务端关闭）时调用；每次 `on_lease` 之后必有续租或恰好一次 `on_lease_expired`。按 `host_id` 记录在线状态的实现，可能收到已被新会话取代的旧会话的到期回调，按 `peer.session_id` 区分。
   - `ServerLimits`：`max_inflight_per_session` 只覆盖正在执行处理器的任务；`response_queue_per_connection` 是每连接「执行中 + 写出中」的合计上限，耗尽时读循环停读。`serve()` 拒绝这两项及 `event_queue_per_connection` 为 0。
   - `ServerHandle::disconnect_peer` 也关闭 TLS 已完成、尚未 Hello 的连接；`close_listener` 之后，该地址上的连接排空前仍计入 `max_connections`。
   - 行为：`ControlClient::send_lease` 写到一半被取消会关闭连接；`send_request` 在写队列中被取消的请求不再写出。
6. **验收 1（最终态 `6934d17`，两机加锁，均未等锁）**：Mac / Arch `scripts/validate.sh` 均 7 步全过，计数一致：ws-core lib 3、failover 27、session 38、tls 25、unit 12、identity_cwd 1、ws-proto 61。failover 连跑 Mac 10/10、Arch 5/5，每次 27/27，无偶发失败。日志 Mac `/tmp/ws-r1f-evidence/Z-mac-{validate,failover-<i>,failover-loop}.txt`，Arch `~/ws-r1f-evidence/`（已拷回 Mac `/tmp/ws-r1f-evidence/arch/`）。
7. **验收 7–8 实测**（与第 1 轮整改对照）：

| 项 | Mac（n=10） | Arch（n=5） | 第 1 轮整改 | 变化 |
|---|---|---|---|---|
| 7 静默丢包 `Liveness` | 2746–2751 ms | 2745–2751 ms | 2733–2744 / 2744–2769 ms | 持平 |
| 7 端点关闭 `ConnectionLost` | 0–1 ms | 0–1 ms | 0–2 ms | 无 |
| 7 `via_host` 下线 / 出口下线 | 0 ms | 0 ms | 0 ms | 无 |
| 8 升档 streak / 距上次切换 | 3 / 18795–18805 ms | 3 / 18787–18806 ms | 3 / 18794–18816 ms | 持平 |

8. **失败项**：无。**待现场**：无。

### 审查第 3 轮整改（R1-G，采纳 7 条：#1 #3 #5 #6 #7 #8 #9；#2 不采纳、#4 记 BACKLOG，均未做；本批不做同类自查）

1. **提交**（未 push）：`0cbd9c6 docs(02)`（契约先行，规则 4）→ `a9e8539` #6 → `5f52e0e` #7 → `a755e25` #5 → `3cf1cb8` #1 → `2f8bdab` #3 → `a50334f` #8 → `885882f` #9 → `007d7ad` #7 测试 helper 清理（删掉恒无操作的参数）。代码提交逐个检出跑 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`，8/8 通过（`/tmp/ws-r1g-evidence/per-commit.txt`）。
2. **02 改动**（`0cbd9c6`，§ 1.5）：任一顶层键重复（含未知键）属于信封错误（#7）；没通过 § 1.1 结构检查（截断、深度超限、indefinite 长度）的帧不做信封辨认，直接关连接（#6）；成功结果的类型与 `method` 不符，与其他编码失败一样改回 `internal`（#5）。#1 #3 #8 #9 不涉及契约。
3. **逐条**（前置 / 后置输出在 Mac `/tmp/ws-r1g-evidence/{pre,post}-r3-*.txt`）：

| # | 改法 | 测试 | 修复前 |
|---|---|---|---|
| 1 | 读循环申请发送位和执行许可时，同时 `select` `conn.closed()`；连接已关就退出读循环，脱附并调用 `on_disconnected`，已开始的处理器照常完成 | `closed_conn_waiting_for_send_slot_detaches`（发送上限 1）、`closed_conn_waiting_for_inflight_permit_detaches`（执行上限 1）。两者每会话连接上限都是 1，处理器被闸住；第二个请求停在等待上时关闭连接，3s 内带 resume 重连必须成功 | 均失败（`resume reconnect must succeed within 3s`：旧连接没有脱附，被拒 `too many session connections`） |
| 3 | `spawn_connect` 改用 `lock_owned` 持 Hello 锁；Hello 成功后不写共享会话，guard 随 `Internal::Connected` 交给 actor。actor 在 `on_connected` 确认该尝试仍有效后，用 `adopt_session` 采纳会话（原逻辑整段搬入；与 Active 冲突仍按 `session mismatch` 走原 Err 分支），处理完才释放锁。作废的尝试不再发布会话，会话采纳与下一次 Hello 仍串行 | `stale_hello_does_not_back_off_other_endpoint`（两个假服务端：A 的 Hello 挂起 → A 出口断开 → B 出口恢复、停在 Hello 锁上 → 放行 A；B 必须在 700ms 内发出不带 resume 的 Hello） | 失败 5/5（`B hello must arrive within 700ms without backoff`：B 看到 `(S, baseline=false)` 后进入 1s 退避）；修复后 10/10 |
| 5 | `Response` 编码前核对成功结果的变体与 `method`（新增私有 `RpcResult::method()`），不符即编码错误；服务端 `write_response` 已有的回退改回同 `request_id`、同 `method` 的 `internal`。server.rs 未改 | `response_encode_rejects_result_method_mismatch`（ws-proto）、`mismatched_result_variant_becomes_internal_error`（`host.info` 处理器返回 `SessionPing` 结果；同连接的后续调用必须成功） | 均失败（编码返回 Ok；客户端解码失败后关闭连接，调用得到 `Closed`） |
| 6 | `peek_head` 去掉开头的 `scan_type`，`type` 判别移到 `EnvelopeHead::decode` 第一步。`decode_payload` 先做结构检查（定长、深度 ≤ 32、顶层 map）才调用 decode，`skip` 与信封解析因此只作用在已校验的字节上 | `peek_head_checks_frame_structure_before_scanning`（ws-proto 单测，用 `#[cfg(test)]` 计数器统计 `scan_type` 调用；深度 40、`0x9f 0xff`、截断三种载荷必须返回 None 且计数为 0，合法信封作对照返回 Some）；`malformed_frame_structure_closes_connection`（同样三种载荷经 Stream 0 发出，必须没有响应帧并关闭连接） | 单测失败（计数为 1：结构检查前已经遍历了载荷）。server 测试修复前就通过：旧代码随后的 `decode_payload` 同样返回 None，外部行为不变，差别只在结构检查前多做的那次遍历 |
| 7 | `decode_request_envelope` 用 `HashSet` 检查全部顶层键唯一（不按对端声明的长度预分配），取代原来只查已知字段的四处判断；只出现一次的未知键照旧跳过 | `request_envelope_rejects_duplicate_unknown_keys` | 失败（含两个同名未知键的请求解码为 Ok；params 不合法时 `peek_head` 返回 Some） |
| 8 | `send_request` 等许可之前先查同 id 是否在途；拿到许可后在插入锁内的复核保留 | `duplicate_id_rejected_before_waiting_for_permit`（32 个在途请求占满客户端许可，再发同 id 必须在 500ms 内得到 `DuplicateRequestId`） | 失败（`Elapsed`：卡在等许可） |
| 9 | `FAIL_TMP_SYNC` 与 `identity::tests` 改为 `#[cfg(all(test, unix))]` | Windows 交叉编译仍受 ring / MSVC 头文件限制；改为临时把 identity.rs 里的 `unix` 翻成 `windows`，再编译 lib 单测目标（`cargo test -p ws-core --lib --no-run`），已还原 | 失败（`no associated function load_or_create`，identity.rs:268/273）；修复后 lib 单测目标编译干净 |

4. **附带发现（未改，待裁定）**：`crates/ws-core/tests/unit.rs` 的 `identity_file_created_0600`、`identity_reload_same_host_id`、`identity_rejects_group_readable_key` 直接调用 `Identity::load_or_create`（第 101、116、125 行），没有 unix 门，真实 Windows 上 `--all-targets` 仍会在这里编译失败（翻转编译的输出里可见 `unit.rs:101`）。问题从 R1 起就有，CI 的 Windows runner 只跑 `cargo build --workspace`，所以没暴露。本批只修这 7 条，未改。
5. **对外 API 变化**（R2 接线用）：没有新增公开项，以下是行为变化。
   - `Response` 编码时，成功结果的变体与 `method` 不符会返回编码错误（`encode_frame` 返回 Err），服务端据此回 `internal`：`ws-daemon` 的处理器必须返回与方法对应的结果变体。
   - 请求信封里任一顶层键重复（含未知键）即解码失败，服务端关闭连接。
   - `ControlClient::send_request`：同 id 在途时，即使许可已占满也立即返回 `DuplicateRequestId`。
   - 服务端：读循环等发送位或执行许可时，连接一关闭就立即脱附并调用 `on_disconnected`，此时该连接上已开始的处理器可能还在执行。
6. **验收 1（最终态 `007d7ad`，两机加锁，均未等锁）**：Mac / Arch `scripts/validate.sh` 均 7 步全过，计数一致：ws-core lib 3、failover 28、session 43、tls 25、unit 12、identity_cwd 1、ws-proto lib 1 + protocol 63。Arch 上的 `.git` 指向 Mac 路径，不能 `git log`；改为比对 `crates/` 下全部 `.rs` 的 sha256，两机一致。failover 连跑 Mac 10/10、Arch 5/5，每次 28/28，无偶发失败。日志：Mac `/tmp/ws-r1g-evidence/Z-mac-{validate,loop,failover-<i>}.txt`，Arch 拷回 Mac `/tmp/ws-r1g-evidence/arch/`。
7. **验收 7–8 实测**：连跑命令没有带 `--nocapture`，日志里取不到时序；每台机器另跑了一次带 `--nocapture` 的（均 28/28），下表是这一次的单点值。

| 项 | Mac | Arch | 第 2 轮整改（区间） | 变化 |
|---|---|---|---|---|
| 7 静默丢包 `Liveness` | 2750 ms | 2745 ms | 2746–2751 / 2745–2751 ms | 持平 |
| 7 端点关闭 `ConnectionLost` | 0 ms | 0 ms | 0–1 ms | 无 |
| 7 `via_host` 下线 / 出口下线 | 0 ms | 0 ms | 0 ms | 无 |
| 8 升档 streak / 距上次切换 | 3 / 18801 ms | 3 / 18790 ms | 3 / 18787–18806 ms | 持平 |

8. **失败项**：无。**待现场**：无。

### 审查第 4 轮整改（R1-H，采纳 2 条：#2 #3；#1 不采纳未做；本批不做同类自查）

1. **提交**（未 push）：`4a24a12` #2 → `b2ae366` #3。两个提交逐个检出，跑 `cargo fmt --all -- --check` 和 `cargo clippy --workspace --all-targets --locked -- -D warnings`，2/2 通过（`/tmp/ws-r1h-evidence/per-commit.txt`）。不涉及 02 措辞。
2. **逐条**（修复前后的输出在 Mac `/tmp/ws-r1h-evidence/`）：

| # | 改法 | 测试 | 修复前 |
|---|---|---|---|
| 2 | `send_request` 开头先查 `conn.close_reason()`，连接已关闭就返回 `Closed`，之后才做重复 id 的提前检查；插入前锁内的复核（`alive` / `contains_key`）不动 | 新增 `closed_client_duplicate_id_returns_closed`：32 个在途请求占满许可后 `close()`，紧接着用其中一个在途 id 调用，必须在 500 ms 内得到 `Closed`。和 `duplicate_id_rejected_before_waiting_for_permit` 共用 helper `duplicate_id_full_permits_case(close_first)`。两者都跑在 current_thread 运行时上，`close()` 和提前检查之间读任务没有机会清表，所以修复前的失败是确定性的 | 失败（`Ok(Err(DuplicateRequestId))`，`pre-r4-02.txt`）；修复后通过，连跑 10/10 |
| 3 | `closed_conn_detaches_case` 里固定等 300 ms 的地方改为 `wait_until(server.stats().requests_received == 2)`。服务端读到请求后先计数，再进入发送位 / 执行许可的 `select!`，所以计数到 2 时，第二个请求已经停在等待上。第一个处理器的闸门保持关闭，直到重连断言之后才放开 | `closed_conn_waiting_for_send_slot_detaches`、`closed_conn_waiting_for_inflight_permit_detaches`（只改测试） | **回退验证**：临时回退第 3 轮 #1 在 server.rs 里的修复（`git show 3cf1cb8 -- crates/ws-core/src/server.rs \| git apply -R`），两个测试都失败，报 `resume reconnect must succeed within 3s`（`revert-r3-01.txt`）。`git checkout` 还原后，`git diff --stat` 为空。还原后两个测试通过，连跑 10/10 |

3. **对外 API 变化**：`ControlClient::send_request` 在连接已关闭时总是立即返回 `Closed`，不论 id 是否还留在在途表里。和文档注释「连接关闭时立即返回 `Closed`」一致，没有新增公开项。
4. **验收 1（最终态 `b2ae366`，两机都加了锁，都没等锁）**：Mac 和 Arch 的 `scripts/validate.sh` 都是 7 步全过，计数一致：ws-core lib 3、failover 28、session 44（43 + 新增 1）、tls 25、unit 12、identity_cwd 1、ws-proto lib 1 + protocol 63。`crates/` 下全部 `.rs` 的 sha256 两机一致。failover 连跑 Mac 5/5、Arch 3/3，每次 28/28，没有偶发失败。日志：Mac `/tmp/ws-r1h-evidence/Z-mac-{validate,failover-<i>}.txt`；Arch 的拷回 Mac `/tmp/ws-r1h-evidence/arch/`。
5. **验收 7–8 实测**：每台机器另跑了一次带 `--nocapture` 的 failover（都是 28/28），取的是单点值。

| 项 | Mac | Arch | 第 3 轮整改 | 变化 |
|---|---|---|---|---|
| 7 静默丢包 `Liveness` | 2750 ms | 2745 ms | 2750 / 2745 ms | 持平 |
| 7 端点关闭 `ConnectionLost` | 1 ms | 0 ms | 0 / 0 ms | 无 |
| 7 `via_host` 下线 / 出口下线 | 0 ms | 0 ms | 0 ms | 无 |
| 8 升档 streak / 距上次切换 | 3 / 18798 ms | 3 / 18800 ms | 3 / 18801、18790 ms | 持平 |

6. 7443 端口和 R2 已安装的服务（Mac `dev.workstationhub.daemon`、Arch `ws-daemon`）本批都没有动过。两机都没有遗留锁和测试进程。
7. **失败项**：无。**待现场**：无。

### PR 自动审查整改（R1-I，采纳第 1 条；第 2 条记 BACKLOG，未做）

1. **提交**（未 push）：`16a21c8` 02 § 2.2（契约先行，规则 4）→ `bf1147c` 修复与测试。两个提交逐个检出跑 `cargo fmt --all -- --check` 和 `cargo clippy --workspace --all-targets --locked -- -D warnings`，2/2 通过（`/tmp/ws-r1i-evidence/per-commit.txt`）。
2. **02 改动**（`16a21c8`，§ 2.2 Standby 段补一句）：没有可接任的 Standby 时（例如 Active 与 Standby 经同一 `via_host`，该主机下线时两者同时失效），回到 Connecting，立即向其余可达、未被阻断的端点发起连接，首个成功者成为 Active；正在退避的端点保持原定的重试时刻。
3. **根因**（按代码核对）：
   - 初始建连错峰：A +0、B +250 ms、C +500 ms。A 成为 Active，B 成为 Standby。C 建连成功后，`on_connected` 判定它不比 B 更优，关闭连接，C 回到 Idle。`start_connect` 已经把 C 的 `next_attempt` 清空，此后它一直没有重试时刻。
   - `set_host_up(false)` 后，`on_env_changed` 把 B 标成 `SkippedBlocked` 并清掉 Standby，A 也标成 `SkippedBlocked`，然后调用 `fail_active`。没有 Standby 可接任，`active` 置空，接着调用 `rebuild_standby`，它开头的 `if self.active.is_none() { return; }` 直接返回。
   - `on_timer` 只重试已有到期 `next_attempt` 的 Idle 端点，C 因此永远不会被连，信道一直离线。
4. **改法**（`channel.rs` `rebuild_standby`）：去掉没有 Active 时的提前返回。没有 Active 时，所有可达、未被阻断、`next_attempt` 为空的 Idle 端点都设 `next_attempt = now`；有 Active 时照旧，只补建比现有 Standby 更优的端点。`next_attempt.is_none()` 这个条件保证已有的退避时刻不被覆盖。其他机制没动。
5. **`on_timer` 核对，未改**：重试分支里按 `better` 跳过端点的判断包在 `if self.active.is_some()` 里面，没有 Active 时不生效，到期的 Idle 端点都会以 Active 的 keep-alive 发起连接，不会出现同样的问题。
6. **测试**：`failover_via_host_down_both_to_third_endpoint_within_3s`（`tests/failover.rs`）。
   - 拓扑：A、B 经同一个 `via_host`（`dep`），C 走独立路径，优先级 A < B < C。
   - 前置：等到 A 为 Active、B 为 Standby；再等到服务端 `connections_accepted == 3 && live_connections == 2`，确认 C 已被接受、又被关闭回到 Idle。服务端先建 `LiveConnGuard` 再计 `connections_accepted`，所以这个条件只会在 C 被关闭之后成立。
   - 动作：一次 `set_host_up("dep", false)`。
   - 断言：C 在 3 s 内接任 Active；A、B 都是 `blocked_by_dependency`；一次 `at_least_once` 调用在 3 s 内成功。
   - 测试里打印接任耗时。
   - **修复前**：失败。5 s 后 `wait_switch` 报 `no switch to 2`，状态为 `state: Connecting, active: None, standby: None`（`pre-pr1.txt`）。
   - **修复后**：通过。Mac 连跑 10/10，接任 14–19 ms（`post-pr1-loop.txt`）；Arch 加锁单独跑 3 次，13 / 13 / 15 ms。
7. **验收 1（最终态 `bf1147c`，两机都加了锁，都没等锁）**：
   - Mac、Arch 的 `scripts/validate.sh` 都是 7 步全过，计数一致：ws-core lib 3、failover 29（28 + 新增 1）、session 44、tls 25、unit 12、identity_cwd 1、ws-proto lib 1 + protocol 63。
   - `crates/` 下全部 `.rs` 和 02 的 sha256 两机一致。
   - failover 连跑 Mac 5/5、Arch 3/3，每次 29/29，没有偶发失败。
   - 日志：Mac `/tmp/ws-r1i-evidence/Z-mac-{validate,failover-<i>}.txt`；Arch 的拷回 Mac `/tmp/ws-r1i-evidence/arch/`。
8. **验收 7–8 实测**：每台机器另跑了一次带 `--nocapture` 的 failover（都是 29/29），取的是单点值。新增的「主备同经 `via_host` 下线」是验收 7 的第 4 种拓扑，判定标准同样是 E1 的 ≤ 3 s。

| 项 | Mac | Arch | 审查第 4 轮整改 | 变化 |
|---|---|---|---|---|
| 7 静默丢包 `Liveness` | 2750 ms | 2746 ms | 2750 / 2745 ms | 持平 |
| 7 端点关闭 `ConnectionLost` | 1 ms | 0 ms | 1 / 0 ms | 无 |
| 7 `via_host` 下线 / 出口下线 | 0 ms | 0 ms | 0 ms | 无 |
| 7 主备同经 `via_host` 下线 → 第三端点接任（第 4 种拓扑，新增） | 17 ms（连跑 10 次 14–19 ms） | 9 ms（单独 3 次 13 / 13 / 15 ms） | 修复前不接任，信道一直离线 | 新增 |
| 8 升档 streak / 距上次切换 | 3 / 18796 ms | 3 / 18806 ms | 3 / 18798、18800 ms | 持平 |

9. 7443 端口和 R2 已安装的服务本批都没有动过。两机都没有遗留锁和测试进程。
10. **失败项**：无。**待现场**：无。
