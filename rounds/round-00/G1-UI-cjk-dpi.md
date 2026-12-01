# G1-UI — 中文与 DPI

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：已完成（旧版 IME 按所有者裁定不测）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

动态加载 `msyh.ttc`；在不同 DPI 的显示器之间拖动窗口；新版微软拼音（TSF）与旧版 IME 下，候选窗和预编辑窗的位置

## 通过标准

文字清晰；候选窗贴近输入框；内存不暴涨

## 退路

中文输入字段在编辑态临时改用原生 Win32 `EDIT` 子窗口

## 环境与版本

- ROG：Windows 11 26300。
  - 自带屏 2880×1800，DPI 168（175%），由 AMD Radeon 780M 驱动；
  - XMI27A1 3840×2160，DPI 144（150%），经 USB‑C 由 **NVIDIA RTX 4060 Laptop** 驱动（`EnumDisplayDevices`：`\\.\DISPLAY1 → AMD`，`\\.\DISPLAY23 → NVIDIA`）。
- 构建：Odin dev-2026-11a（`dev-2026-11-nightly:9a69916`）；`Capati/odin-imgui` `5402a80`（Dear ImGui 1.92.9b docking），MSVC 19.44 `/MT`（后改加 `/Z7`，见 E11）。
- spike：与 E11 共用 [`spikes/e11-ui/`](spikes/e11-ui/)。
  - 字体：Per-Monitor V2 感知，`msyh.ttc` 16 px，配合 1.92 的动态字形（`ConfigDpiScaleFonts`）；
  - DPI：收到 `WM_DPICHANGED` 时按比例 `Style_ScaleAllSizes` 并设置 `FontScaleDpi`；
  - 输入框：ImGui `InputText`，由 imgui win32 后端处理 IME。
- D3D11 设备建在默认适配器上，也就是 AMD 集显（崩溃转储里加载的是 `amdxx64`）。
- 原始数据：[`data/e11-ui-2026-12-01.txt`](data/e11-ui-2026-12-01.txt)，含所有者现场结果和 task 3 的内存序列。

## 实测

### 2026-12-01 · 新版微软拼音 + 跨 DPI（所有者在场）

```text
[font] msyh.ttc loaded with dynamic glyph lookup
[ime] input committed ×7
[dpi] dpi=144 scale=1.50   （拖到外接屏）
[dpi] dpi=168 scale=1.75   （拖回自带屏）
rss（工作集）：81.0 MB → 拖到外接屏后峰值 166.0 MB → 回到自带屏后 144.9 MB
```

- 所有者分别在自带屏、外接屏上用新版微软拼音打字并上屏，确认：
  - 中文清晰，没有方块或乱码；
  - 候选窗贴着输入框；
  - 跨屏后字号和控件尺寸正确。
- 旧版 IME 不测：所有者裁定「常用的输入法能输入就行」。

### 2026-12-01 · 内存是否持续增长（自动挪屏 20 次）

```text
priv（MB）：第 1 次 60（自带屏）→ 第 2 次 133.2（第一次到外接屏）→ 第 2–16 次 132.8–133.3 → 第 17–18 次 140.5–140.6 → 空闲 60 s 后 140.6
ws  （MB）：随所在屏交替，自带屏约 103–115，外接屏约 113–125
```

- **会稳定下来，没有随次数线性增长**：私有内存分阶梯上涨，每个台阶都是平的。
- 第一次挪到外接屏时私有内存多了约 73 MB。外接屏由 NVIDIA 驱动，而界面的设备在 AMD 上，所以这时开始走跨适配器呈现。这个解释还只是推测，没有拆分验证。
- 之后的小台阶符合「新缩放下按需生成字形」的预期。

## 结论

**通过**：文字清晰，候选窗贴近输入框，内存会稳定下来，不需要退路。旧版 IME 按所有者裁定不测。

- 给 `ws-ui` 的观察（R-UI 时再定，暂不改文档）：
  - 界面进程常驻约 130–140 MB 私有内存，明显高于 agent。01 § 4.4 没有给 `ws-ui` 定预算。
  - 在混合显卡机器上，窗口所在的屏可能由另一块 GPU 驱动。是否让 D3D11 设备跟随窗口所在屏的适配器（按 DXGI output 选择适配器，跨屏时重建设备），可以和 E11 的设备重建路径一起评估。
