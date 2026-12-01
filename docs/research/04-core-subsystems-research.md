# 04 — 核心子系统可行性调研（需求 2 / 3 / 4 / 6）

> **修订版 v2（2026-11-30，红队审计后）**。本文覆盖四个需求：显示器拓扑与 DDC/CI、局域网多信道切换、主控端环境感知与策略、Windows ↔ macOS 剪贴板（Linux 剪贴板已移出范围，D4）。
>
> 本版新增或修正：
> - DDC 脑裂自愈（审计 U4）；
> - 实测网络拓扑与按出口网卡分类（P0-1、C6）；
> - Windows 感知的若干细节（C7、F20）；
> - Arch 会话与电源启动链（O2）；
> - macOS 剪贴板隐私限制（F15）；
> - Linux 剪贴板同步移出范围（v2.1 决策 D4）；
> - 剪贴板传输、防回环与安全模型（B1、S4）。

---

## 一、需求 2：显示器应用模式与 DDC/CI

> 术语：需求原文中的“DCCD”即 VESA **DDC/CI**。常用 VCP 码：`0x60` 输入源、`0xD6` 电源模式、`0x10` 亮度。

### 1.1 三种显示器模式
1. **`master_attached`**：显示器接在 Windows 上，服务端画面靠串流显示，不需要 DDC。
2. **`server_attached`**：显示器接在服务端上，只做电源与唤醒控制（`caffeinate -u`、Wayland DPMS、VCP `0xD6`）。
3. **`shared_multi_input`**：同一台显示器接了多路输入，例如 `HDMI1 → Mac mini M4`、`USB‑C → ROG Windows`。模型如下：
   `Monitor { edid_hash, usb_hub_vid_pid?, auto_input_scan, inputs: [{ port_label, host_id, vcp_code, vcp_value, vcp_readback: active_only | unreliable }] }`（读回可靠性按输入标注，E13）

### 1.2 三端 DDC/CI 驱动实况
| 平台 | 实现 | 坑点与对策 |
|---|---|---|
| **Windows（`ws-agent`）** | `Dxva2.dll`（`GetPhysicalMonitorsFromHMONITOR`、`SetVCPFeature`、`GetVCPFeatureAndVCPFeatureReply`、能力串）+ `EnumDisplayDevicesW` 按 EDID 匹配 | 1. 廉价 USB‑C 扩展坞和主动转接线常屏蔽 AUX/I2C。2. 各厂商 `0x60` 编码不统一（小米 USB‑C=`0x10`、HDMI=`0x11`）。社区经验显示，LG 部分型号要用私有 `0xF4`，且需要特殊的 I2C 源地址，`Dxva2` 发不出来，只能在 Linux 上用 `ddcutil --i2c-source-addr` 实现；三星 Tizen 系列完全禁用 DDC/CI；Dell 连续发命令需间隔 ≥50ms。3. 发现显示器时解析 MCCS 能力串，允许用户自定义并测试 VCP 值。 |
| **macOS Apple Silicon（M4）** | 进程内私有 IOKit `IOAVService`，枚举时跳过没有 IORegistry 路径的显示器（虚拟屏）；**不再回退 `m1ddc`**（E2：只要存在 `CGVirtualDisplay`，`m1ddc` 在 `IORegistryEntryCopyFromPath` 处空指针崩溃）| Intel 时代的 `IOI2CInterface` 已废弃。旧仓库已在 Mac mini M4 的 HDMI 2.1 口上实证 `m1ddc` 可稳定切换（`monitor_usb_arrival.rs:186-219`）。BetterDisplay 只作为用户自装的可选回退，不作为依赖。 |
| **Linux（Arch 无头）** | `libddcutil`（v2.2+），先把 DRM 连接器映射到 `/dev/i2c-*`，禁止盲扫 SMBus | 加载 `i2c-dev` 模块；无头服务端要把服务用户加入 `i2c` 组（`uaccess` 规则只对活跃 seat 生效，且唤醒后可能出现 `EACCES` 竞态，需要重试 200–500ms）。 |

