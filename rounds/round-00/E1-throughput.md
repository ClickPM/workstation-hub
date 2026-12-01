# E1 — 吞吐与依赖

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G2　机器：ROG + Mac + Arch　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① `iperf3` 与 quinn `perf` 单连接分别测 Win↔Mac（雷电）、Win↔Arch（经 Mac `bridge0`）、Win↔Mac（LAN/Wi‑Fi）。② 测量过程中重启 Mac，观察 Arch 雷电路径与端点状态。③ 记录 Windows USB4 网卡的 IP 配置（`Get-NetIPConfiguration`）与网络类别（`Get-NetConnectionProfile`）

## 通过标准

得到实测吞吐与 RTT，据此确定串流码率档位；`via_host` 降档 ≤ 3s

## 退路

雷电档实测偏低时，下调雷电码率档位

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300；rustc 1.98.1（msvc）；spike `spikes/e1-quic`（quinn 0.11.12 / quinn-proto 0.11.19 / quinn-udp 0.5.16，rustls 0.23.46 + ring 0.17.14，tokio 1.54.1）。
- Mac：macOS 27.2.1（26B131），同一 spike 在 `~/ws-r0-spikes/e1-quic` 用 `~/.cargo/bin/cargo build --release` 构建。
- iperf3：三端均未安装（所有者待装）。

## 实测

### 2026-12-01 · ③ Windows 网卡与网络类别（ROG 未接桌面拓扑时的基线）

```text
PS> Get-NetAdapter
本地连接     Sangfor aTrust VNIC                         Not Present  0 bps
以太网 3     TAP-Windows Adapter V9                      Disconnected 100 Mbps
WLAN         MediaTek Wi-Fi 6E MT7922 (RZ616) 160MHz ... Up           573.5 Mbps
Tailscale    Tailscale Tunnel                            Up           100 Gbps
蓝牙网络连接 Bluetooth Device (Personal Area Network)    Disconnected 3 Mbps
PS> Get-NetIPAddress -AddressFamily IPv4   →  WLAN 10.10.10.202/21 (Dhcp)，其余均 169.254.x（WellKnown）
PS> Get-NetConnectionProfile               →  WLAN "Variflight 2" Public / Internet；Tailscale Private
PS> Find-NetRoute -RemoteIPAddress 10.0.0.2         →  WLAN, 0.0.0.0/0 via 10.10.10.1
PS> Find-NetRoute -RemoteIPAddress 192.168.100.169  →  WLAN, 0.0.0.0/0 via 10.10.10.1
PS> tracert -d 192.168.100.169             →  1: 10.10.10.1  2: 192.168.100.169（≈ 5 ms）
```

- 雷电线未插：没有 USB4 网卡出现，`10.0.0.0/24` 不在任何活动接口上，却**经默认路由可达**（`10.0.0.2` / `10.0.0.3` ping 通）——这与 02 § 2.1 的 `not_reachable_from_here` 判据（「没有能直达该端点子网的接口」）一致，但说明「ping 得通」不能当作雷电档在线的依据，必须看出口网卡。
- 旧仓库的两个管理员计划任务仍在运行：`Workstation-USB4-RouteWatch`、`Workstation-Monitor-USB-Arrival`（`Get-ScheduledTask`，State=Running）。前者会改路由表，雷电档测量时要记录它当时的路由动作。
- Windows UDP 卸载：`netsh int udp show global` → Receive Offload（URO）enabled、Send Offload（USO）enabled（02 § 1.1 待 E1/E12 决定是否关闭）。

### 2026-12-01 · ① Win↔Mac（LAN / Wi‑Fi 档）quinn 单连接

原始输出：[`data/e1-wifi-quic-2026-12-01.txt`](data/e1-wifi-quic-2026-12-01.txt)。路径：ROG `WLAN` 10.10.10.202 → 路由器 10.10.10.1 → Mac `bridge0` 192.168.100.169（TTL 63，2 跳）。服务端 `qserver --listen 192.168.100.169:4433 --trust-any`（Mac），客户端 `qclient`（ROG），mTLS + 钉 SPKI，ALPN `wsh/1`，keep-alive 1000 ms。

| 测量 | 结果 |
|---|---|
| ICMP `ping -n 20` | min 5 / avg 11 / max 84 ms，0% 丢包 |
| QUIC 握手 ×20（新连接） | min 8.3 / p50 9.7 / p95 25.3 / max 33.5 ms，0 错误 |
| QUIC 应用层 RTT ×200 | min 5.2 / p50 6.4 / p95 14.8 / max 42.6 ms；`path_min_rtt` 5.0 ms |
| 下行（Mac→ROG）10 s ×3 | 45.1 / 56.6 / 66.6 Mbit/s，客户端侧 0 丢包 |
| 上行（ROG→Mac）10 s ×3 | 220.5 / 199.3 / 224.4 Mbit/s；丢包 5 / 577 / 6，拥塞事件 2 / 5 / 1 |

观察（**未下结论**）：
- 下行只有上行的 1/4 左右，且三次逐次上升。`conn` 统计是客户端侧的，下行时的 `cwnd=12000` 是 ROG 的发送窗口，**不反映** Mac 的发送窗口，所以这组数据分不清瓶颈在 Wi‑Fi 下行、Mac 发送侧还是 Windows 接收路径（URO 开着）。
- **待做的判别**：iperf3 同路径 `-R` 对照（iperf3 装好后）；若 iperf3 下行也 ≈ 50–70 Mbit/s → 是 Wi‑Fi / AP 下行，若 iperf3 下行明显更高 → 怀疑 quinn 在 Windows 的接收路径，再关 URO 复测。
- Wi‑Fi 档的串流码率档位等雷电档、iperf3 对照都出来后一起定。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
