# G1-SNS — 感知

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

agent 隐藏顶层窗口捕获 `WM_WTSSESSION_CHANGE`、`GUID_CONSOLE_DISPLAY_STATE`（验证注册时的首次回调被忽略）、合盖、`CM_Register_Notification`、`NotifyIpInterfaceChange`

## 通过标准

事件齐全，无启动误触发

## 退路

—

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300；rustc 1.98.1；`windows` crate `=0.62.2`（0.101.0 发布于 2026-11-30，不足 7 天，未用）。

## 实测

### 2026-12-01 · 启动冒烟（无人操作 15 s）

spike [`spikes/g1-sns`](spikes/g1-sns/)：普通顶层窗口（`WS_OVERLAPPEDWINDOW`，从不显示，**非** `HWND_MESSAGE`），注册 WTS 会话、`GUID_CONSOLE_DISPLAY_STATE` / `GUID_LIDSWITCH_STATE_CHANGE`、`RegisterSuspendResumeNotification`（窗口）+ `PowerRegisterSuspendResumeNotification`（回调）、`CM_Register_Notification`（MONITOR / USB_HUB / USB_DEVICE 三个接口类）、`NotifyIpInterfaceChange` + `NotifyUnicastIpAddressChange`（`InitialNotification=TRUE`）。原始输出 [`data/g1-sns-smoke-2026-12-01.jsonl`](data/g1-sns-smoke-2026-12-01.jsonl)。

```text
window-created  visible=false overlapped=true message-only=false
…全部注册 rc=0…
ipinterface  MibInitialNotification row=null  initial=true   (×2)
unicastaddr  MibInitialNotification row=null  initial=true   (×2)
powerbroadcast PBT_POWERSETTINGCHANGE display-on value=1  initial=true
powerbroadcast PBT_POWERSETTINGCHANGE lid-open   value=1  initial=true
memory at-start workingset=7.6 MiB private=1.3 MiB；at-exit workingset=10.1 MiB private=1.7 MiB
```

观察：
- **注册即回调已复现**（审计 C7）：两个 power setting 注册后各立刻回调一次当前值；spike 把每个 GUID 的首个回调标 `initial=true`，15 s 内**没有其他事件**——无启动误触发。
- `NotifyIpInterfaceChange` / `NotifyUnicastIpAddressChange` 的初始回调 `Row` 为 NULL（文档里的「枚举提示」语义），各来两次（`AF_UNSPEC` 下 v4 / v6 各一次）；产品代码要把它当「去全量枚举一次」的信号，不能解引用 Row。
- 注销：`WTSUnRegisterSessionNotification`（注意大写 R）、`UnregisterSuspendResumeNotification`、`PowerUnregisterSuspendResumeNotification`、`UnregisterPowerSettingNotification`、`CM_Unregister_Notification`、`CancelMibChangeNotify2` 逐一调用。

### 2026-12-01 · 现场批次 A（所有者操作 ROG；ROG 接雷电 + XMI27A1，交流供电）

**第 1 轮**（[`data/g1-sns-batchA-run1-2026-12-01.jsonl`](data/g1-sns-batchA-run1-2026-12-01.jsonl)）：`WTS_SESSION_LOCK` 14:16:05.884 / `WTS_SESSION_UNLOCK` 14:16:22.522 正常；合盖 14:16:45.634 `lid-closed` → 14:16:45.671 `display-off` 之后**进程消失**：没有 `shutdown` / `at-exit` 日志，stderr 为空，Application 日志也没有崩溃事件；同时运行的 qclient 没受影响。

- **根因（spike 缺陷，已修）**：`PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, Recipient, …)` 的 `Recipient` 必须是指向 `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback, Context }` 的指针，spike 直接传了回调函数地址；系统在第一次真实挂起时把函数开头的机器码当结构体读、跳到垃圾地址，进程被终止。改为 `Box::leak` 一个 `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS`（生存期覆盖整个注册期），clippy 干净。**产品代码同一处必须照此写**。
- 第 1 轮的 U 盘插拔、关开 Wi‑Fi 因进程已退出而没采到；第 3 步「开始 → 睡眠」只睡了 3.8 s 就被 Windows Hello 人脸检测唤醒（Kernel-Power 507 `Reason=32`），所有者说明「没过多久就自动回到锁屏，Hello 认出人脸就解锁了」。

