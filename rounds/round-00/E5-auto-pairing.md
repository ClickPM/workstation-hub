# E5 — 自动配对

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G3　机器：ROG + Mac　状态：已完成　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

脚本执行 `moonlight pair <ip> --pin N`，同时 `GET /api/pin` → `POST /api/pin {pairing_id, pin, name}`。再测配对过期、两个配对并发时能否正确拒绝

## 通过标准

一次成功；异常情况可识别

## 退路

退回手动在 Sunshine Web UI 输入 PIN

## 环境与版本

- ROG：moonlight-qt 6.2.0 便携版，经雷电对 `10.0.0.2` 配对。
- Mac：Sunshine 官方预发布版 v2026.1128.53041；管理 API `https://localhost:47990`，HTTP Basic，凭据在 Mac 本机 0600 文件里。
- 两个 moonlight 身份：
  - 便携身份：在安装目录下运行，有 `portable.dat`；
  - 注册表身份：在其他目录运行时 moonlight 不认 `portable.dat`，于是把身份写进 HKCU。这个身份是 16:32 一次误操作建出来的，本项正好拿它当「第二个客户端」。
- 驱动：[`spikes/e5-pair/`](spikes/e5-pair/)。
  - ROG 侧 `e5-lib.sh`：生成随机 PIN、在后台启动 `pair`；PIN 经 stdin 传给 Mac。
  - Mac 侧 `e5_pin.py`：轮询 `GET /api/pin`，恰好匹配一个会话才 `POST`，匹配到多个就拒绝。
  - 两边都不打印 PIN、`pairing_id` 和凭据；`pairing_id` 只显示 sha256 的前 8 位。
- 接口形状核对自 Sunshine 源码（`738edb6`，`confighttp.cpp` / `nvhttp.cpp` / `nvhttp.h`）：
  - `GET /api/pin` 返回 `{"pairings":[{"id","name","address"}]}`；
  - 待配对会话 5 分钟过期（`PAIRING_SESSION_TIMEOUT`），最多同时 32 个；
  - `POST /api/pin` 最长等到 `min(会话过期, ping_timeout)`。
- 原始数据：[`data/e5-pairing-2026-12-01.txt`](data/e5-pairing-2026-12-01.txt)。

## 实测

### 2026-12-01 · 先解除配对

`POST /api/clients/unpair {uuid: CF877A0A-…}` → `status: true`，`/api/clients/list` 为空。

### P2 · PIN 错误

```text
matched 'roth' from 10.0.0.1 3acacf8e after 0.82s
POST /api/pin 200 {'status': False} 10.02s
moonlight：Qt Critical: Incorrect PIN
```

- 能识别：`status: false`，moonlight 也报了 `Incorrect PIN`。
- 但 API 要等约 10 s（`ping_timeout`）才返回。
- moonlight 的 `pair` 进程停在错误对话框上不退出，被我结束掉了。

### P3 · 两个配对同时进来

```text
GET /api/pin → [('roth','10.0.0.1','9e3e1a36'), ('roth','10.0.0.1','438ac49f')]
REFUSE: 2 pending sessions named 'roth'
DELETE /api/pin ×2 → status: true
两个 moonlight：Request failed: 400 "Pairing request cancelled by operator"
```

- Sunshine 本身会同时接受多个待配对会话。拒绝是本项目匹配逻辑的责任。
- **两个会话名称都是 `roth`、来源地址相同**：moonlight-qt 在 `/pair` 请求里固定上报 `devicename=roth`，名称区分不了客户端；同一台机器上的两个身份，连地址也区分不了。

### P4 · 过期

```text
17:34:42  pair 启动，不提交 PIN
01:35:12 … 01:39:14  GET /api/pin → [('roth','10.0.0.1','bdc12281')]（每 30 s 一次）
17:38:49  moonlight 退出（日志 00:04:07 "Aborting timed out request … phrase=getservercert"）
01:39:44  GET /api/pin → []
01:40:50  过期后补交 PIN → 找不到会话，失败
```

- Sunshine 在约 5 分钟时清掉了这个会话，与源码一致。
- moonlight 在 4 分 07 秒退出时，所有者正好关掉了它的配对窗口，所以没法确定这是 moonlight 自己超时，还是窗口被关。
- 不论哪种原因，moonlight 放弃之后，Sunshine 上还会留下约 1 分钟的「孤儿」待配对会话。

### P1 · 正常配对（同时恢复 ROG 的配对）

```text
matched 'roth' from 10.0.0.1 cdf4e240 after 0.81s
POST /api/pin 200 {'status': True} 0.03s
/api/clients/list → [('ROG', '27119A71-…', True)]
Moonlight.exe list 10.0.0.2 → Desktop / Steam Big Picture
```

## 结论

**通过**：一次成功（匹配 0.8 s、提交 0.03 s）；PIN 错误、并发请求和过期都能识别；不需要退路。

- **推翻原方案「按名称匹配」**：moonlight-qt 固定上报 `roth`，名称不参与匹配。
- 改为：只看待配对会话的 `address`；必须恰好有一个会话的 `address` 属于发起方主控端已认证控制连接的对端地址；没有或多于一个就失败，不做猜测。
- 失败、超时或取消时，daemon 立即 `DELETE /api/pin` 清理该会话，避免留下孤儿会话。
- PIN 错误时，`POST /api/pin` 要等约 `ping_timeout` 才返回 `false`，`timeout_s` 要覆盖这段时间。
- 已回改：[02 `sunshine.pair_begin`](../../docs/architecture/02-protocol-and-ffi-spec.md)（契约改动，规则 4）、[research/03 § 2.3](../../docs/research/03-streaming-sunshine-moonlight.md)。
- 残余风险不变：`/pair` 走明文 HTTP 加 4 位 PIN；同一主控端上若有两个 moonlight 身份同时配对，只能拒绝。
