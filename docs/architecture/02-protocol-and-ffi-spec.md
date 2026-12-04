# 02 — 线协议（`ws-proto`）、本地协议（`ws-local`）、配置 Schema 与 V1 C-ABI 规范

> **修订版 v2（2026-11-30，红队审计后）**。本文定义四份接口契约：**① C/S QUIC 线协议**、**② 信道管理规则**、**③ 本地 TOML 配置**、**④ 本地 IPC 协议 `ws-local` 与 V1 `libwsstream` C-ABI**。
>
> **相对 v1 的变更**：编码定为 CBOR（审计 C4）；大流量改走独立数据连接（C3）；新增会话序号、重放缓冲与 RPC 幂等（C1）；身份只从握手推导（P0-5）；以“双连接热备”替代 Make-Before-Break，信道类型按本机出口网卡判定（P0-1、C2）；Sunshine 配对改用 `pairing_id`，去掉切流路径中的 `reset_stream`（P0-3）；删除 Odin↔Rust C-ABI，改为 `ws-local` 进程间协议（P0-6）。
>
> **v2.1**：剪贴板相关的 RPC 只在 Windows ↔ macOS 之间使用，Linux 版 `ws-daemon` 不声明 `clipboard` 能力（D4）；`capture_target` 原定为常驻虚拟屏（D1；2026-12-01 经 E2 改裁为默认物理屏，按显示器的 HPD 行为启用虚拟屏）；Sunshine 跟进官方预发布版（D2，2026-12-01 改裁；原为只接受正式发布版）。
>
> **R6 / M3（2026-12-04）**：新增 `wsh-pair/1` CPace 配对连接、按接口白名单的 mDNS 发现契约、Windows ↔ macOS 文件剪贴板与断点续传、`master_lid_closed` 触发器及策略编辑本地接口。新增字段均为可选扩展，新增方法 / 枚举值按能力协商使用；R1–R5 既有必填字段、帧格式与文本 / 图片语义保持不变。

---

## 一、`ws-proto` 线协议（QUIC + mTLS）

### 1.1 连接拓扑与帧格式

| 连接 | ALPN | 何时建立 | 承载 |
|---|---|---|---|
| **控制连接（Active）** | `wsh/1` | 常驻，走当前最优端点 | Stream 0（双向）：`Hello` + RPC 请求/响应；Stream 1（服务端→客户端单向）：带序号的事件；Stream 2（客户端→服务端单向）：`PresenceLease` 续租与主控事件 |
| **热备连接（Standby）** | `wsh/1` | 常驻，走次优端点 | 只做握手和保活（5s），不承载 RPC；切换时直接升为 Active |
| **数据连接** | `wsh-data/1` | 按需建立，与当前 Active 使用相同目标地址 / 本机出口；R5 每次文本 / 图片传输独立建立、完成即关闭；R6 文件传输沿用同一按需连接并支持票据绑定 `offset` 断点续传 | Windows 发起的双向流：`[TicketHeader][Chunk…]`；R6 文件规则见「R6 文件剪贴板」 |
| **配对连接** | `wsh-pair/1` | 按需建立；仅当服务端已通过本地 UDS `trust.pair_open` 打开配对窗口时接受 | 单条双向流：RFC 9807 CPace-Ristretto255-SHA512 交换与双向密钥确认；不执行 `wsh/1` 的 `Hello`，详见「CPace 配对握手」 |

- **把数据连接单独拆出来**，是为了让大文件使用自己的拥塞窗口，不挤压控制连接的心跳与 RPC 排队时延（审计 C3）。Wi‑Fi 档位可以配置限速。
- **帧格式**：`[u32 长度，大端][CBOR map]`。控制连接单帧上限为 **1 MiB（1,048,576 字节）**；读到 4 字节头时若长度为 0 或超过上限，立即拒绝并关闭/丢弃该帧，**不读 body、不按声明长度分配**。CBOR 容器嵌套深度上限为 32；不支持 indefinite 长度 map / array / 字符串，截断或深度超限均在类型化解码前拒绝；发送方出帧前做同样的校验（顶层 map、定长、深度），不合法的出站数据在本端返回编码错误、不发出。使用 `minicbor`；未知 key 忽略，未知枚举值映射为 `Unknown`。**不使用 Postcard**，因为它不支持跳过未知字段。
- **CBOR 编码约定**：map key 一律为文本，并等于本文中的字段名（snake_case）；方法名、事件名、枚举值、错误码也编码为文本。`Option` 字段为 `None` 时不写 key。128 位 id（`request_id` / `session_id` / `instance_id` / `offer_id`）编码为定长 CBOR byte string，长度不符即解码错误；`edid_hash` 是文本标识，与 `displays.toml` 同值，格式见 § 3.2「`edid_hash` 定义」。解码器不得按对端声明的数组 / 文本 / bytes 长度预分配。
- **流的逻辑编号**：Stream 0 = 客户端发起的第一条双向流；Stream 1 = 服务端在发出 `server_hello` 后打开的第一条单向流；Stream 2 = 客户端发起的第一条单向流（仅 Active，承载 `presence_lease`）。Stream 0 第一帧必须是 `client_hello`，服务端回 `server_hello` 或 `hello_reject`（随后关闭）；Hello 前收到其他帧或控制连接出现多余流即关闭连接。Stream 0 / Stream 1 异常结束（EOF、流复位、帧格式或信封解码错误）都视为该控制连接失效：发现的一方关闭整条连接，客户端按 § 2.2 降档或重连；`params` 不合法只回 `invalid_params`，不在此列（§ 1.5）。
- **顶层 `type` 判别**：控制连接每个 payload 都是 map，并含文本 key `type`：`client_hello` / `server_hello` / `hello_reject` / `request` / `response`（Stream 0）、`event` / `state_snapshot`（Stream 1）、`presence_lease`（Stream 2）。未知 `type` 映射为 `Unknown`；其余字段随对应消息解码，未知 key 忽略。
- **QUIC 参数**：保留 quinn 默认的 PMTUD；控制连接 `keep_alive_interval = 1000ms`；Windows 的 USO/URO 行为由 Phase 0 E1/E12 实测后决定是否关闭。

### 1.2 握手与身份
1. TLS 1.3 双向认证，证书使用 Ed25519 自签。
2. **对端身份 = `SHA-256(对端证书 SPKI)`，只从握手中已认证的证书推导**：
   - 客户端比对 `hosts.toml` 中的 `pinned_spki_sha256`；
   - 服务端在 TLS 1.3 握手阶段比对自己的信任库。**配对窗口关闭时，未锚定证书必须在握手阶段直接失败**；仅当本机 UDS `trust.pair_open` 显式打开短窗口时，才允许未信任的自签证书完成握手，且仍必须验证证书有效期与 `verify_tls13_signature`。
   - 窗口打开期间完成的 `wsh/1` / `wsh-data/1` 连接，在 `accept` 取得 ALPN 后、读取任何流或执行 Hello 前必须再次实时比对 TrustStore；未锚定立即以 `pinned_key_mismatch` 关闭。`wsh-pair/1` 则继续由 CPace 双向确认。
   - 不一致时立即断开，并上报 `pinned_key_mismatch`。
3. 握手完成后交换 `Hello`：
   - **`ClientHello`**：`api_revision`、`api_min_revision`、`capabilities`、`resume: { session_id, last_event_seq }?`。续接既有会话（`resume`）时，`ClientHello.capabilities` 中是否声明 `clipboard` 必须与该会话建立时一致；若发生翻转，服务端主动关闭该连接。
   - **`ServerHello`**：`api_revision`、`api_min_revision`、`capabilities`（如 `ddc`、`power_display`、`clipboard`、`sunshine`、`virtual_display`）、`instance_id`、`session_id`、`resume_result: replayed | snapshot_required`
   - macOS daemon 在剪贴板功能已启用且配置了唯一对端 SPKI 时宣告 `clipboard` 能力；启动时的信任库内容不参与能力宣告。mTLS 仍校验当前信任库；剪贴板 RPC、公告与数据传输还须校验已配置对端及实时会话授权。
- **QUIC 连接配额**：配对与常规连接共享同一监听端口与 QUIC Endpoint。应用层活跃配额由两套完全独立信号量执行：`wsh/1` 与 `wsh-data/1` 合计占用 `max_connections`（默认 64）个受信槽位，`wsh-pair/1` 只占用独立 4 槽位；已建立的配对连接绝不挤占受信控制 / 数据连接配额，满载的受信连接也绝不阻塞配对配额。外层 QUIC `incoming` 另按 `open_connections()`（含 ALPN 识别前的预握手连接与短暂 QUIC draining 状态）设置资源安全天花板：启用配对时为 `max_connections + pair_headroom * 2`（默认 `64 + 8 = 72`），为 4 条活跃配对与 4 条 draining 配对留出余量；未启用配对时为 `max_connections`。该外层上限只在极端突发洪泛超出资源预算时于入站层保护内存，不参与常规活跃 / draining 期间的跨类配额调度。TLS 握手阶段受 `hello_timeout` 约束，防止未完成握手长期占用 headroom。
4. **任何自声明的 `host_id` 字段都不参与身份判定。** 版本协商规则：双方兼容当且仅当各自 `api_revision ≥ 对方 api_min_revision`；协商结果为双方 `api_revision` 的较小值。版本区间不兼容时，服务端发送 `hello_reject { code: "version_incompatible", api_revision, api_min_revision, message }` 代替 `server_hello`，在拒绝帧送达后（最长等 Hello 超时）主动关闭连接，不等对端关闭；`message` 必须写清双方区间并指出应升级哪一侧。

#### CPace 配对握手（R6）

- **通道与 TLS**：`wsh-pair/1` 仍是 TLS 1.3 双向 Ed25519 自签证书，但配对认证校验器不要求证书已在 `trust.toml` / `hosts.toml` 中。双方必须调用 rustls 的 `verify_tls13_signature` 验证 `CertificateVerify`，并校验证书 `not_before ≤ 当前时间 < not_after`；禁止直接返回 `HandshakeSignatureValid::assertion()`。通过校验后，只从已认证证书导出 `client_spki_sha256` / `server_spki_sha256`（各 32 字节），不得信任帧内自声明身份。
- **期望 SPKI**：R6 客户端必须经本地 `hosts.pair_cpace` 必填携带发现得到的 `spki_prefix`（`server_spki_sha256` 前 8 字节的 16 位小写十六进制）。客户端在发出 `pair_start` 前比较完整 `server_spki_sha256` 的前缀；不符立即断开并返回 `pinned_key_mismatch`。`wsh-pair/1` 帧内不重复传递该前缀，避免把发现提示误当作认证身份。
- **配对码**：服务端仅经本地 UDS `trust.pair_open` 用 CSPRNG 生成 8 字符无歧义 base32 子集码，字母表精确为 `23456789ABCDEFGHJKMNPQRSTUVWXYZ`（31 个符号）；规范化时仅忽略大小写与连字符 `-`，其他字符（含 `0` / `1` / `I` / `L` / `O`）一律拒绝，结果必须为 8 字符大写。UI 可按 `XXXX-XXXX` 展示，但 CPace 口令是规范化后的 8 字节 ASCII。配对码、ISK 与中间密钥严禁入日志、诊断或仓库（规则 8）。
- **帧与顺序**：配对连接只允许一条客户端发起的双向流。每帧仍为 `[u32be][CBOR map]`，上限 1 MiB，顶层必须含文本 `type`，定长容器、深度 ≤ 32；不执行 `client_hello` / `server_hello`。每次尝试使用全新随机 nonce 与 CPace 消息，禁止跨连接重放。

| 顺序 | 方向 | `type` | 其余字段与约束 |
|---|---|---|---|
| 1 | C→S | `pair_start` | `{ client_nonce: bytes(16) }`；nonce 必须为密码学随机新值 |
| 2 | S→C | `pair_challenge` | `{ server_nonce: bytes(16), server_msg: bytes(32), remaining_attempts: u8, expires_in_s: u32 }`；`server_msg` 是 Ristretto255 压缩群元素，`remaining_attempts` 为当前剩余次数（新窗口初始为 3），`expires_in_s` 为窗口剩余整秒（向上取整） |
| 2（拒绝） | S→C | `pair_reject` | `{ code, message, remaining_attempts? }`；`code` 只取 `invalid_params` / `pin_rejected` / `pair_locked` / `pair_window_closed`。可代替 `pair_challenge`，也可在 `pair_response` 校验失败时发送；对本次尝试是终止帧，`message` 不得含配对码或密钥 |
| 3 | C→S | `pair_response` | `{ client_msg: bytes(32), client_mac: bytes(32), client_label: string }`；`client_msg` 是 Ristretto255 压缩群元素，`client_label` 为 1..=128 字节、无控制字符的展示名 |
| 4 | S→C | `pair_finish` | `{ server_mac: bytes(32), os: "macos"\|"linux", hostname: string, listen_addrs: [string] }`；`hostname` 为无控制字符且不超过 255 字节的展示名，`listen_addrs` 为 0..=32 个合法 socket 地址。仅在 `client_mac` 校验成功、`trust.toml` 原子写入成功且窗口停止接受新连接后发送 |

- **CPace 派生**：严格采用 **`draft-irtf-cfrg-cpace-18`（2026-02）`CPaceRistretto255` Initiator-Responder 模式**（不是 RFC 9807；RFC 9807 是 OPAQUE）。`G.DSI = b"CPaceRistretto255"`、`G.DSI_ISK = b"CPaceRistretto255_ISK"`、`H = SHA-512`（`H.s_in_bytes = 128`）；`prepend_len` 为 LEB128 变长前缀，`lv_cat(*args)` 为依次 `prepend_len(arg)` 拼接。`generator_string(DSI, PRS, CI, sid, 128) = lv_cat(DSI, PRS, zero_bytes(max(0, 128 - 1 - len(prepend_len(PRS)) - len(prepend_len(DSI)))), CI, sid)`，`g = RistrettoPoint::from_uniform_bytes(SHA-512(generator_string))`。因服务端先发 `server_msg`、客户端后发 `client_msg`，CPace Initiator（Party A）= 服务端（`Ya = server_msg`），CPace Responder（Party B）= 客户端（`Yb = client_msg`）。协议输入精确定义为：
  - `PRS` = 规范化 8 字节 ASCII 配对码；
  - `sid = b"wsh-pair-sid-v1" || client_nonce || server_nonce`；
  - `CI = lv_cat(b"wsh-pair-ci-v1", server_spki_sha256, client_spki_sha256)`；
  - `ADa = b"wsh-pair-ada-v1" || server_spki_sha256 || server_nonce`；
  - `ADb = b"wsh-pair-adb-v1" || client_spki_sha256 || client_nonce`。
  双方校验对端群元素合法且非单位元，计算 `K = encode(ya * decode(Yb)) = encode(yb * decode(Ya))`，并拒绝 `K == identity`。`transcript_ir(Ya, ADa, Yb, ADb) = lv_cat(Ya, ADa) || lv_cat(Yb, ADb)`；`ISK = SHA-512(lv_cat(b"CPaceRistretto255_ISK", sid, K) || transcript_ir(Ya, ADa, Yb, ADb))`，输出完整 64 字节，内存以 `Zeroizing` 托管。
