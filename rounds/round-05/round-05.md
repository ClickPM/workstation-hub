# Round 05 — 阶段一：剪贴板后端先行

> 状态：阶段一后端无人验证与独立审查 0 findings 收口（2026-12-03，待现场验收与合并）　里程碑：M2（仅后端）　分支：`round-05-backend`　基线：`origin/main` = `0ab4fc4`（合入 R4 PR #5 后）　PR：[#6](https://github.com/ClickPM/workstation-hub/pull/6)

## 角色

- 开发者（主会话）：
  - 2026-12-02：Devin Fusion，`gpt-6.2-sol (xhigh)` + `SWE 2.1`（所有者指定；完成首版全栈编码、门禁与首轮 13 项软件 high + 2 项 P2 整改，留未提交工作树）。
  - **2026-12-03 交接**：Antigravity / `Gemini 4 Neon (High)`（所有者 2026-12-03 指定接手 `D:/variFlight_work/ws-r5-clip`，负责裁定落地、合并 `origin/main`（含 R4）、CI 验证与独立审查收口）。
- 审查者：
  - 首轮（2026-12-02）：Mac mini `codex` CLI `gpt-6.2-sol (xhigh)` 独立只读会话。
  - **2026-12-03 起（第 2 轮及后续复审）**：Mac mini `/Users/clcik/.local/bin/agy` CLI，`--model claude-opus-5-5-high`（所有者 2026-12-03 指定，替代本机缺失的 `codex`；跨模型独立、严格只读、`--sandbox --disable-slash-commands`，不改文件、不做 git 写操作、不跑构建/测试）。

## 目标与前置

在 ROG 主控与 Mac mini 之间，用 `ws.exe` 验收双向 UTF-8 文本 / PNG 图片、隐私状态、设置和最近元数据，不依赖 UI。R3 已并入；E7 已通过，自签 `.app` + Aqua LaunchAgent，无需启用显式触发退路。阶段二 `ws-ui` 待 R4 合入后另做；D4 不做 Linux，D5 不用像素哈希，D6 文件留 R6。

## 裁定门

阶段二的交付及验收见 [R5 UI 任务卡](round-05-ui.md)；固定样例画板 01–06、09 的 2A 收口 SHA 为 `5e9c4ac0bca6830a19f03d281eb99f60057b7d27`，作为 2B 布局与主题不变核对的基线。

| 问题 | 推荐 | 备选 | 状态 |
|---|---|---|---|
| 后端先行及并行隔离 | **独立 worktree / target / Mac 测试服务** | 等 R4 合入 | 所有者 2026-12-02 已裁定 |
| 默认与对端授权 | **默认关闭、仅指定已锚定 SPKI；不依赖自声明身份或信任库中的其他主机** | 开启时广播给所有已信任主机 | 按规范保守缺省推进 |
| macOS 公开 `NSPasteboard` 写入并发语义（首轮设计层 high） | **接受公开 API 最佳努力自动写入（主线程临写前复核 `changeCount` + `clearContents`/`writeObjects`，不宣称原子、不用私有 API）** | 改显式触发或取消 Win→Mac 自动写 | **已裁定（2026-12-03，按推荐；已回写 `02` § 1.5）** |
| R5 接手、合并 R4 `main` 与审查执行器 | **Antigravity (`Gemini 4 Neon`) 接手、先提交存档再合入最新 `origin/main`、改用 Mac mini `agy` `claude-opus-5-5-high` 独立只读审查、收口 0 high 后保持 Draft PR 待确认合并** | 维持旧基线或等 Devin 恢复 | **已裁定（2026-12-03，所有者指定）** |

## 交付物

- `docs/architecture/02-protocol-and-ffi-spec.md`：线协议、独立数据流、`hosts.toml` / `daemon.toml` 与 `ws-local` 契约先行。
- `crates/ws-proto` / `crates/ws-core`：有界剪贴板元数据、尺寸门、mTLS 数据传输、BLAKE3 校验及三层防回环核心。
- `crates/ws-agent` / `crates/ws-daemon`：Win32 隐藏顶层窗监听；Mac NSPasteboard 轮询；双向写入和敏感过滤；设置持久化及元数据快照 / 增量。
- `crates/ws-cli`：查询 / 设置 / 最近条目。新增直接依赖：`blake3`（CC0-1.0 OR Apache-2.0，规则 1 已裁定，分片校验与近期写入去重）；`png`（MIT OR Apache-2.0，PNG 头检查、Windows DIB 转换及平台共用有界解码；受 `cargo deny` 门禁）。

