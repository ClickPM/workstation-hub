# 03 — Phase 0′ 实机排雷门禁与分阶段实施路线图

> **修订版 v2（2026-11-30，红队审计后）**
> - 原 Phase 0（3–5 天）只覆盖了工具链和单机串流，漏掉了网络拓扑、DDC 与显示拓扑耦合、剪贴板隐私、远程引导、无头启动链路等关键前置验证，因此扩为 **Phase 0′（2–3 周）**。
> - **v2.1 待定项收口**（审计记录 §四）：采集目标定为常驻虚拟屏（D1；2026-12-01 经 E2 改裁为默认采集物理屏、虚拟屏按需）；Sunshine 用稳定版（D2；2026-12-01 经 E3 改裁为跟进官方预发布版）；Linux 剪贴板移出范围，删除 E10（D4）；不采用像素哈希，删除 E14（D5）。实验由 15 项减为 **13 项**。
> - 原 Phase 1 MVP（2.5–3.5 周）按原范围的现实工作量约 23–31 人周（审计 W1），现拆为 **M1 / M2 / M3** 三个里程碑；V1 内嵌串流单独立项。
> - 执行原则不变：Phase 0′ 每个门禁都必须有明确结论（通过，或启用退路）之后才进入编码。

---

## 一、Phase 0′ 门禁（2–3 周）

### G1 — Windows 工具链与双进程骨架
| 实验 | 步骤 | 通过标准 | 退路 |
|---|---|---|---|
| **E11** 构建与诊断 | ① 用 premake + MSVC 以 `/MT` 构建 `Capati/odin-imgui`（固定 1.92.9b-docking），链接进 `ws-ui`。② `ws-agent`（Rust，`+crt-static`）与 `ws-ui` 通过命名管道跑通 `ws-local` 的快照、增量和 `resync_required`。③ agent 内触发 panic、ui 内触发访问违例，验证日志、minidump 和用归档 PDB 还原符号。④ 用 `dxcap -forcetdr` 或 Win+Ctrl+Shift+B 模拟设备丢失 | 四项全部可控；托盘态下 ui 能被管道事件及时唤醒 | ImGui 绑定构建失败时，改用 `dear_bindings` 自行生成 |
| **G1-UI** 中文与 DPI | 动态加载 `msyh.ttc`；在不同 DPI 的显示器之间拖动窗口；新版微软拼音（TSF）与旧版 IME 下，候选窗和预编辑窗的位置 | 文字清晰；候选窗贴近输入框；内存不暴涨 | 中文输入字段在编辑态临时改用原生 Win32 `EDIT` 子窗口 |
| **G1-SNS** 感知 | agent 隐藏顶层窗口捕获 `WM_WTSSESSION_CHANGE`、`GUID_CONSOLE_DISPLAY_STATE`（验证注册时的首次回调被忽略）、合盖、`CM_Register_Notification`、`NotifyIpInterfaceChange` | 事件齐全，无启动误触发 | — |

### G2 — 网络拓扑与 Windows 网络栈
| 实验 | 步骤 | 通过标准 | 退路 |
|---|---|---|---|
| **E1** 吞吐与依赖 | ① `iperf3` 与 quinn `perf` 单连接分别测 Win↔Mac（雷电）、Win↔Arch（经 Mac `bridge0`）、Win↔Mac（LAN/Wi‑Fi）。② 测量过程中重启 Mac，观察 Arch 雷电路径与端点状态。③ 记录 Windows USB4 网卡的 IP 配置（`Get-NetIPConfiguration`）与网络类别（`Get-NetConnectionProfile`） | 得到实测吞吐与 RTT，据此确定串流码率档位；`via_host` 降档 ≤ 3s | 雷电档实测偏低时，下调雷电码率档位 |
| **E12** 防火墙与待机 | ① 在公用配置文件下：QUIC 客户端连通性；mDNS 收包（M3 的前提）。② S0ix：DAM 何时冻结 agent；租约过期时间；恢复后重连耗时 | 明确“一次性管理员步骤”（防火墙规则或把网卡改为专用网络）是否必要，并写入安装说明 | mDNS 不可用时，M3 只保留手动端点与 SSH 引导 |

