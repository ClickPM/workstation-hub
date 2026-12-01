# E12 — 防火墙与待机

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G2　机器：ROG（Mac 作对端）　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 在公用配置文件下：QUIC 客户端连通性；mDNS 收包（M3 的前提）。② S0ix：DAM 何时冻结 agent；租约过期时间；恢复后重连耗时

## 通过标准

明确“一次性管理员步骤”（防火墙规则或把网卡改为专用网络）是否必要，并写入安装说明

## 退路

mDNS 不可用时，M3 只保留手动端点与 SSH 引导

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300，交流供电，接雷电（`以太网 4`，USB4 P2P，`10.0.0.1/24`，网络类别 Public）+ XMI27A1；ROG 上 Parsec 客户端常驻（待机期间 `AudioPlaying=true`）。
- spike：[`spikes/e1-quic`](spikes/e1-quic/) 新增 `qclient watch`（一条长连接、每秒 ping、断开后每 500 ms 重连，逐事件输出墙钟与 `wall_gap_ms`）；[`spikes/e12-mdns`](spikes/e12-mdns/)（`socket2`，两种 mDNS 查询方式）。服务端：Mac `qserver --listen 10.0.0.2:4435`（quinn 默认 `max_idle_timeout = 30 s`，`keep_alive_interval = 1 s`）。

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

### 2026-12-01 · ① mDNS 收包（雷电，Public，防火墙全开）

`e12-mdns` 向 `224.0.0.251:5353` 发 `_services._dns-sd._udp.local PTR` 查询，每种方式 8 s、3 次；为避开已有规则，每种方式用一个从没运行过的 exe 路径：

| 方式 | 套接字 | 结果 | 防火墙 |
|---|---|---|---|
| legacy（RFC 6762 § 6.7：从临时端口查询，响应方单播回到该端口） | 绑 `0.0.0.0:0` | 收到 Mac `10.0.0.2:5353` 3 个应答 | **无弹窗、无新规则**（`Get-NetFirewallApplicationFilter` 查不到该 exe） |
| QM（绑 5353、入组、收组播应答） | 绑 `0.0.0.0:5353` + `IP_ADD_MEMBERSHIP` | 24–25 个来源 | **弹出「Windows 安全中心警报」**，所有者点了允许 → 系统为该 exe 建了 `Inbound Allow Private, Public` 两条规则 |

- QM 的结果是放行之后得到的，不能证明未放行时的行为；能确定的是：**被动收组播必然触发首次运行的防火墙确认**，legacy 方式完全不需要。
- 旁见：经雷电收到了 `192.168.100.0/24` 有线办公网二十多台主机的 mDNS——Mac `bridge0` 把雷电与有线 LAN 桥成同一个二层（research/03 § 2.3 已指出「雷电不是物理隔离」），M3 的发现结果必须以 SPKI 过滤，不能把「在雷电口上看到」当成可信。另有经 WLAN 的 `10.10.x.x` 来源（共享的 5353 套接字会收到所有已入组接口的包）。
- **测试遗留**：`D:\target\release\e12-mdns.exe` 与 `e12-mdns-qm.exe` 各有两条入站允许规则（所有者点允许产生）。删除需管理员：`Get-NetFirewallApplicationFilter | ? Program -match 'e12-mdns' | Get-NetFirewallRule | Remove-NetFirewallRule`。

### 2026-12-01 · ② S0ix（与 G1-SNS 第 2 轮同时进行）

原始数据：[`data/e12-quic-watch-2026-12-01.jsonl`](data/e12-quic-watch-2026-12-01.jsonl)（客户端）、[`data/e12-qserver-2026-12-01.log`](data/e12-qserver-2026-12-01.log)（服务端）、[`data/e12-kernel-power-2026-12-01.txt`](data/e12-kernel-power-2026-12-01.txt)（Kernel-Power 506 / 507）。

| 待机 | 进入 → 退出（Kernel-Power） | 客户端冻结（`wall_gap_ms`） | 恢复后 | 恢复 → 可用 |
|---|---|---|---|---|
| 合盖 #1 | 14:16:45.7 → 14:17:10.7（睡 24.1 s） | 26 721 ms | 2 次 ping 超时 → `reset by peer`（服务端已因 30 s 空闲丢弃连接）→ 3 ms 后重连，握手 2.5 ms | ≈ 8.7 s |
| 开始 → 睡眠 | 14:17:36.8 → 14:17:40.9（Hello 唤醒，睡 3.8 s） | 6 598 ms | 2 次 ping 超时后**原连接继续可用**（未超过空闲上限） | ≈ 8 s |
| 合盖 #2（≥ 60 s） | 14:23:57.0 → 14:26:10.6（睡 132.7 s） | **134 074 ms** | 2 次超时 → `reset by peer` → 3 ms 后重连，握手 2.8 ms | **≈ 7.8 s**（10.0.0.1 在 14:26:18.08 才可用，14:26:18.43 重连成功） |

- **DAM 何时冻结**：`PBT_APMSUSPEND` 14:23:57.256 之后，客户端最后一次 ping 在 14:23:57.333 完成，此后整个待机期间**零输出**（断网待机 `DisconnectedStandby=true`，`DripsResidency=0`，无周期性解冻）。即挂起通知后只有约 0.1 s 的尽力投递窗口——与 research/04「`on_master_sleep` 只能尽力投递、以租约过期为准」一致。
- **租约过期时间**：主控冻结后服务端再也收不到任何包，按 02 的 `lease_ttl_s = 15` 将在冻结后约 15 s 判定「主控已离开」；本 spike 服务端用的是 quinn 默认 30 s 空闲超时，两次长待机后都已丢弃连接（恢复时收到 stateless reset）。
- **恢复后重连耗时**：≈ 7.8–8.7 s，几乎全部花在雷电网卡被删除重建 + 地址 DAD 上（G1-SNS：14:26:11.4 删除 → 14:26:14.6 重建 → 14:26:18.1 可用）；网络可用后 QUIC 重连只要 3 ms + 握手 2.5–2.8 ms。产品侧应以「出口网卡地址可用」为触发点立即重连，而不是等固定退避。
- 关开 Wi‑Fi（14:26:39 → 14:27:08）期间雷电上的 QUIC 长连接没有任何中断。

## 结论

**通过**：
- 一次性管理员步骤**不需要**：QUIC 只做客户端，Public 下出站无阻；M3 的 mDNS 发现改用 **legacy 单播应答查询**（临时端口发查询、收单播回复），在 Public 下无防火墙弹窗、无规则即可工作。只有被动收组播（绑 5353）才会触发首次运行的防火墙确认，产品不这样做。已回改 [research/04 § 2](../../docs/research/04-core-subsystems-research.md) 的「网络类别」条与 [04 § 1.4](../../docs/architecture/04-host-management-and-onboarding.md)。
- S0ix：挂起通知后约 0.1 s 进程即被冻结、整个待机期间不解冻；恢复后约 8 s 重新连上（网卡恢复主导）。数据与 02 的租约参数（15 s / 3 s）相容，不需要改契约。
- 未启用退路（mDNS 可用）。
