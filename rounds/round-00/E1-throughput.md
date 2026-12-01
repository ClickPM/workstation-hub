# E1 — 吞吐与依赖

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G2　机器：ROG + Mac + Arch　状态：已完成（② 重启 Mac 移入 BACKLOG）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① `iperf3` 与 quinn `perf` 单连接分别测 Win↔Mac（雷电）、Win↔Arch（经 Mac `bridge0`）、Win↔Mac（LAN/Wi‑Fi）。② 测量过程中重启 Mac，观察 Arch 雷电路径与端点状态。③ 记录 Windows USB4 网卡的 IP 配置（`Get-NetIPConfiguration`）与网络类别（`Get-NetConnectionProfile`）

## 通过标准

得到实测吞吐与 RTT，据此确定串流码率档位；`via_host` 降档 ≤ 3s

## 退路

雷电档实测偏低时，下调雷电码率档位

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300；rustc 1.98.1（msvc）；spike `spikes/e1-quic`（quinn 0.11.12 / quinn-proto 0.11.19 / quinn-udp 0.5.16，rustls 0.23.46 + ring 0.17.14，tokio 1.54.1）。
- Mac：macOS 27.2.1（26B131），同一 spike 在 `~/ws-r0-spikes/e1-quic` 用 `~/.cargo/bin/cargo build --release` 构建。
- iperf3：三端均为 3.22.1（ROG winget `ar51an.iPerf3`，Mac brew，Arch pacman；2026-12-01 装，安装日志 [`data/tools-install-2026-12-01.txt`](data/tools-install-2026-12-01.txt)）。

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

### 2026-12-01 · ① 接上雷电后三条路径（iperf3 3.22.1 + quinn spike）

原始输出：[`data/e1-tb-2026-12-01.txt`](data/e1-tb-2026-12-01.txt)（每次吞吐测量前后都记了 `以太网 4`（USB4）与 `WLAN` 的收发字节增量，用来证明流量实际走了哪块网卡）。服务端一律显式绑定地址（Mac `10.0.0.2` / `192.168.100.169`，Arch `10.0.0.3`）。

| 测量 | P1 Win↔Mac 雷电（10.0.0.2） | P2 Win↔Arch 经 Mac `bridge0`（10.0.0.3） | P3 Win↔Mac Wi‑Fi（源绑 10.10.10.202） |
|---|---|---|---|
| ICMP ping ×20 | <1 ms，0% 丢包 | 平均 <1 ms（最长 4 ms），0% | 平均 17 ms（3–126 ms），0% |
| iperf3 TCP 上行 ×2 | 6.63 / 6.58 Gbit/s | 948 / 947 Mbit/s | 62.0 / 39.8 Mbit/s |
| iperf3 TCP 下行（-R）×2 | 7.74 / 7.28 Gbit/s | 949 / 944 Mbit/s | 70.5 / 47.0 Mbit/s |
| iperf3 UDP 下行 500M | 丢包 0.0069% | 0.018% | — |
| iperf3 UDP 下行 1000M | 1000 Mbit/s，丢包 0.028% | 实到 954 Mbit/s（线速），0.067% | — |
| iperf3 UDP 下行 2000M | 1.98 Gbit/s，丢包 0.99% | 实到 954 Mbit/s，0.062% | — |
| iperf3 UDP 下行 100M / 200M | — | — | 实到 71.5 Mbit/s 丢 12% / 110 Mbit/s 丢 27% |
| QUIC 握手 ×20 | p50 2.27 / p95 3.03 ms，0 错误 | p50 3.77 / p95 5.02 ms，0 错误 | p50 29.1 / p95 127 ms，0 错误 |
| QUIC RTT ×200 | p50 0.31 / p95 0.52 ms | p50 0.63 / p95 0.92 ms | p50 11.2 / p95 37.7 ms |
| quinn 单流下行 ×3 | 1616 / 1623 / 1707 Mbit/s | 880 / 875 / 883 Mbit/s | 23.6 / 29.8 / 50.0 Mbit/s |
| quinn 单流上行 ×3 | 1437 / 1401 / 1422 Mbit/s | 896 / 904 / 898 Mbit/s | 69.3 / 56.0 / 34.7 Mbit/s |

