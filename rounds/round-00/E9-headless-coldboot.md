# E9 — 无头冷启动链

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G4　机器：Arch　状态：启动链通过（内屏 1920×1200）；>1080p 启用退路（HDMI 假负载，待采购）；60 分钟空闲通过　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

合盖冷启动：logind 的 `HandleLidSwitch*=ignore` → 内核参数 `video=<CONN>:e drm.edid_firmware=…` → GDM `AutomaticLogin` → GNOME 会话 → Sunshine（KMS + VAAPI）→ ws-daemon（会话相关子系统懒启动）。之后空闲 60 分钟（已关闭 gsd 与 GDM 登录界面的自动挂起）；执行 `pacman -Syu` 重装 Sunshine，看 `setcap` 是否保留；`:3389` RDP 是否共存；`uinput` 输入是否正常；确认 GPU 厂商（NVIDIA 专有驱动不支持 `edid_firmware`）

## 通过标准

全程无人值守可用，不睡眠

## 退路

关闭合盖无头，改为外接 HDMI 假负载

## 环境与版本

- Arch 130：Lenovo（Subsystem 3c44），Intel Raptor Lake-P UHD（i915，iHD VA 驱动 26.3.5），内核 7.3.6-arch1-2，GNOME / mutter 51.1，gnome-control-center 51.2.1；常年合盖，所有者只经 RDP（gnome-remote-desktop 用户级，`screen-share-mode = 'extend'`）使用。
- Sunshine：`2026.914.233613-1` → **`2026.1128.53041-1` 预发布版**（D2 改裁；`sunshine-2026.1128.53041-1-x86_64.pkg.tar.zst` sha256 `dbe0617b…59880` 与 GitHub digest 一致，`pacman -U`）。
- Sunshine 配置 `~/.config/sunshine/sunshine.conf`（0600）：`capture = kms`、`encoder = vaapi`、`adapter_name = /dev/dri/renderD128`、`lan/wan_encryption_mode = 2`、`origin_web_ui_allowed = pc`；管理凭据 32 字节随机，只存 Arch `~/.config/sunshine/ws-admin.cred`（0600）。用户服务 `app-dev.lizardbyte.app.Sunshine.service` 已 `enable`（挂在 `graphical-session.target`）。
- 原始输出：[`data/e9-arch-2026-12-01.txt`](data/e9-arch-2026-12-01.txt)。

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

### 2026-12-01 · 现场批次 D（所有者在线，同意重启 3 次、改 GDM 挂起、只重装 Sunshine）

**setcap 保留**（以 `pacman -U` 稳定版 → 预发布版代替 `pacman -Syu`，所有者裁定）：

```text
before: sunshine 2026.914.233613-1 / /usr/bin/sunshine cap_sys_admin,cap_sys_nice=p
after:  sunshine 2026.1128.53041-1 / /usr/bin/sunshine cap_sys_admin,cap_sys_nice=p
```

包带安装脚本（`Install Script: Yes`），升级后能力位保留 → research/03 担心的「pacman 升级丢 setcap、需要 hook」**不需要**。

**uinput**：包自带 `/usr/lib/udev/rules.d/60-sunshine.rules`（`GROUP="input", MODE="0660", TAG+="uaccess"`），装包后 `/dev/uinput` 为 `crw-rw----+ root input` 且 ACL `user:chenkun:rw-`——上午快照里的「仅 root 可写」是装包前的状态，**不需要手工补 udev 规则**。所有者确认串流中键鼠生效。

**GDM 侧挂起**：改前 `gdm` 用户 `sleep-inactive-ac-type = 'suspend'`、`…-battery-type = 'suspend'`（只靠 `sleep/suspend/hibernate/hybrid-sleep.target` 均 masked 兜底）。所有者同意后：新建 `/etc/dconf/profile/gdm`（`user-db:user` / `system-db:gdm` / `file-db:/usr/share/gdm/greeter-dconf-defaults`，覆盖 `/usr/share/dconf/profile/gdm`）+ `/etc/dconf/db/gdm.d/90-ws-no-suspend`（两键 = `'nothing'`）+ `dconf update`；读回 `'nothing'` / `'nothing'`。

**冷启动链**（`sudo systemctl reboot`，合盖；代替按电源键）：

```text
Startup finished in 5.845s (firmware) + 6.188s (loader) + 2.373s (kernel) + 8.401s (userspace) = 22.809s
[ 4.78] gdm-autologin: session opened for user chenkun
[ 4.90] gkr-pam: couldn't unlock the login keyring.
[11.59] Started Self-hosted game stream host for Moonlight.
Sunshine: Monitor 0 is eDP-1: 内置显示器 / Screencasting with KMS / Found HEVC encoder: hevc_vaapi
lid: closed；eDP-1 connected enabled；/dev/uinput ACL user:chenkun:rw-
ss: *:3389 gnome-remote-desktop；0.0.0.0:47989/47990 sunshine
```

- 关机到 SSH 可用约 28 s；**合盖时 eDP-1 仍 connected / enabled**（mutter 只在有外接屏时才关内屏），所以**不需要强制 EDID 也有可采集的输出**。
- 自动登录后 login keyring 未解锁（research/03 § 2.2 已预见）；本轮没有组件依赖 keyring，记录不处理。
- avahi 未运行，Sunshine 报 `Failed to create client: Daemon 不在运行`（mDNS 发布失败）；按 IP 配对不受影响，留给 M3 / E12。
- Sunshine 默认监听 `0.0.0.0`；原计划的 nftables 网卡限定已由所有者 2026-12-01 裁定删除（见 E15）。