### G3 — Mac mini M4（macOS 27.2.1）
| 实验 | 步骤 | 通过标准 | 退路 |
|---|---|---|---|
| **E3** Sunshine 稳定版验证（D2） | 安装官方 DMG（当前稳定版 v2026.914，AVFoundation 采集），用 `spctl -a -vv` 确认 `Notarized Developer ID` 且 Team ID 为 `F8XQ7XCN2R`，**不重签**。让它采集常驻虚拟屏，在雷电下 4K60 压测 30 分钟，检查光标、点击、修饰键；升级到下一个正式版后 TCC 授权是否保留；周期性复确认弹窗的频率，以及显示器切在 Windows 输入时会怎样 | 稳定版在 27.2.1 上能稳定采集虚拟屏；升级后授权保留 | Mac 串流回退到 Parsec，控制面不受影响；SCK 后端进入正式版后再复测 |
| **E2** 常驻虚拟屏验证（D1） | ① 用 `CGVirtualDisplay` 原型创建一块与主控屏同分辨率的虚拟屏，扩展排列、不设为主屏，作为 Sunshine 的 `output_name`。② 串流期间用 `m1ddc` 把显示器在 HDMI 与 USB‑C 之间来回切换，记录 `system_profiler SPDisplaysDataType`、窗口位置和 Sunshine 日志（是否出现 503 “Is a display connected”）。③ 记录 HDMI 的 HPD 是否随输入切换消失，以及窗口是否迁移到虚拟屏。④ Mac 熄屏后，显示器是否自动扫描并切到 Windows 输入 | DDC 来回切换中串流不断，物理屏上的窗口不被重排；回填 HPD 行为与窗口归属规则 | 若 `CGVirtualDisplay` 在 27.2.1 上不可用，临时改用用户自装的 BetterDisplay 创建虚拟屏；若仍不行，串流期间禁止把显示器切离 Mac，并在 UI 中提示。**2026-12-01 改裁后**：所有者裁定显示器切到 Mac 时不需要维持串流，采集目标默认改为物理屏（D1），见 [E2](../../rounds/round-00/E2-virtual-display.md) |
| **E4** 切流恢复 | 在 `10.0.0.2` 上串流时拔掉主控雷电线，在 `192.168.100.169` 上执行 `moonlight stream … Desktop`（内部走 `/resume`）。分别测 `ping_timeout` = 10s 和 3s | 恢复画面 ≤ 6s；无 503；未触发 prep-cmd 的 `undo` | 加大 `ping_timeout`，接受更长恢复时间 |
| **E5** 自动配对 | 脚本执行 `moonlight pair <ip> --pin N`，同时 `GET /api/pin` → `POST /api/pin {pairing_id, pin, name}`。再测配对过期、两个配对并发时能否正确拒绝 | 一次成功；异常情况可识别 | 退回手动在 Sunshine Web UI 输入 PIN |
| **E7** 剪贴板隐私 | 一个用 `rcodesign` 签名的测试 `.app` 作为 LaunchAgent，在后台读取通用剪贴板：先在默认设置下测，再加上 `defaults write <bundle-id> EnablePasteboardPrivacyDeveloperPreview -bool yes` 测；读取 `accessBehavior` | 不弹窗；或者一次“始终允许”后长期有效 | 弹窗无法消除时，Mac→其他端方向改为用户显式触发同步（快捷键） |
| **E8** 远程引导预演 | 从 Windows 经 SSH 上传签名 `.app` 并执行 `launchctl bootstrap gui/$UID`，分别在用户已登录、重启后停在登录窗口两种状态下测；记录“已添加后台项目”通知与 `privacy_status` | 定稿“现场一次性清单” | — |

### G4 — Arch Linux 130
| 实验 | 步骤 | 通过标准 | 退路 |
|---|---|---|---|
| **E9** 无头冷启动链 | 合盖冷启动：logind 的 `HandleLidSwitch*=ignore` → 内核参数 `video=<CONN>:e drm.edid_firmware=…` → GDM `AutomaticLogin` → GNOME 会话 → Sunshine（KMS + VAAPI）→ ws-daemon（会话相关子系统懒启动）。之后空闲 60 分钟（已关闭 gsd 与 GDM 登录界面的自动挂起）；执行 `pacman -Syu` 重装 Sunshine，看 `setcap` 是否保留；`:3389` RDP 是否共存；`uinput` 输入是否正常；确认 GPU 厂商（NVIDIA 专有驱动不支持 `edid_firmware`） | 全程无人值守可用，不睡眠 | 关闭合盖无头，改为外接 HDMI 假负载 |

> E10（GNOME 剪贴板后端对比）已随 D4 取消：Linux 不做剪贴板同步。

### G5 — 跨端
| 实验 | 步骤 | 通过标准 | 退路 |
|---|---|---|---|
| **E6** 侧车窗口 | moonlight-qt 分别以 `windowed` 和 `borderless`（无边框全屏）运行；外部用 `SetWindowPos` 一次性移动到目标屏；跨 DPI；Alt‑Tab；键鼠捕获与 Win 键；最小化与恢复 | 体验可接受 → V1 内嵌降为可选 | — |
| **E13** DDC 实测 | Windows 经 USB‑C 对 `XMI27A1` 调 `SetVCPFeature(0x60)`；在三端分别读回 `0x60`，看是否可靠；记录每个输入的 HPD 行为 | 回填 `vcp_readback_reliable` 与 `auto_input_scan` | 读回不可靠时，owner 推导只靠 HPD 与 EDID |
| **E15** 安全冒烟 | 以 `ssh://-oProxyCommand=…` 为目标时被拒；known_hosts 中无记录时，引导在未确认前拒绝继续；rustls 校验器的负向测试；`lan_encryption_mode=2` 下 moonlight-qt 能正常串流；pf 规则在 en1 上拦截 Sunshine 端口（**2026-12-01 所有者裁定删除此项**） | 全部按预期拒绝或通过 | — |

