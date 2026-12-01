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

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

<!-- 通过 / 启用退路：<哪条>；推翻架构结论时链接到 docs/ 的改动 -->