### 1.3 `active_video_owner` 与脑裂自愈
- **非活跃端口失联**：主机 A 用 DDC 把显示器切给主机 B 后，多数显示器会关闭非活跃端口的 I2C 应答，于是 A 无法再单方面切回。所以切换命令**必须发给当前持有视频信号的主机**（这是对旧仓库 `monitor_usb_arrival.rs` 思路的推广）。
  - **E13 实测（XMI27A1，2026-12-01）**：非当前源的 Windows 读 `0x60` 报 `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND`，`SetVCPFeature` **返回成功但被静默丢弃**；USB‑C 与 HDMI 两路的 **HPD 都不随输入切换变化**，Windows 也收不到显示器 / USB Hub 的到达或移除事件。「DisplayPort 会拉低 HPD」在这台显示器上不成立，HPD / Hub 事件不能用来确认切换。
- **owner 是推导出来的状态，不是权威值**：
  - **输入证据**：各主机上报的 EDID 在线与 HPD 状态；Windows 端显示器内置 USB Hub 的接入与拔出（显示器自带 KVM 时，Hub 跟随当前输入）；VCP `0x60` 读回（只采用 `vcp_readback = active_only` 的输入：读到本输入值 → 本机是 owner，读失败 → 本机不是 owner；E13 实测这是 XMI27A1 上唯一可靠的 owner 判据）；最近一次切换命令及其时间戳。
  - **输出**：`Known(host, confidence)` 或 `Unknown`。
- **脑裂来源**：
  - 用户按了显示器的物理按键；
  - **自动输入扫描**：例如 Mac 熄屏导致 HDMI 无信号，显示器自己跳到 Windows 那一路；
  - 拔插线缆；
  - 显示器断电重启。
- **自愈流程**：
  1. 任何证据变化都触发重新推导；
  2. 切换前重新探测一次；
  3. `display.set_vcp` 带上 `expected_owner`，服务端核对本机确实是当前视频源后才执行（比较后再设置）；
  4. 若 owner 为 `Unknown`：按“当前能看到该 EDID 且 HPD 在线的主机”顺序逐个尝试，每次尝试后 3s 内确认结果——优先用 `active_only` 输入的 `0x60` 读回，HPD / USB Hub 事件只在显示器确实会随输入变化时才可用（XMI27A1 不会，E13）；写入返回成功不算确认；
  5. 仍然失败，依次兜底：唤醒目标主机的视频输出并让其他主机熄屏，借助显示器的自动扫描；最后提示用户手动按显示器 OSD；
  6. UI 提供“我刚手动切过输入”按钮，用于强制重新同步；
  7. 每次切换后进入 4s 冷却期，防止来回乒乓。
- **与串流的关系**：Mac 默认采集物理屏（D1 改裁，research/03 §2.1）。显示器切到 Mac 时 agent 结束本地 moonlight（不需要维持串流），切回主控端后 `/resume`；XMI27A1 切输入时 HPD 不掉，切到主控端的过程中串流不受影响（E2）。策略引擎在 Mac 有活跃串流会话时，**不**对 Mac 下发 `display_sleep`——即使下发，Sunshine 也会立刻把屏幕点亮（E2）。

---

## 二、需求 3：主机配置与局域网多信道切换

### 2.1 实测拓扑（2026-11-30，Mac mini M4 本机）
- Mac 的 `bridge0` 成员是 `en0`（内置千兆）、`en7`（USB 千兆网卡）和 `en2`/`en3`/`en4`（雷电口），**`10.0.0.2/24` 和 `192.168.100.169/24` 都挂在 `bridge0` 上**，MTU 为 1500。
- Arch 的 `10.0.0.3` 的 ARP 表项位于 Mac 的 `bridge0` 上，说明 **Windows↔Arch 的雷电路径要经 Mac 的软件网桥转发**，Mac 睡眠、重启或网桥重配都会让这条路径中断。
- Mac 的 Wi‑Fi `en1` 位于另一个 /21 共享网段，有独立的默认路由，ARP 表里能看到大量其他主机。该网段**不作为任何信道**，也不监听。
- **结论**：“雷电”和“有线”是同一个二层域里的不同路径，不能靠远端 IP 判断信道类型。