> E14（图片往返像素哈希）已随 D5 取消；改为在 M2 验收中检查“图片在 Win ↔ Mac 之间往返不回环”。

---

## 二、分期交付路线图

### M1 — 控制面闭环（6–8 周）
**目标**：完全替代旧仓库的 3 个 exe 和 PowerShell 事件桥。
1. `ws-proto` / `ws-core`：quinn 双向认证、SPKI 校验器（含负向测试）、会话重放与 RPC 幂等、双连接热备信道管理（`via_host`、按出口网卡分类）。
2. `ws-daemon`（mac/linux）：仅监听显式地址；DDC（mac 为进程内 IOAVService，枚举时跳过没有 IORegistry 路径的显示器，不再回退 m1ddc——E2：有虚拟屏时 m1ddc 崩溃；linux 为 libddcutil）；显示电源；`privacy_status`；Sunshine 托管（跟进官方预发布版、强制配置项、`pairing_id` 配对）；采集目标（默认物理屏，切走输入会掉 HPD 的显示器才用 `CGVirtualDisplay` 虚拟屏，D1 改裁）。
3. `ws-agent` + `ws.exe`：Win32 感知、策略引擎（`policies.toml` 中 3 条核心规则）、本地 DDC、Host 注册表与 CLI（`ws hosts list|check|put|remove|bootstrap`）、SSH 引导（加固版，见 arch/04 §1.1）。
4. `ws-ui`（最小版）：托盘、主机与信道状态页、手动切换信道、DDC 切换、“启动串流”按钮。
5. 串流：一次性自动配对；moonlight-qt 作为独立窗口启动；切换信道时在新端点重新执行 `/resume`。

**验收**：旧组件全部下线（见 §四）；E4 指标达标；拔插雷电线 20 次，状态一致、无泄漏。

### M2 — 界面与剪贴板（4–6 周）
1. `ws-ui` 完整界面：SSH 引导向导、手动多端点表单、显示器与策略页、诊断页（TCC、剪贴板访问策略、i2c、Sunshine）。
2. 剪贴板（**仅 Windows ↔ macOS**，D4）：
   - 同步文本与图片；
   - 三层防回环，第 3 层用“最近写入”BLAKE3 环形表，不用像素哈希（D5）；
   - 图片尺寸上限、敏感条目过滤、`CanUploadToCloudClipboard=0`；
   - 验收用例包含“图片在 Win ↔ Mac 之间往返不回环”。

### M3 — 发现、配对与文件（4–6 周）
1. mDNS 发现（仅在允许的接口上）+ CPace 配对（服务端本地开配对窗口，最多 3 次尝试后锁定）。
2. 文件剪贴板（Windows ↔ macOS）：**默认按需拉取**；小文件自动落盘改为按主机可选开启（默认关闭，单项 ≤ 8MB，从不自动拉取文件夹，D6）；收到的文件打来源标记（MOTW / quarantine），并做完整的路径净化。
3. 策略编辑器（规则增删改 + 校验）。

### V1 — 内嵌零拷贝串流（10–16 周，单独立项）
- **立项条件**：E6 的结论显示独立窗口体验不足，且 M1–M3 已稳定。
- **内容**：`libwsstream`（GameStream HTTP/配对、`moonlight-common-c`、FFmpeg D3D11VA、Opus/WASAPI、自持设备 + keyed mutex 交付帧）、Odin 合成与 HUD、`WH_KEYBOARD_LL` 键盘捕获。
- **为什么估这么久**：moonlight-qt 的 `nvhttp` 与配对模块依赖 Qt 网络、XML、SSL，D3D11 渲染器与它自己的 SDL 渲染框架耦合，帧节奏控制、音频抖动缓冲、HDR 都要重做，实际是重写而非“薄封装”。

### V2 — 增强（待定）
可视化拓扑编辑器、Home 注册中心同步、主机模板导入导出、无特权本地 TCP 转发器、Explorer 虚拟文件拖拽、WAN/Tailscale 信道。

