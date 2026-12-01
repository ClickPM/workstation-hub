# G1-SNS — 感知

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：未开始　任务卡：[round-00](round-00.md)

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

### 待做（现场批次 A：所有者操作 ROG）

按顺序各做一次并记录对应事件：Win+L 锁屏 → 解锁；等显示器自动熄屏（或 `powercfg` 设 1 分钟）→ 唤醒；合盖 → 开盖；进入现代待机 → 唤醒；插拔一个 USB 设备 / Hub；关开 Wi‑Fi。命令：`D:\target\release\g1-sns.exe --secs 0`（Ctrl+C 结束，日志在 `spikes/g1-sns/out/`）。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