## 验收

| 检查 | 判据 | 平台 |
|---|---|---|
| 协议与配置 | 默认关闭、Linux 拒绝、非法尺寸／错误票据／摘要／身份拒绝、旧快照可解码 | 自动化 |
| 双向传输与防回环 | 文本、PNG 分别由两端复制，验证各一次接收；去掉来源标记的同格式重写仍不回环；敏感标记样本零传输 | Win / Mac 自动化 + 实机 |
| CLI / IPC | 状态、开关持久化、最近元数据增量及重新订阅；无正文、票据、原始敏感格式；文件方法仍不支持 | ROG |
| 权限 | 签名独立 `.app` 的 `privacy_status` 与 GUI 行为一致，不写 TCC | Mac mini |
| 资源 | Windows 空闲 RSS ≤ 30 MB、macOS 空闲 RSS ≤ 80 MB、传输峰值 ≤ 80 MB；Win 不轮询，Mac 200/500 ms；在途正文与单片长度有界 | ROG / Mac mini |
| 门禁 | `CARGO_TARGET_DIR='D:\target-r5' bash scripts/validate.sh`；三平台 CI；独立审查 0 high | ROG / GitHub |

## 禁止

不改 `client-odin/`、`design/`、`docs/ui-reference/`、`rounds/round-04/`、`stream.*`、`ROUNDS.md` 和其他 worktree；Windows Cargo 仅 `D:\target-r5`；Mac 仅隔离前缀、配置、测试 LaunchAgent 与 `17445`，不改动 `7443`，只用 `rcodesign` 签名。无提权、无防火墙／路由／网卡变动、无锁屏／睡眠／重启、不碰 Parsec / Armoury Crate；本地测试进程只按精确 PID 清理。只开 Draft PR，不合并、不转正式。

## 代码审查

