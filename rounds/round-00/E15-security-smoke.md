# E15 — 安全冒烟

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G5　机器：ROG + Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

以 `ssh://-oProxyCommand=…` 为目标时被拒；known_hosts 中无记录时，引导在未确认前拒绝继续；rustls 校验器的负向测试；`lan_encryption_mode=2` 下 moonlight-qt 能正常串流；pf 规则在 en1 上拦截 Sunshine 端口

## 通过标准

全部按预期拒绝或通过

## 退路

—

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