**配对与串流**（ROG moonlight-qt 6.2.0 → `10.0.0.3`，经 Mac `bridge0` + Arch USB 千兆）：免手抄 PIN 流程同 E3，Sunshine 看到的对端地址是 `10.0.0.1`（桥接为二层）；`Video encryption enabled`、`Creating encoder [hevc_vaapi]`。所有者确认：**画面流畅跟手、键鼠生效、串流同时 RDP 可连可操作**。所有者指出：**1080p 在 4K 显示器上很糊**（eDP 面板 1920×1200）。

**强制 EDID 拿高分辨率 → 本机不可行**（所有者同意两次额外重启）：

1. `drm.edid_firmware=HDMI-A-1:edid/xmi27a1.bin video=HDMI-A-1:e` + EDID 放进 initramfs（`FILES+=`），先用 Windows 注册表里 XMI27A1 的 EDID（来自 USB‑C / DP 输入，sha256 `13b9a3ea…7331`）：HDMI-A-1 被强制启用、mutter 关掉合盖的 eDP、Sunshine `Monitor 0 is HDMI-1: Xiaomi Corporation 27"`，但最高只有 **1920×1080**。
2. 发现该 EDID 的 CTA 块没有 HDMI VSDB，换成 Mac 经 HDMI 读到的 EDID（带 HDMI VSDB 340 MHz + HF‑VSDB 600 MHz，sha256 `11f3bfb1…26ba`）再重启：EDID 已生效，**仍只有 1920×1080**。
3. `drm.debug=0x04` 下重新探测得到根因：

```text
[CONNECTOR:521:HDMI-A-1] HDMI: DVI dual 0, max TMDS clock 340000 kHz
[CONNECTOR:521:HDMI-A-1] HF-VSDB: max TMDS clock: 600000 KHz, HDMI 2.1 support: no
drm_dp_dual_mode_detect: DP dual mode HDMI ID:  (err -6)
Rejected mode: "3840x2160": 60 594000 … (CLOCK_HIGH)
Rejected mode: "2560x1440": 60 241500 … (CLOCK_HIGH)
Rejected mode: "3840x2160": 30 297000 … (CLOCK_HIGH)
```

  这台机器的 HDMI 口在 VBT 里是 DP++（双模）口；口上没有真实设备时双模适配器探测失败，i915 按 Type‑1 DVI 适配器处理，TMDS 上限 165 MHz——**与 EDID 内容无关**，2560×1440 也过不了。
4. 回退：`/etc/default/grub`、`grub.cfg`（与改前备份 diff 完全一致）、initramfs、EDID 文件与 `mkinitcpio.conf.d` 片段全部撤回；运行时 `echo detect > /sys/class/drm/card1-HDMI-A-1/status` 后 mutter 自动重新启用 eDP，Sunshine 重启后回到 `Monitor 0 is eDP-1`，未再重启。保留的备份：`/etc/default/grub.ws-bak-20261201`、`/boot/grub/grub.cfg.ws-bak-20261201`。
  - 过程中一次 `echo detect` 曾让 HDMI-A-1 断开约 10 s（当时 eDP 被关），随即 `echo on` 恢复，seat0 会话未受影响。

**RDP 为什么是 2K**：所有者的 gnome-remote-desktop 为 `screen-share-mode = 'extend'`，每次 RDP 连接由 mutter 新建一块与客户端同分辨率的虚拟屏（日志 `Added virtual monitor Meta-0` / `Removed virtual monitor Meta-0`）。KMS 采集只看真实 CRTC，采不到这块虚拟屏。

**设置 → 显示器页闪退**：`gnome-control-center` SIGSEGV 于 `cc_display_monitor_set_active`（两次 coredump，13:43）。所有者说明：RDP 里不会；以前用 noVNC 时也会——即只有「合盖内屏」这一块物理输出、没有 RDP 虚拟屏时触发，是**既有上游问题**，与本轮改动无关，不进 BACKLOG。

**空闲 60 分钟**：起点 2026-12-01 14:05:43（本次开机 14:02:35），起点前本次开机日志无任何挂起尝试（`journalctl -b | grep -i suspend` 只有内核与 rtkit 的启动信息），四个 sleep target 均 masked。**复核（2026-12-01 15:08:03，空闲 62 分钟）：通过**——期间无人操作 GNOME 会话（只有开发者的 SSH 只读查询），无任何挂起尝试，未重启，Sunshine 进程一直在：

```text
$ journalctl --since "2026-12-01 14:05:43" | grep -iE "suspend|sleep|hibernat|PM: |lid " | grep -v COMMAND=   → （空）
$ journalctl --since "2026-12-01 14:05:43" | grep -iE "PM: suspend|Suspending|systemd-sleep" | wc -l          → 0
$ uptime -s → 2026-12-01 14:02:35（与起点相同）；/proc/uptime 3927 s
$ systemctl show -p UnitFileState sleep.target suspend.target hibernate.target hybrid-sleep.target → masked ×4
$ pgrep -a sunshine → 11774 /usr/bin/sunshine（与 14:05 同一 PID）
```

## 结论

**启动链通过；高分辨率启用退路**：合盖冷启动 → GDM 自动登录 → GNOME → Sunshine（KMS + VAAPI，预发布版）→ 加密串流 → RDP 共存 → uinput 注入全部无人值守可用，`setcap` 包升级后保留；但只能采到内屏 1920×1200。强制 EDID 在本机 HDMI 口（DP++）上被 i915 限到 165 MHz，**所有者 2026-12-01 选择退路：外接 HDMI 4K 假负载**（待采购；到货后补测 4K60 与 mutter 关闭合盖内屏后的单屏行为，已记入 [BACKLOG](../BACKLOG.md) P4）。空闲 60 分钟不睡眠：通过（实测 62 分钟无挂起）。

已回改 [research/03 § 2.2](../../docs/research/03-streaming-sunshine-moonlight.md)。