### 砍除 / 延后清单（审计 W2）
| 原计划 | 新处置 | 理由 |
|---|---|---|
| Make-Before-Break 状态机 | 改为双连接热备 + 幂等 RPC | 局域网握手只需毫秒级；复杂度主要来自“序号追平”，用会话重放统一解决 |
| 6 位 SAS 配对 | 删除；M3 改用 CPace | 无头服务端无法比对；不带承诺的 SAS 可被中间人碰撞 |
| “添加主机”三页签 | M1 只有 CLI；M2 两页（SSH / 手动）；M3 加“发现”页 | 跟随功能分期 |
| 小文件自动落盘默认开启 | 默认关闭，可按主机开启，单项 ≤ 8MB（D6） | 避免每次复制都推送数据、频繁写盘 |
| RGBA 像素 SHA-256 | 删除（D5） | 开销大，且跨系统转换后哈希本就不稳定 |
| Linux（Arch）剪贴板同步 | 移出范围（D4）；需要时使用 GNOME RDP（`:3389`）会话自带的剪贴板 | GNOME 不提供 data-control，候选方案都依赖私有 API 或合成器内扩展，维护成本高 |
| 虚拟屏 15–30s 宽限期 | 改为常驻虚拟屏；2026-12-01 再改为默认采集物理屏、虚拟屏按需（D1 改裁） | 显示器切到 Mac 时结束串流、切回时 `/resume`，仍不需要宽限期状态机 |
| BetterDisplay 依赖 | 改用 `CGVirtualDisplay` 自实现 | 专有软件，不能随 GPL 包分发 |
| 串流 HUD、自定义 VCP 界面、导入导出、Home 同步、TCP 转发 | 移到 V1 / V2 | 不在最小可用闭环内 |

---

## 三、工期估算（1 名熟练开发者全职 + AI 辅助）

| 模块 | v1 文档隐含 | 修订估计 |
|---|---|---|
| ws-proto、quinn 双向认证、SPKI 校验器、RPC/事件/版本协商 | Phase 1 的一部分 | 2–3 周 |
| SSH 信任引导与信任库 | 〃 | 1 周 |
| 信道管理（热备、`via_host`、出口网卡分类）+ 故障注入测试 | 〃 | 1.5–2 周 |
| Host 注册表、原子落盘、Actor 差量协调、CLI | 〃 | 1.5 周 |
| SSH 引导 mac/linux（rcodesign、launchd、systemd、自检） | 〃 | 2–3 周 |
| ws-daemon mac（DDC、电源、TCC 自检、Sunshine、虚拟屏） | 〃 | 2–3 周 |
| ws-daemon linux | 〃 | 1–1.5 周 |
| ws-agent（Win32 感知、策略、DDC、本地 IPC） | 〃 | 2–3 周 |
| ws-ui 外壳与页面 | 〃 | 4–6 周 |
| Sunshine 自动配对 + moonlight-qt 编排 | 〃 | 1 周 |
| CI、打包、签名（三平台） | 〃 | 1–1.5 周 |
| 联调与修复 | 〃 | 4–5 周 |
| **按 v1 原范围合计** | **2.5–3.5 周** | **约 23–31 周** |
| Win ↔ Mac 剪贴板（文本 / 图片 / 文件；Linux 已移出范围） | Phase 2 的一部分 | 4–7 周 |
| libwsstream 内嵌串流 | Phase 2 的一部分（research/03 单项另估 4–6 人周） | 10–16 周 |

**修订后的总排期**：Phase 0′ 2–3 周 + M1 6–8 周 + M2 4–6 周 + M3 4–6 周 = **16–23 周**，即可完成不含内嵌串流的完整功能；V1 另需 10–16 周。

---

## 四、旧仓库（`workstation-dashboard`）退役迁移清单

M1 验收后，按下表分步下线：

| 旧资产 | 替代组件 | 下线方式 |
|---|---|---|
| `workstation-dashboard.exe`（`src/main.rs`、`src/mac_lock.rs`） | `ws-ui.exe` + `ws-agent.exe` | 停用旧自启项，注册 agent 的 HKCU `Run` 项 |
| `scripts/windows-lock-events.ps1` | `ws-agent` Win32 感知线程 | 随旧程序删除 |
| `MonitorUsbArrival.exe`（管理员计划任务） | `ws-agent` 的 `CM_Register_Notification` + `policies.toml` | `Unregister-ScheduledTask Workstation-Monitor-USB-Arrival` |
| `usb4-route-watch.exe`（管理员计划任务） | `ws-agent` 直接按端点拨号 | **暂时保留**，供 T3 Code、SSH、FreeRDP 等第三方工具使用，直到 V2 的 TCP 转发器上线，或这些工具改为直连 `10.0.0.x` |
| `mac/install.sh`（`com.workstationhub.mac-lock`） | `WorkStationDaemon.app` | `launchctl bootout`，删除旧 plist 与 `/tmp` 轮询目录 |
| Parsec | Sunshine + moonlight-qt | E3/E4 通过前保留作回退；注意 `parsecd` 当前会阻止 Mac 熄屏，与 `display_sleep` 策略冲突 |
