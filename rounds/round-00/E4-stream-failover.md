# E4 — 切流恢复

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：ROG + Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

在 `10.0.0.2` 上串流时拔掉主控雷电线，在 `192.168.100.169` 上执行 `moonlight stream … Desktop`（内部走 `/resume`）。分别测 `ping_timeout` = 10s 和 3s

## 通过标准

恢复画面 ≤ 6s；无 503；未触发 prep-cmd 的 `undo`

## 退路

加大 `ping_timeout`，接受更长恢复时间

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