### 2.2 端点模型与分类
- `Host { host_id = SHA-256(SPKI), label, os, endpoints: [{ id, priority, addr, kind_hint, via_host?, bind_local_ip? }] }`
- **运行时分类**：对每个端点地址调用 `GetBestInterfaceEx` 取出口网卡，再读 `MIB_IF_ROW2` 得出 `usb4_tb | wired | wifi | other`。配置中的 `kind_hint` 只用于展示。
- **`via_host`**：声明某个端点依赖另一台主机转发（Arch 的雷电端点依赖 Mac）。被依赖的主机下线时，该端点立即判为不可用。
- **应用层直连**：不修改 OS 路由表，没有提权和全局副作用，兼容 Windows 的强主机模型（RFC 1122）。多网卡同网段时，用 `bind(local_ip)` 或 `IP_UNICAST_IF` 锁定出口。T3 Code、SSH、FreeRDP 等第三方工具在过渡期继续使用旧的 `usb4-route-watch` 或直连 `10.0.0.x`；无特权的本地 TCP 转发器推迟到 V2。

### 2.3 探测与切换
完整规则见 arch/02 §二，要点如下：
- 用“**Active + Standby 双连接热备**”替代 Make-Before-Break：降档就是把 Standby 直接升为 Active，在途 RPC 用原 `request_id` 重发，事件由会话重放补齐。
- **升档**：更高优先级的端点连续 3 次探测通过（1s 间隔，约 3s），且距上次切换 ≥ 8s。
- **降档**：本机出口网卡下线（≤ 300ms）、Active 连接 3s 内没收到任何包、或 `via_host` 下线，满足任一条件立即降档。
- **事件驱动**：用 `NotifyIpInterfaceChange` / `NotifyUnicastIpAddressChange`（取代阻塞式的 `NotifyAddrChange`）在网卡就绪时触发探测。
- **QUIC 注意事项**：
  - 两端地址同时变化时无法迁移连接，所以每个端点一条独立连接；
  - quinn 默认启用 PMTUD；
  - Windows 的发送/接收分段卸载叫 **USO/URO**（不是 GSO），是否关闭由 E1/E12 实测决定；
  - 大流量走独立的数据连接，避免挤压心跳。
- **吞吐预期**：MTU 1500 的软件网桥加上用户态 QUIC，单连接现实量级约 1–3 Gbps（E1 实测 2026-12-01：Win↔Mac 雷电 quinn 单流下行 1.62–1.71、上行 1.40–1.44 Gbit/s，同路径 iperf3 TCP 6.6–7.7 Gbit/s，瓶颈不在网桥：下行受接收端丢包触发的拥塞控制压制，见 E1 记录）。v1 中“100MB 只要 50–100ms”的说法作废。
- **Windows 网络类别**：USB4 网卡没有网关，会被识别为“未识别网络”，默认使用**公用**防火墙配置。QUIC 客户端的出站连接不受影响；~~mDNS 入站需要防火墙规则，或把网卡改为专用网络（一次性管理员操作，E12 确认）。~~ **E12 实测（2026-12-01）**：被动收组播（绑 5353 入组）在 Public 下会触发首次运行的防火墙确认；改用 **legacy 单播应答查询**（RFC 6762 § 6.7：从临时端口发查询，响应方单播回到该端口）则无弹窗、无规则也能收到 Mac 的应答——M3 的发现照此实现，**不需要一次性管理员步骤**。另：经雷电能收到整个有线办公网的 mDNS（Mac `bridge0` 桥接），发现结果必须按 SPKI 过滤。

---

## 三、需求 4：主控端环境感知与服务端策略（不锁屏）

