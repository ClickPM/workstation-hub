# Round 00 — Phase 0′ 实机排雷门禁

> 状态：已完成（2026-12-01）　里程碑：Phase 0′　分支：`round-00`（worktree `D:\variFlight_work\workstation-hub-round-00`）　基线：`main` = 657bdd7

## 角色（由所有者指定；空着就先问，不自选）

- 开发者（主会话）：Devin / Fusion（所有者指定 2026-12-01）
- 审查者：**免审**——R0 的 spike 与实验记录全部免审（所有者指定 2026-12-01）；提交说明写「未审查（所有者指定）」

## 目标

[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一的 13 项编号实验（E1–E15，E10 / E14 已删）+ G1-UI / G1-SNS 两项检查，每项在 `rounds/round-00/` 有一份记录并给出结论（**通过** / **启用退路**）；被推翻的架构结论已回改 `docs/`。

## 前置

- 无前序轮次。机器：ROG 幻14 Air `ckROG14air`（本机，Windows 主控）、Mac mini M4 `ClcikdeMac-mini.local`（macOS 27.2.1 / 26B131，SSH `mac`）、Arch 130 `archlinux`（kernel 7.3.6-arch1-2，Intel Raptor Lake-P UHD，SSH `130`）。三台 SSH 免密可达（2026-12-01 实测）。
- `pins/upstream.json` 在 R1 建立；R0 用到的上游版本逐项记在各实验记录里，R1 落 pins 时以此为准。

## 裁定门

| # | 问题 | 推荐 | 备选 | 状态 |
|---|---|---|---|---|
| 1 | 开发者 / 审查者 | —（所有者指定） | — | 已裁定（2026-12-01）：开发者 Devin / Fusion；R0 免审 |
| 2 | 执行顺序与现场配合 | **Windows 先行；Mac / Arch 经 SSH 在目标机执行；需人在场的步骤攒批找所有者** | 严格按 G1→G5；只建骨架 | 已裁定（2026-12-01，按推荐） |
| 3 | 实验工具安装 | 开发者装用户级、sudo 归所有者 | **全部由所有者装**（开发者只列清单与版本）；开发者用 sudo | 已裁定（2026-12-01）：**全部由所有者装**，清单见下；**同日改裁：由开发者直接安装并验证**（所有者原话「要安装的工具你直接帮我装，帮我验证」），ROG 需要提权的步骤走 UAC 由所有者点确认 |
| 5 | Sunshine 发布通道（E3） | 仅 R0 试预发布版取证，不改 D2 | 直接启用退路（Parsec）；等下一个稳定版 | 已裁定（2026-12-01）：**项目从稳定版切换到预发布版，并且后续跟进预发布版**（所有者原话）；已回改 AGENTS 规则 5、README、01 / 02 / 03、research/03、ROUNDS、审查任务书 |
| 4 | 分支形态 | **独立 worktree + `round-00` 分支**（owner-rulings § 4：活动期间不在共享工作副本开分支） | 共享副本 `git switch -c` | 按既有规则执行 |
| 6 | 采集目标与切流（E2） | **默认采集物理屏，虚拟屏只用于会掉 HPD 的显示器；切到 Mac 时结束 moonlight** | 保持常驻虚拟屏；切到 Mac 时不管串流 | 已裁定（2026-12-01，按推荐）；另裁定 Mac DDC 由 `ws-daemon` 自实现 IOAVService、跳过没有 IORegistry 路径的显示器 |
| 7 | Sunshine 媒体端口网卡限定（E15 ⑤） | 保留 pf / nftables 限定 | 删除 | 已裁定（2026-12-01）：**删除**（所有者原话「没必要做如此加固，只需要在 C/S 握手阶段做认证」）；已回改规则 7 |
| 8 | `ws-daemon` 只监听显式地址 | **保留**（规则 2 / 01 § 五） | 放开为 `0.0.0.0` | 已裁定（2026-12-01，按推荐） |
| 9 | 重启类场景（E1 ②、E8 登录窗口态）与 30 分钟压测（E3） | — | — | 已裁定（2026-12-01）：验证阶段不做，记入 BACKLOG |
| 10 | 旧版 IME（G1-UI） | — | — | 已裁定（2026-12-01）：不测（所有者原话「我常用的输入法能输入就行」） |

## 工具安装清单（所有者执行；版本为 2026-12-01 各上游最新稳定版）

| 机器 | 工具 | 版本 / 来源 | 用于 |
|---|---|---|---|
| ROG | Odin | `dev-2026-11a`（`odin-windows-amd64-dev-2026-11a.zip`，sha256 `259effed…c31fd`），解压后加入 PATH | E11、G1-UI |
| ROG | premake | `v5.0.0`（premake-core release，Windows zip），加入 PATH | E11 |
| ROG | WinDbg / cdb | `winget install Microsoft.WinDbg`（Windows Kits 里当前**没有** `cdb.exe`） | E11 ③ 符号还原 |
| ROG | Graphics Tools（`dxcap`） | 管理员：`DISM /Online /Add-Capability /CapabilityName:Tools.Graphics.DirectX~~~~0.0.1.0`（可选；没有就用 Win+Ctrl+Shift+B） | E11 ④ |
| ROG | iperf3 | 3.x Windows 构建（如 `winget install ar51an.iPerf3`） | E1 |
| ROG | moonlight-qt | `v6.2.0`（`MoonlightSetup-6.2.0.exe` 或 `MoonlightPortable-x64-6.2.0.zip`） | E4、E5、E6、E15 |
| Mac | Sunshine | ~~`v2026.914.233613`~~ → **`v2026.1128.53041` 预发布版**（D2 改裁，2026-12-01 已装）；原稳定版：`v2026.914.233613`（`Sunshine-macOS-arm64.dmg`，上游仓库已迁到 `SunshineStream/Sunshine`）；装后 `spctl -a -vv /Applications/Sunshine.app` 核 Team ID `F8XQ7XCN2R`，**不重签** | E3、E2、E4、E5、E15 |
| Mac | iperf3 | `brew install iperf3` | E1 |
| Mac | rcodesign | `brew install rcodesign` 或 `cargo install apple-codesign` | E7、E8 |
| Arch | Sunshine | **`v2026.1128.53041` 预发布版**（D2 改裁，2026-12-01 已升级）；原：`v2026.914.233613`（`sunshine-2026.914.233613-1-x86_64.pkg.tar.zst`，`pacman -U`） | E9 |
| Arch | ddcutil、iperf3 | `pacman -S ddcutil iperf3`；`i2c-dev` 模块 | E13、E1 |

本机已有（2026-12-01 实测）：ROG — rustc / cargo 1.98.1（msvc）、VS 2022 Build Tools 17.14（含 VC x64 工具集）、Windows SDK 10.0.26100.0、Python 3.14、OpenSSH；Mac — cargo、Xcode（`swiftc`）、`m1ddc`、`dns-sd`、brew、Parsec.app；Arch — cargo。

## 交付物

- 本任务卡 + 15 份实验记录 `rounds/round-00/{E1,E2,E3,E4,E5,E6,E7,E8,E9,E11,E12,E13,E15,G1-UI,G1-SNS}-*.md`。
- spike：`rounds/round-00/spikes/<名称>/`（各自独立 Cargo / Odin 工程，不进 `crates/` / `client-odin/`，规则 11）。
- spike 新增的直接依赖（规则 1）：`quinn` / `rustls` / `tokio` / `windows` / `mdns-sd` 在已裁定清单内；测试证书用 `rcgen`（MIT OR Apache-2.0，仅 spike 生成自签证书，产品代码是否引入到 R1 再定）。
- 实验结论推翻架构结论时：先改 `docs/architecture/` / `docs/research/` 对应段（规则 11）。

## 验收

| # | 检查 | 命令 / 期望 | 平台 |
|---|---|---|---|
| 1 | 15 份记录都有结论 | 每份「结论」段为「通过」或「启用退路：<哪条>」，附命令与原始输出摘录 | 三端 |
| 2 | 回改文档 | 推翻的结论已改 `docs/`，记录里链接到改动 | — |
| 3 | spike 只在 R0 目录 | `git diff --stat main...HEAD` 只含 `rounds/`、`docs/`、`ROUNDS.md`、`docs/agent-notes/` | — |

## 现场批次（需所有者在场；攒批后一起做）

| 批次 | 前提 | 涉及 |
|---|---|---|
| A · ROG 在手即可 | 所有者操作 ROG（锁屏、合盖、拔插 USB、开关 Wi‑Fi、待机） | G1-SNS、E12 ②、G1-UI 的 IME 部分 |
| B · 桌面拓扑 | ROG 接雷电线 + XMI27A1（USB‑C） | E1 雷电档、E4、E6、E13、G1-UI 跨 DPI、E2 ②–④ |
| C · Mac 本机 | 所有者在 Mac 前：TCC 授权弹窗、登录窗口、重启 | E3、E7、E8、E1 ②（重启 Mac） |
| D · Arch 本机 | 所有者在 Arch 前：合盖冷启动、sudo 改内核参数 / GDM | E9 |

## 禁止

默认继承：不加画板没有的界面功能（规则 3）；不越过运行单元边界（规则 2）；不在上游源码里改代码（规则 5）；不在 Phase 0′ 结论前写产品代码（规则 11）。另：不改三台机器上的系统配置（防火墙、网络类别、内核参数、GDM、pf）——这类步骤列命令交所有者执行；不重启 / 不让任何机器睡眠，除非所有者当场确认。

## 验收结果（2026-12-01）

1. **15 份记录都有结论**：13 项「通过」，E9 为「启动链通过 + 启用退路」，E11 为「通过（④ 限注入）」。验证阶段不做的场景都已记入 [BACKLOG](../BACKLOG.md)，共 8 条。
2. **回改文档**：被推翻的结论都已回改，各记录的「结论」段里链接到改动处。改动包括：
   - E13 读回可靠性；
   - E1 码率档位；
   - D2 改为跟进预发布版；
   - E7、E12、G1-SNS 的结论；
   - D1 改为采集物理屏，Mac DDC 改为 IOAVService；
   - E5 改为按地址匹配；
   - 规则 7 删去 pf 网卡限定。
3. **spike 只在 R0 目录**：`git diff --name-only main...HEAD` 除 `rounds/`、`docs/`、`ROUNDS.md` 外，还有 `AGENTS.md`（规则 5、规则 7）、`README.md`（修订记录与决策摘要）、`.review/review-prompt.md`（Sunshine 通道）。三处都是所有者裁定后回改的规则与决策文档，不含 spike 代码；`crates/`、`client-odin/` 没有改动。

## 代码审查

- 审查器与模型：免审（所有者指定 2026-12-01）
- 结论：未审查（所有者指定）

## 失败处理

同一验收项针对性整改后连续 2 次验证仍不过 → 写 `rounds/round-00/BLOCKED.md`，停下呼人。禁止放宽验收标准自我通过。

## 本轮实测

### 2026-12-01 · 起点快照（ROG）

- ROG **未接桌面拓扑**：无 USB4 / 雷电网卡；显示器只有内屏 `ATNA40CU05-0`（XMI27A1 未接）。
- 网络：`WLAN` `10.10.10.202/21`（DHCP，`NetworkCategory = Public`）、`Tailscale`（Private）、TAP / 蓝牙均断开；到 `192.168.100.169` 与 `10.0.0.2` / `10.0.0.3` 都经 `10.10.10.1` 路由可达，`192.168.100.169` RTT ≈ 5 ms（2 跳）。
- 待机：`powercfg /a` → 「待机 (S0 低电量待机) 网络已断开连接」；「连接的网络」形态不支持。

### 2026-12-01 · 接上雷电后（ROG）

```text
PS> Get-NetAdapter        → 以太网 4  USB4(TM) P2P Network Adapter  Up  20 Gbps；另多出 vEthernet (FSE HostVnic) Hyper-V Up 10 Gbps
PS> Get-NetIPAddress      → 以太网 4  10.0.0.1/24  Manual
PS> Get-NetConnectionProfile → 以太网 4 "网络 2" = Public（审计 C6 预言的「未识别网络 → 公用」成立）
PS> Find-NetRoute         → 10.0.0.2 / 10.0.0.3 走 以太网 4 on-link（10.0.0.0/24）；192.168.100.169 走 以太网 4 的 /32 主机路由 via 10.0.0.2
PS> WmiMonitorID          → ATNA40CU05-0（内屏）、Mi Monitor（XMI27A1）
sudo：Mac、Arch 均可免密 `sudo -n`；ROG 当前会话非管理员
```

- `192.168.100.169/32 via 10.0.0.2` 这条主机路由不是 DHCP / 手动配置得来的，应是旧的 `Workstation-USB4-RouteWatch` 计划任务加的（规则 7 不允许新组件这样做）。E1 测「Win↔Mac LAN」档时要先确认它把流量拐到了雷电上，否则 LAN 档测到的其实是雷电。

## 进度

| 项 | 记录 | 机器 | 状态 | 结论 |
|---|---|---|---|---|
| E11 | [E11-build-diagnostics](E11-build-diagnostics.md) | ROG | 已完成 | **通过（④ 限注入）**：`/MT` 构建、管道快照 / 增量 / resync、托盘唤醒约 0.1 ms、panic / 访问违例 + 归档 PDB 还原；Win+Ctrl+Shift+B 不触发设备丢失、dxcap 装不上，真实 TDR 记为残余风险；imgui 库需 `/Z7` |
| G1-UI | [G1-UI-cjk-dpi](G1-UI-cjk-dpi.md) | ROG | 已完成（旧版 IME 按所有者裁定不测） | **通过**：新版微软拼音在 175% / 150% 下清晰、候选窗贴近；内存分阶梯后平稳（私有约 133–141 MB） |
| G1-SNS | [G1-SNS-sensing](G1-SNS-sensing.md) | ROG | 已完成（修复 spike 的挂起回调注册后） | **通过**；已回改 research/04 |
| E1 | [E1-throughput](E1-throughput.md) | 三端 | 已完成（② 移入 BACKLOG） | **通过**：三条路径吞吐 / RTT 已测，码率档位已回改 research/03；② 重启 Mac 与 `via_host` 降档移入 BACKLOG |
| E12 | [E12-firewall-standby](E12-firewall-standby.md) | ROG | 已完成 | **通过**：无需管理员步骤（mDNS 用 legacy 单播查询）；待机恢复约 8 s 重连；已回改 research/04、04 |
| E3 | [E3-sunshine-stable](E3-sunshine-stable.md) | Mac | 已完成 | **通过**（D2 改裁，预发布版）；压测 / 复确认弹窗移入 BACKLOG，虚拟屏采集随 D1 改裁取消，`libvirtualhid` 不涉及规则 1；已回改规则 5 等 |
| E2 | [E2-virtual-display](E2-virtual-display.md) | Mac | 已完成 | **通过（D1 改裁）**：`CGVirtualDisplay` 可用；XMI27A1 切输入 HPD 不掉、串流不断、窗口不重排；有虚拟屏时 `m1ddc` 崩溃。所有者裁定：切到 Mac 不维持串流、默认采集物理屏、Mac DDC 自实现 IOAVService；已回改 README / 01 / 02 / 03 / research/03 / research/04 / ROUNDS / 审计记录 |
| E4 | [E4-stream-failover](E4-stream-failover.md) | ROG + Mac | 已完成 | **通过**：拔雷电后约 2.6 s 恢复（带 `--absolute-mouse` 约 6 s），无 503、无 `undo`；待解决：moonlight 会改用 mDNS 地址，雷电路径靠旧仓库 `/32` 路由；已回改 01 |
| E5 | [E5-auto-pairing](E5-auto-pairing.md) | ROG + Mac | 已完成 | **通过**：一次成功；PIN 错 / 并发 / 过期可识别；moonlight 固定上报 `roth`，改为按地址匹配唯一会话；已回改 02 / research/03 |
| E7 | [E7-clipboard-privacy](E7-clipboard-privacy.md) | Mac | 已完成 | **通过**：不弹窗，`accessBehavior = alwaysAllow`；已回改 research/04、04 清单 |
| E8 | [E8-remote-bootstrap](E8-remote-bootstrap.md) | ROG + Mac | 已完成（登录窗口态移入 BACKLOG） | **通过**：已登录态全流程可行，macOS 现场清单已定稿 |
| E9 | [E9-headless-coldboot](E9-headless-coldboot.md) | Arch | 已完成 | **启动链通过；启用退路**：HDMI 4K 假负载（待采购，到货补测记入 BACKLOG） |
| E6 | [E6-sidecar-window](E6-sidecar-window.md) | ROG + Mac | 已完成 | **通过**：windowed / borderless 跨 DPI 挪屏、Win 键、最小化还原正常；Alt‑Tab 需先 `Ctrl+Alt+Shift+Z`；V1 内嵌降为可选 |
| E13 | [E13-ddc](E13-ddc.md) | ROG + Mac（Arch 未接显示器） | 已完成 | **通过**；读回按输入标注，已回改 02 / research/04 |
| E15 | [E15-security-smoke](E15-security-smoke.md) | 三端 | 已完成 | **通过**：①②③④ 通过；⑤ pf 网卡限定由所有者裁定删除，已回改 AGENTS 规则 7 / 01 / 02 / 03 / 04 / research/03 / ROUNDS |
