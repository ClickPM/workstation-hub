# 实测机器与本机事实

> 相关：`AGENTS.md` 规则 10（平台改动在目标机实测）。实测拓扑的详细数据在 [`docs/research/01-baseline-and-rex-audit.md`](../research/01-baseline-and-rex-audit.md) § 1.4。

## 三台机器

| 角色 | 机器 | 系统 | 关键事实 |
|---|---|---|---|
| Windows 主控端 | ROG 幻14 Air（主机名 `CKROG14AIR`） | Windows | 跑 `ws-agent` / `ws-ui` / `ws.exe`；USB4 网卡走雷电、另有有线与 Wi‑Fi；显示器 `XMI27A1` 经 USB‑C 接入 |
| macOS 服务端 | **Mac mini M4（Mac16,10）——就是本仓库所在的开发机**（本机） | macOS 27.2.1（Build 26B131，2026-11-30 实测） | `bridge0` 桥接 3 个雷电口 + 2 个有线口，同时持有 `10.0.0.2/24` 与 `192.168.100.169/24`，MTU 1500；Wi‑Fi `en1` 在共享网段、须排除在监听面之外 |
| Linux 服务端 | Arch Linux 130 | Arch（GNOME + GDM） | 经 Mac `bridge0` 走雷电路径到达（`10.0.0.3`）；GNOME RDP `:3389` |

## 在本机（Mac mini）上工作时

- macOS / 网络 / Sunshine 相关的结论**用只读探针在本机核实**，别凭文档假设：`sw_vers`、`ifconfig bridge0`、`pmset -g`、`netstat -rn`、`system_profiler SPDisplaysDataType`。
  2026-11-30 红队审计时，文档里「macOS 27.0.1」「雷电与有线是不同子网」两条都被本机探针推翻过。
- 系统版本可能已升级：引用版本号前重跑 `sw_vers`。
- 旧原型仓库在 `/Users/clcik/Projects/workstation-dashboard`（本机），退役清单见 `docs/architecture/03` § 四。
- **不要从 `/` 或 `~` 做全盘遍历**（`find`、`grep -r`、`du`、`fd`、`rg` 等），只在 worktree 或明确的目录里搜（本机；所有者规定，2026-12-01）。
  - 现象：2026-12-01 约 15:13 起，`cargo check`（连空项目也是）、`df`、`mount`、`lsof` 全部卡在内核里不返回，进程处于 `U` 状态；`NetAuthSysAgent`、`fseventsd`、`diskarbitrationd` 一并卡住。
  - 真因：`~/WinD` 是指向 ROG `smb://…/D` 的自动挂载，一次从 `/` 开始的 `find` 遍历进了这块卷，挂载随之死掉。cargo 给 `target/` 设「不备份」属性时会让 Spotlight 查询所有已挂载的卷，于是卡在这块死卷上。
  - 判据：`ps -axo pid,stat,comm` 里有长时间处于 `U` 状态的进程，且 `mount` 本身不返回。
  - 怎么办：不要杀进程、不要重启；请所有者卸载那块 SMB 卷（当时由总监督在所有者同意后卸载，cargo 随即恢复）。
- 本机可用的工具（2026-11-30 实测）：`cargo` / `rustc`、`python3`、`node`、`gh`、Microsoft Edge（`scripts/render-design.sh` 默认用它）；**没有 `odin`**（`ws-ui` 只在 Windows 构建）。

## 换机器 / 换执行器要重核