- 所有者指定：独立只读 `gpt-6.2-sol (xhigh)`，按会话隔离，不冒称与 Fusion 的主模型不同。
- 首轮全量：基线 `92f2f94a`，含未跟踪新文件；2026-12-02 在 Mac mini 的隔离源码副本以 `scripts/review.sh --scope worktree --wait --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh -c approval_policy=never -c web_search=disabled --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'` 发起。执行器退出 `0`，审查前后源码、差异和工作树状态的摘要一致。记录标识 `20261202-095941-10926-review`；17 项（14 high / 3 P2 / 0 P3）。继续整改，未达到 0 high。
- 首轮软件整改项（已采纳，待复审）：排队公告绑定到达时的 Windows 序号；控制连接失效后拒绝提交；撤销立即作废票据及在途许可；`hosts.put` 不回写旧剪贴板设置；Mac 类型过滤与同一 `NSPasteboardItem` 正文读取绑定；读票据前关闭自有内存转储；拒绝截断 `BI_BITFIELDS`；限制 Mac PNG 缓冲并减少 AppKit 整份拷贝；握手时收紧 QUIC 初始流量；Mac 新签发票据不因轮询滞后误作废；IPC 不发布删除前的旧状态；更换 SPKI 后不继承最近条目；修正 Linux lint。另采纳两项 P2（隐私 DWORD 仅接受 `1`、手写 FFI 补安全注释）。
- 未关闭 high（设计层）→ **已裁定关闭（2026-12-03）**：macOS 公开 `NSPasteboard` API 不提供以 `changeCount` 为条件的原子替换且严禁私有 API。所有者于 2026-12-03 拍板接受公开 API 最佳努力自动写入（主线程临写前复核 `changeCount` + `clearContents`/`writeObjects`，不宣称原子性）；已回写 `docs/architecture/02-protocol-and-ffi-spec.md` § 1.5。
- P2 实测：采纳，自动化实机证据与仍需到场的原生剪贴板、敏感条目和传输峰值检查分别记账。复审及最终结论待补。
- 整改后初测：Windows workspace Clippy（`-D warnings`）和 `cargo test -p ws-agent -p ws-core --locked clipboard` 通过；新增 200 KiB 双向正文跨 64 KiB QUIC 窗口用例。Mac mini `cargo clippy -p ws-daemon --all-targets --locked -- -D warnings` 和 `cargo test -p ws-daemon --lib --locked clipboard` 通过（16 项）。这些结果不等于 Linux CI 或 0 high。
- **第 2 轮**（`0ab4fc4...f2e9406`，`--scope branch`，Mac mini 隔离副本 `/tmp/ws-r5-review-r2/repo`，`agy --model claude-opus-5-5-high --sandbox --disable-slash-commands`，记录 `20261202-150216-75431-review.out.md`，退出码 `0`，审查前后 `HEAD` 均为 `f2e9406`、`git status --porcelain` 均为空）：**`findings: 8（high 0 / P2 3 / P3 5）`**
  1. `[P2]` `crates/ws-agent/src/clipboard/tests.rs:97,121,132` 协调器三条单测未经过 `ClipboardCoordinator` 真实入口，属于假通过 → **采纳** → 重写为基于真实 `HostRegistry` + `ws_core::server` + `ClipboardPort` 调用 `record_entry` / `snapshot` / `snapshot_row` / `offer` / `process_inbound` 的回归测试，并补大图 pre-pull 拒绝用例。
  2. `[P2]` `rounds/round-05/round-05.md` 平台剪贴板原生端到端复制粘贴、敏感条目与传输峰值 RSS 尚未在目标机实测 → **部分采纳 / 攒批待验** → 当前所有者不在电脑前，按授权将需人工桌面操作的原生剪贴板复制粘贴、敏感样本与带连接峰值 RSS 明确保留在「现场批次」，不宣称已完成；合入 `main` 前由所有者到场补齐命令与输出。
  3. `[P2]` `crates/ws-core/src/server.rs:899-904` resume 时 `clipboard` 能力翻转关闭连接未写进 `02` → **采纳** → 已在 `docs/architecture/02-protocol-and-ffi-spec.md` § 1.2 补全该会话校验规则。
  4. `[P3]` `crates/ws-agent/src/clipboard.rs:159,499` Windows 入向超 32 MiB DIB 预算的图片仍先拉正文再解码拒绝 → **采纳** → 新增 `exceeds_local_dib_budget(&offer)` 在 `offer()` 与 `process_inbound()` 拉取前直接拦截。
  5. `[P3]` `crates/ws-daemon/src/platform/macos/clipboard.rs:281,292-296` macOS 采样在 AppKit 主线程做 PNG 解码与 TIFF 转换 → **记 BACKLOG** → 按评审边界不新增跨线程/阻塞派发改动，已登记 `rounds/BACKLOG.md`（有界 8 MiB / 4 MiB 上限，不阻断）。
  6. `[P3]` `crates/ws-core/src/server.rs:1427-1431` 控制连接连接级 `receive_window` 为 64 KiB 与单流相同，Stream 0 积压可能饿死 Stream 2 续租 → **采纳** → 将控制连接 `receive_window` 调为 `512 * 1024`（8× 单流窗口，匹配 `send_window`）。
  7. `[P3]` `crates/ws-agent/src/clipboard.rs:528-570` Windows 入向在截止时刻附近提交后可能因外层 `timeout_at` 丢失 `recent` 与 `0x00` 确认 → **记 BACKLOG** → 窄窗口低概率项，已登记 `rounds/BACKLOG.md`。
  8. `[P3]` `crates/ws-daemon/src/clipboard.rs:206-210` 8 个保留会话上限映射为 `ticket_expired` 与 `02` 不一致 → **采纳** → 改为 `ErrorCode::Internal`。