- **双向确认**：`confirm_key = blake3::derive_key("wsh-pair-confirm-key-v1", &ISK)`（32 字节，`Zeroizing`）；`confirm_transcript = b"wsh-pair-transcript-v1" || b"wsh-pair-context-v1" || client_spki_sha256 || server_spki_sha256 || client_nonce || server_nonce || server_msg || client_msg || u32be(client_label_len) || client_label`。`client_mac = BLAKE3-keyed(confirm_key, b"wsh-pair-client-confirm" || confirm_transcript)`、`server_mac = BLAKE3-keyed(confirm_key, b"wsh-pair-server-confirm" || confirm_transcript)`，输出均为 32 字节；校验必须常量时间。`client_label` 取 agent 本机主机名（净化后），不可用时使用 `Windows`。客户端须先验证 `server_mac`，再把完整 `server_spki_sha256` 锚定进 `hosts.toml`。
- **失败与窗口状态机**：服务端校验 `client_mac` 失败时失败计数 +1；剩余 2 / 1 次时返回 `pair_reject { code: "pin_rejected", remaining_attempts: 2\|1, message }`，窗口在 TTL 内保持打开，客户端可用新连接重试；第 3 次失败立即关闭窗口与全部在途配对连接，并返回 `pair_reject { code: "pair_locked", remaining_attempts: 0, message }`。成功或 TTL 到期同样自动关闭窗口；已关闭窗口上的新尝试返回 `pair_window_closed`。`pair_locked` 只锁当前窗口，新的本机 `trust.pair_open` 会生成新配对码并将计数重置为 3。同一时间至多一个窗口，已有窗口时 `trust.pair_open` 返回 `pair_busy`。成功时先停止接受新配对连接、原子写入 `trust.toml`，再允许当前已认证连接发送 `pair_finish`，最后关闭该连接。
- **本地边界**：配对窗口只能由服务端本机 UDS 的 `trust.pair_open` 打开，远端 QUIC 一律拒绝；`trust.pair_close` 可提前关闭。`pair_finish` 的 `os` / `hostname` / `listen_addrs` 是只读、非认证的展示与初始配置参考；最终身份、能力与端点仍以常规 `wsh/1` 控制连接为准。
- **资源与窗口隔离**：配对连接使用独立于已信任控制 / 数据连接槽位的至多 4 条在途配额。窗口关闭时最多等首条流 2 秒以发送 `pair_window_closed` 后关闭；窗口打开时整次交互截止时间为 `min(window_remaining_ttl, 15s)`。每个窗口分配单调递增 `window_id`；成功提交只关闭同 `window_id` 的其它连接，绝不关闭正在发送 `pair_finish` 的已验证连接，旧连接退出也不得影响新窗口。信任提交（原子写盘与运行时 TrustStore 刷新）在独立任务中顺序完成，外层连接超时只能停止等待结果 / 发送 `pair_finish`，不能取消已开始的提交。

### 1.3 RPC 与事件目录

| 类别 | 方法 / 事件 | 方向 | 语义与约束 |
|---|---|---|---|
| 自检 | `host.info` / `host.privacy_status` | C→S | OS 版本、Sunshine 状态。macOS 额外返回：Sunshine 的屏幕录制、辅助功能、系统录音 TCC 状态，以及 ws-daemon 的剪贴板访问策略（`NSPasteboard.accessBehavior`）；Linux 额外返回：`i2c` 权限、`gsd-power` 挂起设置（当前用户与 `gdm` 两侧分开报）、GDM 自动登录、Sunshine `setcap` 状态。字段与取值见 § 1.5 |
| 自检 | `host.network_interfaces` | C→S | 列出远端接口，**含网桥成员关系**（如 `bridge0: [en0 wired, en7 usb_ethernet, en2..en4 thunderbolt]`）与监听状态，`kind` 取值见 § 1.5；只作为提示，客户端最终仍按本机出口网卡判定 |
| 显示 | `display.list` | C→S | `edid_hash?`、`uuid?`、`connector?`、`hpd`、`ddc_capable`、`is_virtual`（是否为本项目创建的虚拟屏；其他虚拟屏不列出）。没有 EDID 的显示器省略 `edid_hash`，平台给不出的 `uuid` / `connector` 省略，见 § 1.5 |
| 显示 | `display.read_vcp` | C→S | `{ edid_hash, code }` → `{ value, max }`；用于推导 owner，可靠性由该输入的 `vcp_readback` 标注（`active_only`：本机是当前源时可靠，读失败即判定本机不是当前源；`unreliable`：不参与推导）。实测：XMI27A1 上 Windows（E13）为 `active_only`（非当前源时报 `ERROR_GRAPHICS_DDCCI_INVALID_MESSAGE_COMMAND`）；Mac HDMI（2026-12-01 现场实测，`ws-daemon` 自实现的 IOAVService）为 `active_only`（当前源返回 `17`，非当前源校验应答失败报 `invalid DDC reply`；历史说明：E13 经 `m1ddc` 测得随机值，推测原因是 `m1ddc` 未校验应答，未验证） |
| 显示 | `display.set_vcp` | C→S | `{ edid_hash, code, value, expected_owner, switch_cooldown_s? }`。`expected_owner` 是客户端推导出的当前视频源主机的 `host_id`（SPKI 哈希的 64 位小写十六进制，规则 4；不是 `hosts.toml` 的 `id`）。服务端先比较再设置：只在 `expected_owner` 等于本机 `host_id` 时继续，否则返回 `cas_mismatch`、不碰总线；再执行冷却时间，时长取请求里的 `switch_cooldown_s`（客户端从 `displays.toml` 对应 monitor 带上），省略为 4 s；**幂等**。**写入返回成功不代表生效**（E13：非当前源的 `SetVCPFeature` 返回成功、被显示器静默丢弃），切换结果以 `active_only` 输入的读回确认 |
| 显示 | `display.ensure_capture_target` | C→S | mac：`{ target: physical\|virtual }`，**幂等**。`physical`（默认）：确保没有本项目创建的虚拟屏、Sunshine 不设 `output_name`；`virtual`（仅当该输入 `hpd_on_switch_away = "dropped"`）：确保虚拟屏存在（**不设为主显示器**），把它当前的 `CGDirectDisplayID` 写入 `output_name` 并重启 Sunshine，再从 Sunshine 日志确认选中的就是该编号（指向不存在的编号时 Sunshine 静默改采物理屏，E2）。返回 `{ target, display_id }`。只在 Sunshine 托管已生效时提供（§ 3.4「Sunshine 托管」）；未生效时 ServerHello 不声明 `virtual_display`，本方法返回 `not_supported`，不碰 `sunshine.conf`、不重启 Sunshine |
| 电源 | `policy.report_master_state` | C→S | `{ state: awake\|idle\|sleeping\|lid_closed }`；只能尽力投递，以租约过期为准 |
| 电源 | `policy.exec_action` | C→S | `{ action: display_wake\|display_sleep\|custom_hook, hook_name? }`；`custom_hook` 必须为 `at_most_once`。`display_sleep` 仅当服务端 `daemon.toml` 的 `power.allow_remote_display_sleep = true` 时执行，否则返回 `not_supported`、不碰电源；`display_wake` 不受该开关约束（唤醒没有安全成本，主控端解锁 / 到位时必须能唤醒） |
| Sunshine | `sunshine.status` | C→S | 版本、运行状态、会话数、编码器、采集后端（AVFoundation / SCK / KMS / NvFBC / wlr / X11）；字段与取值见 § 1.5 |
| Sunshine | `sunshine.pair_begin` | C→S | `{ pin, client_name, timeout_s ≤ 30 }`：服务端轮询 `GET /api/pin`，要求**恰好一个**待配对会话的 `address` 属于发起方主控端（同一已认证 `host_id`）全部已认证控制连接（Active 与 Standby，不限于发起本次调用的那条连接）的对端地址（只比较 IP，IPv4 映射的 IPv6 地址按 IPv4 比较），再 `POST /api/pin {pairing_id, pin, name: client_name}`；没有或多于一个时失败，不做猜测。**名称不参与匹配**（E5：moonlight-qt 固定上报 `roth`）。发现阶段（轮询间隔与进行中的 `GET` 都算）以 `timeout_s` 为截止，`POST` 只在截止前开始。失败、超时或取消时立即 `DELETE /api/pin` 清理该会话（moonlight 放弃后 Sunshine 仍会保留到 5 分钟过期）；在发现阶段被取消或到截止时，还没有确认匹配的会话，此时再做一次有界的 `GET /api/pin`，对属于发起方的会话同样 `DELETE`。PIN 错误时 `POST /api/pin` 要等约 `ping_timeout` 才返回 `false`。服务端同一时刻只处理一个 `pair_begin`（不论来自哪个主控端；同一 `request_id` 的重发由去重缓存合并，不算新请求），已有在途配对时返回 `pair_busy`；被 `sunshine.pair_cancel` 取消时返回 `pair_cancelled`。`pairing_id` 只在 daemon 内部使用，不出现在线协议中（规则 8） |
| Sunshine | `sunshine.pair_cancel` | C→S | `{}`：取消同一主控端（同一已认证 `host_id`，不要求同一条连接：信道切换后取消可能走另一条连接）当前在途的 `pair_begin`，由该 `pair_begin` 负责 `DELETE /api/pin` 清理并以 `pair_cancelled` 结束；没有在途配对、或在途配对属于其他主控端时直接成功，不影响它 |
| Sunshine | `sunshine.end_session` | C→S | **仅用户显式“结束串流会话”时调用**（`POST /api/apps/close`）；切流路径禁止使用。Sunshine 回 `status: false`（未结束）时返回 `internal`，不报成功 |
| 会话 | `session.ping` | C→S | `{}` → `{}`；由 `ws-core` 框架直接应答，不进去重缓存、不交给业务处理器；用于升档探测与被提升 Standby 的 Active 保活 |
| 剪贴板 | `clipboard.offer` | C→S（仅 Win→Mac） | 只含元数据：`{ offer_id, origin, seq, kind, mimes, total_bytes, entries[{name, size, mtime}], image?{w, h} }`；**不预先计算内容哈希**；R5 文本 / 图片成功结果携带一次性 `ticket` 与 TTL，Mac→Win 方向改用 `event.clip_offer` + `clipboard.pull`；R6 增加 `kind = "file"` 与 `offset` 断点续传，详见「R5 文本 / 图片剪贴板」与「R6 文件剪贴板」 |
| 剪贴板 | `clipboard.pull` | C→S（仅 Win→Mac） | 对 `event.clip_offer` 公告的 Mac→Win offer 申请一次性 `ticket`（TTL 60s，绑定 `offer_id`、已认证对端 SPKI、当前控制会话；R6 文件还绑定 `offset`）→ 在数据连接上传输，按分片用 BLAKE3 校验；不发送反向 RPC，R6 文件按需拉取与断点续传规则见「R6 文件剪贴板」 |
| 事件 | `event.display_changed` / `event.owner_changed` / `event.health_changed` / `event.clip_offer` | S→C | 带会话序号 `seq`，可重放。`owner_changed`：服务端不推导 owner（由主控端汇总各端 `display.read_vcp` 统一推导），只在某 `edid_hash` 出现、消失、HPD 变化，或本机实际写了 `0x60` 时发 `{ edid_hash }`，省略 `owner` 表示请主控端重新推导。`health_changed` 表示服务端整体健康：任一主控端（按 `host_id`，以它最近续租的会话为准，旧会话的到期不计）的 `presence_lease` 过期即 `degraded`（`message = "presence lease expired"`），全部恢复即 `healthy`（`message = "presence lease renewed"`）；撤销某主控端的信任（`trust remove`）时移除它的租约与主控状态记录，此后它的续租与到期都不再计入，移除后整体恢复即 `healthy`（`message = "presence lease removed"`）；只在整体状态翻转时发 |
| 本地 | `event.hosts_changed` | agent 内部 | 注册表变更后通知 Host Actor 做差量协调 |

### 1.4 会话、顺序与幂等（审计 C1）
- **会话**：首次连接时服务端分配一个 128 位 `session_id`；断线后保留 10 分钟，期间换任何端点重连都能恢复同一会话。`session_id` 只对同一已认证 `host_id` 有效；无 `resume`、会话未知 / 过期 / 属于其他 host_id → 新建会话，`resume_result = snapshot_required` 并先推 `state_snapshot`。有效 `resume` 且缺失区间 `(last_event_seq, 当前 seq]` 为空或全部在环内 → `replayed` 并按序补发；否则（含 `last_event_seq > 当前 seq`）→ `snapshot_required` + `state_snapshot`。`state_snapshot.seq` 为推送时当前 seq，之后只发更大 seq。只有首条连接可以不带 `resume` 发 Hello；同一 Channel 的其他连接要等拿到 `session_id`、并且首份 `state_snapshot`（基线）已经送达后再 Hello。基线送达前，客户端不交付事件、不推进 `last_event_seq`；首条连接在送达基线前失效时，客户端丢弃该 `session_id`，下一条连接不带 `resume` 重新 Hello（新会话，服务端先推 `state_snapshot`）；客户端已放弃的连接尝试（例如 Hello 进行中出口失效）即使随后握手成功，也按同样方式处理，不采用它拿到的 `session_id`。Standby 也完成 Hello 并挂接同一会话；事件发往全部挂接连接，客户端按 seq 去重；RPC（`session.ping` 除外）与 `presence_lease` 只走 Active。
- **事件序号**：服务端事件带会话内单调递增的 `seq`；服务端保留重放环（最近 1024 条或 120 秒）。客户端重连时携带 `last_event_seq`：在环内就补发缺失事件；超出范围就返回 `snapshot_required`，并推送全量 `state_snapshot`。
- **RPC 幂等**：每个请求带 128 位随机 `request_id`。服务端去重缓存按会话隔离，保存“请求 → 结果”（最多 4096 条，保留 10 分钟）。重复 `request_id` 在原请求仍执行中时等待同一结果，不再执行；同一 `request_id` 换 method → `invalid_params`。处理器执行不随连接断开而取消。
- **两类投递语义**：
  - 默认 `at_least_once`：方法本身必须幂等，如 `set_vcp`（带 CAS）、`display_wake`、`display_sleep`；
  - `at_most_once`：用于 `custom_hook` 这类不可重复执行的操作。服务端执行前先落账；若响应丢失，客户端得到 `unknown_outcome`，由 UI 提示用户，**不会自动重试**。
