# E2 — 常驻虚拟屏验证（D1）

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 用 `CGVirtualDisplay` 原型创建一块与主控屏同分辨率的虚拟屏，扩展排列、不设为主屏，作为 Sunshine 的 `output_name`。② 串流期间用 `m1ddc` 把显示器在 HDMI 与 USB‑C 之间来回切换，记录 `system_profiler SPDisplaysDataType`、窗口位置和 Sunshine 日志（是否出现 503 “Is a display connected”）。③ 记录 HDMI 的 HPD 是否随输入切换消失，以及窗口是否迁移到虚拟屏。④ Mac 熄屏后，显示器是否自动扫描并切到 Windows 输入

## 通过标准

DDC 来回切换中串流不断，物理屏上的窗口不被重排；回填 HPD 行为与窗口归属规则

## 退路

若 `CGVirtualDisplay` 在 27.2.1 上不可用，临时改用用户自装的 BetterDisplay 创建虚拟屏；若仍不行，串流期间禁止把显示器切离 Mac，并在 UI 中提示

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