| 项 | 现状 | 怎么重核 |
|---|---|---|
| 开发机身份 | 工作副本有两份：Mac mini `/Users/clcik/Projects/workstation-hub`；ROG `D:\variFlight_work\workstation-hub`（R0 起在 ROG 上开发，2026-12-01）。ROG 经 SSH 别名 `mac`（`192.168.100.169`）/ `130`（`192.168.100.130`）免密访问另两台 | 在 ROG 上开发时，mac / linux 项经 SSH 在目标机执行；需要 GUI / 现场的步骤仍须所有者在目标机前完成 |
| ROG SSH 私有参考目录（2026-12-02 所有者补充） | Mac 与 Arch Linux 的 SSH 私有配置与参考文档位于 `D:\variFlight_work\VariFlightWork\AI基础设施\_private`；本机 `~/.ssh/config` 已配置 `mac`（`192.168.100.169`，用户 `clcik`）与 `130`（`192.168.100.130`，用户 `chenkun`）免密直连 | **遵守规则 8**：仅记录目录位置与别名，严禁将 `_private` 或 `~/.ssh/` 中的任何私钥、凭据、密码抄入仓库或日志 |
| ROG 桌面拓扑（2026-12-02 实测） | **在桌面拓扑**：`以太网 4`（`USB4(TM) P2P Network Adapter`，Up 20 Gbps，`10.0.0.1/24`，ifIndex 15）在线，`Find-NetRoute -RemoteIPAddress 10.0.0.2` 直走 `以太网 4`；`WLAN` Up 573.5 Mbps；`XMI27A1`（Mi Monitor）经 USB‑C 接入 | 每次开机/挪动工位后重跑 `Get-NetAdapter`、`Find-NetRoute -RemoteIPAddress 10.0.0.2`、`WmiMonitorID` |
| ROG 硬件与工具链（2026-12-02 实测） | CPU 为 `AMD Ryzen 9 8945HS w/ Radeon 780M Graphics`（8 物理核 / 16 逻辑处理器）；`rustc 1.98.1`、`cargo-deny 0.22.2`（用户态装于 `%USERPROFILE%\.cargo\bin\cargo-deny.exe`）、MSVC VS 2022 Build Tools、`gh`（`ClickPM`）、Python `C:\Python314\python.exe`、`Git Bash` 5.2.37（`C:\Program Files\Git\bin\bash.exe`） | **PowerShell PATH 坑**：默认 `bash` 命中 `C:\WINDOWS\system32\bash.exe`（WSL），跑 `scripts/validate.sh` / `scripts/review.sh` 须显式用 `"C:\Program Files\Git\bin\bash.exe"`（跑 `review.sh` 另须把指向 `/c/Python314/python` 的 `python3` shim 放到 `PATH` 前面） |
| `XMI27A1` 跨机 EDID 差异（2026-12-02 实测） | Windows USB‑C 读到的 `EDID[12..16]` 为 `13 00 00 00`（原 `EDID[8..18]` 算法得 `xmi27a1-e169ae8480f24a3f`），Mac HDMI 为 `12 01 00 00`（`xmi27a1-9a5e19b758511d6b`）；但 `0xFF` ASCII 序列号描述符 `"5877500079568"` 两端逐字节一致 | 计算 `edid_hash` 须按 `02` § 3.2 最新约定（优先取 `0xFF` ASCII 序列号，由 `ws-proto` 统一提供） |
| ROG 的 cargo 产物位置 | 用户级环境变量 `CARGO_TARGET_DIR=D:\target`（2026-12-01 实测）：所有 spike 共用 `D:\target\release\`，工程目录下**没有** `target/` | `echo $CARGO_TARGET_DIR`；找不到 exe 时先看这里 |
| ROG 上结束后台原生进程 | Git Bash（msys）的 `kill $!` 杀不掉后台启动的原生 Windows exe（2026-12-01 实测） | 用 `taskkill /PID <pid> /F` 或 PowerShell `Stop-Process` |
| 画板渲染浏览器 | Edge（`/Applications/Microsoft Edge.app`） | 没有时设 `BROWSER=<Chromium 系浏览器>` 再跑 `scripts/render-design.sh` |
| Windows 上渲染画板（2026-12-01 实测，`CKROG14AIR` Git Bash） | 脚本找不到 Edge；`python3` 是 WindowsApps 占位符（exit 49），真 Python 在 `/c/Python314/python` | 建一个 `python3` → `python` 的 shim 放到 PATH 前面，再 `BROWSER="/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe" bash scripts/render-design.sh`；git `core.autocrlf=true`，比对导出包与入库文件要用 `git hash-object --no-filters`，不要直接 `cmp` 工作区 |
| 审查执行器 | 未指定（由所有者在开发阶段指定） | 指定并实测后登记到 `docs/review-workflow.md` § 2 |
