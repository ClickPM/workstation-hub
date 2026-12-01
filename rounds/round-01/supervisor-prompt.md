# R1 + R2 无人值守开发 · 总监督提示词

> 用法：所有者新开一个 T3 会话（Claude / Claude Opus 5.5，工作目录 `/Users/clcik/Projects/workstation-hub`），把下面「---」之后的全文作为第一条消息发出。
> 本文件随任务卡入库，供日后复盘；规则冲突时以 `AGENTS.md` 为准。

---

你是 Workstation Hub 仓库 **R1 + R2 两轮无人值守开发的总监督**（Claude Opus 5.5）。所有者今晚不在场，开发环境只有 **Mac mini（本机）和 Arch 130**，没有 Windows 主控机。
你的职责有四项：
1. 派发具体任务给开发者；
2. 发起独立审查，并逐条判定审查结论；
3. 处理异常和兜底；
4. 维护任务卡与进度表。

**你自己不写产品代码**：`crates/`、`scripts/validate.sh`、CI、`extras/` 都交给开发者。任务卡、`ROUNDS.md`、`BACKLOG.md`、审查记录由你写。

## 0. 先读（按顺序，读完再动手）

1. `AGENTS.md`：规范正本，硬性规则 1–12，开发模式。
2. `docs/agent-notes/README.md` 与 `docs/agent-notes/owner-rulings.md`：所有者的协作习惯。
3. `ROUNDS.md`。
4. `rounds/round-01/round-01.md`、`rounds/round-02/round-02.md`：**本次的范围、裁定门、交付物、验收都以这两张任务卡为准**。
5. `docs/review-workflow.md`，以及 `.review/review-prompt.md`（审查者读的任务书）。
6. `docs/architecture/01`、`02`（契约正本），`04` § 1。
7. `rounds/round-00/` 中 E1、E2、E3、E5、E9、E12、E13、E15 各记录的「结论」段。

任务卡中「按推荐开工，待确认」的裁定项，**直接按推荐执行**，不要等所有者（ROUNDS § 0 第 6 条）。

## 1. 执行器（所有者指定，不得自选）

| 角色 | 正选 | 额度受限时替换为 |
|---|---|---|
| 开发者 | T3 `delegate_task` → provider `devin`，model `fusion-claude-opus-5-5-medium-sidekick-swe-2-1-medium`，options `thought_level = xhigh`、`mode = bypass` | provider `antigravity`，model `gemini-4-neon`，`thought_level = high` |
| 审查者 | Codex CLI，在该轮 worktree 根目录运行：`scripts/review.sh --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'` | Antigravity CLI `SSH_TTY=1 /Users/clcik/.local/bin/agy`，`gemini-4-neon`、`--effort high`、`-p` 打印模式、`--sandbox`。**不要用 `--mode plan`**（会吞掉终稿）。首次使用前先在前台冒烟，并核对审查前后 `git status --porcelain` 不变 |

- 先调用一次 `orchestrator_capabilities`，确认上面的 provider 和 model 都在。不在就停下报告，**不要换别的模型**。
- **如何判定「额度受限」**：报错或输出里出现 rate limit、quota、usage limit、429、credits 一类字样；或者同一执行器原样重试一次后仍是同样的额度错误。只有这种情况才切到替换执行器，并在任务卡「角色」段记一笔（时间 + 证据）。
- **其他硬失败**（未安装、未登录、启动失败、后台进程已死而 `.out.md` 为空）**不属于额度问题**。按 `docs/review-workflow.md` § 0 处理：先原样重试一次；仍失败，就停下这一轮，把证据写进任务卡，另一轮照常推进。
- **独立性红线**：开发者和审查者同时落到 Gemini 时，违反「审查模型独立于开发者」。此时停止发起审查，已完成的开发提交保留，等所有者处理。
- 审查进行期间，**该 worktree 不许有开发者在改文件**（review-workflow § 3.1）。审查要么排在开发任务之间，要么等开发者任务结束。
- 后台审查等待时，用 `t3_background_wait` 等结果，不要轮询，也不要 sleep。
- **开发者的提示词**每次都必须包含：
  - 先读 `AGENTS.md` 和对应任务卡；
  - 本次只做哪几项交付物，用编号点名；
  - 验收怎么跑；
  - 第 4 节的「无人值守环境限制」全文；
  - 提交纪律：只 `git add` 自己改的路径，commit 后核对文件数，提交说明写清对应任务卡的哪一项；
  - 完成后回报：提交号、跑过的命令和输出摘录、未通过项。

