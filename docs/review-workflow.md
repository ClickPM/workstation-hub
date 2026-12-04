# 独立审查工作流（执行器由所有者指定；硬失败就停下喊人）

> **本文只管「谁来审、怎么发起、结果怎么取回、什么时候算失败」。审查的策略**（范围口径 / 复审收口标准 / 审查边界）
> **正本在 [`AGENTS.md`](../AGENTS.md)「开发模式」与 [`iterations/README.md`](../iterations/README.md) § 2，本文不复述、只引用。**
> 审查者读的任务书是 [`.review/review-prompt.md`](../.review/review-prompt.md)（入库，改契约改它）；发起脚本是 [`scripts/review.sh`](../scripts/review.sh)。
> 冲突时：任务书（每轮口径）> 本文（操作正本）。

## 0. 执行器：由所有者指定，本仓库不钉死

| 项 | 口径 |
|---|---|
| 谁指定 | **所有者**，在发起审查前指定执行器（CLI 或子代理）与模型，写进任务卡「代码审查」段 |
| 独立性（不许动） | ① **只读**：不改文件、不做 git 写操作、不跑构建 / 测试；② **模型独立于开发者主会话**（不同模型，子代理不继承主会话模型）；③ 同一轮审查只用一个执行器 |
| 没指定时 | **不发起、不自选**：`scripts/review.sh` 不带 `--exec` 只生成任务书；停下问所有者 |
| 硬失败 | 未安装 / 未登录 / 启动失败 / 限流 / 后台进程已死而 `.out.md` 仍空 → **停下喊人**，把现象与证据（`.err.log`、退出码、`.out.md` 是否为空）写进任务卡；不自动换执行器 |
| 瞬时故障 | 连接中断、执行器自身的重试报错 → 先**原样重试一次**同一执行器；仍失败才按硬失败处理。「等得久」「改动小」不是理由 |

**空 `.out.md` 且退出码 0 不一定是失败**：先查发起参数（例如执行器的「计划 / plan」模式会把终稿吞掉，见 § 3），再谈失败。

## 1. 发起（在仓库根跑）

```bash
# 轮次前两轮：全量分支 diff（main...HEAD）
scripts/review.sh --exec "<执行器命令>"

# 轮次第 3 轮起 / 迭代默认一轮：只审 <基线>..HEAD
scripts/review.sh --scope since --base <上一轮已审提交或分支基线> --exec "<执行器命令>"

# 未提交的改动（含未跟踪文件）
scripts/review.sh --scope worktree --exec "<执行器命令>"

# 质疑设计取舍那一档
scripts/review.sh --kind adversarial --exec "<执行器命令>"

# 小 diff 前台阻塞跑
scripts/review.sh --scope since --base <sha> --wait --exec "<执行器命令>"

# 执行器还没指定：只生成任务书（交给所有者点名的子代理时用这个）
scripts/review.sh --scope since --base <sha> --note "<本轮要点>"
```

- 执行器命令由 `bash -c` 执行，读环境变量 `$REVIEW_PROMPT`（实例化任务书的绝对路径）与 `$REVIEW_RANGE`；也可用环境变量 `REVIEW_EXEC` 传入。
- 产物落 `.review/runs/<时间戳>-<kind>.{prompt.md,out.md,err.log}`（整个 `runs/` gitignored），**结果在结束时一次性落地**，中途无输出是正常的。
- 用**子代理**审查时：提示词固定为「读 `AGENTS.md` 与 `<实例化任务书路径>`，严格按第 1 到 6 节执行审查；只输出第 5 节格式的结论，不修改任何文件」，并写死「不许修改 / 创建 / 删除文件，不许 git 写操作，不许跑构建 / 测试」；子代理类型选只读的，模型显式指定（不继承主会话）。子代理的输出直接回填任务卡，不落 `.review/runs/`。
- 子代理不会自动读 `AGENTS.md`，提示词里必须点名。

## 2. 已实测的执行器（所有者指定并实测后在此登记）

> 每登记一种，写清：所有者指定日期、命令原文、实测平台、耗时基线、踩过的坑。**未登记的执行器第一次用时，按 § 0 的失败口径谨慎判断。**