### 3.1 砍掉“离开时锁屏”及其代价
1. 消除了与串流的硬冲突：macOS 锁屏后由 `loginwindow` 接管，Sunshine 无法远程解锁。
2. 不再依赖私有 API `SACLockScreenImmediate`（`CGSession` 在当前系统上已不存在，本机已核实）。
3. 策略收敛为：归来唤醒、离开熄屏、热插拔触发 DDC、串流预热或暂停、自定义 Hook。
4. **代价需写明（审计 O4）**：如果要“熄屏但不触发锁屏”，就得关闭 Mac 的“显示器关闭后立即要求密码”，这会削弱物理安全。所以服务端的 `power.allow_remote_display_sleep` **默认关闭**，由用户按主机自行开启。此外，Mac 当前 `SleepDisabled 1`，且 `parsecd` 正在阻止熄屏；保留 Parsec 作为回退时，熄屏策略会被它抵消。

### 3.2 Windows 主控端原生感知（在 `ws-agent` 内实现）
- **隐藏顶层窗口**：不能用 `HWND_MESSAGE`，纯消息窗口收不到会话与电源广播。
- **现代待机 S0ix**：~~ROG 幻14 Air 这类机器进入待机时往往**不发** `PBT_APMSUSPEND`。~~ **G1-SNS 实测（2026-12-01）**：本机合盖进入现代待机时**会发** `PBT_APMSUSPEND` / `PBT_APMRESUMEAUTOMATIC` / `PBT_APMRESUMESUSPEND`，窗口与回调两路都到（回调早约 50 ms）；挂起通知后约 0.1 s 桌面进程即被冻结、整个断网待机期间不解冻，恢复后雷电网卡约 6.7 s 才重新可用（E12）。仍按下列组合注册：
  - `PowerRegisterSuspendResumeNotification`（`DEVICE_NOTIFY_CALLBACK` 时第二个参数是指向 `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback, Context }` 的指针，结构体须在注册期间一直有效；直接传函数指针会在第一次真实挂起时让进程终止——G1-SNS 实测踩到）
  - `RegisterPowerSettingNotification`，监听 `GUID_CONSOLE_DISPLAY_STATE`（0=灭，1=亮，2=暗）与 `GUID_LIDSWITCH_STATE_CHANGE`
- **注册即回调**：`RegisterPowerSettingNotification` 注册时会立即回调一次当前值，首次回调只用于初始化状态，不能触发策略（审计 C7）。
- **DAM 冻结**：现代待机期间，桌面应用会被冻结。`on_master_sleep` 只能尽力投递，**租约过期才是“主控已离开”的可靠判据**。
- **会话、空闲、硬件、网络事件**：
  - `WTSRegisterSessionNotification`：本机解锁触发唤醒与预热；本机锁屏只触发远端熄屏或暂停串流，不锁远端；
  - `GetLastInputInfo()`：计算差值时注意 32 位 tick 回绕；
  - `CM_Register_Notification`：显示器与 USB Hub 的接入与拔出；
  - `NotifyIpInterfaceChange` 加 64 位 `GetIfEntry2` 计数器。旧代码用的 32 位计数器在 20Gbps 下约每 1.6s 溢出一次。
- **Win11 24H2 读取 SSID**：未获得位置授权时，`WlanQueryInterface` 返回 `ERROR_ACCESS_DENIED`。微软建议改用 `WlanConnectionProfileDetails.GetConnectedSsid`。“是否在工位”的主判据仍然是 COM `INetworkListManagerEvents` 加上协作服务端是否可达，SSID 只作可选辅助。

### 3.3 断联租约（`PresenceLease`）
主控端每 3s 续租一次（`ttl = 15s`），正常退出时发送 `LeaseDisarm`。租约过期后，服务端执行 `on_master_lost`：熄屏（仅限已开启该选项的主机）、暂停任务，但**不锁屏**。主控端重连后执行 `on_master_returned`：唤醒显示并同步状态。

### 3.4 Arch 会话与电源启动链（审计 O2）
- **启动顺序**：开启 linger 后，用户级 systemd 在开机时就启动了，早于 GNOME 会话：
  - `DBUS_SESSION_BUS_ADDRESS` 与 `XDG_RUNTIME_DIR` 此时已可用；
  - **`WAYLAND_DISPLAY` 还不存在**。