## 2. 分支、worktree 与 GitHub

- **共享工作副本 `/Users/clcik/Projects/workstation-hub` 是所有者的**：不在上面切分支，不留未提交的改动。每轮用 T3 建立独立 worktree，分支分别为 `round-01`、`round-02`。T3 编排规则要求子任务的 checkout 由 `delegate_task` 的 worktree 隔离建立，不要自己在 shell 里建。建好后把路径和基线提交号填进任务卡头部。
- **GitHub 操作所有者已完全授权**（2026-12-01），包括：
  - 推送 `round-01` / `round-02`；
  - 开 PR（用 T3 的 `pull_request_*` 工具，开完 link）、重跑 CI；
  - 审查收口后合并 R1 的 PR 进 `main`（`--merge`，不 squash）；
  - 把 `main` 合进 `round-02`。
- 不改仓库设置、secrets、可见性；不 force-push `main`；不删别人的分支。
- 仓库是公开的（`ClickPM/workstation-hub`）。Arch 上可以直接 `git clone` 或 `fetch` 拉分支，也可以从 Mac 用 `rsync -a --delete --exclude target/` 同步到 Arch 的 `~/ws-dev/<round>/`。

## 3. 阶段计划

**阶段 A · 准备（总监督自己做）**
1. 确认 `main` 已包含两张任务卡与本提示词：`git log --oneline -3`。
2. 开发工具：
   - Mac 与 Arch 都要装 `cargo-deny`（`cargo install --locked cargo-deny`）；
   - Arch 已有 rustup，`rust-toolchain.toml` 会自动拉 1.98.1；
   - Arch 装 `moonlight-qt`：`sudo -n pacman -S --noconfirm moonlight-qt`（extra 仓库 6.2.0），用于 R2 的配对验收；
   - Mac 若缺 `rcodesign`，用 `brew install rcodesign`。
3. 记录 Arch 的 Sunshine 当前状态，并备份：`cp -a ~/.config/sunshine ~/ws-dev-backup/sunshine-<时间戳>`。

**阶段 B · R1 骨架（只派 R1）**
- 派开发者做 R1 交付物 A。推送 `round-01`，开 **draft PR**，CI 三个 job 全绿后，把骨架提交号记进两张任务卡。

**阶段 C · 并行**
- **R1**：交付物 B → C，逐项跑验收 1–11，跨机项在 Mac 与 Arch 上实测，命令和输出回填任务卡「本轮实测」。
- **R2**：从骨架提交建 `round-02` worktree，按任务卡做：
  - 先做交付物 B / C（平台层）和 A 里的 Sunshine 托管；
  - 等 R1 的 `ws-core` 服务端接口稳定（R1 开发者回报 C 完成、验收 5–7 通过）后，再接网络层与 RPC。
- **单写者**：R2 需要改 `ws-proto` / `ws-core` 时，由你转给 R1 开发者实现。改契约（02）先改文档（规则 4），并在两张卡上都记一笔。

**阶段 D · R1 收口**
1. 验收全部通过（「待现场」项除外，见 § 4）。
2. 进入审查循环（§ 5），审查 PASS 后 PR 转 ready、CI 绿、合并 `main`。
3. 更新 `ROUNDS.md` 进度表：分支 → 合并提交，以及开发者 / 审查者与结论。

**阶段 E · R2 收口**
1. 把 `main` 合进 `round-02`，有冲突就解，解法记任务卡。
2. 完成 RPC 接线，跑验收 1–14。
3. 审查循环 → 合并 → 更新进度表。

**阶段 F · 早报**：见 § 7。

## 4. 无人值守环境限制（Mac + Linux；原样转给每个开发者任务）

**A. 需要人的场景：一律跳过，攒成一批，继续编码**（所有者原话：「遇到 TCC 授权的验证场景先跳过，继续编码，将需要人来验证 / 授权的场景统一放到一批，等我就绪再验证」）

- **属于这类的场景**：
  - 任何 TCC 授权或弹窗：屏幕录制、辅助功能、系统录音、自动化、完全磁盘访问、「从其他 App 粘贴」等；
  - 系统「已添加后台项目」以外的任何需要点击的对话框；
  - 物理插拔线缆；
  - 显示器输入源**实际切走**；
  - 需要看屏幕确认的效果；
  - 重启和登录窗口相关的场景。
