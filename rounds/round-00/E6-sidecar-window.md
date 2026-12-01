# E6 — 侧车窗口

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G5　机器：ROG + Mac　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

moonlight-qt 分别以 `windowed` 和 `borderless`（无边框全屏）运行；外部用 `SetWindowPos` 一次性移动到目标屏；跨 DPI；Alt‑Tab；键鼠捕获与 Win 键；最小化与恢复

## 通过标准

体验可接受 → V1 内嵌降为可选

## 退路

—

## 环境与版本

- ROG：Windows 11 26300，moonlight-qt 6.2.0 便携版。启动命令：`stream 10.0.0.2 Desktop --resolution 3840x2160 --fps 60 --capture-system-keys always --display-mode windowed|borderless`。
- 两块屏：
  - ROG 自带屏 2880×1800，DPI 168（175%）；
  - XMI27A1 3840×2160，DPI 144（150%），排在自带屏左侧。
- Mac：Sunshine 官方预发布版 v2026.1128.53041。
- 辅助脚本：[`spikes/e6-window/e6-win.ps1`](spikes/e6-window/e6-win.ps1)。以 Per-Monitor V2 身份运行，列出显示器和 moonlight 的 `SDL_app` 窗口；`move` 用 `SetWindowPos(NOSIZE | NOZORDER | NOACTIVATE)` 挪窗口。
- 原始数据：[`data/e6-window-2026-12-01.txt`](data/e6-window-2026-12-01.txt)。

## 实测

### 2026-12-01 · windowed（所有者在场）

```text
启动：hwnd=0x60F1A class=SDL_app rect=(276,158)-(2604,1518) size=2328x1360 dpi=168（自带屏）style=0x16CF0000
SetWindowPos(-3500,100) → True
之后：rect=(-3500,100)-(-1174,1452) size=2326x1352 dpi=144（外接屏）
```

- 挪屏后，窗口的物理像素尺寸基本不变（逻辑尺寸随 DPI 变大），串流照常继续。
- 所有者逐项确认：
  - 画面清晰；
  - 点进窗口后 Win 键传到 Mac，没有弹出 Windows 开始菜单；
  - 最小化后从任务栏还原正常；
  - 用鼠标拖回自带屏正常。
- **Alt‑Tab**：键鼠被 moonlight 捕获时，Alt‑Tab 也会传给 Mac。要先按 `Ctrl+Alt+Shift+Z` 释放键鼠，才能切到 Windows 的其他窗口。这是 `--capture-system-keys always` 的预期行为。
- 这次会话的统计：29.0 FPS（画面基本静止）、主机处理延迟 23 ms。网络延迟 18 ms、网络丢帧 5.77%，像是 Wi‑Fi 的数字，但这次没记录 UDP 本端地址，路径无法确认，不作为雷电数据使用。

### 2026-12-01 · borderless（所有者在场）

```text
启动：rect=(0,0)-(2880,1800) size=2880x1800 dpi=168 style=0x96020000（铺满自带屏），UDP 本端 10.0.0.1（雷电）
SetWindowPos(-3840,-169) → True
之后：rect=(-3840,-169)-(0,1991) size=3840x2160 dpi=144（自动铺满外接屏）
```

- 用 `SetWindowPos` 挪到另一块屏后，无边框全屏会按目标屏重新铺满。
- 所有者确认：
  - 外接屏上画面清晰、没有黑边；
  - Win 键传到 Mac；
  - 释放键鼠后 Alt‑Tab 能切走再切回；
  - 用任务栏或 Win+D 最小化后还原正常。
- 测试结束时，窗口已是窗口模式、回到了自带屏（style `0x16CF0000`）。可能是测试过程中切换过全屏，所有者没报告异常。
- 这次会话走雷电：40.7 FPS、网络延迟 1 ms、网络丢帧 0%、抖动丢帧 1.22%、主机处理延迟 28.6 ms。

## 结论

**通过：体验可接受，V1 内嵌降为可选。**

- 独立顶层窗口的 moonlight-qt 加上外部一次性 `SetWindowPos`，可以满足 MVP。
- 对 ws-agent / ws-ui 的启示：
  1. 用 `--capture-system-keys always` 时，UI 要提示释放热键 `Ctrl+Alt+Shift+Z`；
  2. 无边框模式要在启动后把窗口挪到目标屏，它会自己铺满目标屏，不需要再设尺寸；
  3. 和 E4 一样，`--absolute-mouse` 的取舍留到 R3。
