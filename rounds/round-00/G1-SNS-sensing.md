# G1-SNS — 感知

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

agent 隐藏顶层窗口捕获 `WM_WTSSESSION_CHANGE`、`GUID_CONSOLE_DISPLAY_STATE`（验证注册时的首次回调被忽略）、合盖、`CM_Register_Notification`、`NotifyIpInterfaceChange`

## 通过标准

事件齐全，无启动误触发

## 退路

—

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
