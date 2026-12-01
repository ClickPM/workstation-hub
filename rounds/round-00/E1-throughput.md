# E1 — 吞吐与依赖

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G2　机器：ROG + Mac + Arch　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① `iperf3` 与 quinn `perf` 单连接分别测 Win↔Mac（雷电）、Win↔Arch（经 Mac `bridge0`）、Win↔Mac（LAN/Wi‑Fi）。② 测量过程中重启 Mac，观察 Arch 雷电路径与端点状态。③ 记录 Windows USB4 网卡的 IP 配置（`Get-NetIPConfiguration`）与网络类别（`Get-NetConnectionProfile`）

## 通过标准

得到实测吞吐与 RTT，据此确定串流码率档位；`via_host` 降档 ≤ 3s

## 退路

雷电档实测偏低时，下调雷电码率档位

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