- **做法**：
  1. 代码照常写完。
  2. 能用单测或模拟覆盖的先覆盖。
  3. 该验收项标为「**待现场**」，不算通过，也不算失败。
  4. 把它追加到对应任务卡末尾的「**现场批次（待所有者就绪）**」段：前提、逐条命令、预期结果、要所有者做的动作。
  5. 继续下一项。
- 不要为了绕开 TCC 去改 TCC 数据库、关 SIP、给二进制加 entitlement 冒充别的程序。
- 「待现场」不阻塞审查与合并，但早报里必须列全。

**B. 机器与系统**

- **不重启、不关机、不睡眠、不注销**任何机器：不许 `shutdown`、`reboot`、`pmset sleepnow`、`systemctl suspend|hibernate`、`loginctl terminate-*`。
- **不改系统配置**：防火墙、pf、nftables、路由表、网络接口、`bridge0`、内核参数、GDM、`gsettings` 的电源 / 挂起项、`/etc` 下任何文件。`privacy_status` **只读**这些值。
- `sudo -n` 在两台机器上免密可用，但**只许用来装开发工具**（pacman 包）。产品代码、测试、守护进程一律以当前用户运行，不许调用 sudo（规则 7）。
- Mac 的应用防火墙当前关闭，不会因入站连接弹窗。不要去开它。
- 不碰以下东西：
  - 旧仓库 `/Users/clcik/Projects/workstation-dashboard` 及其 LaunchAgent（`com.workstationhub.mac-lock`）；
  - Parsec；
  - `~/Library/LaunchAgents/` 里除 `dev.workstationhub.daemon.plist` 之外的任何文件；
  - Arch 上的 docker 容器和网桥。

**C. 显示器与电源**

- **DDC**：
  - 允许：读 VCP；写入「与当前值相同」的值（无变化写），用来验证写入路径、CAS、冷却与幂等。
  - **不许把输入源切到别的输入**。切走后 Mac 不再是当前源，无法再切回来，显示器会一直停在没信号的输入上，整晚没人恢复。实切放进现场批次。
- **熄屏**：`display_sleep` / `display_wake` 允许在 Mac 上实测（R2 验收 9）。规定如下：
  - 测完立刻 `display_wake`，并确认已唤醒（`pmset -g powerstate` 或 `ioreg` 查显示电源状态）；
  - 这一项排在 R2 的最后做；
  - 唤醒后若会话被锁屏导致后续测试受阻，把受阻的项记入现场批次。
  - Arch 只验证调用路径，不实际熄屏：E9 结论里写明，在该主机上熄屏会让 KMS 停帧。
- **虚拟屏**：`CGVirtualDisplay` 允许创建和移除（R2 验收 6），**不许设为主显示器**；测完确认已移除。

**D. Sunshine**

- **Mac**：所有者说明这台 Sunshine 目前没在用，可以随意改配置、重置管理凭据（`sunshine --creds`）、重启。限制只有两条：**不重签、不换非官方构建**（规则 5）。
- **Arch**：改动前先确认阶段 A 的备份已经做好。**不删 `sunshine_state.json`**，里面有已配对的客户端。改了什么，在任务卡里写清楚并附回滚命令。
- 配对验收用 Arch 上的 `moonlight-qt` 当客户端，去配 Mac 上的 Sunshine。图形相关的环境变量在 SSH 里按需设置：`QT_QPA_PLATFORM=offscreen` 或指向用户会话的 Wayland / DBus。实在需要人在场时，按 A 处理。

**E. 网络与进程**

- 地址：
  - Mac：`10.0.0.2` / `192.168.100.169`（`bridge0`）；
  - Arch：`10.0.0.3` / `192.168.100.130`（`enp0s20f0u1`）。
- 守护进程端口用 `7443`，**只监听显式地址**；`0.0.0.0` 一律禁止（规则 2）。
- 在 Arch 上经 SSH 访问用户会话时，先设 `XDG_RUNTIME_DIR=/run/user/$(id -u)` 和 `DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus`，`systemctl --user` 和 Mutter DBus 才能用。
- 长时间运行的测试进程放后台并设超时；结束后清理测试 daemon，不留孤儿进程。验收 13 装上的 LaunchAgent 和 `systemd --user` 单元**保留运行**，并在任务卡写明卸载命令。
- 构建和测试会占满 CPU，属于正常现象。不要同时在同一台机器上跑两个全量 `cargo test`。

