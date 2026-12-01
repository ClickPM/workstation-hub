# E13 — DDC 实测

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G5　机器：ROG + Mac + Arch　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

Windows 经 USB‑C 对 `XMI27A1` 调 `SetVCPFeature(0x60)`；在三端分别读回 `0x60`，看是否可靠；记录每个输入的 HPD 行为

## 通过标准

回填 `vcp_readback_reliable` 与 `auto_input_scan`

## 退路

读回不可靠时，owner 推导只靠 HPD 与 EDID

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
