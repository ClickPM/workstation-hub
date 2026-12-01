# E12 — 防火墙与待机

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G2　机器：ROG（Mac 作对端）　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 在公用配置文件下：QUIC 客户端连通性；mDNS 收包（M3 的前提）。② S0ix：DAM 何时冻结 agent；租约过期时间；恢复后重连耗时

## 通过标准

明确“一次性管理员步骤”（防火墙规则或把网卡改为专用网络）是否必要，并写入安装说明

## 退路

mDNS 不可用时，M3 只保留手动端点与 SSH 引导

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

### 2026-12-01 · 基线（ROG，Windows 11 专业版 10.0.26300）

```text
PS> Get-NetFirewallProfile   → Domain / Private / Public 均 Enabled=True，默认动作 NotConfigured（即系统默认：入站阻止、出站允许）
PS> Get-NetConnectionProfile → WLAN "Variflight 2" = Public；Tailscale = Private
PS> powercfg /a              → 可用：待机 (S0 低电量待机) 网络已断开连接；休眠；快速启动
                               不可用：S1/S2/S3、混合睡眠；「待机(S0 低电量待机) 连接的网络」不支持
PS> netsh int udp show global → URO enabled / USO enabled
```

- 当前就处在「公用配置文件」下，可以直接做 ① 的 QUIC 客户端连通性（出站）。
- mDNS 收包要在**同一二层网段**有广播源：当前 ROG 在 `10.10.10.0/21`、Mac 在 `192.168.100.0/24`，中间隔着路由器，组播过不去，① 的 mDNS 部分留到接回桌面拓扑（USB4 网卡被识别为「未识别网络 → Public」）时做。
- S0ix 形态是「网络已断开」：待机期间网卡断开，② 要测的是恢复后的重连耗时，而不是待机中保活。

### 2026-12-01 · ① 公用配置文件下的 QUIC 客户端连通性 —— 通过

在 WLAN = **Public**、防火墙三个配置文件全开、未加任何规则的状态下，ROG 上的 `qclient` 向 Mac `192.168.100.169:4433/udp` 发起 QUIC：握手 20/20 成功、RTT 200/200、上下行 bulk 各 3 次全部完成（原始输出 [`data/e1-wifi-quic-2026-12-01.txt`](data/e1-wifi-quic-2026-12-01.txt)）。期间没有出现防火墙弹窗。
→ `ws-agent` 只做 QUIC **客户端**，出站 UDP 及其回包在 Public 下不需要任何管理员步骤。mDNS 收包（入站组播）仍待测。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
