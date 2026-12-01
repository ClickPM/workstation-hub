# E4 — 切流恢复

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：ROG + Mac　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

在 `10.0.0.2` 上串流时拔掉主控雷电线，在 `192.168.100.169` 上执行 `moonlight stream … Desktop`（内部走 `/resume`）。分别测 `ping_timeout` = 10s 和 3s

## 通过标准

恢复画面 ≤ 6s；无 503；未触发 prep-cmd 的 `undo`

## 退路

加大 `ping_timeout`，接受更长恢复时间

## 环境与版本

- ROG：Windows 11 26300，moonlight-qt 6.2.0 便携版；雷电 `以太网 4`（USB4 P2P，20 Gbps，`10.0.0.1`），Wi‑Fi `WLAN`（`10.10.10.202`）。
- Mac：Sunshine 官方预发布版 v2026.1128.53041。测试期间临时加了 `global_prep_cmd`：`do` / `undo` 各把 unix 时间戳写入 `~/.ws-e4/prep.log`，测完已删除并恢复配置。
- 驱动脚本：[`spikes/e4-failover/e4-failover.ps1`](spikes/e4-failover/e4-failover.ps1)。流程：先对 `10.0.0.2` 开串流；以 100 ms 间隔轮询 USB4 网卡，掉线即强杀 moonlight，再对 `192.168.100.169` 执行 `stream`，并从日志里抓 `Received first video packet`。
- 原始数据：[`data/e4-failover-2026-12-01.txt`](data/e4-failover-2026-12-01.txt)。ROG 与 Mac 时钟差 < 0.3 s。

## 实测

### 2026-12-01 · 两次拔线（所有者在场）

| 运行 | `ping_timeout` | moonlight 参数 | 掉线检测 | 首个视频包 | 恢复 | 503 | `undo` |
|---|---|---|---|---|---|---|---|
| pt10 | 10 s | 带 `--absolute-mouse` | 16:54:06.046 | moonlight 启动后第 6 s（≈ 16:54:12） | **≈ 6.0 s** | 无 | 无 |
| pt3-noabs | 3 s | 不带 `--absolute-mouse` | 16:57:49.119 | 16:57:51.737 | **≈ 2.6 s** | 无 | 无 |

```text
pt10 moonlight#2：00:00:01 "mac-mini-m4" is now online at "192.168.100.169:47989"
                  00:00:01 Qt Warning: 启用远程桌面鼠标模式可能会导致游戏出现问题。
                  00:00:05 /resume → Launch response status_code="200" <resume>1</resume>；Interface Type: Wifi
                  00:00:06 Received first video packet after 100 ms
pt3   moonlight#2：00:00:01 is now online → 00:00:02 /resume 200 → 00:00:02 Received first video packet
Sunshine pt10：00:54:11.028 CLIENT DISCONNECTED（旧会话，与新 /resume 同时）→ 00:54:11.912 New streaming session started [active sessions: 1]
Sunshine pt3 ：00:57:51.378 New streaming session started [active sessions: 2]（旧会话尚未回收）；之后重开串流时为 [active sessions: 1]
prep.log：do 1796115199.721（pt10 首次启动）、do 1796115438.066（Sunshine 重启后 pt3 首次启动）；undo 只出现在 kill -TERM Sunshine 时（1796115425.387、1796117497.823）
```

- 恢复时间的构成：
  - moonlight 启动后约 1 s 经 Wi‑Fi 发现主机；
  - 带 `--absolute-mouse` 时，moonlight 会先显示「远程桌面鼠标模式」启动警告，**多等约 3–4 s**；
  - `/resume` 加首个视频包不到 1 s。
- 拔线后切到的是 Wi‑Fi（第二次运行里 moonlight 的 UDP 本端地址是 `10.10.10.202`），`/resume` 都返回 200，没有 503。
- 旧会话的处理两次不同：
  - pt10：新的 `/resume` 到达时，旧会话被立即断开；
  - pt3：新会话启动时显示 `active sessions: 2`，旧会话随后被静默回收。
  - 两种情况都不影响新串流，也都没有触发 `undo`。`undo` 只在 Sunshine 本身退出时执行。
- **拔线前走雷电，靠的是旧仓库的路由**：两次运行中，moonlight 命令行给的是 `10.0.0.2`，但它随即按 mDNS 改用 `192.168.100.169`（`"mac-mini-m4" is now at 192.168.100.169`）。这个地址走雷电，是因为旧仓库 `Workstation-USB4-RouteWatch` 加了一条 `/32` 主机路由（`192.168.100.169/32 → 10.0.0.2`，ifIndex 15）。规则 7 禁止产品修改路由表，所以「怎样让 moonlight 只用雷电端点」仍是待解决项。

## 结论

**通过**：恢复 ≤ 6 s（不带 `--absolute-mouse` 时约 2.6 s），无 503，未触发 `undo`；`ping_timeout` 保持默认 10 s 即可，不需要退路。

- 对 agent 启动 moonlight 的启示：
  - `--absolute-mouse` 每次启动都会多等 3–4 s。它带来的「光标可自由进出、配合本地光标获得 Parsec 式跟手」（E3）与切流恢复时间互相冲突，留待 R3 串流编排时由所有者取舍；
  - 无论哪种取舍，ws-agent 切流时都要直接重新执行 `stream`，不要等旧会话被回收。
- **待解决（R3 前）**：moonlight-qt 会自行选用 mDNS 学到的地址，不一定用命令行给的端点。在不改路由的前提下，要验证「按信道选端点」能否落到 moonlight 上。可能的方向：关闭 moonlight 的 mDNS 发现；为每条信道维护独立的 moonlight 主机条目。原有的信道选择方案（01 § 4.3 第 3 条）依赖这一点。
- D1 改裁后（E2），「显示器切回主控端时重新 `stream`」走的是同一条 `/resume` 路径，本项的恢复时间同样适用。