- **切换连接时**：Active **失效**导致的切换，`at_least_once` 在途请求用原 `request_id` 在新 Active 重发；`at_most_once` 在途请求本地立即以 `unknown_outcome` 结束且不重发。**升档**（原 Active 仍健康、转为 Standby）时，已发出的请求继续在原连接上等响应，不按失效处理；该连接之后若关闭，其上仍在等待的请求同样按失效处理（`at_least_once` 用原 `request_id` 在当前 Active 重发，`at_most_once` 以 `unknown_outcome` 结束）。


### 1.5 载荷字段

`request` 信封字段为 `request_id`（16 字节）、`delivery`（`at_least_once` 缺省 / `at_most_once`）、`method`、`params`；`request_id` 与 `delivery` 不重复出现在 params 中。`response` 信封字段为 `request_id`、`method`，且 `result` 与 `error` 恰有一个。`error` 形状为 `{ code, message }`。服务端能解析出信封的 `request_id` 与 `method`、但 `params` 缺失或类型 / 取值不合法时，回 `invalid_params`，Stream 0 继续读下一帧；信封本身无法解析（缺 `request_id` / `method`、顶层键数量超过上限 **32**（含 `type` 与所有已知 / 未知键；读取 map 长度后即拒绝，不分配或写入去重表）、任一顶层键重复（含未知键），或字段类型错误，含 `delivery`）按 § 1.1 关闭连接；没通过 § 1.1 结构检查（截断、深度超限、indefinite 长度）的帧不做信封辨认，同样关闭连接。响应编码后不合法、成功结果的类型与 `method` 不符，或超过 1 MiB 帧上限时，服务端改回同 `request_id`、同 `method` 的 `internal` 错误；Stream 0 写入失败按 § 1.1 关闭连接。

| 方法 | params | result |
|---|---|---|
| `host.info` | `{}` | `{ os, os_version, arch, hostname, sunshine }`；`sunshine` 可省略 |
| `host.privacy_status` | `{}` | `{ mac?, linux?, allow_remote_display_sleep? }`；mac 子项为 `sunshine_screen_recording` / `sunshine_accessibility` / `sunshine_system_audio` / `clipboard_access_policy`，Linux 子项为 `i2c_permission` / `gsd_power_suspend_user` / `gsd_power_suspend_gdm` / `gdm_autologin_enabled` / `sunshine_setcap`；查不到的分项省略 |
| `host.network_interfaces` | `{}` | `{ interfaces: [{ name, addrs, kind: bridge\|wired\|wifi\|usb_ethernet\|thunderbolt\|virtual\|other, bridge_members, listening? }] }` |
| `display.list` | `{}` | `{ displays: [{ edid_hash?, uuid?, connector?, hpd, ddc_capable, is_virtual }] }` |
| `display.read_vcp` | `{ edid_hash, code }` | `{ value, max }` |
| `display.set_vcp` | `{ edid_hash, code, value, expected_owner, switch_cooldown_s? }`（`switch_cooldown_s` 省略为 4） | `{}` |
| `display.ensure_capture_target` | `{ target: physical\|virtual }` | `{ target, display_id }` |
| `policy.report_master_state` | `{ state: awake\|idle\|sleeping\|lid_closed }` | `{}` |
| `policy.exec_action` | `{ action: display_wake\|display_sleep\|custom_hook, hook_name? }` | `{}` |
| `sunshine.status` | `{}` | `{ version?, running, sessions, encoder?, capture_backend?: avfoundation\|sck\|kms\|nvfbc\|wlr\|x11 }` |
| `sunshine.pair_begin` | `{ pin, client_name, timeout_s }`（`timeout_s ≤ 30`） | `{}` |
| `sunshine.pair_cancel` | `{}` | `{}` |
| `sunshine.end_session` | `{}` | `{}` |
| `clipboard.offer` | `{ offer_id, origin, seq, kind, mimes, total_bytes, entries[{name,size,mtime}], image?{w,h} }` | `{ ticket?, expires_in_s?, offset? }` |
| `session.ping` | `{}` | `{}`（框架直接应答，不进去重缓存，用于升档探测与被提升 Standby 的 Active 保活） |
| `clipboard.pull` | `{ offer_id, offset?: u64 }`（`offset` 缺省 0，仅 R6 文件允许） | `{ ticket, expires_in_s }` |

结果字段的取值与语义：
- `host.info`：`os` 取 `macos` / `linux`；`arch` 取 Rust `std::env::consts::ARCH`（如 `aarch64` / `x86_64`）；`hostname` 为本机主机名。
- `host.privacy_status` 的 `mac`：
  - `sunshine_screen_recording` / `sunshine_accessibility` / `sunshine_system_audio` 取 `granted | denied | not_determined | on_use`，来自 Sunshine 的 `/api/permissions`；`on_use` 表示首次使用时才由系统询问。
  - `clipboard_access_policy` 取 `default | ask | always_allow | always_deny`，即本进程的 `NSPasteboard.accessBehavior`。
- `host.privacy_status` 的 `allow_remote_display_sleep`：可选布尔值，表示 macOS / Linux daemon 当前已加载的 `[power].allow_remote_display_sleep` 设置；省略或查询超时一律不得当作已授权。它只报告设置，绝不修改设置，也不执行任何电源动作。
- `host.privacy_status` 的 `linux`（均为布尔）：
  - `i2c_permission`：当前进程能以读写方式打开至少一个 `/dev/i2c-*`（组成员或 uaccess ACL 均可）。
  - `gsd_power_suspend_user` / `gsd_power_suspend_gdm`：当前用户 / `gdm` 用户一侧，`org.gnome.settings-daemon.plugins.power` 的 `sleep-inactive-ac-type` 或 `sleep-inactive-battery-type` 任一不为 `nothing` 即为 true。
  - `sunshine_setcap`：Sunshine 可执行文件的 permitted 能力集含 `cap_sys_admin`。
- `host.network_interfaces`：`kind` 取 `bridge | wired | wifi | usb_ethernet | thunderbolt | virtual | other`，分不出类别的接口报 `other`。
- `display.list`：`is_virtual` 只标本项目创建的虚拟屏，其他虚拟屏（AirPlay、随航等：没有 EDID、不能 DDC，与 owner 推导无关）不列出。没有 EDID 的显示器（含本项目的虚拟屏）省略 `edid_hash`（§ 3.2）；平台给不出时省略 `uuid`（如 Linux DRM 没有显示器 UUID）与 `connector`（如 macOS 只在能确定是 HDMI 时给出）。`display_changed` 事件的 `displays` 与此相同。
- `sunshine.status`：`running` 表示 Sunshine 管理 API 可达；`encoder` 是当前一次启动日志里探测到的编码器，多个用 `, ` 连接；`version` / `encoder` / `capture_backend` 未知时（如 Sunshine 未运行、日志读不到）省略。`sessions` 是从当前一次启动的 Sunshine 日志推导的值（最近一次 `active sessions: N` 减去其后的断开数），只供显示、不作决策依据：它可能滞后于实际，被 Sunshine 静默回收的会话仍会计入（E4）；读不到当前一次启动的日志时为 0。

事件 payload 编码为 `event { seq, event, data }`；`event` 文本不带 `event.` 前缀：`display_changed` 的 data 为 `{ displays }`，`owner_changed` 为 `{ edid_hash, owner? }`，`health_changed` 为 `{ status, message? }`，`clip_offer` 为 `clipboard.offer` 的 params。控制连接的 `state_snapshot` payload 为 `{ seq, state }`。`state` 是 CBOR map（文本 key）：`{ displays?, health: { status: healthy|degraded, message? }, lease: none|active|expired, master_state?: awake|idle|sleeping|lid_closed, capture_target?: { target: physical|virtual, display_id } }`。它是服务端缓存的只读视图，生成时不做 DDC / Sunshine I/O：`displays` 与 `display.list` 的结果同形；daemon 先完成启动时的首次显示器枚举，再开始接受控制连接；首次枚举失败、且之后还没有一次成功刷新时省略 `displays`（不是空数组，主控端应改调 `display.list`），之后第一次成功刷新照常发 `display_changed`；`health` 与 `event.health_changed` 同义；`lease` 与 `master_state` 指本连接对端主控端（按 `host_id`）的租约状态与最近一次上报的主控状态，从未续租为 `none`，从未上报则省略 `master_state`；`capture_target` 只在 mac、且本进程确认过采集目标后出现，`display_id` 与 `display.ensure_capture_target` 的返回值相同；最近一次 `display.ensure_capture_target` 失败后省略（实际采集目标此时未知），直到再次确认成功。`presence_lease` 的 payload 为 `{ ttl_ms }`；续租间隔由信道参数表的 `lease_renew_s` 决定。

#### R5 文本 / 图片剪贴板

- Windows 发 `clipboard.offer`，成功结果增加 `ticket?`（32 随机字节的 64 位小写十六进制）与 `expires_in_s?`（60）；通过校验的 Win→Mac offer 两者齐备。Mac 发 `event.clip_offer`；Windows 用 `clipboard.pull { offer_id }` 取得 Mac→Win 同形票据（两个字段必有）。R5 不发送反向 RPC；文件保持保留、不实现。`origin` 只校验协议方向，不用于身份；接收端按已认证 SPKI 和当前控制会话绑定票据。Mac 仅向已指定且仍受信、已声明能力的对端会话推送 offer；没有授权不读正文。旧 offer 在剪贴板变化后作废，不能因重放触发过时写入。
- `seq` 为来源端当前会话/进程生命周期内单调递增、非零序号；重放不得重复写入。文本只接受 `kind=text, mimes=["text/plain;charset=utf-8"]`、规范 UTF-8、无 NUL、`1..=1048576` 字节；图片只接受 `kind=image, mimes=["image/png"]`、`1..=15728640` 编码字节；`image={w,h}` 非零且单边不得超过 16384，实际 PNG 头部尺寸必须完全一致，且像素数不得超过 100000000、目标本机配置及解码资源上限。二者 `entries=[]`，文本省略 `image`；不支持多 MIME / 文件。公告只带元数据，不携带正文或摘要。
- `wsh-data/1` 与当前 Active 相同目标地址／本机出口，独立 mTLS 连接。Windows 始终发起双向流，先写固定 `TicketHeader = offer_id[16] || ticket[32]`（原始字节，无长度前缀）。daemon 验证身份、方向、offer/当前会话与票据 TTL，并原子兑换（一次；检查失败不得消耗其他身份的票据）。然后来源端写若干 `Chunk = len:u32be || blake3[32] || raw[len]`，每片 `1..=262144`、累计恰等于 `total_bytes` 后 FIN，不允许额外字节，不压缩。接收端须验证所有分片、内容类型、会话仍授权、剪贴板未被更新的写入前置条件，才写 OS（macOS 公开 `NSPasteboard` API 不支持以 `changeCount` 为条件的原子替换，且禁止使用私有 API；macOS daemon 在主线程临写前复核 `changeCount` 并执行最佳努力 `clearContents` + `writeObjects`，并发本机复制下不宣称原子性、亦不保证 `clearContents` 后写失败时保留原内容——所有者 2026-12-03 裁定接受）；成功才写单字节 `0x00` 后 FIN，失败停止/复位，不发成功确认。两向各限一个在途正文，连接/帧/传输均有截止时间；R5 一次传输用一条按需连接，完成即关闭，不续传（文件的连接复用/offset 留 R6）。数据连接或授权失效不重发正文。控制帧格式与 1 MiB 上限不变。
- 三层防回环：认证源序号去重；本机窗口 / OS 变更序号和私有来源标记（`dev.workstationhub.clipboard.origin`）；对实际剪贴板表示的 `(MIME, 长度, BLAKE3)` 做有界近期写入去重（不做像素哈希）。文件表示另按有序 `(sanitized_name, size, dev, ino, mtime)` 元数据指纹防回环，且只读本地元数据、不读正文，以区分同一缓存文件被其它应用重建 URL 与另一目录的同名同大小文件。不转发远端入站内容。任一敏感格式先拒绝再读正文；不把剪贴板内容、票据写入日志、诊断或磁盘。关闭设置或身份撤销时取消在途并拒绝晚到写入。
- `host.privacy_status` 的剪贴板专项字段报告形状与取值不变；macOS 只在 `clipboard_access_policy = always_allow` 时读取剪贴板正文，避免无头会话触发系统授权弹窗。
- 平台转换资源上限：Windows 侧 DIB 解码内存预算 32 MiB（`MAX_DIB_BYTES`），CF_DIBV5 输出按 `124 + w*h*4` 精确分配、超限在分配前拒绝；macOS 侧 TIFF 输入编码不超过 4 MiB、解码像素不超过 2,097,152、位深 ≥16 按元数据在转换前拒绝，转换输出不超过 8 MiB。macOS 平台的 PNG 采样及入向正文上限均为 8 MiB（`MAX_MAC_PNG_BYTES`，线协议上限 15 MiB 不变）；入向按 offer 的 `total_bytes` 拒绝超限项，不出票、不接收正文。收到正文后将其原缓冲移交 `NSData`，避免 Rust 到 AppKit 再复制整份内容；序号偏离时先丢弃旧缓存正文再采样新内容。
- 错误映射：同步关闭、平台不支持或超出 R5 范围（含文件）用 `not_supported`；类型、尺寸或元数据不合法用 `invalid_params`；offer 缺失 / 过期、票据已消费或过期用 `ticket_expired`；超时用 `timeout`，其余未分类失败用 `internal`。

#### R6 文件剪贴板

