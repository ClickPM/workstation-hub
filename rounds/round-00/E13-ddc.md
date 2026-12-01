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

### 2026-12-01 · 前置状态

- ROG：XMI27A1 **未接**（`WmiMonitorID` 只有内屏 `ATNA40CU05-0`）→ Windows 侧 `SetVCPFeature(0x60)` / 读回要等现场批次 B。
- Mac：`m1ddc display list` → `[1] Mi Monitor (C3744EFA-…)`，Mac 当前是 XMI27A1 的视频源之一（HDMI）。
- Arch：无 `/dev/i2c-*`、未加载 `i2c-dev`、用户不在 `i2c` 组；`ddcutil` 未装；且 Arch 的外接口（DP-1 / DP-2 / HDMI-A-1）均 disconnected——**Arch 是否接在 XMI27A1 上需所有者确认**，未接则 Arch 侧读回不适用。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