- **处理方式**：
  - 剪贴板同步移出 Linux 范围（D4）后，Linux 版 `ws-daemon` 只剩 QUIC、DDC 和 Sunshine 托管，**不再依赖 Wayland 会话环境**，随 `default.target` 启动即可；
  - 唯一与会话相关的是可选的 Mutter 显示电源控制，130 默认不用。即使启用，也要等 `graphical-session.target` 激活后再按需连接。
- **无人值守前提**：
  - GDM `AutomaticLogin`；
  - 用户和 `gdm` 两边都把 `sleep-inactive-ac-type` 设为 `'nothing'`（否则 gsd-power 与 GDM 登录界面约 20 分钟空闲后会挂起）；
  - logind 合盖设为 `ignore`。
- **显示电源**：Wayland 下没有 `xset dpms`，需要通过 Mutter 的 `org.gnome.Mutter.DisplayConfig` `PowerSaveMode` 属性控制。130 是假 EDID 无头机，默认不对它下发熄屏。

---

## 四、需求 6：Windows ↔ macOS 剪贴板同步（文字 + 图片 + 文件）

> 2026 年主流的 Sunshine + Moonlight 依然没有原生双向剪贴板同步。分期安排：M2 先做文本与图片，M3 再做文件。
>
> **Linux（Arch）不做剪贴板同步（D4）**：需要时使用 GNOME RDP（`:3389`）会话自带的剪贴板。

### 4.1 两端机制与深坑（附 Linux 移出范围的原因）
| 平台 | 监听与读写 | 坑点与对策 |
|---|---|---|
| **Windows（`ws-agent`）** | `AddClipboardFormatListener`；打开剪贴板失败时按 10–50ms 退避重试；图片同时写 `"PNG"` 和 `CF_DIBV5` | 很多 Electron 等应用只认真实路径的 `CF_HDROP`，用 `WM_RENDERFORMAT` 延迟渲染大文件会卡死粘贴方的 UI。因此文件拉取完成后才发布真实路径。写入远端来源的内容时设置 `CanUploadToCloudClipboard = 0`，避免被同步到微软云剪贴板。 |
| **macOS** | Aqua 会话内每 200ms 轮询 `NSPasteboard.general.changeCount`（闲置或熄屏时退避到 500ms） | ① **剪贴板隐私（v1 遗漏）**：macOS 15.4 引入了 Pasteboard Privacy 预览，Apple 文档称 `accessBehavior` 对通用剪贴板默认是“询问”。~~在 27.x 上是否默认生效**尚未证实**。~~ **E7 实测（2026-12-01，macOS 27.2.1）：不生效**——自签 LaunchAgent `.app` 后台读取通用剪贴板不弹窗，`accessBehavior = alwaysAllow`，即使打开 `EnablePasteboardPrivacyDeveloperPreview` 也一样（[E7](../../rounds/round-00/E7-clipboard-privacy.md)）。若将来系统把默认值改为“询问”，后台读取会触发“从其他 App 粘贴”授权提示（据报道 MDM 也无法预置），所以仍通过 `privacy_status` 上报 `accessBehavior`。② **Finder `Cmd+V`**：`NSFilePromiseProvider` 面向拖放，Finder 粘贴文件需要已落盘文件的 `public.file-url`，因此文件拉取完成后才发布 URL。 |
| **Arch（已移出范围，D4）** | — | Mutter 仍未实现 `ext-data-control-v1` / `wlr-data-control`（mutter#524 仍未关闭），`wl-clipboard`、`arboard` 这类后台工具在 GNOME 下无效。可行方案要么依赖私有 API（Mutter RemoteDesktop D-Bus 剪贴板，无兼容承诺），要么需要 portal 授权与 RemoteDesktop 会话，要么要在合成器进程内运行 Shell 扩展（每个大版本都要适配，且有阻塞合成器、开放剪贴板的风险）。维护成本与风险过高，因此不做。若将来恢复，候选方案见审计记录 F14。 |

