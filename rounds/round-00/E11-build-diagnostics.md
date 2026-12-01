# E11 — 构建与诊断

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 用 premake + MSVC 以 `/MT` 构建 `Capati/odin-imgui`（固定 1.92.9b-docking），链接进 `ws-ui`。② `ws-agent`（Rust，`+crt-static`）与 `ws-ui` 通过命名管道跑通 `ws-local` 的快照、增量和 `resync_required`。③ agent 内触发 panic、ui 内触发访问违例，验证日志、minidump 和用归档 PDB 还原符号。④ 用 `dxcap -forcetdr` 或 Win+Ctrl+Shift+B 模拟设备丢失

## 通过标准

四项全部可控；托盘态下 ui 能被管道事件及时唤醒

## 退路

ImGui 绑定构建失败时，改用 `dear_bindings` 自行生成

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