- **第 3 轮**（`f2e9406..f256c12`，`--scope since --base f2e9406`，Mac mini 隔离副本 `/tmp/ws-r5-review-r3/repo`，`agy --model claude-opus-5-5-high --sandbox --disable-slash-commands`，记录 `20261202-152022-79745-review.out.md`，退出码 `0`，审查前后 `HEAD` 均为 `f256c12`、`git status --porcelain` 均为空）：**`findings: 4（high 0 / P2 1 / P3 3）`**
  1. `[P2]` `rounds/round-05/round-05.md:57-65` 第 2 轮整改提交 `f256c12` 缺 Windows 侧 clippy / test 实测命令与输出 → **采纳** → 补跑 ROG `scripts/validate.sh`（7/7 通过，308 passed）并把命令与输出回填「本轮实测」。
  2. `[P3]` `crates/ws-agent/src/clipboard/tests.rs:186-188` SPKI 变更用例最后一条用 `&peer_a` + `&lease_a`，就算漏掉 `lease.lock_live()` 仍会被 `peer == peer_b` 过滤 → **采纳** → 改为 `&peer_b` + `&lease_a`，确保真正验证租约失效门禁。
  3. `[P3]` `crates/ws-agent/src/clipboard/tests.rs:446-471` 超大 DIB 用例在系统序号为 `0`（如 CI Session 0）时会白过，且未覆盖 `process_inbound()` 入口 → **采纳** → 为 `ClipboardPort` 增加 `#[cfg(test)] new_mock` 与非零序号断言（同步修复 CI Windows runner 序号为 `0` 的失败），并补充直接调用 `coord.process_inbound(...)` 断言 `pulls == 0`。
  4. `[P3]` `crates/ws-core/tests/clipboard_transport.rs:202-203`、`crates/ws-agent/src/clipboard/tests.rs:1` 两处注释与实现不符 → **采纳** → 更新为「64 KiB 单流窗口（serve 侧 stream_receive_window）」与真实协调器测试说明。
- **第 4 轮**（`f256c12..560e4c8`，`--scope since --base f256c12`，Mac mini 隔离副本 `/tmp/ws-r5-review-r4/repo`，`agy --model claude-opus-5-5-high --sandbox --disable-slash-commands`，记录 `20261202-152717-81760-review.out.md`，退出码 `0`，审查前后 `HEAD` 均为 `560e4c8`、`git status --porcelain` 均为空）：**`findings: 1（high 0 / P2 0 / P3 1）`**
  1. `[P3]` `crates/ws-agent/src/clipboard/tests.rs:439` 超大 DIB 用例里 `assert_ne!(port.sequence(), 0)` 对固定 `100` 的 mock 恒为真，且三条「不得 pull」用例缺正向对照证明夹具在条件齐备时确实会触发 `pulls == 1` → **采纳** → 删掉恒为真的 `assert_ne!` 并新增 `clipboard_valid_offer_reaches_server_pull_once`（同夹具下条件齐备调用 `process_inbound` 断言 `pulls == 1`）。
- **第 5 轮**（`560e4c8..195dff8`，`--scope since --base 560e4c8`，Mac mini 隔离副本 `/tmp/ws-r5-review-r5/repo`，`agy --model claude-opus-5-5-high --sandbox --disable-slash-commands`，记录 `20261202-153124-83065-review.out.md`，退出码 `0`，审查前后 `HEAD` 均为 `195dff8`、`git status --porcelain` 均为空）：**`findings: 0`**（无修改文件、无构建执行；全轮收口 0 high / 0 P2 / 0 P3）。

## 本轮实测

