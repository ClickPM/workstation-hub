# E9 — 无头冷启动链

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G4　机器：Arch　状态：未开始　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

合盖冷启动：logind 的 `HandleLidSwitch*=ignore` → 内核参数 `video=<CONN>:e drm.edid_firmware=…` → GDM `AutomaticLogin` → GNOME 会话 → Sunshine（KMS + VAAPI）→ ws-daemon（会话相关子系统懒启动）。之后空闲 60 分钟（已关闭 gsd 与 GDM 登录界面的自动挂起）；执行 `pacman -Syu` 重装 Sunshine，看 `setcap` 是否保留；`:3389` RDP 是否共存；`uinput` 输入是否正常；确认 GPU 厂商（NVIDIA 专有驱动不支持 `edid_firmware`）

## 通过标准

全程无人值守可用，不睡眠

## 退路

关闭合盖无头，改为外接 HDMI 假负载

## 环境与版本

<!-- 机器、系统版本、上游版本、spike 路径与提交 -->

## 实测

### 2026-12-01 · 现状快照（只读，SSH `130`）

```text
$ uname -a        → Linux archlinux 7.3.6-arch1-2 x86_64
$ cat /proc/cmdline
BOOT_IMAGE=/vmlinuz-linux root=UUID=… rw rootflags=subvol=@ zswap.enabled=0 rootfstype=btrfs loglevel=5 resume=UUID=…
$ lspci -k | grep -A3 VGA → Intel Raptor Lake-P [UHD Graphics]，Subsystem Lenovo 3c44，driver i915（modules i915, xe）
$ /sys/class/drm/card1-*  → eDP-1 connected/enabled；DP-1、DP-2、HDMI-A-1 disconnected
$ cat /proc/acpi/button/lid/*/state → closed
$ logind.conf(.d)  → HandleLidSwitch=ignore, HandleLidSwitchExternalPower=ignore, HandleLidSwitchDocked=ignore
$ /etc/gdm/custom.conf → AutomaticLoginEnable=True, AutomaticLogin=chenkun
$ loginctl list-sessions → chenkun seat0 tty2（GDM 自动登录会话在）+ 若干非 seat 会话
$ systemctl is-enabled sleep.target suspend.target → masked / masked
$ gsettings get …power sleep-inactive-ac-type（用户） → 'nothing'
$ ss -ltnp → *:3389 gnome-remote-desktop 在监听；47989/47990 无（Sunshine 未装）
$ ls -l /dev/uinput → crw------- root root（普通用户无权写）
$ ls /dev/i2c-* ; lsmod | grep i2c_dev → 都没有；用户组 chenkun, docker, wheel（无 i2c）
```

观察：
- GPU 是 Intel（i915），**不是 NVIDIA**，`drm.edid_firmware` 可用。
- 合盖状态下 `eDP-1` 仍为 connected / enabled，内核参数里**还没有** `video=<CONN>:e drm.edid_firmware=…`。需要实测：合盖冷启动时 GNOME 是否仍把 eDP 当活动输出（若是，强制 EDID 可能不必要；若否，再加内核参数）。
- logind 合盖 ignore、GDM 自动登录、sleep/suspend target masked、用户侧 gsd 不挂起——链路的前三环已就位；**GDM 用户（`gdm`）侧的 `sleep-inactive-ac-type` 未核**（需要 sudo：`sudo -u gdm dbus-run-session gsettings get …`）。
- `/dev/uinput` 仅 root 可写、无 `i2c-dev`：Sunshine 的输入注入与 E13 的 DDC 都需要所有者补 udev 规则 / 加组 / 加载模块。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
