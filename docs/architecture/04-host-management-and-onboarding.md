# 04 — 灵活 Host 添加、远程引导与热管理规范（参考 Rex）

> **修订版 v2（2026-11-30，红队审计后）**。目标不变：借鉴 Rex 的 `rex server install ssh://…`、`rex hosts put/check/list/remove` 与 `hosts_changed` 热重载，让主机增删改无需手改文件、无需重启。
>
> **相对 v1 的变更**：
> - SSH 引导全面加固（审计 S1），且不再承诺“零人工”：macOS 的 TCC 授权与 Arch 的系统级前置项都需要一次性现场操作（O1、O2）。
> - 新主机的信任 MVP 只能经 SSH 建立；mDNS 发现与 CPace 配对推迟到 M3，删除 6 位 SAS（P0-5）。
> - `hosts.toml` 改为由 `ws-agent` 单一写入，热协调改用 Host Actor（P0-6、C5）。
> - 端点按本机出口网卡分类，并新增 `via_host` 依赖（P0-1）。

---

## 一、添加入口（全部收敛到 `HostRegistry`，唯一写者为 `ws-agent`）

### 1.1 SSH 远程引导（M1，主力入口）
**输入校验**：接受 `ssh://[user@]host[:port]` 或 `~/.ssh/config` 中的别名。
- host 或别名须匹配 `^[A-Za-z0-9._-]+$`（或带方括号的 IPv6），且**不得以 `-` 开头**；
- user 须匹配 `^[a-z_][a-z0-9_.-]*$`；port 必须是数字。

所有调用统一写成：
```text
ssh.exe -o BatchMode=yes -o StrictHostKeyChecking=yes -- <target> <固定命令>
```
说明：
- 使用系统 `C:\Windows\System32\OpenSSH\ssh.exe`，沿用用户的 `~/.ssh/config`；
- Windows 上的 ssh-agent 走命名管道 `\\.\pipe\openssh-ssh-agent`，不是 `SSH_AUTH_SOCK`；
- 不开启 agent 转发。

**流水线**：

| 步骤 | 内容 | 失败处理 |
|---|---|---|
| 0. 解析 | 按上面的规则校验目标；拒绝 `-oProxyCommand=…` 一类参数注入 | 直接报错 |
| 1. 主机密钥确认 | 用 `ssh-keygen -F <host>` 查找 known_hosts。没有记录时，不自动信任 `ssh-keyscan` 的结果，而是在 UI/CLI 展示 SHA256 指纹，请用户与服务端本机 `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` 的输出核对，确认后才写入。**禁止 `StrictHostKeyChecking=no` / `accept-new`**（旧仓库 `src/main.rs:837` 的写法不得沿用） | 用户未确认则终止 |
| 2. 探测 | 执行固定命令 `uname -sm; id -u; sw_vers -productVersion 2>/dev/null \|\| cat /etc/os-release`，并读取已安装版本 | 不支持的 OS/架构则终止 |
| 3. 投递 | 在用户缓存目录下 `mktemp -d` 建 staging 目录（权限 `0700`）→ 用 `scp --` 上传构件和带版本号的 `install.sh` → 远端用 `shasum -a 256` / `sha256sum` 与本地清单比对 → 原子安装。mac：rename 为 `~/Applications/WorkStationDaemon.app`，旧版本保留为 `.bak`；linux：装到 `~/.local/lib/workstation-hub/<版本>/`，再切换 `current` 符号链接。安装参数**通过 stdin 以 JSON 传给 `install.sh`**，不在命令行上拼接 | 校验失败即回滚，staging 目录随后删除 |
| 4. 服务注册 | **mac**：写入 `~/Library/LaunchAgents/dev.workstationhub.daemon.plist`（`LimitLoadToSessionType=Aqua`、`RunAtLoad`、`KeepAlive`、`AssociatedBundleIdentifiers`）。`launchctl print gui/$UID` 成功（说明有 Aqua 会话）时执行 `launchctl bootstrap gui/$UID …`，否则标记为“下次登录生效”。系统会弹“已添加后台项目”通知，属正常现象。<br>**linux**：安装 `~/.config/systemd/user/ws-daemon.service` 并 `enable --now`；执行 `loginctl enable-linger`。若 polkit 拒绝（SSH 会话不是 active 会话），提示用户执行一次 `sudo loginctl enable-linger <user>` | 记录为待办，引导继续 |
| 5. 信任交换 | 在 SSH 会话内完成：agent 把自己的 SPKI 经 stdin 交给 `ws-daemon trust add-client --label <名称>`（写入 `0600` 信任库）；`ws-daemon identity show` 输出服务端 SPKI 哈希（密钥不存在时首次生成），agent 将其写入 `pinned_spki_sha256`。**不需要任何配对码** | 失败则回滚安装 |
| 6. 端点生成 | 读取 `ws-daemon net list --json`（含网桥成员关系），agent 对每个候选地址按本机出口网卡判定类型，生成按优先级排序的端点建议：例如识别到 Arch 的 `10.0.0.3` 只能经 Mac `bridge0` 到达时，建议 `via_host = "mac-mini-m4"`；同时生成服务端 `daemon.toml` 的 `listen` 建议，**默认排除共享网段**（如 Mac 的 Wi‑Fi `en1`）。由用户确认后写入 | 用户可以逐项修改 |
| 7. 收尾自检 | 运行 `hosts check`，并调用 `host.privacy_status` 生成“现场一次性清单”（见下） | — |