### Round 05 阶段二（`round-05-ui`）：T3 `delegate_task` → `pi` `openai-codex/gpt-6.2-sol`（`thinking: xhigh`）（所有者 2026-12-03 指定）

- 主控为 Antigravity `Gemini 4 Neon (High)`，开发者为 T3 驱动 `pi` `cliproxy-dmit/yzrs/step-5`（`thinking: max`）；独立只读审查由所有者 2026-12-03 指定为 T3 驱动 `pi` + `openai-codex/gpt-6.2-sol`（`thinking: xhigh`，非 CLIProxy），三角色跨模型独立。
- 2026-12-03 冒烟实测通过（`executedModel: openai-codex/gpt-6.2-sol`，6 s 返回 `READY`）。
- 发起方式：先在目标工作树通过 Git Bash（`"C:\Program Files\Git\bin\bash.exe"`，配合 `/c/Python314/python` shim）跑不带 `--exec` 的 `scripts/review.sh` 生成 `.review/runs/<时间戳>-review.prompt.md`，再为每轮审查新开独立 `delegate_task`（`role: "review"`, `providerInstanceId: "pi"`, `model: "openai-codex/gpt-6.2-sol"`, `options: {"thinking": "xhigh"}`），提示词强制只读（不改文件、不做 git 写操作、不跑构建/测试），审查前后比对 `git status --porcelain` 与 `git rev-parse HEAD` 验证零修改，并将终稿保存为 `.review/runs/<时间戳>-review.out.md`。
- 坑：`pi` 目录中另存在 `cliproxy-dmit/gpt-6.2-sol` 与 `openai/gpt-6.2-sol-healthcare`，`orchestrator_capabilities` 默认前几项会省略 `openai-codex/gpt-6.2-sol`，须用 `search: "openai-codex"` 或 `"sol"` 检索确认准确 model ID。

### Round 05 复审：`agy` CLI `claude-opus-5-5-high`（所有者 2026-12-03 指定）

- 开发者为 Antigravity `Gemini 4 Neon`；本机未装 `codex`，所有者 2026-12-03 指定改用 Mac mini 上的 `/Users/clcik/.local/bin/agy` CLI 调度 `claude-opus-5-5-high` 承担独立只读审查（跨模型独立）。
- 2026-12-03 Mac mini 实测冒烟通过（`agy 1.5.21`）：
  - 注意 `--print` / `-p` 不能与 `--model` 错位，须写成 `-p "$(cat "$REVIEW_PROMPT")"` 紧跟提示词；`--mode plan` 在 `--disable-slash-commands` 下无效果且会打印 warning，只读约束由 `--sandbox` 与提示词禁止写/构建共同保障，并在审查前后比对 `git status --porcelain` 与 `git rev-parse HEAD` 验证零修改。

```bash
scripts/review.sh --scope branch --wait --exec '/Users/clcik/.local/bin/agy --model claude-opus-5-5-high --sandbox --disable-slash-commands --output-format text -p "$(cat "$REVIEW_PROMPT")"'
```

### Round 05：独立只读会话（所有者 2026-12-02 指定）

- 开发为 Devin Fusion（gpt-6.2-sol xhigh + SWE 2.1）；本轮审查固定 gpt-6.2-sol xhigh。所有者裁定以每轮新开的独立只读会话保障本轮独立性，不复用实施会话，不改文件、不做 git 写操作、不跑构建或测试；不声明为不同模型。
- Mac mini 的 Codex CLI 0.173.0 已冒烟验证：实际调度 `gpt-6.2-sol`，`reasoning effort: xhigh`、`sandbox: read-only`、`approval: never`。在隔离的审查源码副本中发起，先将 Windows 文本换行归一化，再比对审查前后的状态、diff 与未跟踪文件摘要。

```bash
scripts/review.sh --scope worktree --wait --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh -c approval_policy=never -c web_search=disabled --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'
```

### Antigravity 隔离审查子代理（所有者指定 2026-12-02，R3 起用）