**第 2 轮**（修复后；[`data/g1-sns-batchA-run2-2026-12-01.jsonl`](data/g1-sns-batchA-run2-2026-12-01.jsonl)；所有者：合盖 ≥ 60 s → 开盖解锁 → 插拔 Ventoy U 盘 → 关开 Wi‑Fi）：

```text
14:21:39.534 display-on / lid-open（initial=true，注册即回调，已忽略）；ipinterface / unicastaddr MibInitialNotification ×2（initial）
14:23:57.144 PBT_POWERSETTINGCHANGE lid-closed value=0
14:23:57.178 PBT_POWERSETTINGCHANGE display-off value=0
14:23:57.256 power-callback PBT_APMSUSPEND           ← 回调路径（修复后）
14:23:57.307 powerbroadcast PBT_APMSUSPEND           ← 窗口路径
14:23:57.364 wts WTS_SESSION_LOCK
             （Kernel-Power 506 14:23:56.974 Reason=15 进入现代待机；507 14:26:10.614 退出，SleepDuration 132.7 s，DisconnectedStandby=true）
14:26:11.340 power-callback PBT_APMRESUMEAUTOMATIC / PBT_APMRESUMESUSPEND
14:26:11.351 powerbroadcast PBT_APMRESUMEAUTOMATIC
14:26:11.383–.711 unicastaddr / ipinterface MibDeleteInstance：以太网 4（USB4 P2P）的 fe80:: 与 10.0.0.1 被删
14:26:11.711 lid-open value=1；14:26:11.743 display-on value=1；14:26:11.802 powerbroadcast PBT_APMRESUMESUSPEND
14:26:11.949 wts WTS_SESSION_UNLOCK（Hello 人脸）
14:26:14.557–14:26:18.081 以太网 4 MibAddInstance → 10.0.0.1 回来 → operstatus=1 → 10.0.0.1 MibParameterNotification（DAD 完成）
14:26:18.234 cm deviceinterface-arrival  USB#VID_0951&PID_1666（Kingston U 盘，GUID_DEVINTERFACE_USB_DEVICE）
14:26:33.470 cm deviceinterface-removal  同上
14:26:39.558 起 WLAN：10.10.10.202 删除 → 14:26:46.575 拿到 169.254.34.101（APIPA）→ 14:27:03 删除 → 14:27:05.489 10.10.10.202 回来 → 14:27:08.611 可用
14:27:40.191 shutdown（taskkill 发 WM_CLOSE，正常注销）；at-exit workingset 10.3 MiB / private 2.0 MiB
```

观察：
- 本机**会发** `PBT_APMSUSPEND` / `PBT_APMRESUMEAUTOMATIC` / `PBT_APMRESUMESUSPEND`，窗口与回调两路都到，回调路径早约 50 ms；推翻 research/04「这类机器往往不发 `PBT_APMSUSPEND`」（已回改）。
- 合盖即使外接 XMI27A1（`ExternalMonitorConnectedState=true`）也进入现代待机：「合盖 = 主控离开」在本机成立。锁屏事件在挂起通知之后约 0.1 s。
- 恢复时雷电网卡先被删除再重建，约 6.7 s 后地址才可用（见 E12）；同时蓝牙 PAN / TAP / Tailscale / WLAN 都会刷出大量 `MibParameterNotification`——产品要按 LUID 过滤到关心的出口网卡，不能「有通知就重探测全部」。
- U 盘只触发 `USB_DEVICE` 接口类，不触发 `USB_HUB` / `MONITOR`（符合预期）；Hub / 显示器类到达在 E13 里也没出现，需在真实插拔扩展坞时再看（不影响本项结论）。
- 熄屏只经合盖路径验证（`display-off` / `display-on` 均到）；空闲超时熄屏走同一个 `GUID_CONSOLE_DISPLAY_STATE`，未单独测。

## 结论

**通过**（spike 修复挂起回调的注册方式后）：会话锁定 / 解锁、合盖 / 开盖、熄屏 / 亮屏、现代待机挂起 / 恢复（窗口 + 回调两路）、USB 设备到达 / 移除、网卡与地址变化全部捕获；注册即回调被正确标为 `initial`，无启动误触发。已回改 [research/04 § 3.2](../../docs/research/04-core-subsystems-research.md)（ROG 会发 `PBT_APMSUSPEND`；`DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS` 的正确用法）。