- 环境门：`git fetch origin main` → `git merge-base --is-ancestor 92f2f94a origin/main` → `git worktree add -b round-05-backend D:/variFlight_work/ws-r5-clip origin/main`；初始 worktree 清洁。ROG `cargo 1.98.1`、`cargo-deny 0.22.2`，GitHub 已登录。`ssh mac`：27.2.1（26B131）、arm64，`cargo`、`rcodesign` 及当前 Aqua 用户存在，未见 UDP 17445 监听；未触碰 7443。
- Windows：`CARGO_TARGET_DIR='D:\target-r5' bash scripts/validate.sh` 完整门禁通过（fmt、clippy、测试、依赖与许可证、unsafe 位置、forbid 及画板索引；日志 `D:\target-r5\validate.log`）。为通过禁止 yanked 依赖的门禁，锁文件内传递依赖 `pin-project-lite` 从 0.2.18 更新到 0.2.19。
- Mac mini：用独立源码与 target 运行 `cargo clippy -p ws-daemon --all-targets --locked -- -D warnings` 与 `cargo test -p ws-daemon --all-targets --locked clipboard`，均通过（13 项剪贴板用例）。覆盖了票据重放／过期／会话保留、SPKI + trust + 在线声明能力门禁、TIFF 边界及隐私状态映射；未读写现场通用剪贴板。
- 双向合成 QUIC 正文传输、分片哈希／限长、坏流拒绝及 PNG/DIB 表示往返去重通过自动化。原生应用、生产形态的权限观察与实机资源测量与这些测试分别记账。
- 实机冒烟（首审整改前版本）：Mac mini 使用 `rcodesign sign` / `rcodesign verify` 签名与校验临时 `.app`，在独立 HOME、配置、证书与 Aqua LaunchAgent 下监听 `127.0.0.1:17445` 和 `10.0.0.2:17445`；`wsc_dev ... info` 两条本机地址均建立 mTLS 并返回 `macOS 27.2.1 (26B131)`。`ps -o rss` 采样 62,800 → 64,240 KiB；没有开启实机同步，未测传输峰值。测试 LaunchAgent 与前缀已清理，`17445` 无监听，生产 `7443` 测前测后均为 PID 1257。
- 实机冒烟（首审整改前版本）：ROG 以 `ws-agent --root <isolated> --pipe-suffix r5smoke1` 启动，`ws --pipe-suffix r5smoke1 --agent-exe <test-exe> clipboard` 的 `status`、`settings`、`recent`、`cancel` 均退出 `0`；默认关闭、开关切换成功、无最近条目且空闲 `cancelled=false`。`hosts list` 为 `Connecting`，不据此声称跨机连接成功。`WorkingSet64` 30 × 1 s 为 17,801,216–18,321,408 bytes，平均 17,939,660 bytes；不是带连接或传输峰值验收。只停止测试 PID 24500，随后无测试管道。
- **2026-12-03 合入最新 `origin/main`（含 R4 `0ab4fc4`）后复测**：
  - Windows（`CARGO_TARGET_DIR='D:\target-r5' bash scripts/validate.sh`，日志 `D:\target-r5\validate-postmerge.log`）：7 步全绿（fmt / clippy `-D warnings` / `cargo test --workspace --locked` 共 306 passed, 0 failed / `cargo deny check` / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）。
  - Mac mini 隔离副本（`/tmp/ws-r5-mac-check/repo`，`CARGO_TARGET_DIR=/tmp/ws-r5-mac-target`）：`cargo clippy -p ws-daemon --all-targets --locked -- -D warnings` 通过，`cargo test -p ws-daemon --all-targets --locked` 通过（lib 204 passed + dispatch 16 passed，共 220 passed, 0 failed）。`17445` 无监听，生产 `7443` PID `1257` 未受影响。
- **2026-12-03 第 2 / 3 轮整改后双端全量复测**：
  - Mac mini 隔离副本（第 2 轮整改、`CARGO_TARGET_DIR=/tmp/ws-r5-mac-target`）：`cargo clippy --workspace --all-targets --locked -- -D warnings` 通过，`cargo test --workspace --locked` 全通过（`ws-agent` 50+1、`ws-cli` 8、`ws-core` 8+4+34+1+46+25、`ws-daemon` 12+204+16、`ws-proto` 6+76，共 491 passed, 0 failed）。
  - ROG Windows（第 3 / 4 轮整改后，`CARGO_TARGET_DIR='D:\target-r5' bash scripts/validate.sh`，日志 `D:\target-r5\validate-r4fix.log`）：7 步全绿（fmt / clippy `-D warnings` / `cargo test --workspace --locked` 共 309 passed, 0 failed，含重写后的 4 条拦截回归 + 正向 `clipboard_valid_offer_reaches_server_pull_once` 与 `ws-cli` 元数据输出单测 / `cargo deny check` / `unsafe` 位置门 / `forbid(unsafe_code)` 门 / 画板索引一致性）。

## 现场批次

- 使用合成样本，在 Win→Mac 与 Mac→Win 各复制文本和 RGB／带透明度图片；目标机原生应用粘贴目视确认，核对两端 `ws clipboard recent` 只新增一次接收、无回环，分别验证带来源标记与移除标记但正文表示不变时的去重。
- 使用带敏感、瞬态、云剪贴板禁用标记的合成条目，核对对端无新增；确认 `privacy_status` 与 Mac 桌面授权行为一致。需所有者在场的项目只记录、不等待，不把未做项写成通过。
- macOS 写入裁定已由所有者于 2026-12-03 拍板接受公开 API 最佳努力自动写入并写入 `02` § 1.5；待到场后启用原生同步，补测两端稳定 Active 时的空闲 RSS、双向近上限图片的 RSS 峰值、设置重启持久化与 IPC 重订阅。
- 失败处理：同一验收项针对性整改两次仍未通过，记录 `BLOCKED.md`；保留 Draft 状态和未通过证据，继续不依赖该项的工作。