- 所有者指定 2026-12-02：R3 主控、开发与审查全部在 ROG（Windows）Antigravity 客户端内由 Gemini 完成，不使用 Claude、Codex 或 T3。实测 `invoke_subagent(..., Model: "pro")` 在当前客户端中实际调度 `gemini-4-hydrogen-tiered-xhigh`（与开发子代理 `gemini-4-neon-xhigh` 天然模型隔离，同属 Antigravity 内 Gemini 4 家族）。
- 独立性保障（开发与审查隔离保证）：
  1. **只读子代理**：通过 `invoke_subagent`（`define_subagent` 设置 `EnableWriteTools: false`、`EnableSubagentTools: false`）发起审查，禁止改写文件、git 写操作或跑构建/测试。
  2. **每次新开、不进看板**：每次审查都**新开**一个独立子代理实例，绝不复用；审查子代理不在共享 swarm 看板上，完全看不到开发子代理的对话、任务书或回报。
  3. **产物与任务书生成**：主控在 `ws-r3` 内显式用 `"C:\Program Files\Git\bin\bash.exe"`（并将指向 `/c/Python314/python` 的 `python3` shim 放在 `PATH` 前面）运行不带 `--exec` 的 `scripts/review.sh`，生成 `.review/runs/<时间戳>-<kind>.prompt.md`，同时把对应 `git diff --stat` 与 `git diff` 导出为同名 `.diff` 文件供只读审查子代理直接读取；输出按第 5 节格式保存为同名 `.review/runs/<时间戳>-<kind>.out.md`。
  4. **零修改核验**：每次发起前与收回后分别执行 `git status --porcelain`，确认工作树状态完全一致。
- 耗时基线：第 1 轮全量 47 文件 / ~19k 行耗时 961 s（327 步），审查前后 `git status --porcelain` 均为空。

### Codex CLI（所有者指定 2026-12-01，R1 / R2 起用）

```bash
scripts/review.sh --exec 'codex exec -s read-only -m gpt-6.2-sol -c model_reasoning_effort=xhigh --skip-git-repo-check "$(cat "$REVIEW_PROMPT")"'
```

- 实测平台：Mac mini（codex-cli 0.172.0，2026-12-01 冒烟通过：`-s read-only` 下 stdout 只有终稿，进度与 token 统计走 stderr，正好对上 `review.sh` 的 `.out.md` / `.err.log` 分流）。
- `-s read-only` 由沙箱强制只读、禁网，满足 § 0 独立性 ①。
- 耗时基线：首次完整审查后回填。
- 额度受限时的替换（所有者预先指定）：Antigravity `agy` / `gemini-4-neon` `high`；首次使用前先前台冒烟，并核对审查前后 `git status --porcelain` 不变。

（下面是参考仓库 AcpAgentClient 在 Windows 上实测过的形态，**仅供参考，本仓库未实测**：）

```bash
# cursor CLI：--mode ask 强制只读且终稿走正常文本通道；--force 压住审批弹窗（后台无 TTY 会永远挂起）
scripts/review.sh --exec 'cursor-agent -p --mode ask --force --trust --output-format text --model <模型> "$(cat "$REVIEW_PROMPT")"'
```

## 3. 通用坑（来自参考仓库的实测，与执行器无关的部分）

1. **审查期间不要改仓库里的文件、不跑构建**：审查者实时读工作树，中途改动会让它报出你已经修掉的东西。同一工作树里并行跑着另一个开发会话也算改。
2. **只读必须由执行器强制**，不能只靠提示词；但别用会吞终稿的「plan / 计划」模式——表现是跑满时长、退出码 0、`.out.md` 只有一个换行。
3. **后台跑时别把脚本 stdout 接管道**（`| tail`）：后台执行器继承管道，`tail` 会等到审查结束。
4. **执行器未登录会等交互输入**：后台跑就是永远不结束、`.out.md` 永远空。第一次用某个执行器前先在前台确认登录态。
5. **不采纳的 finding**：写理由时把数字算清（别只写「概率低」）；能补一条用例锁住行为的就补，下一轮 `--note` 里点名「已核实前提不成立，勿重复报除非给出反例」。

## 4. 各执行器共用

- findings 逐条处理后回填任务卡「代码审查」段（采纳整改 / 不采纳及理由）；审查产物本体不入库，任务卡里记结论与条数。
- 范围外的既有问题不报，记 `rounds/BACKLOG.md`。
- 只动了文档 / 注释的合并不发复审；免审只认所有者逐项指定。