- **平台与 MIME**：R6 起文件不再保留；仅 Windows ↔ macOS（D4），Linux 既不宣告 `clipboard` 能力，也对文件 offer / pull 返回 `not_supported`。文件 offer 的 `kind` 精确为 `"file"`，`mimes` 必须精确等于 `["application/x-wsh-files"]`；`text/uri-list` 可作为落盘后 macOS OS 剪贴板的附加表示，但不是线协议 offer MIME。`image` 必须省略。文本 / 图片仍完整适用上一节 R5 规则。
- **offer 元数据**：`clipboard.offer`（Win→Mac）与 `event.clip_offer`（Mac→Win）的 `entries` 为 1..=64 项，每项 `{ name: string, size: u64, mtime: i64 }`，`mtime` 为 Unix 毫秒；仅允许普通文件，目录、符号链接、硬链接、重解析点与特殊文件一律拒绝。`total_bytes` 必须精确等于所有 `entry.size` 之和且 `≤ 2147483648`（2 GiB，与缓存 LRU 上限一致）。公告只带元数据，不预先计算内容哈希，也不携带本地绝对路径。来源端在公告时与每次读取前都重新核验文件类型、身份和元数据；发生变化即终止，不发送混合版本的内容。
- **按需拉取与票据**：文件默认按需拉取，控制连接 Stream 0 保持严格 C→S 请求/响应模型（**不发送反向 RPC**）。
  - **Mac→Win**：Mac 发出 `event.clip_offer`；Windows 记入待拉取列表，由本地 `clipboard.pull`（或开启 `auto_fetch_files` 且满足 ≤ 8 MiB 条件时自动）发起 C→S `clipboard.pull { offer_id, offset? }`。`offset` 缺省 0、仅文件允许，且必须 `≤ total_bytes`；Mac 校验后把 `offer_id`、已认证对端 SPKI、当前会话、`offset`、60 s TTL 与一次性消费标记绑定进 32 字节 ticket 返回。文本 / 图片携带 `offset` 键即 `invalid_params`。
  - **Win→Mac**：Windows 发出 C→S `clipboard.offer`。仅当 Mac 端 `daemon.toml` 已启用 `clipboard.auto_fetch_files = true` 且满足普通文件与 `≤ auto_fetch_max_bytes`（≤ 8 MiB）条件时，Mac 才在 `clipboard.offer` 响应中返回 `{ ticket, expires_in_s, offset? }`（若已有同一 `offer_id` 的已校验 `.part` 前缀则通过 `offset` 指示续传偏移，否则省略或为 0），Windows 随即在 `wsh-data/1` 推送；未开启自动落盘或超限时，Mac 省略 `ticket`（按需不拉取）。
- **数据流与断点续传**：`wsh-data/1` 的 `TicketHeader` 保持 R5 的 48 字节固定格式 `offer_id[16] || ticket[32]`，不因 `offset` 改变。Windows 始终是数据连接发起方；来源端从 ticket 绑定的全局字节 `offset` 开始，按 `entries` 顺序确定的拼接流发送第 `i` 个文件区间 `[sum_before, sum_before + entry.size)` 的原始字节。每片仍为 `Chunk = len:u32be || blake3[32] || raw[len]`，`blake3` 是且仅是 `raw` 的 32 字节 BLAKE3 摘要，`1 ≤ len ≤ 262144`，不压缩、不额外封装；分片可跨文件边界，接收端按全局区间拆分。总偏移恰等于 `total_bytes` 后来源端 FIN，不允许额外字节。接收端逐片校验 BLAKE3，并把已校验前缀写入 `clip-cache/<peer_spki_sha256>/<offer_id>/files/<sanitized_name>.part`；内部状态标记（`.offer-meta` / `.published` 等）留在 offer 目录根层，与用户文件名空间隔离。断点续传只能从跨文件连续、已校验的 `.part` 前缀长度发起，不得跳过空洞或把未校验尾部计入 `offset`。macOS 在 `<offer_dir>/.offer-meta` 持久化完整身份 `(peer_spki_sha256, offer_id, seq, total_bytes, entries[(name, size, mtime)])`；任何非零 `resume_offset` 返回前必须逐项核对，缺失或不一致时清空旧 `files/` 并从 0 开始。
- **原子落盘与发布**：全部文件接收并校验完成、逐文件写入来源标记后，分别将 `.part` 原子 rename 到 `files/` 内的净化最终文件名；全部落盘成功后才发布 OS 剪贴板：Windows 发布 `CF_HDROP` 并设置 `CanUploadToCloudClipboard = 0`，macOS 发布 `public.file-url` 并写入私有 origin 标记 `dev.workstationhub.clipboard.origin`。随后接收端写单字节 `0x00` 并 FIN；任一校验、写入、标记或 rename 失败都停止 / 复位连接，不发成功确认，不发布部分结果。缓存中已完成的最终文件可保留供剪贴板引用；`pending_files` 只包含净化展示元数据，不含本地绝对路径。
- **自动落盘（D6）**：目标主机的 `auto_fetch_files` 默认 `false`。仅当它为 `true`、`entries` 全部为普通文件、每个 `entry.size ≤ auto_fetch_max_bytes` 且 `total_bytes ≤ auto_fetch_max_bytes` 时才自动发起拉取；`auto_fetch_max_bytes ≤ 8388608`（8 MiB）。任一条件不满足即保持按需待拉取状态；目录永不自动拉取。
- **路径与文件名净化**：`name` 只能是单个文件名，拒绝空名、`.` / `..`、`/` / `\`、绝对路径、Windows 保留设备名（`CON` / `PRN` / `AUX` / `NUL` / `COM1..9` / `LPT1..9`，含带扩展名形式）、NTFS ADS `:`、非法字符 `<>:"|?*`、控制字符、尾点 / 尾空格与超长完整路径（含 `.part` 后缀；Windows 以 `MAX_PATH` 为上限）。同批次按大小写不敏感与 Unicode NFC 归一化后的键检查冲突，NFC/NFD 变体或仅大小写不同的名称整批拒绝，不静默改名。缓存根目录、offer 目录与目标文件均须拒绝符号链接、硬链接和重解析点；Unix 落地文件权限统一 `0600`，剥离对端权限位。
- **来源标记与缓存卫生**：Windows 接收文件写 `Zone.Identifier`（`ZoneId=3`），缓存位于 `%LOCALAPPDATA%\workstation-hub\clip-cache\`，避开 OneDrive；macOS 写 `com.apple.quarantine`。`clip-cache/` 权限 `0700`，macOS 设 `.metadata_never_index` 并排除 Time Machine；Windows 以当前用户 ACL 限制访问。启动、写入后与低频维护按 LRU 淘汰，缓存总量不超过 2 GiB 且文件最长保留 6 小时；活跃 `.part` 不参与被动淘汰。Windows 收到 `master_session_locked` 时立即取消在途文件传输并清空整个 `clip-cache/`。敏感条目（Windows `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory == 0`，macOS `org.nspasteboard.ConcealedType` / `TransientType`）一律在读取正文前拒绝，绝不部分同步。
- **错误映射**：Linux / 同步关闭 / 平台不支持用 `not_supported`；文件名、entries、MIME、`total_bytes`、`offset` 或文件类型不合法用 `invalid_params`；offer 缺失 / 过期或 ticket 已消费 / 过期用 `ticket_expired`；传输超时用 `timeout`；分片校验、落盘或来源标记失败用 `internal` 并复位数据流。配对错误另见 § 1.6。

### 1.6 错误码目录

| 错误码 | 语义 |
|---|---|
| `pinned_key_mismatch` | 对端证书 SPKI 与锚定身份不符 |
| `snapshot_required` | 事件重放环已覆盖不到请求的断点 |
| `unknown_outcome` | `at_most_once` 操作执行结果因连接中断而不可知 |
| `blocked_by_dependency` | 端点依赖的 `via_host` 不可用 |
| `not_reachable_from_here` | 本机没有能直达该端点的接口 |
| `unknown_hook` | 请求的自定义 hook 未注册 |
| `version_incompatible` | 双方 API revision 区间不相交 |
| `frame_too_large` | 帧长度为零或超过 1 MiB |
| `cas_mismatch` | `set_vcp` 的 `expected_owner` 不等于本机 `host_id`（本机不是客户端认定的当前视频源） |
| `cooldown_active` | 显示器切换冷却期尚未结束 |
| `unknown_method` | 方法名不在目录中 |
| `invalid_params` | 参数缺失、类型或取值不合法；含剪贴板类型、尺寸、文件名 / entries / `offset` 等元数据不合法 |
| `not_supported` | 对端未声明所需能力，或服务端不支持 / 未启用该操作（如平台不支持、显示器不支持 DDC 或该 VCP 码、`display_sleep` 被 `allow_remote_display_sleep = false` 关闭）；含剪贴板同步关闭、Linux 文件剪贴板等平台不支持操作。R5 范围外操作在 R5 返回此码；R6 文件仅在 Windows ↔ macOS 支持 |
| `local_only` | 特权方法只能从本地 `ws-local` 调用 |
| `pair_no_pending_session` | Sunshine 没有待配对会话 |
| `pair_ambiguous` | Sunshine 存在多个候选待配对会话 |
| `pin_rejected` | Sunshine 拒绝 PIN，或 CPace 配对码 / `client_mac` 校验失败；CPace 失败时 `remaining_attempts` 透出剩余次数 |
| `pair_cancelled` | `pair_begin` 被 `sunshine.pair_cancel` 取消 |
| `pair_busy` | 服务端已有另一个在途的 `pair_begin`，或已打开 CPace 配对窗口 |
| `pair_locked` | CPace 配对连续失败 3 次，窗口已立即关闭；`remaining_attempts = 0` |
| `pair_window_closed` | CPace 配对窗口已成功、过期或被 `trust.pair_close` 关闭 |
| `ticket_expired` | 数据传输 offer 缺失 / 过期，或 ticket 已消费 / 过期 |
| `timeout` | 操作超时 |
| `internal` | 未分类内部错误 |

---

## 二、信道管理（替代 Make-Before-Break）

### 2.1 端点分类与依赖
- **类型以运行时为准**：agent 对每个端点地址调用 `GetBestInterfaceEx`，读取出口网卡的 `MIB_IF_ROW2`（`Type`、`MediaType`、`PhysicalMediumType`、`Description`），得出 `usb4_tb | wired | wifi | other`。配置里的 `kind_hint` 只用于展示；与运行时结果不一致时给出告警。
- **`not_reachable_from_here`**：本机没有能直达该端点子网的接口（例如雷电线未插时，`10.0.0.0/24` 不在任何活动接口上）。这种情况直接跳过，不算故障。
- **`via_host` 依赖**：Arch 的雷电端点要经 Mac 的 `bridge0` 转发，因此声明 `via_host = "mac-mini-m4"`。Mac 的 Host Actor 报告下线时，该端点立刻判为 `blocked_by_dependency` 并降档，不必等超时。

### 2.2 状态机

```mermaid
stateDiagram-v2
    [*] --> Connecting
    Connecting --> Active: 首个成功者（初次建连按优先级错峰 250ms 并发握手）
    Active --> Active: 更高优先级端点连续 K=3 次探测通过且距上次切换 ≥8s（升档，原 Active 降为 Standby 或排空关闭）
    Active --> Active: 本机出口网卡下线 / 3s 未收到任何包 / via_host 下线 → 切换到 Standby（降档）
    Active --> Connecting: Active 失效，且没有可接任的 Standby
    Connecting --> Disconnected: 所有端点 not_reachable_from_here 或均失败
    Disconnected --> Connecting: 网卡变更通知 / 定时重试（指数退避，上限 30s）
```

- **Active**：优先级最高的健康端点，承载全部 RPC 与事件。
- **Standby**：次优健康端点上的一条预先建好的连接，每 5s 保活，不承载流量。降档就是把它直接升为 Active（只是切换一个指针，无需握手），随后在后台为下一个端点补建 Standby。没有可接任的 Standby 时（例如 Active 与 Standby 经同一 `via_host`，该主机下线时两者同时失效）回到 Connecting，立即向其余可达、未被阻断的端点发起连接，首个成功者成为 Active；正在退避的端点保持原定的重试时刻。
- **存活判定**：看该连接 UDP socket 最后一次收到数据报的时刻（任何包，包括 ACK）；`now − last_rx ≥ liveness_timeout_ms` 即降档。Standby 接任 Active 时，存活窗口从接任时刻起算（取 `last_rx` 与接任时刻中较晚者），并立即发一次 `session.ping`：Standby 按 5s 保活，接任时 `last_rx` 可能早已超过 3s。连接建立时记下出口网卡；之后出口变为 `not_reachable_from_here`，或出口网卡变化，都按「出口网卡下线」立即降档；只是换了出口网卡、目标仍可达且依赖可用的端点，旧连接关闭后立即重连，不按不可达跳过。Standby 槽位 = 已连接的、优先级最高的非 Active 端点；更高优先级端点恢复后接替低优先级 Standby，后者关闭。只有 Standby 优先级高于 Active 时才每 `probe_interval_ms` 发 `session.ping` 探测，单次超时同为 `probe_interval_ms`；连续 K 次成功且距上次切换（含首次进入 Active）≥ `promote_cooldown_s` 才升档，任一次失败计数清零。探测串行：上一次探测完成（成功或超时）后再隔 `probe_interval` 发下一次，同一时刻至多一个在途探测。失效降档不受 K / 冷却限制。

### 2.3 默认参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| `probe_interval_ms` | 1000 | 升档探测：QUIC 握手 + `Ping` RPC |
| `promote_k` | 3 | 连续通过次数（约 3s） |
| `promote_cooldown_s` | 8 | 距上次切换的最短间隔 |
| `keep_alive_ms`（Active） | 1000 | quinn keep-alive |
| `liveness_timeout_ms` | 3000 | Active 连接多久没收到任何包就降档 |
| `standby_keep_alive_ms` | 5000 | — |
| `lease_ttl_s` / `lease_renew_s` | 15 / 3 | `PresenceLease` |
| `connect_stagger_ms` | 250 | 并发握手错峰 |
| `connect_timeout_ms` | 3000 | 单次连接 / Hello 超时 |
| `backoff_initial_ms` / `backoff_max_ms` | 1000 / 30000 | 每次连接失败翻倍，Hello 成功后复位 |
| `max_idle_timeout_ms` | 15000 | 传输层兜底，Active / Standby 相同 |
| `rpc_timeout_ms` | 10000 | RPC 响应超时 |

**预期检测时延**：本机拔线（网卡下线事件）≤ 300ms；对端或中间 Mac 故障 ≤ 3s。QUIC 无法在两端地址同时改变时迁移连接，所以每个端点一条独立连接是必要的。

---

## 三、本地配置 Schema

配置文件与线协议相反：**拒绝未知字段与未知枚举值**（避免拼写错误被静默忽略）。除 `daemon.toml` 的 `[network]` 外，省略的配置节取保守缺省：功能关闭、`allow_remote_display_sleep = false`、`auto_fetch_files = false`、`auto_fetch_max_bytes = 8388608`；省略的字段：`displays.toml` 的 `switch_cooldown_s` 缺省 4（与 `display.set_vcp` 一致），`daemon.toml` `[display] virtual` 的 `hidpi` 缺省 true。校验规则包括：host / monitor / rule / endpoint id 与 priority 唯一；`via_host` 必须存在、指向另一台主机且无环；`ssh_bootstrap_target` 不得以 `-` 开头；socket 地址端口非 0、不得为未指定地址；`daemon.toml` 的 `listen` 非空且无重复项；Sunshine enforce 三项必须精确等于本文安全值；`sunshine.manage = true` 时，`admin_url` 必须为本轮固定端点 `https://127.0.0.1:47990`（末尾 `/` 可选，不含用户信息、路径或其他主机/端口），`manage = false` 时不校验 `admin_url`；`custom_hook` 的 delivery 必须为 `at_most_once`；`[display] virtual` 在 `hidpi = true` 时 `width` / `height` 必须为偶数；`trust.toml` 的 `spki_sha256` 必须是 64 位小写十六进制且在文件内唯一，`added_at` 必须是带时区的日期时间。

