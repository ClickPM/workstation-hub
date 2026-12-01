# rounds 目录约定

`rounds/` 保存轮次任务卡与轮次级管理产出，不保存产品源码、构建产物或大体积原始日志。轮次总览与 roadmap 见仓库根 [`ROUNDS.md`](../ROUNDS.md)（各轮的目标 / 交付物 / 验收 / 裁定门在它的 § 1–§ 3，任务卡按对应节填）。
与 [`iterations/`](../iterations/README.md) 并列：轮次留给里程碑级工作，日常修复与单画板功能走迭代（判据在那里 § 0）。`BACKLOG.md` 放在本目录，是两条流程共用的唯一入口。

## 目录结构

```text
rounds/
├── README.md
├── TEMPLATE.md
├── BACKLOG.md          # 台账：只留本项目自己的未关闭条目，按 P0–P5 分档，每条「标题 + 产品 + 技术」三行
├── BACKLOG-CLOSED.md   # 台账：已处理条目，连结论压成一行存档
└── round-NN/
    ├── round-NN.md      # 任务卡（开工时从 TEMPLATE.md 建立）
    ├── BLOCKED.md       # 仅在触发阻塞规则时创建
    └── <其他轮次级产出>  # 可选：实验记录、测量数据、截图、探针脚本；round-00 另有 spikes/（规则 11）
```

## 放置规则

- `rounds/` 根目录只放跨轮次文件：本说明、任务卡模板、两份 backlog。
- 每轮开工第一步：`cp rounds/TEMPLATE.md rounds/round-NN/round-NN.md`，按 ROUNDS.md 对应轮填好目标 / 交付物 / 验收，**并请所有者填「开发者 / 审查者」两栏**（AGENTS.md「角色与执行器」），再开始实现。
- 任务卡范围**不得超出功能边界**：界面以 `design/README.md` 的画板为准，非界面以 `docs/architecture/` 与 ROUNDS.md 的里程碑为准。
- **Phase 0′（round-00）的实验**：每项实验一份记录 `rounds/round-00/E<N>-<短名>.md`（步骤、命令、原始输出摘录、结论：通过 / 启用退路），结论推翻架构文档时先改文档（规则 11）；spike 代码放 `rounds/round-00/spikes/`，不进 `crates/` / `client-odin/`。
- 实测记录默认回填任务卡；内容过长时拆成同目录独立 Markdown 并从任务卡链接。平台相关改动附目标机的命令与输出（规则 10）。
- 独立审查的 findings 处理记录（逐条：采纳整改 / 不采纳及理由）回填任务卡「代码审查」段；发起方式见 [`docs/review-workflow.md`](../docs/review-workflow.md)，运行产物落 `.review/runs/`（gitignored），不复制进轮次目录。
- 阻塞报告固定为 `rounds/round-NN/BLOCKED.md`：同一验收项针对性整改后连续 2 次验证仍不过 → 写 BLOCKED 停下呼人，禁止放宽验收自我通过。
- 跨轮次发现的问题写进 `BACKLOG.md`，不当场顺手改；**只收本项目自己的问题**，出在上游（Sunshine、moonlight-qt、Dear ImGui、OS）的不进。新增条目挑一档追在该档末尾，不新开档位、一条只进一档。
- 条目处理完成（已落地 / 已裁定 / 已实测出结论）时，把它的**技术行连同结论压成一行** `- [x]` 剪到 `BACKLOG-CLOSED.md` 末尾，写明去向（`→ round-NN` / `→ iteration-NN` / `裁定不做 <日期>`）。
- **实现与画板不一致的不进 BACKLOG**：记 [`design/DIVERGENCE.md`](../design/DIVERGENCE.md)（AGENTS.md 规则 3）。