**现场一次性清单（无法远程完成的部分）**：
- **macOS**：
  - 在 Mac 前为 Sunshine 授予“屏幕录制”“辅助功能”（27.2.1 + 预发布版上“系统录音”未单独弹窗，E3）；授予屏幕录制后需重启 Sunshine；
  - **仅当** `privacy_status` 报告 `accessBehavior ≠ alwaysAllow` 时，在“隐私与安全性 → 从其他 App 粘贴”中把 WorkStationDaemon 设为“始终允许”（E7：27.2.1 上为 `alwaysAllow`，不弹窗）；
  - 确认 Sunshine 为官方签名（Team ID `F8XQ7XCN2R`），**不要重签**。
- **Arch**（需要 root）：
  - logind 合盖设为 `ignore`；
  - 内核参数加入强制 EDID；
  - GDM 自动登录；
  - 关闭 gsd 与 GDM 登录界面的自动挂起；
  - 把用户加入 `i2c` 组；
  - 安装 Sunshine 以及维持 `setcap` 的 pacman hook；
  - 配置 nftables 规则。

  这些项 MVP 只检测、给出提示，不自动修改。
- **可选：Sunshine 自动配对**：检测到 Sunshine 时，优先经雷电端点执行 arch/01 §4.3 的配对流程。

**取消**：`hosts.cancel_bootstrap` 会终止 `ssh.exe` 子进程，回滚已投递的文件，并删除 staging 目录。

### 1.2 手动编辑端点（M1 用 CLI，M2 有 UI）
- 只用于**已建立信任**的主机：调整端点、优先级、`bind_local_ip`、`via_host`、`enabled`、`label`。
- 新主机的信任只能通过 SSH 引导（M1）或 CPace 配对（M3）获得；在没有锚定 SPKI 的情况下，手动添加的端点不会发起连接。
- 输入裸 IP 时自动补全默认端口（如 `10.0.0.2` → `10.0.0.2:7443`）；保存前先做一次 `hosts check`。

### 1.3 同构 CLI（`ws.exe` / `ws`，经本地 IPC 访问 agent/daemon）
```text
ws hosts list                               # 主机、当前活动/热备端点、出口网卡类型、RTT、SPKI 前 8 字节
ws hosts check [host_id]                    # 并发探测全部端点并核验身份
ws hosts put <id> --endpoint 1:10.0.0.3:7443,via=mac-mini-m4,bind=10.0.0.1 --endpoint 2:192.168.100.130:7443
ws hosts remove <id>                        # 移除主机及其信任锚定，Host Actor 优雅退出
ws hosts bootstrap <ssh-target> [--dry-run] [--no-sunshine-pair]
ws trust list | ws trust remove <spki>      # 仅本地
ws pair open --ttl 120                      # M3：在服务端本机打开配对窗口
```
主机模板导入导出推迟到 V2。

### 1.4 mDNS 发现 + CPace 配对（M3）
- **发现**：只在允许的接口上浏览 `_workstation-hub._udp.local.`（QUIC 跑在 UDP 上，v1 写成了 `_tcp`，已更正）。主控端用 **legacy 单播应答查询**（从临时端口发查询，不绑 5353），在 Public 网络类别下不触发防火墙确认、不需要管理员步骤（E12）。TXT 记录只放 `v=1` 和 SPKI 前 8 字节，不暴露 OS 或主机名等额外信息。同一 SPKI 的多个地址自动合并成同一主机下的多个端点。
- **配对**：
  1. 用户在服务端本机（或经 SSH）执行 `ws pair open --ttl 120`，服务端显示一个 8 位 base32 配对码；
  2. 用户在主控端输入配对码；
  3. 双方以配对码为口令执行 CPace，握手记录绑定双方 SPKI 与会话标识；
  4. 成功后双方各自锚定对方的 SPKI。
- **限制**：同一时间只允许一个配对窗口；连续失败 3 次即关闭窗口；成功或超时后自动关闭。配对窗口只能经本地 IPC 打开，远端无法发起。

---

## 二、并发探测与就地诊断（`hosts check`）

探测方式：对每个端点并发执行 QUIC 握手，从握手中推导 SPKI 并比对锚定值，再发一次 `Ping` RPC。

