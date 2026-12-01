# E2 — 常驻虚拟屏验证（D1）

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：已完成（D1 改裁）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 用 `CGVirtualDisplay` 原型创建一块与主控屏同分辨率的虚拟屏，扩展排列、不设为主屏，作为 Sunshine 的 `output_name`。② 串流期间用 `m1ddc` 把显示器在 HDMI 与 USB‑C 之间来回切换，记录 `system_profiler SPDisplaysDataType`、窗口位置和 Sunshine 日志（是否出现 503 “Is a display connected”）。③ 记录 HDMI 的 HPD 是否随输入切换消失，以及窗口是否迁移到虚拟屏。④ Mac 熄屏后，显示器是否自动扫描并切到 Windows 输入

## 通过标准

DDC 来回切换中串流不断，物理屏上的窗口不被重排；回填 HPD 行为与窗口归属规则

## 退路

若 `CGVirtualDisplay` 在 27.2.1 上不可用，临时改用用户自装的 BetterDisplay 创建虚拟屏；若仍不行，串流期间禁止把显示器切离 Mac，并在 UI 中提示

## 环境与版本

- Mac mini M4，macOS 27.2.1（26B131）；XMI27A1：Mac 经 HDMI 2.1（`0x60 = 17`），ROG 经 USB‑C（`0x60 = 16`）。
- Sunshine 官方预发布版 v2026.1128.53041（ScreenCaptureKit 采集 + 原生 VideoToolbox 编码）；ROG moonlight-qt 6.2.0 便携版。链路是雷电 `10.0.0.1 → 10.0.0.2`：moonlight 经 mDNS 改用 `192.168.100.169`，这个地址由旧仓库加的 `/32` 主机路由送上雷电。
- spike：[`spikes/e2-vdisplay/`](spikes/e2-vdisplay/)。Swift + 私有 `CGVirtualDisplay` 头文件，`rcodesign` 用自签身份签名，以 LaunchAgent `dev.workstationhub.e2vdisplay` 运行。主模式 1920×1080 pt HiDPI @60（3840×2160 像素），备选模式 1440×900 pt。第二版改用 AppKit `NSApplication` 运行循环。
- 原始数据：
  - [`data/e2-phase1-2026-12-01.txt`](data/e2-phase1-2026-12-01.txt)：虚拟屏生命周期、编号、模式；
  - [`data/e2-vdisplay-2026-12-01.jsonl`](data/e2-vdisplay-2026-12-01.jsonl)：spike 事件全量，窗口只记 owner 和 bounds，不记标题；
  - [`data/e2-stream-2026-12-01.txt`](data/e2-stream-2026-12-01.txt)：串流、DDC、熄屏、陈旧 `output_name`。

## 实测

### 2026-12-01 · 现状快照（只读，SSH `mac`）

```text
$ sw_vers → macOS 27.2.1 (26B131)
$ system_profiler SPDisplaysDataType
  Apple M4 · Displays: Mi Monitor  3840 x 2160, UI Looks like 1920 x 1080 @ 60.00Hz, Main Display: Yes, Online: Yes
$ m1ddc display list → [1] Mi Monitor (C3744EFA-E4AB-4CEA-A860-2B75E3B13CC1)
$ pmset -g → SleepDisabled 1；sleep 0（被 coreaudiod / caffeinate / powerd 阻止）；displaysleep 5（被 parsecd 阻止）
$ pmset -g assertions → parsecd 持有 PreventUserIdleDisplaySleep "Parsec Hosting"（306 h）
```

- 当前只有一块物理屏（Mi Monitor = XMI27A1，HDMI 2.1），没有虚拟屏；`swiftc` / Xcode 可用，可写 `CGVirtualDisplay` 原型。
- Parsec 仍在托管并阻止熄屏——④（Mac 熄屏后显示器是否自动扫描到 Windows 输入）要先停掉 Parsec 才能测，否则显示器永远不熄。（实测改用 `pmset displaysleepnow`，不受 Parsec 的空闲断言影响。）

### 2026-12-01 · ① 虚拟屏原型（所有者离场期间，SSH）

```text
system_profiler：Workstation Hub Virtual  3840 x 2160, UI Looks like 1920 x 1080 @ 60.00Hz, Online: Yes（非 Main Display）
defaults read com.apple.spaces spans-displays → 不存在（各显示器独立空间，默认值）
```