### 4.2 传输模型（修订）
1. **公告只带元数据**：`clipboard.offer { offer_id, origin, seq, kind, mimes, total_bytes, entries[{name, size, mtime}], image?{w, h} }`。**公告前不计算内容哈希**，否则在资源管理器里复制 50GB 文件夹就会先同步读完 50GB（审计 B1）。
2. **文本与图片**：自动同步。上限：文本 ≤ 1MB，图片编码后 ≤ 15MB，且像素数 ≤ 1 亿。在数据连接上传输，按分片用 BLAKE3 校验。
3. **文件**：
   - **默认按需拉取**：主控端托盘或 HUD 提示“Mac 复制了 3 项，共 2.4GB，点击拉取”；拉取完成后再发布 `CF_HDROP` / `public.file-url` / `text/uri-list`。
   - 自动落盘只作为按主机开启的选项：默认关闭，单项 ≤ 8MB（D6），**从不自动拉取文件夹**。
   - 支持 `offset` 断点续传；先写 `.part` 文件，完成后原子重命名。

### 4.3 防回环（修订）
- **第 1 层**：`(origin_host_id, seq)` 严格单调去重。
- **第 2 层**：写入本机剪贴板后，立即记录 OS 的变更序号（`GetClipboardSequenceNumber()`、`changeCount`、Linux 写入令牌），对应的变更通知直接忽略。
- **第 3 层**：维护一个“最近写入”环形表，记录 `(mime, 长度, 实际写入字节的 BLAKE3)`，用来识别剪贴板管理器把内容重新写回造成的回声。
- **不采用 RGBA 像素哈希（D5）**，原因有两个：
  - **开销**：4K 截图转成 RGBA 是 33MB，8K 是 133MB，解码加哈希要 100–400ms，内存峰值也高；
  - **不稳定**：跨系统转换时，色彩空间（P3→sRGB）、`CF_DIBV5` 的预乘 alpha、24/32 位色深、16 位 PNG 都会改变像素，同一张图往返后哈希本来就对不上。

  “图片在 Win ↔ Mac 之间往返不回环”列为 M2 的验收用例。
- 检测到 FreeRDP 或 Parsec 窗口处于活跃状态时，自动暂停同步，并提示用户。

### 4.4 安全与隐私（审计 S4）
- **路径与文件名净化**：
  - 拒绝绝对路径、`..`、符号链接与硬链接条目；
  - 拒绝 Windows 保留设备名（`CON`/`NUL`/`AUX`…）、NTFS 备用数据流（`:`）、结尾的点和空格；
  - 处理大小写冲突（NTFS 与 APFS 默认不区分大小写）和 Unicode NFC/NFD 冲突；
  - 超过 `MAX_PATH` 的路径一律拒绝；
  - 拒绝落入作为重解析点的目标目录。
- **炸弹防护**：
  - 图片先读头部宽高，超过像素上限就拒绝解码；
  - zstd 每个分片限制解压后大小，累计不得超过 `total_bytes`；不带内容大小的帧直接拒绝。
- **权限位**：去掉 setuid/setgid，文件统一 `0600`/`0644`，不保留对端的权限位。
- **来源标记**：收到的文件在 Windows 上写 `Zone.Identifier`（ZoneId=3），在 macOS 上写 `com.apple.quarantine`。这样 SmartScreen、Office 和 Gatekeeper 会照常检查，避免防护最弱的一端成为横向移动跳板。
- **缓存卫生**：
  - `clip-cache/` 权限 `0700`；
  - 排除 Time Machine（`tmutil addexclusion`）与 Spotlight（`.metadata_never_index`），且不放在 OneDrive 同步目录下；
  - LRU 上限 2GB 或 6 小时，主控锁屏时清空。
- **敏感条目一律不同步**：
  - Windows：`ExcludeClipboardContentFromMonitorProcessing`，`CanIncludeInClipboardHistory == 0`；
  - macOS：`org.nspasteboard.ConcealedType` / `TransientType`。
