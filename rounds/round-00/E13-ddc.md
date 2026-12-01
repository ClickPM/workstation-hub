# E13 — DDC 实测

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G5　机器：ROG + Mac + Arch　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

Windows 经 USB‑C 对 `XMI27A1` 调 `SetVCPFeature(0x60)`；在三端分别读回 `0x60`，看是否可靠；记录每个输入的 HPD 行为

## 通过标准

回填 `vcp_readback_reliable` 与 `auto_input_scan`

## 退路

读回不可靠时，owner 推导只靠 HPD 与 EDID

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300；XMI27A1 经 USB‑C 接入（Windows 设备名 `DISPLAY6`）；spike [`spikes/e13-ddc-win`](spikes/e13-ddc-win/)（dxva2，`windows =0.62.2`）。
- Mac：macOS 27.2.1，XMI27A1 经 HDMI 2.1；`/opt/homebrew/bin/m1ddc`。
- Arch：`ddcutil 3.0.2`，`modprobe i2c-dev`（仅运行时）后 `ddcutil detect` 只发现内屏 eDP-1（BOE，「laptop displays do not support DDC/CI」）——**Arch 没有接 XMI27A1**，Arch 侧读回不适用。

## 实测

### 2026-12-01 · 前置状态

- ROG：XMI27A1 **未接**（`WmiMonitorID` 只有内屏 `ATNA40CU05-0`）→ Windows 侧 `SetVCPFeature(0x60)` / 读回要等现场批次 B。
- Mac：`m1ddc display list` → `[1] Mi Monitor (C3744EFA-…)`，Mac 当前是 XMI27A1 的视频源之一（HDMI）。
- Arch：无 `/dev/i2c-*`、未加载 `i2c-dev`、用户不在 `i2c` 组；`ddcutil` 未装；且 Arch 的外接口（DP-1 / DP-2 / HDMI-A-1）均 disconnected——**Arch 是否接在 XMI27A1 上需所有者确认**，未接则 Arch 侧读回不适用。

### 2026-12-01 · 切输入实测（所有者在场并同意）

原始输出：[`data/e13-ddc-2026-12-01.txt`](data/e13-ddc-2026-12-01.txt)；切换期间 Windows 侧事件：[`data/e13-g1sns-during-switch-2026-12-01.jsonl`](data/e13-g1sns-during-switch-2026-12-01.jsonl)（g1-sns 120 s，监听 MONITOR / USB_HUB / USB_DEVICE 接口类）。输入取值：16 = USB‑C（ROG），17 = HDMI（Mac）。

| 步骤 | Windows `GetVCPFeatureAndVCPReply(0x60)` | Windows `SetVCPFeature` | Mac `m1ddc display 1 get input` | 两端显示器枚举 |
|---|---|---|---|---|
| 基线（输入 = 16） | 10/10 成功，`current=16 max=22`，55–65 ms | — | 105, −107, −125, 101, −26（噪声） | Win：Mi Monitor 在；Mac：Online Yes |
| `set 60 17`（Win → Mac） | — | `ok`，59 ms，**画面确实切到 Mac** | — | — |
| 切走后 3 s | **5/5 失败**，`0xC0262589` = `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND` | — | −48, −26, −128, 93, −71（噪声） | 两端均无变化 |
| `set 60 16`（Win 试图切回） | 仍 5/5 失败（同上错误） | **返回 `ok`，但画面没有切回** | — | 两端均无变化 |
| 兜底 `m1ddc display 1 set input 16`（Mac） | 5/5 成功，`current=16` | — | — | — |

- 能力串（`ddc caps`）里 `60` 的可选值为 `0F 10 11 12`（DP1? / USB‑C / HDMI1 / HDMI2），与旧仓库的 16 / 17 一致。
- **HPD / 枚举全程不变**：Windows 的 `WmiMonitorID` / `Get-PnpDevice -Class Monitor` 在切走、切回期间都没变；g1-sns 在 120 s 里**没有收到任何 CM 到达 / 移除事件**（显示器的 USB Hub 也没有重新枚举）；Mac 的 `system_profiler` 一直是 `Mi Monitor … Online: Yes, Main Display: Yes`。
- **事后漂移**（数据文件末尾补记）：约 20 分钟后无人操作 DDC，Windows 读回再次报同一错误（即输入已不是 16）；`m1ddc set input 16` 后恢复。→ **所有者说明（2026-12-01）：这是现有机制的预期影响**（不是显示器自发的自动扫描）。

### 结论推导

1. **只有当前视频源能切输入**（research/04 § 1.3 的前提成立）；而且非当前源的写入**返回成功但被显示器静默丢弃**——`SetVCPFeature` 的返回值不能当作切换成功的证据。
2. **Windows 读回是可靠的 owner 判据**：ROG 是当前源时读回稳定、正确；不是当前源时稳定地报 `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND`。在「只有 ROG 与 Mac 两路输入」的拓扑下，这一个探针就能判定 owner（读到 16 → ROG；报该错误 → 不是 ROG）。
3. **Mac 读回不可靠**：无论 Mac 是不是当前源，`m1ddc get input` 都返回随机值；Mac 侧只能写不能读。
4. **XMI27A1 的 HPD 不随输入切换变化**，USB‑C 与 HDMI 两路都一直在线，Windows 也收不到 Hub / 显示器事件——research/04 § 1.3「DisplayPort 还会拉低 HPD」「每次尝试后 3s 内用 HPD 或 USB Hub 事件确认结果」在这台显示器上**不成立**。确认切换结果只能靠 Windows 读回。
5. 这条对 E2 是好消息：切走输入时 Mac 不会丢显示器，窗口不会因此被重排（E2 ③ 仍要在串流时实测窗口归属）。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

**通过**（不启用退路；退路「owner 推导只靠 HPD 与 EDID」在这台显示器上本来也走不通，因为 HPD 不变）。回填：

- `vcp_readback_reliable` 不能是整台显示器一个布尔值，改为**按输入标注**：`master-windows`（USB‑C）= `active_only`（是当前源时可靠，读失败即「不是当前源」）；`mac-mini-m4`（HDMI）= `unreliable`。
- `auto_input_scan = true`（**待确认**：20 分钟后的漂移已由所有者说明为现有机制的预期影响，不能当显示器自发扫描的证据；E2 ④「Mac 熄屏后是否自动扫描到 Windows」时直接观测）。
- 切换后的确认手段：一律用 Windows 读回（≤ 3 s 内重试读 0x60），不用 HPD / Hub 事件；`SetVCPFeature` 返回成功不算确认。

已回改文档：`docs/architecture/02-protocol-and-ffi-spec.md` § 1.3（`display.read_vcp` / `display.set_vcp`）与 § 3.2（`displays.toml`）、`docs/research/04-core-subsystems-research.md` § 1.1 / § 1.3。