- 创建可行：`3840×2160 @ 60, hiDPI = 1` 的显示效果与物理 Mi Monitor 一致；排在物理屏右侧 x = 1920，不是主屏。
- 生命周期跟随进程：SIGKILL / bootout 后第一次轮询（< 240 ms）虚拟屏就消失了。
- 创建、删除、切模式时，物理屏上已有窗口的 bounds 都没变。
- **显示器编号不稳定**：
  - 虚拟屏先后拿到 4、6、7、8、9、10、11、12；
  - 物理屏在第一次拆除虚拟屏后从 2 变成 3，之后一直是 3。
  - `CGDisplayCreateUUIDFromDisplayID` 的 UUID 是稳定的：虚拟屏 `7BCB7FCC-…` 跨重建不变，物理屏是 `C3744EFA-…`。
  - Sunshine 的 `device_id`（`macos-cg-<hash>`）跟着编号变（虚拟屏编号 10 → `…b1b56b4218d8babc`，11 → `…b1b56c4218d8bc6f`），不能当稳定键。
- **运行中切模式会丢 HiDPI**：
  - 用 `applySettings` 切到 1440×900 pt 后，system_profiler 显示「2880 x 1800, UI Looks like 2880 x 1800」；
  - 再切回主模式，变成「3840 x 2160, UI Looks like 3840 x 2160」；
  - 只有新建时给定的模式才是 HiDPI。
- **重配置回调**：只有 CFRunLoop 时一次都收不到；改用 AppKit `NSApplication` 运行循环后能收到（`begin` / `add` / `setMode` / `moved` / `desktopShape`）。
- spike 空闲 RSS 13 MB。

### 2026-12-01 · ② ③ 串流中切换输入（所有者在场）

```text
sunshine.conf：output_name = 11（当时的虚拟屏编号）
Sunshine：Configuring selected display (11) to stream · SCCapture stream configured: 3840x2160 @ 60 fps · CLIENT CONNECTED
m1ddc display list（有虚拟屏）→ rc=139（SIGSEGV）
崩溃报告：m1ddc getOnlineDisplayInfos → IOKit IORegistryEntryCopyFromPath → CFStringGetLength（KERN_INVALID_ADDRESS at 0x0）
bootout 虚拟屏 → m1ddc display list 正常（rc=0）；重新 bootstrap（编号 12）→ 又是 rc=139
```

- 开测前：16:31 ROG 读回还是 16；约 16:32 显示器被旧仓库的 `workstation-dashboard.exe` 切到了 Mac（该进程 16:32:01 启动）。所有者关掉 dashboard 后才开始测。
- **只要虚拟屏存在，`m1ddc` 就必然崩溃**：脚本跑了 3 轮「Mac → ROG」一次都没切成。崩溃发生在枚举阶段：`m1ddc` 枚举到虚拟屏时拿到空的 IORegistry 路径。因果已核对：拆掉虚拟屏后恢复正常，重建后再次崩溃。
- 改由所有者按显示器 OSD 切到 USB‑C（ROG 读回 16），再由 ROG `SetVCPFeature(0x60, 17)` 切回 Mac（ROG 读回失败，即 Mac 为当前源），共 2 轮。第 2 轮 OSD 切换之后 ROG 读回仍然失败，这一次没能用读回确认。
  - 所有者确认 moonlight 画面始终没断；
  - Mac 物理屏（编号 3）全程 `Online`、未睡眠，**HDMI 的 HPD 不随输入切换消失**（与 E13 一致）；
  - 物理屏上窗口的 bounds 每次都不变，没有迁到虚拟屏；
  - Sunshine 无错误，没有 503。
- 这次串流 12 分钟，虚拟屏画面基本静止：
  - 平均 29.6 FPS（画面静止时 Sunshine 的最低帧率目标约 30）；
  - 主机处理延迟平均 23 ms；
  - 网络延迟 1 ms，丢帧 0%。
- 串虚拟屏时，moonlight 里只有一块空桌面，Mac 的应用窗口都留在物理屏上。显示器切到 ROG 时，用户在串流里看不到这些窗口。

### 2026-12-01 · ④ Mac 熄屏（所有者在场）