### 3.1 `hosts.toml`（主控端，`%APPDATA%\workstation-hub\`，唯一写者为 `ws-agent`）
手工修改由 agent 的文件监视发现，先做 Schema 校验：通过则热生效，失败则回滚并发出通知。

```toml
[[hosts]]
id = "mac-mini-m4"
label = "Mac mini M4"
os = "macos"
enabled = true
pinned_spki_sha256 = "…"            # 即 host_id，由 SSH 引导写入
ssh_bootstrap_target = "mac"        # ~/.ssh/config 别名

  [hosts.clipboard]
  enabled = false
  text = true
  image = true
  auto_fetch_files = false           # 默认按需拉取；仅 macOS 主机可设为 true
  auto_fetch_max_bytes = 8388608     # 1..=8388608（8 MiB）

  [[hosts.endpoints]]
  id = "tb"
  priority = 1
  addr = "10.0.0.2:7443"
  kind_hint = "usb4_tb"             # 仅提示；运行时按本机出口网卡判定
  bind_local_ip = "10.0.0.1"

  [[hosts.endpoints]]
  id = "lan"
  priority = 2
  addr = "192.168.100.169:7443"     # 与 10.0.0.2 同在 Mac bridge0 上
  kind_hint = "wired"

[[hosts]]
id = "arch-130"
label = "Arch Linux 130"
os = "linux"
enabled = true
pinned_spki_sha256 = "…"
ssh_bootstrap_target = "130"

  [[hosts.endpoints]]
  id = "tb"
  priority = 1
  addr = "10.0.0.3:7443"
  kind_hint = "usb4_tb"
  via_host = "mac-mini-m4"          # 雷电路径经 Mac bridge0 转发
  bind_local_ip = "10.0.0.1"

  [[hosts.endpoints]]
  id = "lan"
  priority = 2
  addr = "192.168.100.130:7443"
  kind_hint = "wifi"
```

**剪贴板主机选项**：`[hosts.clipboard]` 省略时取 `enabled = false`、`text = true`、`image = true`、`auto_fetch_files = false`、`auto_fetch_max_bytes = 8388608`；省略其中任一字段也按同一缺省补齐。`enabled` 是该对端的同步总开关，只能在 `os = "macos"` 的主机上为 `true`；Linux 主机为 `true` 时校验失败。`auto_fetch_files` 默认 `false`，仅 macOS 主机可为 `true`；Linux 主机为 `true` 时同样校验失败。`auto_fetch_max_bytes` 合法范围为 `1..=8388608`，即使 `auto_fetch_files = false` 也必须校验。CPace 创建的主机使用 `ssh_bootstrap_target = ""` 表示尚未配置 SSH 引导，该空值不参与 SSH 操作。`ws-agent` 的 Host 注册表以单台主机为粒度原子更新并落盘这组设置；任一字段校验失败则整组不生效，不出现部分应用。

### 3.2 `displays.toml`
```toml
[[monitors]]
id = "main-4k"
label = "工位主屏 4K"
mode = "shared_multi_input"         # master_attached | server_attached | shared_multi_input
edid_hash = "xmi27a1-…"
usb_hub_vid_pid = "VID_1A86&PID_8091"
auto_input_scan = true              # 信号丢失时显示器是否会自动切换输入（脑裂来源）；E2 ④ 确认：不串流时 Mac 熄屏，约 5s 后扫描到 USB-C
switch_cooldown_s = 4

  [[monitors.inputs]]
  host_id = "master-windows"
  port_label = "USB-C"
  vcp_code = 0x60
  vcp_value = 16
  vcp_readback = "active_only"      # active_only | unreliable（E13：按输入标注，不是整台显示器一个布尔值）
  hpd_on_switch_away = "kept"       # kept | dropped：显示器切走该输入后此主机是否仍看到 HPD；dropped 时 Mac 采集改用虚拟屏（D1 改裁）

  [[monitors.inputs]]
  host_id = "mac-mini-m4"
  port_label = "HDMI-1"
  vcp_code = 0x60
  vcp_value = 17
  vcp_readback = "active_only"      # 2026-12-01 现场实测：ws-daemon 自实现 IOAVService 校验应答，非当前源报 invalid DDC reply（E13 用 m1ddc 曾读到随机值）
  hpd_on_switch_away = "kept"       # E13 / E2：XMI27A1 切到 USB-C 后 Mac 的 HDMI 仍在线
```

**`edid_hash` 定义**（R2 交付物 A 初版，2026-12-01；R3 交付物 B1 修订，2026-12-02，裁定门 #3）：同一台物理显示器在各主机、各输入口上的跨端标识，`displays.toml`、`display.*` RPC 与 `owner_changed` 事件里的 `edid_hash` 都是这个值，算法由 `ws-proto::edid` 统一提供。
- **输入**：EDID 基本块（前 128 字节）。前 8 字节必须是 `00 FF FF FF FF FF FF 00`，否则该显示器没有 `edid_hash`。
- **身份摘要输入**：按顺序拼接：
  1. `edid[8..12]`（制造商 ID 2 字节 + 产品码 2 字节）；
  2. `edid[16..18]`（生产周 1 字节 + 生产年 1 字节）；
  3. 序列号分枝：按顺序检查 4 个 18 字节描述符槽（`54..72`、`72..90`、`90..108`、`108..126`），若存在头部 tag 为 `00 00 00 FF 00` 的显示器序列号描述符，且其 13 字节载荷 `block[5..18]` 截断至首个 `\n`（`0x0A`）或 `\0`（`0x00`）并去首尾 ASCII 空白后为非空可打印 ASCII（`0x20..=0x7E`），取首个匹配槽拼入 `b"ascii:" + trimmed_serial`；否则回退拼入 `b"bin:" + edid[12..16]`。
- **格式**：`<pnp><product>-<digest>`，全部小写 ASCII，共 24 字符，满足 `^[a-z]{3}[0-9a-f]{4}-[0-9a-f]{16}$`。
  - `pnp`：bytes 8–9 按大端读成 u16，自高位起每 5 位一个字母（1 → `a` … 26 → `z`），共 3 个字母；任一字母不在 1..26 内，则该显示器没有 `edid_hash`。
  - `product`：bytes 10–11 按小端读成 u16，写成 4 位十六进制。
  - `digest`：`SHA-256(身份摘要输入)` 的前 8 字节，写成 16 位十六进制。
  - 示例：XMI27A1（`pnp=xmi`、`product=27a1`、`week/year=0c23`、ASCII 序列号 `"5877500079568"`）在 Windows USB‑C 与 Mac HDMI 上均为 `xmi27a1-66a124b6238499cd`。
- **为什么不散列完整 EDID、也不直接散列 `EDID[8..18]`**：XMI27A1 不同输入口给出的完整 EDID 不同（E9：Windows USB‑C / DP 与 Mac HDMI 的扩展块不同），且 2026-12-02 实测显示其基本块 `EDID[12..16]` 亦因输入口而异（Windows USB‑C 为 `13 00 00 00`，Mac HDMI 为 `12 01 00 00`），而 `0xFF` ASCII 序列号描述符 `"5877500079568"` 两端逐字节一致。
- **没有 `edid_hash` 的显示器**：读不到 EDID 的显示器（虚拟屏、AirPlay），以及 EDID 头或制造商 ID 不合法的显示器。它们不参与 DDC 与 owner 推导。
- **重复**：两台同型号、序列号也相同（例如无 `0xFF` 描述符且二进制序列号为 0）的显示器会得到同一个 `edid_hash`。服务端遇到一个 `edid_hash` 对应多台显示器时直接拒绝，不做猜测。
- **跨主机一致实测验证（2026-12-02 已通过）**：ROG Windows USB‑C 与 Mac mini M4 HDMI 实测读出的 XMI27A1 基本块经上述算法均产出 `xmi27a1-66a124b6238499cd`。

### 3.3 `policies.toml`
```toml
[[rules]]
id = "usb-hub-switch-to-master"
trigger = "master_usb_arrived"
match_vid_pid = "VID_1A86&PID_8091"
actions = [{ type = "ddc_switch", monitor_id = "main-4k", target_host = "master-windows" }]

[[rules]]
id = "master-sleep-save-display"
trigger = "master_display_off"      # GUID_CONSOLE_DISPLAY_STATE = 0（忽略注册时的首次回调）
enabled = false                     # display_sleep 规则默认禁用；确认物理环境后可显式启用
coalesce_ms = 1200
actions = [
  { host = "mac-mini-m4", type = "display_sleep" },   # 需服务端 power.allow_remote_display_sleep = true
]

[[rules]]
id = "master-unlock-wake"
trigger = "master_session_unlocked"
actions = [{ host = "mac-mini-m4", type = "display_wake" }]

[[rules]]
id = "custom-example"
trigger = "master_session_locked"
actions = [{ host = "arch-130", type = "custom_hook", name = "pause-jobs", delivery = "at_most_once" }]
```

规则字段 `enabled?` 省略时：普通既有规则默认 `true`；凡 `actions` 中含任一 `display_sleep` 的规则（包括混合动作规则）默认 `false`。`display_sleep` 的物理含义是“熄屏不锁屏”：只有远端物理环境中的用户明确接受该取舍，并在服务端 `[power].allow_remote_display_sleep` 显式 opt-in 后才可启用；本地 UI 不能修改该服务端设置。

`trigger` 合法值精确为 `master_usb_arrived` / `master_display_off` / `master_session_unlocked` / `master_session_locked` / `master_lid_closed`。`master_lid_closed` 对应 Win32 `GUID_LIDSWITCH_STATE_CHANGE` 的合盖事件，忽略注册时的首次回调；可与 `coalesce_ms` 防抖使用。任何规则都不得声明或执行远程锁屏动作，`display_sleep` 只允许熄屏、不得解释为锁屏。

### 3.4 `daemon.toml`（服务端，mac `~/Library/Application Support/WorkstationHub/`，linux `$XDG_CONFIG_HOME/workstation-hub/`）
路径与 01 § 五第 6 条的密钥目录相同；未设 `XDG_CONFIG_HOME` 或其值不是绝对路径时为 `~/.config/workstation-hub/`。`[network]` 是唯一必填节，所以文件不存在、解析失败或校验失败时 daemon 都拒绝启动，不回退为缺省配置。
```toml
[network]
listen = ["10.0.0.2:7443", "192.168.100.169:7443"]   # 显式地址，禁止 0.0.0.0；不含 Wi‑Fi en1 所在共享网段
mdns_interfaces = ["bridge0"]                         # M3 启用

[sunshine]
manage = true
release_channel = "prerelease"                        # 官方 GitHub Releases 的预发布版或更新的正式版（D2，2026-12-01 改裁）；拒绝 CI artifact / 第三方构建
admin_url = "https://127.0.0.1:47990"
expected_team_id = "F8XQ7XCN2R"                       # mac：校验官方包签名，禁止重签
enforce = { origin_web_ui_allowed = "pc", lan_encryption_mode = 2, wan_encryption_mode = 2 }

[display]
virtual = { width = 2880, height = 1800, hz = 120, hidpi = true }   # 只在 agent 请求 virtual 采集目标时使用（D1 改裁：默认采集物理屏）；按主控屏实际分辨率填写；hidpi = true（缺省）时 width / height 是像素、点数取一半，两者必须是偶数

[power]
allow_remote_display_sleep = false                    # 开启前须接受“熄屏不锁屏”的物理安全取舍

[clipboard]                                           # 仅 macOS；Linux 版不提供剪贴板同步（D4）
enabled = true
peer_spki_sha256 = "…"                                # 可选；64 位小写十六进制，指定唯一 Windows 对端
auto_fetch_files = false                              # R6：默认按需拉取；仅 macOS 可启用
auto_fetch_max_bytes = 8388608                        # R6：1..=8388608（8 MiB），单项与总量上限，从不自动拉取目录
max_image_pixels = 100000000                          # 1..=100000000
```

**剪贴板同步**：`[clipboard]` 省略时 `enabled = false`。`peer_spki_sha256` 可省略，存在时必须是 64 位小写十六进制；格式不合法按配置校验失败处理。发布或接受 offer 必须同时满足：显式 `enabled = true`，且 `peer_spki_sha256` 已配置并仍存在于 `trust.toml`；缺少该字段、或该对端不在信任库中，只禁用剪贴板同步，不阻止 daemon 启动。R6 起 macOS 的 `auto_fetch_files = true` 合法，`auto_fetch_max_bytes` 合法范围为 `1..=8388608`；仅当全部条目为普通文件、单项与总量均不超过该上限时自动落盘，目录永不自动拉取。Linux 版仍不提供 `[clipboard]` 剪贴板同步（D4）。`max_image_pixels` 合法范围为 `1..=100000000`。

