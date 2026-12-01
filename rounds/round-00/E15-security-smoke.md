# E15 — 安全冒烟

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G5　机器：ROG + Mac　状态：已完成（⑤ 所有者裁定删除）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

以 `ssh://-oProxyCommand=…` 为目标时被拒；known_hosts 中无记录时，引导在未确认前拒绝继续；rustls 校验器的负向测试；`lan_encryption_mode=2` 下 moonlight-qt 能正常串流；pf 规则在 en1 上拦截 Sunshine 端口

## 通过标准

全部按预期拒绝或通过

## 退路

—

## 环境与版本

- ROG：Windows 11 专业版 10.0.26300；OpenSSH_for_Windows_9.5p2；rustc 1.98.1。
- spike：`spikes/e15-ssh-target`、`spikes/e15-spki-verifier`（版本见各段）。

## 实测

### 2026-12-01 · ① `ssh://-oProxyCommand=…` 被拒 —— 通过

spike [`spikes/e15-ssh-target`](spikes/e15-ssh-target/)（按 04 § 1.1 手写校验，无 regex 依赖）：`cargo test` 4/4 通过——6 个合法目标接受，18 个非法目标全部拒绝，包括 `-oProxyCommand=calc`、`ssh://-oProxyCommand=calc`、`ssh://user@-host`、`ssh://%2DoProxyCommand=x`、`ssh://host;id`、`ssh://host$(id)`、`ssh://Root@host`、`ssh://[fe80::1%eth0]`、`ssh://host/path`、`ssh://u@h@h`、端口 0 / 70000 / 非数字；并断言 `--` 紧贴在目标之前。

纵深验证（`ssh-probe`，系统 `C:\Windows\System32\OpenSSH\ssh.exe` = OpenSSH_for_Windows_9.5p2, LibreSSL 3.8.2；原始输出 [`data/e15-ssh-probe-2026-12-01.txt`](data/e15-ssh-probe-2026-12-01.txt)）：即便绕过解析，把 `-oProxyCommand=cmd /c echo PWNED > …\pwned.txt` 放在 `--` 之后，ssh 返回 255 `hostname contains invalid characters`，`pwned.txt` 未生成。

### 2026-12-01 · ② known_hosts 无记录时拒绝继续 —— 通过（ssh 层）

`ssh.exe -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=<空文件> -o GlobalKnownHostsFile=NUL -- mac true` → 退出码 255，`No ED25519 host key is known for 192.168.100.169 and you have requested strict checking. Host key verification failed.`，空的 known_hosts 仍是 0 字节（没有被自动写入）。对照：用户默认 known_hosts 已有该主机 2 行，同参数正常连接退出码 0。
「展示 SHA256 指纹 → 用户核对 → 才写入」这一段属于 R3 引导流程本身，届时按 04 § 1.1 步骤 1 实现并验收。

### 2026-12-01 · ③ rustls 校验器负向测试 —— 通过

spike [`spikes/e15-spki-verifier`](spikes/e15-spki-verifier/)（rustls 0.23.46 + ring，TLS 1.3 only，ALPN `wsh/1`，Ed25519 自签证书由 rcgen 0.14.10 生成，SPKI 用 x509-parser 0.18.1 解析）。`PinnedServerVerifier` / `PinnedClientVerifier` 先校验有效期、再比对 `SHA-256(SPKI)`，`verify_tls13_signature` 一律委托 `rustls::crypto::verify_tls13_signature`，TLS 1.2 签名一律拒绝。内存中握手，`cargo test` 8/8 通过：

| 用例 | 期望 | 结果 |
|---|---|---|
| `ok_mutual_pins` | 双向钉住正确 → 握手成功，`peer_id` = 预期 SPKI 哈希 | ✓ |
| `server_spki_mismatch` | 服务端换了密钥对 → `PinnedKeyMismatch` | ✓ |
| `server_key_swap` | 服务端出示**被钉的证书**但用别的私钥签名 → 签名校验失败 | ✓ |
| `server_expired` / `server_not_yet_valid` | 同密钥、有效期在过去 / 未来 → `Expired` / `NotValidYet` | ✓ |
| `client_unknown` | 客户端 SPKI 不在信任库 → 服务端拒绝 | ✓ |
| `client_key_swap` | 客户端出示受信证书但私钥不对 → 服务端拒绝 | ✓ |
| `teeth_asserting_verifier_lets_key_swap_pass` | 换成直接返回 `assertion()` 的校验器，`server_key_swap` 场景**握手成功** | ✓（证明上面的用例能抓住规则 7 禁止的写法） |

真实网络上也验证了一次：`qclient --pin <64 个 0>` 连 Mac 上的 `qserver` → `invalid peer certificate: Other(PinnedKeyMismatch { … })`（[`data/e1-wifi-quic-2026-12-01.txt`](data/e1-wifi-quic-2026-12-01.txt) 末尾）。

给 R3 的提醒（不是本实验的失败项）：`ssh_args` 把固定命令拆成独立 argv，但 OpenSSH 会把远端命令参数用空格拼起来交给远端 shell——**真正的保证来自「命令是编译期常量、不含用户输入」**，不能把 argv 拆分当成转义手段（04 § 1.1「远端不拼接 shell 字符串」的落实方式）。

### 待做

- ④ `lan_encryption_mode=2` 下 moonlight-qt 能正常串流：**通过**（2026-12-01，Mac Sunshine v2026.914 → ROG moonlight-qt 6.2.0，雷电）。Sunshine 日志 `Video encryption enabled`，moonlight `Launch response` 为 `rtspenc://192.168.100.169:48010`，1080p60 / 4K60 均出画面。见 [E3](E3-sunshine-stable.md)。
- ⑤ pf 规则在 `en1` 上拦截 Sunshine 端口：**所有者 2026-12-01 裁定删除此要求**——「没必要做如此加固，只需要在 C/S 握手阶段做认证」。删除前实测：Sunshine 监听 `*:47984/47989/47990/48010`（含 Wi‑Fi `en1` `10.10.14.67/21`）。

<!-- 每步：命令原文 + 原始输出摘录 + 观察；带日期 -->

## 结论

**通过**：①②③④ 全部按预期拒绝或通过；⑤ 按所有者裁定删除，不再测试。

- 回改：[AGENTS 规则 7](../../AGENTS.md)（删去「媒体端口由 pf / nftables 限定到允许的接口」，规则编号不变）、[01 § 五 第 4 条与目录](../../docs/architecture/01-system-architecture.md)、[02 `daemon.toml`](../../docs/architecture/02-protocol-and-ffi-spec.md)（删除 `restrict_media_ports_to`，配置契约改动）、[03](../../docs/architecture/03-phase0-validation-and-roadmap.md)、[04 § 一](../../docs/architecture/04-host-management-and-onboarding.md)、[research/03 § 2.3](../../docs/research/03-streaming-sunshine-moonlight.md)、[ROUNDS](../../ROUNDS.md) R2。
- 残余风险（所有者已知悉）：同一 Wi‑Fi 网段的设备能查询 Sunshine 的 serverinfo、发起配对请求；`/pair` 为明文 + 4 位 PIN。串流本身仍要求已配对证书与加密（`lan_encryption_mode = 2`），管理网页仅限本机（`origin_web_ui_allowed = pc`）。