观察：
- **雷电（P1）远超原估**：research/03 原写「雷电 150–250 Mbps（受 bridge0 MTU 1500 与软件网桥限制）」——实测 TCP 6.6–7.7 Gbit/s、UDP 1 Gbit/s 几乎无丢包，网桥不是瓶颈。quinn 单流只到 1.4–1.7 Gbit/s。服务端统计（数据文件末尾 qserver 日志）显示：P1 下行每次 Mac 发出约 1.7M 包、丢 ≈ 1.06 万（≈ 0.6%）、拥塞事件 907–1183 次、结束时 `cwnd` 67–119 KB——**下行是被丢包触发的拥塞控制压住的**；同路径 iperf3 UDP 2 Gbit/s 也丢 1%，丢包点**推测**在 ROG 的用户态 UDP 接收（socket 缓冲 / URO），未单独验证。P2 下行 Arch 侧丢包 641–1192、拥塞事件 65–82，属千兆线速附近的正常收敛。1.4–1.7 Gbit/s 对控制连接和剪贴板数据连接都绰绰有余，不追。
- **Arch 路径（P2）被千兆封顶**：Arch 的 `10.0.0.3` 在 `enp0s20f0u1`（USB 千兆网卡，`/sys/class/net/*/speed` = 1000）上，经 Mac `bridge0` 转发。所谓「Arch 雷电路径」实际是「ROG 雷电 → Mac 软件网桥 → 千兆以太网 → Arch」，上限 ≈ 950 Mbit/s。
- **Wi‑Fi（P3）差且不稳**：今天上午同一路径 quinn 上行 199–224 Mbit/s，此时只有 35–69；UDP 100 Mbit/s 就丢 12%。**归属有污染**：源地址绑定在 WLAN 上，上行确实走 WLAN（WLAN tx 52–92 MB），但每次测量 USB4 网卡同时有 ≈ 60–80 MB 入站，ping、上行时也有——这部分不是本次测量的回包就是并行的背景流量，无法从这组数据里分开。对比上午只有 Wi‑Fi 时的 quinn 下行 45–67 Mbit/s 和这里 iperf3 TCP 下行 47–70 Mbit/s，上午「下行只有上行 1/4」更像是 Wi‑Fi / AP 本身的不对称，**不是** quinn 在 Windows 接收路径上的问题（那个假设不成立，URO 暂不需要动）。
- 码率档位（已回改 research/03 § 码率档位）：雷电档可用 moonlight-qt 码率上限；Arch 档按千兆留余量；Wi‑Fi 档明显低于原估的 30–60 Mbps，具体值在 E4 / E6 用真实串流定。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

**通过（② 移入 BACKLOG）**：① ③ 已拿到三条路径的实测吞吐与 RTT，码率档位已据此回改 [research/03](../../docs/research/03-streaming-sunshine-moonlight.md)；不需要退路。

| 路径 | TCP 上行 / 下行 | QUIC RTT p50 |
|---|---|---|
| 雷电 Win↔Mac | 6.6 / 7.3–7.7 Gbit/s | 0.31 ms |
| Win↔Arch（经 Mac 网桥，Arch 侧 USB 千兆网卡） | ≈ 948 / 947 Mbit/s | 0.63 ms |
| Wi‑Fi Win↔Mac | 40–62 / 47–70 Mbit/s | 11 ms |

- ②「测量中重启 Mac」：所有者 2026-12-01 裁定 R0 不做重启，记入 [BACKLOG](../BACKLOG.md) P4「Mac 重启相关场景未验证」。通过标准里的「`via_host` 降档 ≤ 3s」随之未验证。