**mDNS 接口白名单**：`[network].mdns_interfaces` 是接口名数组，缺省为空、不得重复；空列表表示不开启 mDNS 广播。daemon 只在列出的接口上应答 `_workstation-hub._udp.local.`，绝不包含未列出接口；仅通告 `listen` 中实际绑定的地址 / 端口，TXT 记录只允许 `v=1` 与 `spki=<16 位小写十六进制>`，不发布 OS、主机名或其他身份信息。列出的接口不存在或无法绑定时使配置校验失败，不得回退到全部接口。

**Sunshine 托管**（`[sunshine] manage = true`）：daemon 启动时依次校验安装、强制 `enforce` 三项、确保管理凭据。`sunshine.conf` 因此有改动，或运行中的 Sunshine 本次启动日志里的三项取值与强制值不符时，重启 Sunshine；最后经管理 API（`GET /api/config`）与本次启动日志读回三项取值，全部等于强制值才算**托管生效**。任一步失败只告警、daemon 照常启动，但托管不生效：不提供采集目标控制（§ 1.3 `display.ensure_capture_target`）。`manage = false` 同样不提供。本项目写入 `sunshine.conf` 的值在本目录留有来源记录：
- `output_name`：只有当前值等于本项目写入时记录的值、且对应的虚拟屏已不在线时，启动才把它清掉；其他值（如用户自己选的副屏）不动。
- 强制项回滚：只恢复当前值仍等于本项目写入值的条目；接管后被用户改过的条目保留当前值，并报告冲突。

**本机身份私钥 `identity.pem`**：与 `daemon.toml` 同目录，Ed25519 PKCS#8 PEM，文件 `0600`（规则 8）；不存在时由 `ws-daemon run` 或 `ws-daemon identity show` 首次生成，已存在时绝不覆盖。本机 `host_id` 由它的 SPKI 推导（§ 1.2）。

**信任库 `trust.toml`**（R2 裁定 3，2026-12-01）：服务端信任的客户端 SPKI 清单，§ 1.2 第 2 步「服务端比对自己的信任库」读的就是它。
- **路径**：与 `daemon.toml` 同目录，即 01 § 五第 6 条的密钥目录——mac `~/Library/Application Support/WorkstationHub/trust.toml`，linux `$XDG_CONFIG_HOME/workstation-hub/trust.toml`（未设 `XDG_CONFIG_HOME` 时为 `~/.config/workstation-hub/`）。目录 `0700`，文件 `0600`（规则 8）。
- **格式**：TOML，每个客户端一条 `[[clients]]`：

```toml
[[clients]]
spki_sha256 = "3f1c…"                   # 64 位小写十六进制 = SHA-256(客户端证书 SPKI)，即该客户端的 host_id
label = "ROG"                            # 只用于展示与 trust list，不参与身份判定（§ 1.2 第 4 条）
added_at = 2026-12-01T12:00:00Z          # TOML 带时区日期时间，UTC
```

  - `spki_sha256` 在文件内唯一；同一 SPKI 再次 `add-client` 只更新 `label`，不新增条目，`added_at` 保持首次写入的值。
  - 未知 key 拒绝（与 § 3 开头「配置文件拒绝未知字段」一致，顶层与 `[[clients]]` 内都适用）；`spki_sha256` 格式不合法或在文件内重复、`added_at` 不是带时区的日期时间，都让整个文件校验失败。
- **读取**：daemon 启动时加载；文件不存在 = 空信任库（拒绝所有客户端）；解析或校验失败 = 拒绝启动并报错，**不回退为空**，以免静默丢掉信任关系。
- **单一写者**（规则 9）：
  - daemon 运行期间独占持有同目录 `trust.toml.lock` 的排他文件锁（`flock`），是唯一写者；`ws-daemon trust add-client|remove` 与本地 UDS 的 `trust.add_client|remove`（§ 4.1）都由运行中的 daemon 执行写入，写完即生效，新连接按新信任库校验。
  - CLI 子命令先以非阻塞方式尝试获取该锁：拿到即说明 daemon 未运行，由 CLI 持锁直接写；拿不到即说明 daemon 在运行，改经 UDS 交给 daemon 写。
  - 每次写入都是「同目录临时文件（`0600`）+ fsync + rename」，不就地改写。`rename` 已成功、随后的目录 fsync 失败时，按新内容已生效处理：内存与 TLS 信任库照常同步，`trust remove` 照常断开连接，同时向调用方报告持久化错误。
  - `trust remove` 之后，该客户端已建立的控制连接与热备连接由 daemon 立即断开（含已完成 TLS 握手、尚未完成 Hello 的连接：挂接会话前再查一次信任库）。

---

## 四、本地协议与 C-ABI

### 4.1 `ws-local`：agent/daemon ↔ UI/CLI 进程间协议
- **传输**：
  - Windows：命名管道 `\\.\pipe\workstation-hub.<用户SID>`。服务端设置仅当前用户 SID 的 DACL、`PIPE_REJECT_REMOTE_CLIENTS`，并以 `FILE_FLAG_FIRST_PIPE_INSTANCE` 创建首个实例，防止抢占。客户端用 `GetNamedPipeServerProcessId` 校验服务端进程映像路径是否为已安装的 agent。
  - mac/linux：`0600` UDS（`$XDG_RUNTIME_DIR/workstation-hub/ws.sock`、`~/Library/Application Support/WorkstationHub/ws.sock`）。daemon 启动时只删除该路径上属主为当前用户的陈旧 socket；路径上是其他类型的文件或属主不是当前用户时，拒绝启动，不删除。一条响应 10 s 内写不完（客户端不读）即关闭该连接。
- **帧与版本**：与 `ws-proto` 相同（`[u32][CBOR]`，上限同为 1 MiB）。连接后先发 `LocalHello { api_revision, client_kind: ui|cli, pid }`。每个顶层消息同样由文本 key `type` 判别：`local_hello` / `request` / `response` / `state_snapshot` / `state_delta` / `resync_required` / `bootstrap_progress`。`request` / `response` 的信封形状与控制连接相同；外层帧把 `params` / `result` 承载为完整 CBOR map，各方法载荷形状由下表定义（由 `ws-proto::local` 统一编解码；`Option` 字段为 `None` 时省略 key，未知 key 忽略，未知枚举映射为 `Unknown`）。
- **方法目录与载荷（R3 / R4 / R5 / R6 补全）**：
  - R6 新增 `discover.scan|list`、`hosts.pair_cpace`、`clipboard.pull`、`policy.validate|put|delete`，并扩展 `trust.pair_open` / `trust.pair_close`、`clipboard.settings`、`LocalClipboardState` / `LocalClipboardEntry` / `LocalPolicyRuleSummary` 的可选字段。旧 agent 对 R6 新方法返回 `not_supported`；旧读取方忽略新增可选 key，R1–R5 既有必填字段与语义不变。
  - daemon 的 `ws-local` 只实现 `trust.*`（含 R6 的 `trust.pair_open` / `trust.pair_close`）：目录内的其他方法返回 `not_supported`；目录外的方法返回 `unknown_method`，response 的 `method` 写文本 `unknown`。agent 侧实现下表 R3–R6 方法；`trust.pair_open` / `trust.pair_close` 与 `trust.add_client` 在 agent 侧返回 `not_supported`。