| 状态 | 触发条件 | 提示与处理 |
|---|---|---|
| `reachable` | 握手成功，SPKI 与锚定值一致 | 绿色；显示 RTT、出口网卡类型、对端版本，并标出 Active 或 Standby |
| `pinned_key_mismatch` | 端点可达且对端是 ws-daemon，但 SPKI 不一致 | **高危红色告警**：可能是 DHCP 把地址分给了另一台机器，或遭到中间人攻击。拦截该主机的全部业务 RPC，引导用户经 SSH 重新确认 |
| `not_reachable_from_here` | 本机没有能直达该端点子网的接口（如雷电线未插） | 灰色“本端链路未就绪”，不算故障 |
| `blocked_by_dependency` | `via_host` 声明的主机不可达（如 Mac 重启时 Arch 的雷电端点） | 灰色，注明依赖的是哪台主机 |
| `down` / `timeout` | 本机链路在线，但连接超时或被拒绝 | 红色，给出具体原因（超时 / 端口未监听 / 证书被拒），提示检查守护进程、`listen` 配置和防火墙 `7443/udp` |
| `version_incompatible` | `api_revision` 区间不重叠 | 提示升级（可直接调用 `ws hosts bootstrap` 重新部署） |

---

## 三、单写者、原子落盘与差量热协调

1. **单写者**：`hosts.toml` 只由 `ws-agent` 写入；UI 与 CLI 一律经 `ws-local` 提交修改。用户手工编辑文件时，由文件监视发现：校验通过就热生效，否则回滚并发出通知。
2. **原子落盘**：
   - 写入顺序：Schema 校验（`id` 唯一、地址合法、优先级不冲突、`via_host` 不成环）→ 写入 `hosts.toml.tmp` → `FlushFileBuffers` → 把当前版本备份为 `.bak` → `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`；
   - 遇到共享冲突（例如杀毒软件占用文件）时重试 5 次，每次间隔 100ms；
   - 任何一步失败都回滚，并向调用方返回字段级的错误信息。
3. **Host Actor 差量协调**：每台主机一个 tokio 任务，独占这台主机的 Active、Standby 和数据连接，以及在途请求和取消令牌。注册表变化后，只给受影响的 Actor 发消息：

   | 变更 | Actor 行为 |
   |---|---|
   | 新增 | 启动 Actor，开始建立连接 |
   | 移除 / 禁用 | 取消进行中的传输并通知 UI → 发送 `LeaseDisarm` → 关闭各连接 → Actor 退出 |
   | 端点变更 | 重新评估 Active 与 Standby，遵守冷却期；如果当前 Active 端点被删除，按降档处理 |
   | 修改 `id` | 视为“移除 + 新增”。`id` 应保持不变，界面上需要改名时只改 `label` |

   - 其他主机及其正在进行的 moonlight-qt 串流不受影响；
   - 如果被移除的主机正在串流，先提示用户确认。
4. **Home 注册中心跨端同步**（对标 `rex home set`）推迟到 V2。

---

## 四、接入流程与 UI

```mermaid
flowchart LR
    P1["SSH 引导（M1）\n主机密钥确认 → 投递 → 注册 → SPKI 交换"] --> REG["HostRegistry（ws-agent 单写者）\nSchema 校验 + SPKI 锚定"]
    P2["手动端点编辑（M1 CLI / M2 UI）\n仅限已信任主机"] --> REG
    P3["CLI ws hosts put/remove"] --> REG
    P4["mDNS 发现 + CPace（M3）"] --> REG
    REG --> CHK["hosts check\n握手核验 SPKI + 出口网卡分类 + via_host"]
    CHK --> ATOMIC["原子写入 hosts.toml\n失败回滚 .bak"]
    ATOMIC --> EVT["hosts_changed"]
    EVT --> ACT["Host Actor 差量协调\n其他主机零中断"]
```

**ws-ui“添加主机”弹窗分期**：
- **M2，Tab 1：SSH 引导**
  - 输入目标，复选“安装或更新 ws-daemon”“完成后自动配对 Sunshine”；
  - 遇到未知主机密钥时弹出指纹确认框；
  - 实时显示引导日志（解析 → 密钥确认 → 投递 → 注册 → 信任交换 → 端点建议 → 自检）；
  - 结束后显示“现场一次性清单”和端点建议表，由用户确认。
- **M2，Tab 2：端点编辑**
  - 端点优先级表，可拖拽排序：`优先级 | 地址 | 出口网卡（运行时）| via_host | 绑定本机 IP | RTT`；
  - 按钮：“测试全部端点”“保存并热生效”。
- **M3，Tab 3：局域网发现**
  - 列出未绑定的设备，以及已绑定主机新出现的地址；
  - “配对”按钮会提示先在服务端执行 `ws pair open`，再输入配对码。
