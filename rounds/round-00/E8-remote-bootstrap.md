# E8 — 远程引导预演

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：ROG → Mac　状态：已完成（登录窗口态移入 BACKLOG）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

从 Windows 经 SSH 上传签名 `.app` 并执行 `launchctl bootstrap gui/$UID`，分别在用户已登录、重启后停在登录窗口两种状态下测；记录“已添加后台项目”通知与 `privacy_status`

## 通过标准

定稿“现场一次性清单”

## 退路

—

## 环境与版本

- ROG（Git Bash，OpenSSH for Windows）→ Mac mini M4（macOS 27.2.1，用户 `clcik` uid 501，已登录 Aqua 会话）。
- 构件：E7 的 `WSClipProbe.app`（rcodesign 自签）。spike：[`spikes/e7-clip-probe/`](spikes/e7-clip-probe/)（`main.swift` 探针、`build-on-mac.sh` 构建 + rcodesign 自签、`deploy-from-rog.sh` + `remote-install.sh` 远程投递）。

## 实测

### 2026-12-01 · 用户已登录

流程（按 [04](../../docs/architecture/04-host-management-and-onboarding.md) 步骤 3–4 的形状）：Mac 上构建签名 → 打包回 Windows 作为构件 → Windows 计算 sha256 → `ssh -o StrictHostKeyChecking=yes -- mac dd of=.ws-staging/probe.tgz` 上传 → `ssh -- mac sh -s -- <sha256> < remote-install.sh`（唯一参数是本地算出的十六进制摘要，远端先校验格式；不拼接 shell 字符串）→ 远端 `shasum -a 256` 比对 → `codesign --verify --strict` → rename 原子替换到 `~/Applications/WorkStationHub/` → `plutil -lint` 后落 `~/Library/LaunchAgents/dev.workstationhub.e7probe.plist`（`LimitLoadToSessionType=Aqua`、`RunAtLoad`、`KeepAlive`、`AssociatedBundleIdentifiers`）→ `launchctl print gui/501` 成功 → `launchctl bootstrap gui/501`。

```text
artifact sha256 7c2f68c8f42b5a7e4afd219a000d65ec9baa5d5f7000e600f77e24ad2820dd2c (30720 bytes)
bootstrapped gui/501/dev.workstationhub.e7probe
	state = running
	pid = 60901
	last exit code = (never exited)
```

- 所有者确认 Mac 上弹出了「已添加后台项目」类通知（04 已写明属正常现象）。
- `privacy_status` 的剪贴板部分由探针启动日志给出：`access_behavior = alwaysAllow`（见 [E7](E7-clipboard-privacy.md)）。Sunshine TCC 部分见 [E3](E3-sunshine-stable.md)：所有者授予屏幕录制 + 辅助功能，系统录音没有单独弹窗（日志 `Using macOS system audio tap for capture.`）；授予屏幕录制后 Sunshine 要重启才生效。
- 旁见：Mac 上还装着旧仓库的 `~/Library/LaunchAgents/com.workstationhub.mac-lock.plist`（`mac-lock-guard guard`，`KeepAlive`）——旧原型的锁屏守护，与规则 7「不实施任何远程自动锁屏」相悖。不在 R0 动它，按 03 § 四退役清单在 M1 之后处理。

### 登录窗口态：未测

所有者 2026-12-01 指示本批次不做重启观测，「重启后停在登录窗口」这一半没有测。04 的「无 Aqua 会话时标记为下次登录生效」分支（`remote-install.sh` 已实现）未经实测。

## 结论

**通过（登录窗口态移入 BACKLOG）**：已登录态的远程投递 + `launchctl bootstrap` 全流程可行，通知符合预期。现场一次性清单（macOS 部分）据此定稿为：

1. 在 Mac 前为 Sunshine 授予「屏幕录制」「辅助功能」（系统录音在 27.2.1 + 预发布版上未单独弹窗）；授予屏幕录制后重启 Sunshine。
2. 首次投递后会出现「已添加后台项目」通知，无需操作（可在「登录项与扩展」里看到）。
3. 「从其他 App 粘贴」：**仅当** `privacy_status` 报告 `accessBehavior ≠ alwaysAllow` 时才需要设置（E7：27.2.1 上为 `alwaysAllow`）。
4. 确认 Sunshine 为官方签名（Team ID `F8XQ7XCN2R`），不要重签。

登录窗口态：所有者 2026-12-01 裁定 R0 不做重启，记入 [BACKLOG](../BACKLOG.md) P4「Mac 重启相关场景未验证」；补测前 04 的「下次登录生效」分支视为未验证。