| 方法 | params | result | 语义说明 |
|---|---|---|---|
| `hosts.list` | `{}` | `{ hosts: [LocalHostSummary] }` | `LocalHostSummary = { id, label, os: macos\|linux\|windows, enabled, pinned_spki_sha256, ssh_bootstrap_target, state: connecting\|active\|disconnected\|disabled, endpoints: [LocalEndpointSummary], active_endpoint_id?, standby_endpoint_id?, rtt_ms?, os_version?, sunshine?, stream? }`；`LocalEndpointSummary = { id, priority, addr, kind_hint: usb4_tb\|wired\|wifi\|other, runtime_kind?, egress_interface?, via_host?, bind_local_ip?, role?: active\|standby\|idle, rtt_ms? }`；`LocalSunshineSummary = { running, paired, version?, encoder?, capture_backend?: avfoundation\|sck\|kms\|nvfbc\|wlr\|x11 }`；`LocalStreamSummary = { state: idle\|pairing\|starting\|streaming\|failover\|stopping\|error, display_mode?: windowed\|borderless, resolution?, fps?, endpoint_id?, addr?, moonlight_version?, error? }` |
| `discover.scan` | `{ timeout_ms? }` | `{ items: [LocalDiscoveredDevice], allowed_kinds: [usb4_tb\|wired], scanned_at_ms: u64 }` | 仅在允许出口接口（雷电 / 有线，排除 Wi‑Fi 等）发送 RFC 6762 § 6.7 legacy 单播查询；使用临时端口、不绑定 5353。`timeout_ms` 缺省 1500，合法范围 250..=5000。仅聚合 TXT 含 `v=1` 与合法 `spki` 前缀的应答，按 SPKI 前缀合并地址；结果与类型见下文 |
| `discover.list` | `{}` | `{ items: [LocalDiscoveredDevice], allowed_kinds: [usb4_tb\|wired], scanned_at_ms: u64 }` | 返回最近一次扫描缓存，不触发网络包；从未扫描时 `items = []`、`scanned_at_ms = 0`，`allowed_kinds` 仍为 `["usb4_tb", "wired"]` |
| `hosts.put` | `{ id, endpoints: [LocalEndpointSpec], label?, enabled? }` | `{ host: LocalHostSummary, checks: [LocalEndpointCheck] }` | 仅限已建立信任的主机；`LocalEndpointSpec = { id, priority, addr, kind_hint, via_host?, bind_local_ip? }`；裸 IP 自动补 `:7443`，保存前先执行 `hosts.check` 并原子落盘 |
| `hosts.put_endpoints` | `{ id, expected_spki_sha256, expected_endpoints: [LocalEndpointSpec], endpoints: [LocalEndpointSpec] }` | 同 `hosts.put` | 编辑已启用主机的端点表；`expected_*` 是打开表单时的基线，不是新的信任锚点。agent 在探测前与提交前分别比较当前主机的锚点和端点表；不符返回 `invalid_params`，不落盘或更新运行状态。旧 agent 不支持此方法，UI 不得回退到无条件 `hosts.put`。 |
| `hosts.pair_cpace` | `{ spki_prefix, addrs: [string], code, label?, host_id? }` | `{ status: paired\|rejected, host?, remaining_attempts?, code?, message? }` | 对发现地址发起 `wsh-pair/1` CPace 配对；`spki_prefix` 必填且为 16 位小写十六进制，`addrs` 为 1..=32 个合法 socket 地址，`code` 按 § 1.2 规范化。任一握手得到的完整 SPKI 前缀不符即断开并回 `pinned_key_mismatch`；客户端验证 `server_mac` 后，agent 经 `HostRegistry` 原子写入 `hosts.toml` 并启动 Host Actor，返回 `status = "paired"` 与 `host`。服务端返回 `pair_reject`（如 `pin_rejected` / `pair_locked` / `pair_window_closed`）时返回 `status = "rejected"`，附 `code`、`remaining_attempts?` 与不含配对码的 `message`。`host_id?` 缺省生成 `host-<spki 前 16 位小写 hex>`，提供时须为 1..=64 字节安全 ASCII（`[a-zA-Z0-9_.-]`）；无论缺省还是提供，都不得与不同 SPKI 的主机冲突。`label?` 是远端主机展示名，缺省取 `pair_finish.hostname`，提供时须为 1..=128 字节无控制字符；CPace 创建的 host 以 `ssh_bootstrap_target = ""` 表示尚未配置 SSH 引导 |
| `hosts.remove` | `{ id, confirm_streaming? }` | `{ removed }` | 移除主机配置与本地锚定、Host Actor 优雅退出；正在串流且 `confirm_streaming != true` 时拒绝 |
| `hosts.check` | `{ host_id?, candidate_endpoints?: [LocalEndpointSpec] }` | `{ results: [{ host_id, endpoints: [LocalEndpointCheck] }], candidate_checked?: bool }` | 不带候选端点时，保持原有查询（省略 `host_id` 表示全部主机）；带候选端点时，按下文只读探测。`LocalEndpointCheck = { endpoint_id, addr, status: reachable\|pinned_key_mismatch\|not_reachable_from_here\|blocked_by_dependency\|down\|timeout\|version_incompatible, rtt_ms?, runtime_kind?, egress_interface?, peer_api_revision?, via_host?, message? }` |
| `hosts.bootstrap` | `{ ssh_target, host_id?, label?, dry_run?, no_sunshine_pair?, artifact_path?, confirm_host_key?, progress? }` | `{ status: completed\|dry_run_ok\|host_key_confirmation_required\|cancelled, bootstrap_id?, host?, port?, key_type?, sha256_fingerprint?, known_hosts_line?, host_id?, pinned_spki_sha256?, os?, suggested_endpoints?, suggested_listen?, checks?, onsite_checklist?, steps? }` | **非阻塞两段式主机密钥确认**：后台 `ws-agent` 绝不阻塞读 stdin；首次遇到 `known_hosts` 中无记录的目标时，仅返回 `{ status: "host_key_confirmation_required", host, port, key_type, sha256_fingerprint, known_hosts_line, steps? }` 并立即中止、不落盘 `known_hosts`；人类核对指纹后，调用方携带 `confirm_host_key: { host, port, key_type, sha256_fingerprint, known_hosts_line }` 再次调用，agent 复核一致后写入 `known_hosts` 并继续流水线。`progress?` 缺省 `false`；为 `true` 时，最终 Response 前仅向发起连接按序发送 `bootstrap_progress { request_id, bootstrap_id, step:u8 }`，其中 `request_id` 与原请求 wire bytes 完全相同，`step` 严格为 0–7（0 解析目标、1 核对主机密钥、2 探测平台、3 准备与投递安装器、4 调用安装/注册服务、5 交换信任锚、6 生成端点建议、7 自检端点与隐私）。进度只表示进入真实阶段；组合安装器在上传完成后被调用时进入 step 4。主机密钥确认可在 step 1 后终止，dry-run 在 step 2 后终止。进度帧与最终 `steps` 只含固定安全阶段摘要，绝不包含原始 stdout/stderr、指纹、主机或路径；不新增事件 topic。在 opt-in 任务未完成时，同连接只允许 `hosts.cancel_bootstrap`；省略 id 只取消本连接自己的任务，显式 id 仍按管理器语义，断连或有序关停请求普通取消与尽力回滚（关停为连接清理预留至多 30 s；已提交不撤销）。无新增轮询定时器或额外网络任务 |
| `hosts.cancel_bootstrap` | `{ bootstrap_id? }` | `{ cancelled }` | 省略 `bootstrap_id` 只取消同连接当前 opt-in 引导；同连接无在途 opt-in 引导则返回 `cancelled=false`，不影响其他连接。显式 id 取消对应任务；终止 `ssh.exe` 子进程并尽力回滚清理远端 staging |
| `channel.force` | `{ host_id, endpoint_id? }` | `{ host_id, forced_endpoint_id?, active_endpoint_id? }` | 指定 `endpoint_id` 强制切到该端点；省略则清除强制锁定、恢复自动选路 |
| `display.list` | `{ host_id? }` | `{ displays: [LocalDisplayState] }` | 省略 `host_id` 返回本机（`"master-windows"`）与各远端汇总；`LocalDisplayState = { host_id, hpd, ddc_capable, is_virtual, monitor_id?, edid_hash?, uuid?, connector?, active_video_owner?, owner_confidence?: high\|medium\|low, vcp_readback?: active_only\|unreliable, label?, inputs?: [LocalDisplayInput] }`，其中 `LocalDisplayInput = { host_id, port_label, vcp_code, vcp_value, selected }` |
| `display.read_vcp` | `{ host_id, edid_hash, code }` | `{ value, max }` | 读取指定主机上指定显示器的 VCP 值（本机走本地 DDC，远端转线协议 `display.read_vcp`） |
| `display.set_vcp` | `{ edid_hash, code, value, host_id?, switch_cooldown_s?, force_resync? }` | `{ confirmed, active_video_owner?, readback_value? }` | 省略 `host_id` 按推导出的当前视频源路由；`force_resync = true` 时先重探测再切；`confirmed` 表示 3 s 内 `active_only` 读回确认生效 |
| `display.ensure_capture_target` | `{ host_id, target: physical\|virtual }` | `{ target, display_id }` | 转发至目标主机的 `display.ensure_capture_target` |
| `host.privacy_status` | `{ host_id }` | `{ host_id, privacy?, onsite_checklist: [string] }` | 目标必须是现有注册主机；通过已认证 Active 信道查询 § 1.5 同形 `privacy`，不可达、未实现或实时启用状态无效时省略 `privacy`（未知，不视为已授权）；身份变化导致配置不一致时返回 `invalid_params` 供重试。`onsite_checklist` 仅列按服务端检测结果生成的待处理项，不提供清单总项数或已完成项；空清单不证明全部通过。重新检测不修改主机或 OS 配置。主机不支持/不可达时依然返回检测项，不伪造已授权 |
| `policy.list` | `{}` | `{ rules: [LocalPolicyRuleSummary] }` | 列出已加载的 `policies.toml` 规则及最近触发时间（RFC 3339）；`LocalPolicyRuleSummary = { id, trigger, actions_count, match_vid_pid?, coalesce_ms?, last_triggered_at?, enabled?: bool, actions?: [ddc_switch\|display_sleep\|display_wake\|custom_hook], action_specs?: [LocalPolicyActionSpec] }`。R5 实现返回 `enabled` / `actions`，R6 另返回完整 `action_specs`；旧 agent 可省略新增字段 |
| `policy.set_enabled` | `{ id, enabled }` | `LocalPolicyRuleSummary` | 不存在的规则返回 `invalid_params`；原子更新既有 `policies.toml` 并热生效；失败保留原状态；同值幂等。启用任何 `display_sleep` 规则前必须实时验证所有熄屏目标的 `allow_remote_display_sleep = true`，未知或未授权返回 `not_supported`，禁用不需要远端连接。此操作不执行动作，也不替远端授权。禁用会阻止尚未开始的防抖 / 已选择执行；已经开始的 RPC 不回滚 |
| `policy.check_enable` | `{ id }` | `{ id, allowed }` | 本地只读授权预检。不存在的规则返回 `invalid_params`；不存在熄屏目标的规则直接返回 `allowed=true`。含熄屏动作时，使用与 `policy.set_enabled` 相同的认证信道核验所有不同目标；任何一个缺少明确的 `allow_remote_display_sleep=true` 或整批核验超过 5 s，即返回 `allowed=false`。不执行策略、不写盘、不返回目标、配置或远端错误。预检结果不是授权凭证，从禁用切换为启用时必须重新核验。 |
| `policy.validate` | `{ rule: LocalPolicyRuleSpec, original_id? }` | `{ valid: bool, errors: [string], requires_remote_sleep_auth: bool, remote_sleep_allowed?: bool }` | 只读校验，不写盘、不执行动作：校验 ID 唯一性（允许等于 `original_id`）、5 种触发器与条件、动作与目标存在性、`custom_hook` 的 `at_most_once`，并严禁远程锁屏。`original_id?` 提供时必须存在；省略表示新建。`requires_remote_sleep_auth` 仅在规则有效启用且含 `display_sleep` 时为 true；此时用与 `policy.set_enabled` 相同的只读实时核验填充 `remote_sleep_allowed`，未知 / 超时 / 未授权为 false。无需授权或本地校验失败时省略该字段 |
| `policy.put` | `{ rule: LocalPolicyRuleSpec, original_id? }` | `LocalPolicyRuleSummary` | 按 `policy.validate` 校验；`original_id` 省略时新建，提供时更新既有规则。若规则有效启用且含 `display_sleep`，保存前必须重新实时核验全部目标 `allow_remote_display_sleep = true`，任一未知或未授权返回 `not_supported`，不得自动改成禁用态。通过后原子更新 `policies.toml` 并热生效；失败保留原状态。不执行动作、不替远端授权 |
| `policy.delete` | `{ id }` | `{ deleted: bool }` | 删除既有规则、取消该规则待执行防抖、原子写回 `policies.toml` 并热生效；不存在时幂等返回 `deleted=false`，不写盘。已经开始的 RPC 不回滚 |
| `policy.reload` | `{}` | `{ rules_loaded }` | 重新加载并校验 `policies.toml`；校验失败保留旧规则并返回错误 |
| `trust.list` | `{}` | `{ clients: [{ spki_sha256, label, added_at }] }` | **仅本地可用**（agent 侧与 daemon 侧同形）；`added_at` 为 RFC 3339 文本 |
| `trust.add_client` | `{ spki_sha256, label }` | `{ created }` | **仅本地可用**（daemon 侧写入语义见 § 3.4「信任库」；agent 侧返回 `not_supported`）：`spki_sha256` 先去首尾空白、转小写，须为 64 位十六进制；`label` 去首尾空白后不得为空，不超过 128 字节，不含控制字符；不合法回 `invalid_params`。同一 SPKI 已存在时只更新 `label`，`created = false` |
| `trust.remove` | `{ spki_sha256 }` | `{ removed }` | **仅本地可用**（agent 侧移除锚定到该 SPKI 的主机，daemon 侧移除受信客户端并断开连接） |
| `trust.pair_open` | `{ ttl_s? }` | `{ code, ttl_s, expires_at_ms: u64, max_attempts: 3 }` | **daemon 本地 UDS 专用**，agent 返回 `not_supported`。`ttl_s` 缺省 120、范围 10..=300；生成并返回 8 字符规范配对码（只供本机显示，严禁日志 / 诊断），`expires_at_ms` 为 Unix 毫秒。已有打开窗口返回 `pair_busy`；远端 QUIC 一律拒绝 |
| `trust.pair_close` | `{}` | `{ closed: bool }` | **daemon 本地 UDS 专用**，agent 返回 `not_supported`。关闭当前窗口与全部在途配对连接；无窗口时幂等返回 `closed=false` |
| `stream.pair` | `{ host_id, timeout_s? }` | `{ paired, host_id, endpoint_id, client_name }` | 一次性自动配对（E5）：`timeout_s` 省略为 30，须满足 `1 ≤ timeout_s ≤ 30`。agent 在隔离的托管便携工作目录（含 `portable.dat`、`mdns=false`，不改动用户自身 `Moonlight.ini` 或注册表）生成 4 位 PIN（不入日志、不经 IPC 返回），以当前最优可达端点启动 `Moonlight.exe pair <ip> --pin <PIN>` 并经控制连接调用 `sunshine.pair_begin`；失败、超时或取消时调用 `sunshine.pair_cancel` 并按精确 PID 终止子进程 |
| `stream.start` | `{ host_id, display_mode?: windowed\|borderless, resolution?, fps?, bitrate_kbps?, absolute_mouse?, monitor_id? }` | `{ host_id, state: idle\|pairing\|starting\|streaming\|failover\|stopping\|error, endpoint_id, addr, display_mode: windowed\|borderless, pid? }` | 启动独立顶层窗口串流（E4 / E6）：`display_mode` 缺省 `windowed`，`absolute_mouse` 缺省 `false`。agent 每次启动及切流前在按主机隔离的便携 `Moonlight.ini` 中写入 `mdns=false`、将目标主机的 `localaddress` 与 `manualaddress` 均改写为当前 Active 端点 IP、清空 `remoteaddress` / `ipv6address`（保留已配对 `srvcert`/`uuid`），在不修改 OS 路由表（规则 7）的前提下确保 moonlight-qt 严格连向选定端点；指定 `monitor_id` 时在窗口首次出现后执行一次性 `SetWindowPos` 移至目标屏（不建立跨进程 owner/parent 关系）。活动端点切换时 agent 按精确 PID 结束本地 moonlight-qt 并在新端点重新 `stream`（内部走 `/resume`），**严禁调用 `sunshine.end_session`** |
| `stream.stop` | `{ host_id, end_remote_session? }` | `{ host_id, stopped, remote_ended }` | 停止串流：`end_remote_session` 缺省 `false`，仅按精确 PID 停止本地 moonlight-qt 进程；仅当用户显式请求结束远端会话并传 `end_remote_session = true` 时，才额外调用远端 `sunshine.end_session`（切流与显示器切换路径**严禁**传 `true`） |
| `clipboard.status` | `{ host_id? }` | `{ items: [LocalClipboardState] }` | 查询剪贴板本地状态；省略 `host_id` 时返回各主机状态 |
| `clipboard.settings` | `{ host_id, enabled?, text?, image?, auto_fetch_files? }` | `LocalClipboardState` | 按单台主机原子修改并持久化设置；`enabled?` / `text?` / `image?` / `auto_fetch_files?` 至少出现一个，全部省略回 `invalid_params`；主机不支持或范围不允许回 `not_supported`。`auto_fetch_files = true` 仅允许 macOS 主机，Linux 返回 `not_supported` |
| `clipboard.cancel` | `{ host_id }` | `{ cancelled }` | 停止该主机当前在途的剪贴板正文传输 |
| `clipboard.pull` | `{ host_id, offer_id }` | `{ offer_id, status: pulling\|completed }` | 触发指定 Mac 主机待拉取文件 offer 的按需拉取；agent 从已有 `.part` 的已校验前缀计算 `offset` 并调用线协议 `clipboard.pull`，支持断点续传。已完成 offer 幂等返回 `completed`；offer 不存在 / 过期返回 `ticket_expired`，非 macOS 主机返回 `not_supported`。文本 / 图片不经此本地方法 |
| `state.subscribe` | `{ topics: [hosts\|channels\|displays\|transfers\|clipboard\|health\|policies\|events] }` | `{ subscribed: [Topic] }` | 成功后立即推送首份 `state_snapshot`，随后推送所订主题的 `state_delta` |

**R6 发现类型**：`LocalDiscoveredDevice = { spki_prefix, addrs: [LocalDiscoveredAddr], bound_host_id?, bound_host_label?, new_addrs: [LocalDiscoveredAddr] }`；`LocalDiscoveredAddr = { addr, runtime_kind: usb4_tb\|wired, egress_interface? }`。`spki_prefix` 为 16 位小写十六进制，`addr` 为合法 `IP:port`，`addrs` 去重后最多 32 项。`bound_host_id?` / `bound_host_label?` 仅在前缀恰好匹配一台已绑定主机时出现；若多个已绑定主机共享前缀，按未绑定处理，不猜测。`new_addrs` 是 `addrs` 中尚未存在于该主机端点表的子集。发现结果只是提示，信任仍必须由 CPace 或既有锚定验证。

**CPace 主机写入语义**：完整 `server_spki_sha256` 已绑定到既有主机时，`hosts.pair_cpace` 幂等更新展示名并合并去重后的端点，不创建重复主机；此时省略 `host_id` 沿用既有配置 id，提供不同 id 返回 `invalid_params`。新主机使用请求的 `host_id?` 或 `host-<spki 前 16 位小写 hex>`，`os` 取 `pair_finish.os`，`pinned_spki_sha256` 取完整 SPKI 哈希，`ssh_bootstrap_target` 写空字符串。服务端业务拒绝（`pin_rejected` / `pair_locked` / `pair_window_closed`）通过结构化结果 `status = "rejected"` 携带 `code`、`remaining_attempts?` 与不含配对码的 `message`，不改动通用 `ResponseError` 信封形状。

**R6 策略编辑类型**：`LocalPolicyRuleSpec = { id, trigger, enabled?, match_vid_pid?, coalesce_ms?, actions: [LocalPolicyActionSpec] }`；`LocalPolicyActionSpec = { type: ddc_switch\|display_sleep\|display_wake\|custom_hook, monitor_id?, target_host?, host?, name?, delivery? }`。
- `id` 为 1..=64 字节安全 ASCII（`[a-zA-Z0-9_.-]`）；`trigger` 必须为 § 3.3 的 5 个值之一；`enabled?` 沿用配置缺省规则；`coalesce_ms?` 缺省 0、范围 `0..=3600000`；`actions` 为 1..=32 项。
- `master_usb_arrived` 必须提供 `match_vid_pid`，去首尾空白并转大写后须精确匹配 `VID_[0-9A-F]{4}&PID_[0-9A-F]{4}`；其他触发器提供该字段时也须满足同一格式。
- `ddc_switch` 必须且只能提供 `monitor_id` / `target_host`，二者对应已配置显示器与主机（`target_host = "master-windows"` 时表示本机保留目标），且该显示器具有目标主机输入；`display_sleep` / `display_wake` 必须且只能提供 `host`；`custom_hook` 必须且只能提供 `host` / `name` / `delivery`，`name` 为 1..=128 字节无控制字符，`delivery` 必须精确为 `at_most_once`。电源 / hook 动作的目标必须是已配置远端主机。
- 位置无关的字段、未知动作类型、任何远程锁屏动作或把 `display_sleep` 解释为锁屏的规则均使 `valid=false`；`custom_hook` 不得用于锁屏用途，执行时若 hook 未注册仍按 `unknown_hook` 处理。`policy.validate` 不写盘；`policy.put` 必须重新执行相同校验，并在有效启用含 `display_sleep` 时重新实时核验远端授权。

