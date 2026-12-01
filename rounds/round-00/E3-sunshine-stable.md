# E3 — Sunshine 稳定版验证（D2）

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

安装官方 DMG（当前稳定版 v2026.914，AVFoundation 采集），用 `spctl -a -vv` 确认 `Notarized Developer ID` 且 Team ID 为 `F8XQ7XCN2R`，**不重签**。让它采集常驻虚拟屏，在雷电下 4K60 压测 30 分钟，检查光标、点击、修饰键；升级到下一个正式版后 TCC 授权是否保留；周期性复确认弹窗的频率，以及显示器切在 Windows 输入时会怎样

## 通过标准

稳定版在 27.2.1 上能稳定采集虚拟屏；升级后授权保留

## 退路

Mac 串流回退到 Parsec，控制面不受影响；SCK 后端进入正式版后再复测

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
