# E7 — 剪贴板隐私

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

一个用 `rcodesign` 签名的测试 `.app` 作为 LaunchAgent，在后台读取通用剪贴板：先在默认设置下测，再加上 `defaults write <bundle-id> EnablePasteboardPrivacyDeveloperPreview -bool yes` 测；读取 `accessBehavior`

## 通过标准

不弹窗；或者一次“始终允许”后长期有效

## 退路

弹窗无法消除时，Mac→其他端方向改为用户显式触发同步（快捷键）

## 环境与版本

- Mac mini M4，macOS 27.2.1（26B131），Swift 6.4；rcodesign 0.29.0 自签身份（只存 Mac `~/.ws-e7/identity.pem`，0600，未入库），`--code-signature-flags runtime`；`codesign --verify` 通过，`spctl` rejected（自签，符合预期，不影响 LaunchAgent 直接执行二进制）。
- 探针 `WSClipProbe.app`（`dev.workstationhub.e7probe`，`LSUIElement`、`NSApplication` activation policy `.prohibited`），按 research/04 的方案每 200 ms 轮询 `changeCount`，变化时读 `string(forType: .string)`，记录 `accessBehavior`、读取耗时与长度，**不记录内容**；遇 `org.nspasteboard.ConcealedType` 不读。
- spike：[`spikes/e7-clip-probe/`](spikes/e7-clip-probe/)（`main.swift` 探针、`build-on-mac.sh` 构建 + rcodesign 自签、`deploy-from-rog.sh` + `remote-install.sh` 远程投递）；原始日志：[`data/e7-probe-2026-12-01.jsonl`](data/e7-probe-2026-12-01.jsonl)。
- 所有者经 Parsec 远程操作 Mac（看到的是 Mac 真实屏幕，弹窗会出现在 Parsec 画面里）。

## 实测

### 2026-12-01

| 步骤 | `accessBehavior` | 剪贴板变化来源 | 读取 | 弹窗 |
|---|---|---|---|---|
| 默认设置，LaunchAgent 启动 | `alwaysAllow` | 所有者在 Parsec 会话里复制（Parsec 剪贴板同步 / 前台 App） | `read_ok` 57 字符，0.5 ms | 无 |
| `defaults write dev.workstationhub.e7probe EnablePasteboardPrivacyDeveloperPreview -bool yes` + `launchctl kickstart -k` | `alwaysAllow`（`privacy_preview_default: true`） | 所有者复制两次 | 53 / 145 字符，0.4–0.5 ms | 无 |
| 同上 | `alwaysAllow` | SSH 里另一进程 `pbcopy` 写入 | 29 字符，0.4 ms | 无 |

- 读取耗时都在 1 ms 以内，没有任何调用被阻塞（若有授权弹窗，同步读取会卡到用户响应）。
- 全程 `accessBehavior` 没有变化，没有出现 `access_behavior_changed` 事件。
- 收尾：`launchctl bootout` 并删除探针的 LaunchAgent plist（不会下次登录自启）；`~/Applications/WorkStationHub/WSClipProbe.app` 与 `defaults` 开关保留，便于复测。

## 结论

**通过**：macOS 27.2.1 上，后台 LaunchAgent 形态的自签 `.app` 读取通用剪贴板不弹窗；即使打开 `EnablePasteboardPrivacyDeveloperPreview`，`accessBehavior` 仍为 `alwaysAllow`。不启用退路（Mac→其他端改为快捷键触发）。

- 已回改 [research/04](../../docs/research/04-core-subsystems-research.md)（剪贴板隐私行）与 [04 现场一次性清单](../../docs/architecture/04-host-management-and-onboarding.md)：「从其他 App 粘贴」设为始终允许改为**条件项**——只有 `privacy_status` 报告 `accessBehavior ≠ alwaysAllow` 时才列入。
- 保留 `privacy_status` 上报 `accessBehavior`：Apple 后续系统可能把默认值改为 `ask`，到时清单项自动出现。
- 局限：测的是探针而不是正式 `WorkStationDaemon.app`（同为自签 + LaunchAgent 形态）；正式包首装时以 `privacy_status` 复核。