D1 按显示器的 `edid_hash` 跟踪已知视频源变化；只在引起本地串流挂起的同一块屏切回 `master-windows` 时恢复。主机移除或禁用时只停止本地进程，不结束远端会话。

**未保存端点探测**：`candidate_endpoints` 出现时，`host_id` 必须是单台启用、已有 SPKI 锚定的主机，候选列表长度为 1–32。候选列表按 `hosts.put` 的地址、绑定、唯一性和依赖校验规则验证（将候选当作该主机的暂定完整端点表，不修改其他主机）；使用该主机现有锚点和候选自身的经由／绑定进行认证探测。探测期间锚点、OS 或启用状态变化时返回 `invalid_params`，不得把旧身份的结果附给新身份。不落盘，不登记临时绑定，不改变 Actor、运行时 RTT 元数据或订阅状态。候选请求返回 `candidate_checked=true`，旧 agent 可能忽略新字段，调用方不得将缺少该标记的已保存端点结果用于候选。UI 还须按请求和当前未保存组合校验结果，只在 `reachable` 且有 RTT 时显示为已验证。

**端点基线保存**：`hosts.put_endpoints` 的旧表允许 0–32 条，新表要求 1–32 条。旧表按 `LocalEndpointSpec` 解析并与当前配置按唯一 `priority` 排序比较；比较包括 `id`、`priority`、规范化后的地址、链路提示、经由和本机绑定，不比较运行时 RTT/角色。`expected_spki_sha256` 必须是 64 位小写十六进制并匹配 agent 现有锚点；不会用它替换任何信任锚。探测使用各端点的显式绑定，不在提交前登记临时绑定；即使探测无法连通，也不把它当作成功证据。通过探测前后基线比较和 Schema 校验后，仅更新目标主机的端点，沿用 `hosts.put` 的原子写入、Actor 热协调和订阅通知。不接受标签、启停或远端配置变更。agent 的比较保护经其串行处理的配置更新；外部编辑器与原子落盘并发写同一文件不属于该保证。

**SSH 引导构件来源**：已有 CLI 显式 `artifact_path` 优先。不显式传路径且非 dry-run 时，`ws-agent` 从部署时指定的绝对目录 `--bootstrap-artifact-dir <dir>` 读取构件，按步骤 2 识别出的平台固定选用 `ws-daemon-macos-arm64.tar.gz`、`ws-daemon-linux-x86_64` 或 `ws-daemon-linux-aarch64`。目录未配置则在拨号前返回 `not_supported`；缺少该平台的文件则在投递／创建远端 staging 前返回 `not_supported`。不使用当前目录、不自动下载、不让 UI 访问或记录安装包路径。`dry_run=true` 不需要安装包，也不安装或配对；画板 04 的安装选项关闭时采用此模式。

首份 Moonlight 客户端身份落盘前串行配对；已存在的共享身份不得被后续配对改写。便携 `Moonlight.ini` 仅供子进程运行临时使用，不生成明文备份；配对完成落盘、串流退出、停止或关闭 agent 时清理托管目录中的 INI 和旧版遗留的 INI 备份，不接触用户的 Moonlight 配置。

- **剪贴板本地状态类型**：`LocalClipboardState = {host_id, enabled, text, image, supported, recent:[LocalClipboardEntry], auto_fetch_files?: bool, pending_files?: [LocalClipboardFileOffer]}`；`LocalClipboardEntry = {kind:text|image|file, direction:incoming|outgoing, timestamp_ms:u64, total_bytes:u64, hash_prefix?}`；`LocalClipboardFileOffer = { offer_id, direction:incoming|outgoing, timestamp_ms:u64, total_bytes:u64, file_count:u32, display_name, entries:[{name,size}], state:pending|pulling|completed|failed|expired, bytes_done?:u64 }`。`offer_id` 为 16 字节，`entries[].size` 为 u64，`file_count` 必须等于 `entries.len()`。`timestamp_ms` 为 Unix 毫秒；`hash_prefix` 为 8 位小写十六进制，文件条目省略该字段；`recent` 按时间新到旧排序、每台主机最多 8 条，只记录成功完成的传输，绝不记录被敏感格式过滤而压制的条目。R6 返回有效 `auto_fetch_files` 与 `pending_files`（可为空数组）；`pending_files` 每台主机最多 64 项、按时间新到旧排序，`entries` 为 1..=64 项，`bytes_done` 存在时满足 `0 ≤ bytes_done ≤ total_bytes`。`display_name` / `entries[].name` 只含净化后的展示名与元数据，不含本地绝对路径、正文、票据或敏感内容。
- **新增可选字段的订阅兼容性**：`clipboard` 与 `policies` 的 `state_snapshot` / `state_delta` 自然携带上述 R6 可选字段；旧读取方按未知 key 忽略，新读取方把缺失视为空 / false。`policy.validate|put|delete|reload|set_enabled` 引起的规则变化推送 `policies` delta；`policy.put` 修改 id 时先发送旧 key 的 `remove`，再发送新 key 的 upsert。文件 offer 状态、`bytes_done` 与设置变化推送 `clipboard` delta，进度仍受下文每秒 10 次合并限制。
- **订阅语义（保证不静默丢状态）**：
  - 先推送 `state_snapshot { seq, hosts, channels, displays, transfers, clipboard?, health, policies?, events? }`，各节载荷结构如下（均由 `ws-proto::local` 定义）：
    - `hosts`：`{ items: [LocalHostSummary] }`（含 R4 可选字段 `os_version?` / `sunshine?` / `stream?`）；对应 `state_delta` 为 `topic = "hosts"`、`key = host.id`、`value = LocalHostSummary`（`remove` 时省略 `value`）；
    - `channels`：`{ items: [LocalChannelSnapshot] }`，其中 `LocalChannelSnapshot = { host_id, state, active_endpoint_id?, standby_endpoint_id?, forced_endpoint_id?, active_kind?, rtt_ms? }`；对应 `state_delta` 为 `topic = "channels"`、`key = host_id`、`value = LocalChannelSnapshot`；
    - `displays`：`{ items: [LocalDisplayState] }`（含 R4 可选字段 `label?` / `inputs?`）；对应 `state_delta` 为 `topic = "displays"`、`key = "<host_id>:<edid_hash_or_connector>"`、`value = LocalDisplayState`。主机枚举成功后，旧键若不在新列表中（包括成功返回空列表）则发送 `remove`；本地配置删除或禁用主机也移除其键。暂时无法枚举某主机不是拔屏证据，不据此发送 `remove`；
    - `transfers`：`{ items: [LocalTransferSummary] }`，其中 `LocalTransferSummary = { transfer_id, host_id, direction, bytes_done, total_bytes, status }`（R3 / R4 恒为空列表 `[]`；R5 文本 / 图片与 R6 文件剪贴板可填充有界进度元数据，但正文、路径、票据与原始敏感格式绝不进入 `transfers`）；对应 `state_delta` 为 `topic = "transfers"`、`key = transfer_id`、`value = LocalTransferSummary`；
    - `clipboard`：`{ items: [LocalClipboardState] }`，为可选节；对应 `state_delta` 为 `topic = "clipboard"`、`key = host_id`、`value = LocalClipboardState`，主机移除时发送 `remove`。R6 的 `auto_fetch_files` / `pending_files` 与 `kind = file` 的 recent 条目按同一结构载荷。旧版快照可以没有这一节；旧版读取方遇到它时按未知 key 忽略，新版读取方把缺失视为空；
    - `health`：`{ items: [LocalHealthEntry] }`，其中 `LocalHealthEntry = { id, status: healthy\|degraded\|down, message?, lease?: none\|active\|expired, hostname?, os_version?, outlets?: { tb, wired, wifi } }`（`id` 为 `"agent"` 或 `<host_id>`；`hostname` / `os_version` / `outlets` 仅在 `id = "agent"` 时填充，供 `ws-ui` 展示本机名、系统版本与实时出口网卡状态）；对应 `state_delta` 为 `topic = "health"`、`key = id`、`value = LocalHealthEntry`；
    - `policies`：`{ items: [LocalPolicyRuleSummary] }`，为可选节；对应 `state_delta` 为 `topic = "policies"`、`key = rule id`、`value = LocalPolicyRuleSummary`，重载或编辑后删除的规则发送 `remove`。R6 的 `action_specs` 与 `master_lid_closed` 规则按同一结构载荷。旧版快照可以没有这一节；旧版读取方遇到它时按未知 key 忽略，新版读取方把缺失视为空；
    - `events`：`{ items: [LocalEventEntry] }`，为可选节；`LocalEventEntry = { id: u64, timestamp_ms: u64, kind, host_id?, rule_id?, clipboard_kind?: text\|image\|file, total_bytes?: u64 }`，`kind` 取 `channel_online\|channel_offline\|channel_switched\|display_changed\|clipboard_received\|clipboard_sent\|policy_triggered\|host_added\|config_rejected`。事件 `id` 由 agent 分配、非零且递增；快照按新到旧排序，最多 64 条，仅存于 agent 内存并可在 UI 重连后重放。对应 `state_delta` 为 `topic = "events"`、`key = 十进制 id`、`value = LocalEventEntry`；容量淘汰时同一 delta 先携带新事件 upsert，再携带被淘汰 id 的 remove。旧版快照可以没有这一节；旧版读取方遇到它时按未知 key 忽略，新版读取方把缺失视为空。`host_id` / `rule_id` 只能来自已配置 id，且仅当为 1–64 字节的安全可打印 ASCII（`[a-zA-Z0-9_.-]`）时展示；事件不得包含远端 SSH/stdout、错误文本、不受控日志名称、剪贴板正文、哈希或票据。`clipboard_kind` 与 `total_bytes` 只能来自实际完成且已记录的传输；敏感或失败条目绝不出现；
  - 之后推送 `state_delta { seq, ops }`，每条 op 为 `{ topic, op: upsert|remove, key, value? }`；
  - 每个订阅者有一个有界队列（256）。溢出时丢弃积压的增量，发送 `resync_required`，然后重发快照；
  - 传输进度按传输合并，最多每秒推送 10 次。
- **UI 事件循环**：`ws-ui` 对管道发起重叠读，配合 `MsgWaitForMultipleObjectsEx` 等待，不按帧轮询。托盘状态下仍能被及时唤醒。
- **agent 不在时**：UI 显示“后台服务未运行”，并提供启动按钮；CLI 返回非零退出码并给出提示。

### 4.2 串流相关的 agent → UI 事件（V1）
`stream.endpoint_changed { host_id, ip, bitrate_kbps, reason }`：agent 决定目标端点与码率档位，UI 收到后调用 `ws_stream_switch_endpoint`。

### 4.3 `libwsstream` C-ABI（仅 V1，链接进 `ws-ui.exe`）
约定：
- 字符串一律传 `(ptr, len)`；
- 所有结构体首字段为 `struct_size`，用于版本化；
- 不跨边界分配内存（由调用方提供缓冲区）；
- C++ 异常在边界处全部捕获，不得穿出；
- 帧的获取与释放只允许在 UI 渲染线程调用。

```c
typedef struct WsStreamInit {
    uint32_t struct_size;
    LUID     adapter_luid;          // 与 ws-ui 交换链同一适配器（混合显卡时由 UI 选择）
    void   (*log)(void* user, int32_t level, const char* msg, size_t len);
    void*    user;
} WsStreamInit;

int32_t ws_stream_global_init(const WsStreamInit* init);   // libwsstream 自持 D3D11 设备
void    ws_stream_global_shutdown(void);

int32_t ws_stream_pair_begin(const char* ip, size_t ip_len, const char* pin4, size_t pin_len,
                             char* err_buf, size_t err_cap);
WsStreamSession* ws_stream_connect(const WsStreamConfig* cfg);  // host_ip, width, height, fps, bitrate_kbps, codec
void    ws_stream_disconnect(WsStreamSession* s);

// 帧交付：NT 共享句柄 + IDXGIKeyedMutex。UI 以 OpenSharedResource1 打开后缓存；无新帧时返回上一帧的 frame_id（定格）
int32_t ws_stream_acquire_frame(WsStreamSession* s, WsFrameInfo* out); // shared_handle, keyed_mutex_key, w, h, format, colorspace, frame_id
void    ws_stream_release_frame(WsStreamSession* s, uint64_t frame_id);

// 设备丢失（DXGI_ERROR_DEVICE_REMOVED、驱动更新、混合显卡切换）：UI 重建自身设备后调用
int32_t ws_stream_reset_device(const LUID* new_adapter_luid);

int32_t ws_stream_switch_endpoint(WsStreamSession* s, const char* new_ip, size_t ip_len, uint32_t new_bitrate_kbps);
void    ws_stream_get_stats(WsStreamSession* s, WsStreamStats* out);

// 输入透传（UI 已完成 Win→Cmd 等映射）
void ws_stream_send_mouse_move(WsStreamSession* s, int16_t dx, int16_t dy);
void ws_stream_send_mouse_abs(WsStreamSession* s, int16_t x, int16_t y, int16_t w, int16_t h);
void ws_stream_send_mouse_btn(WsStreamSession* s, uint8_t action, uint8_t button);
void ws_stream_send_scroll(WsStreamSession* s, int16_t high_res_delta);
void ws_stream_send_key(WsStreamSession* s, uint16_t vk_or_scan, uint8_t action, uint8_t modifiers);
```

**为什么不共享 UI 的设备**：
- 只调用 `SetMultithreadProtected(TRUE)`，只能保证单个调用串行；FFmpeg D3D11VA 解码与 ImGui 渲染仍会在 immediate context 上交错执行（审计 U1）；
- 设备自持后，两边的设备丢失可以各自独立恢复；
- 将来还能把 `libwsstream` 挪到独立进程，接口无需改动。
