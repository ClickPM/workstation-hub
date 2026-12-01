# E5 — 自动配对

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：ROG + Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

脚本执行 `moonlight pair <ip> --pin N`，同时 `GET /api/pin` → `POST /api/pin {pairing_id, pin, name}`。再测配对过期、两个配对并发时能否正确拒绝

## 通过标准

一次成功；异常情况可识别

## 退路

退回手动在 Sunshine Web UI 输入 PIN

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