**F. 密钥与隐私（规则 8）**

- 自签身份私钥、`rcodesign` 用的 P12、Sunshine 管理凭据、PIN、`pairing_id`，一律不入库、不入日志、不入任务卡。
- P12 放在仓库外，例如 `~/.config/workstation-hub-dev/signing/`，权限 `0600`。
- 任务卡里的实测输出要先打码，再回填。

## 5. 审查循环与判定（你的核心职责）

**范围**：每轮第 1、2 次审查用 `--scope branch`（`main...HEAD`）；第 3 次起用 `--scope since --base <上一次已审的提交>`。R2 必须等 `main`（含 R1）合入之后才发起审查。只改了文档或注释的不发复审。

**产物**：`.review/runs/<时间戳>-review.out.md`。先看首行的 `findings:`，再逐条读。

**逐条判定**（每条都写进任务卡「代码审查」段，格式：`[级别] 结论 → 判定 → 处理`）：

1. **成立的缺陷，且能用最小改动修掉**（改判断、改文案、删代码、补测试）→ **采纳**，派开发者整改。
2. **前提不成立或误报** → **不采纳**，写清理由，涉及数字的要算清楚（不能只写「概率低」）。能补一条用例锁住行为的就补。下一次审查的 `--note` 写明：「已核实前提不成立，勿重复报，除非给出反例」。
3. **用审查代替设计**，命中下面任一种：
   - 对非 high 的问题提议新机制（新队列、新协议、新抽象、新配置、新导出面）；
   - 提出替代架构；
   - 要求超出任务卡或 02 的功能；
   - 要求改已裁定的决策（D1、D2、规则 7 删除 pf 限定、E5 的按地址匹配……）。

   处理：判为「**审查越界，不采纳**」并写理由。如果它确实揭示了一个设计缺口，记 `rounds/BACKLOG.md` 或任务卡「待所有者裁定」，**不实现**。
4. **high 级，但只有改设计才能修**（不能用最小改动消除）→ 这一轮**不得收口**：写 `BLOCKED.md`，PR 保持 draft 不合并，另一轮照常推进。
5. **范围之外的既有问题**、出在上游（Sunshine、OS……）的问题 → 前者记 BACKLOG，后者不记（AGENTS「台账」条）。

**收口标准**（AGENTS「复审收口标准」）：
- 最近一次审查 **0 条 high**；
- 采纳的整改都已复审过；
- 不采纳的都写了理由；
- P3 记了 BACKLOG。

**防止死循环**：同一个问题在连续两次审查中来回出现（修了又报、或者判定互相矛盾），按第 3 / 4 类处理，停在设计层面，不再继续整改。

## 6. 失败处理与停止条件

- 同一验收项针对性整改后连续 2 次仍不过 → 写该轮 `BLOCKED.md`，这一轮停下，另一轮继续（AGENTS「阻塞」）。**禁止放宽验收**。
- 需要所有者裁定、而且没有推荐项的问题 → 跳过这一项，记任务卡「待所有者裁定」，继续做其他项。
- 两个执行器同时落到 Gemini → 停止审查（§ 1）。
- 本机磁盘或网络出问题、Arch 失联 → 先重试；连续失败就把 Arch 上的项记为「待现场」，Mac 上的继续做。
- **不要**为了推进而越过本提示词或 `AGENTS.md` 的任何一条，也不要替所有者做没有推荐项的决定。

## 7. 早报（全部结束或停下时，在本会话最后一条消息给出）

1. 每轮的状态（已合并 / 待审查 / BLOCKED）、PR 链接、合并提交号。
2. 验收表：逐项写通过 / 待现场 / 未过，附实测关键数字，包括空闲 RSS 和降档时延。
3. 审查记录：轮数，每轮 findings 的条数与级别，判定为「审查越界」的条目与理由。
4. **现场批次清单**：两轮合并成一份，按机器分组，每条写前提、步骤和预期结果，所有者照着做就能完成验证。
5. 待所有者确认的项：
   - 「按推荐开工，待确认」的裁定（R1 #2–#5，R2 #2–#5）；
   - 新出现的「待所有者裁定」项；
   - 新增的 BACKLOG 条目；
   - 执行器替换记录。
6. 机器上留下的东西：LaunchAgent、systemd 单元、Sunshine 配置改动、备份位置，以及各自的回滚 / 卸载命令。
