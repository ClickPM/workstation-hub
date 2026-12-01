# E3 — Sunshine 稳定版验证（D2）

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：Mac　状态：进行中（稳定版不达标，待所有者裁定）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

安装官方 DMG（当前稳定版 v2026.914，AVFoundation 采集），用 `spctl -a -vv` 确认 `Notarized Developer ID` 且 Team ID 为 `F8XQ7XCN2R`，**不重签**。让它采集常驻虚拟屏，在雷电下 4K60 压测 30 分钟，检查光标、点击、修饰键；升级到下一个正式版后 TCC 授权是否保留；周期性复确认弹窗的频率，以及显示器切在 Windows 输入时会怎样

## 通过标准

稳定版在 27.2.1 上能稳定采集虚拟屏；升级后授权保留

## 退路

Mac 串流回退到 Parsec，控制面不受影响；SCK 后端进入正式版后再复测

## 环境与版本

- Mac mini M4，macOS 27.2.1（26B131）；Sunshine `v2026.914.233613`（官方 DMG，`spctl` accepted / Notarized Developer ID / Team ID `F8XQ7XCN2R`，未重签），AVFoundation 采集物理屏 Mi Monitor（3840×2160，HiDPI「看起来 1920×1080 @ 60Hz」，HDMI）。
- ROG：moonlight-qt 6.2.0 便携版；链路雷电 `10.0.0.1 → 10.0.0.2`（moonlight 随后经 mDNS 改用 `192.168.100.169`，仍经 `/32` 主机路由走雷电）。
- Sunshine 配置（`~/.config/sunshine/sunshine.conf`，0600）：`lan_encryption_mode = 2`、`wan_encryption_mode = 2`、`origin_web_ui_allowed = pc`；管理凭据 `sunshine --creds` 32 字节随机值，只存 Mac 本机 `~/.config/sunshine/ws-admin.cred`（0600），未入库、未打印。
- Mac 同时运行 Parsec（`parsecd` ≈ 11–13% CPU）。

## 实测

### 2026-12-01 · 首启、TCC、配对（所有者在 Mac 前）

- 首启弹窗：所有者授予 **屏幕录制**、**辅助功能**；未出现「系统录音」单独弹窗，但会话中日志 `Using macOS system audio tap for capture.`，音频可用。授予屏幕录制后需重启 Sunshine（`osascript quit` 被托盘拦截返回 -128，改 `kill -TERM` 后 `open -a` 重启）。
- 免手抄 PIN 配对（research/03 § 2.3 流程）：ROG `Moonlight.exe pair 10.0.0.2 --pin <随机4位>` → Mac 本机 `GET /api/pin` 得唯一会话 `{"address":"10.0.0.1","name":"roth"}` → `POST /api/pin {pairing_id,pin,name:"ROG"}` 返回 `{"status":true}`；`sunshine_state.json` 出现 `named_devices = [ROG]`，ROG `list` 列出 Desktop / Steam Big Picture。**流程可行**；注意 moonlight 上报的 `devicename` 是 `roth`（不是机器名），按名称匹配时要用 moonlight 实际上报值。不带凭据访问 `/api/pin` 返回 401。
- 加密：Sunshine 日志 `Video encryption enabled`，moonlight `Launch response` 为 `rtspenc://…:48010` → **E15 ④ 通过**。
- mDNS 旁证：moonlight 在 ROG 上同时发现了 Wi‑Fi 网段另一台 Sunshine 主机 `<同网段他人主机>`（10.10.x.x）——公司 Wi‑Fi 上有他人的 Sunshine 广播，自动发现不能只按「发现即可信」。

### 2026-12-01 · 串流体验（原始统计：[`data/e3-stream-2026-12-01.txt`](data/e3-stream-2026-12-01.txt)）

| 运行 | 编码器 | 入网帧率 | 网络延迟 | 解码 | 所有者主观 |
|---|---|---|---|---|---|
| 4K60 80 Mbps | FFmpeg `hevc_videotoolbox`（默认） | **29.6 FPS** | 1 ms | 0.8–1.1 ms | 画面清晰；帧率低；**光标完全不跟手**；滚轮很慢 |
| 1080p60 30 Mbps | 同上 | 55.5 FPS | 1 ms | 0.5 ms | 仍不跟手；窗口模式下 Win+Space 被 Windows 截走 |
| 1080p60 30 Mbps，`--capture-system-keys always` | `encoder = software`（libx264） | **60.0 FPS** | 1 ms | 0.7 ms | 比 VT 跟手；组合键生效（Win→Cmd）；**仍明显不如 Parsec** |
| 4K60 80 Mbps | libx264 | — | — | — | 未建立：7 s 后 moonlight 报 `mac-mini-m4 is now offline`，Sunshine 日志 `Main loop has exited`（原因未查明） |

- 网络与客户端解码都不是瓶颈（1 ms / ≤ 1.1 ms）；延迟和帧率上限在 Mac 侧采集 + 编码。
- 上游已知：稳定版用 FFmpeg 的 VideoToolbox 封装，自带一帧以上排队，维护者实测 M5 上 host 延迟 1080p ≈ 33 ms、4K ≈ 100 ms（[Sunshine #5441](https://github.com/LizardByte/Sunshine/issues/5441)）；采集仍是旧的 `AVCaptureScreenInput`。修复为 **#6086 原生 VideoToolbox 编码器**（M5 4K ≈ 24 ms、1080p ≈ 7 ms，仍是硬件编码）与 **#5511 ScreenCaptureKit 采集**，分别于 2026-11-13 / 11-11 合入 master，**不在稳定版 v2026.914 中**；GitHub compare 证实两者都包含在预发布 `v2026.1128.53041`（2026-11-28，`Sunshine-macOS-arm64.dmg` sha256 `2ddc8011…84760`）。
- 所有者要求（2026-12-01）：目标是 **Parsec 同级体验——高帧率、高跟手、高分辨率，两端硬件编解码**；降分辨率 / 降帧率 / 软件编码都不算达标。软件编码实验后已把 `encoder = software` 从配置删除（回到默认硬件编码）。
- 未测：30 分钟压测、升级后 TCC 保留、屏幕录制复确认弹窗频率、显示器切到 Windows 输入时的行为——等裁定后用最终版本测。

## 结论

**待定**：稳定版 v2026.914 在 M4 上达不到所有者要求的体验（4K 只有 ~30 FPS、光标延迟明显）。待所有者裁定是否放行预发布版（与 D2「只用稳定版」冲突）或启用退路（Mac 串流回退到 Parsec）。