```text
串流中（显示器在 HDMI）：00:43:31 pmset displaysleepnow
  Sunshine：Error: SCCapture stream stopped: 找不到任何要捕捉的显示器或窗口 → 0.25 s 后 SCCapture stream configured
  pmset：Display is turned off → Sunshine Created UserIsActive "libdisplaydevice display detection" → Display is turned on（同一秒）
不串流：00:45:35 pmset displaysleepnow → Display is turned off
  ROG 0x60 读回：16:45:37 失败 → 16:45:40 起 current=16
```

- 串流中：采集一中断，Sunshine 重新探测显示器时就把屏幕点亮了。所有者确认 Mac 没熄屏；35 s 内显示器一直停在 HDMI。
- 不串流时：显示器在 **2–5 s 内自动扫描到 USB‑C**。`auto_input_scan = true` 得到直接确认。

### 2026-12-01 · 陈旧 `output_name`（所有者在场）

```text
虚拟屏重建为编号 12，output_name 仍为 11，开串流：
00:47:16–00:47:23  Configuring selected display (11) to stream（约每秒一次）
00:47:23.753       Configuring selected display (3) to stream → SCCapture stream configured: 3840x2160 @ 60 fps
moonlight：/resume 请求 00:00:05 发出，00:00:14 才收到 Launch response
```

- Sunshine 不报错，约 7 s 后静默改采物理屏；moonlight 的 `/resume` 因此多等了约 9 s。
- 所有者确认画面是 Mac 物理屏：先看到的是锁屏界面（④ 熄屏触发的锁屏），在串流里输入密码就解锁了。

### 2026-12-01 · 收尾

- `launchctl bootout` 了 `dev.workstationhub.e2vdisplay`，并删掉它的 plist；App 留在 `~/Applications/WorkStationHub/`，可以复测。
- 拆掉后 `m1ddc display list` 恢复正常。
- `sunshine.conf` 从 `sunshine.conf.bak-e2` 恢复，只剩 4 项强制配置加 `sunshine_name`。

## 结论

**通过（D1 改裁后），不需要退路。**

- `CGVirtualDisplay` 在 27.2.1 上可用，不需要 BetterDisplay。
- XMI27A1 切输入时，Mac HDMI 的 HPD 不掉。串流中切换输入，串流不断、物理屏窗口不被重排、没有 503。不靠虚拟屏、直接采集物理屏也一样成立。
- **所有者裁定（2026-12-01）**：
  1. 显示器切到 Mac 时不需要维持串流：agent 结束本地 moonlight（不调用 `/api/apps/close`），切回主控端时再 `/resume`；
  2. D1 改为**默认采集物理屏**，串流里就是 Mac 的真实桌面和窗口；虚拟屏只用于切走输入会掉 HPD 的显示器（`displays.toml` 标注 `hpd_on_switch_away = "dropped"`）；
  3. Mac DDC 由 `ws-daemon` 进程内自实现 IOAVService，枚举时跳过没有 IORegistry 路径的显示器，**不再回退 `m1ddc`**。
- 启用虚拟屏时的约束（已写入 research/03 § 2.1）：
  - 编号每次重建都会变：每次创建后都要重写 `output_name`、重启 Sunshine，再从日志确认它选中的是哪块屏；
  - 只在创建时定模式，运行中不切模式；
  - 重配置回调要在 AppKit 运行循环里注册；
  - 跨重建要识别同一块虚拟屏，用 UUID。
- 回改：
  - [README](../../README.md) 修订记录；
  - [01 § 4.3](../../docs/architecture/01-system-architecture.md)；
  - [02](../../docs/architecture/02-protocol-and-ffi-spec.md)：`display.ensure_capture_target`、`hpd_on_switch_away`、`daemon.toml [display]`。**这是契约改动（规则 4）**；
  - [03](../../docs/architecture/03-phase0-validation-and-roadmap.md)；
  - [research/03 § 2.1](../../docs/research/03-streaming-sunshine-moonlight.md)；
  - [research/04 § 一](../../docs/research/04-core-subsystems-research.md)；
  - [ROUNDS](../../ROUNDS.md) R2；
  - [审计记录 D1 后续](../../docs/reviews/2026-11-30-red-team-audit.md)。
- E3 待测项里的「采集常驻虚拟屏」随 D1 改裁取消。
