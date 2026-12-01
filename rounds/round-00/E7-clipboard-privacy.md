# E7 — 剪贴板隐私

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

一个用 `rcodesign` 签名的测试 `.app` 作为 LaunchAgent，在后台读取通用剪贴板：先在默认设置下测，再加上 `defaults write <bundle-id> EnablePasteboardPrivacyDeveloperPreview -bool yes` 测；读取 `accessBehavior`

## 通过标准

不弹窗；或者一次“始终允许”后长期有效

## 退路

弹窗无法消除时，Mac→其他端方向改为用户显式触发同步（快捷键）

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
