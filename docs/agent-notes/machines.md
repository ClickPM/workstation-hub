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
- 本机可用的工具（2026-11-30 实测）：`cargo` / `rustc`、`python3`、`node`、`gh`、Microsoft Edge（`scripts/render-design.sh` 默认用它）；**没有 `odin`**（`ws-ui` 只在 Windows 构建）。

## 换机器 / 换执行器要重核

| 项 | 现状 | 怎么重核 |
|---|---|---|
| 开发机身份 | 本仓库工作副本在 Mac mini 上（`/Users/clcik/Projects/workstation-hub`） | 在别的机器上开发时，规则 10 的 mac 项仍须回 Mac mini 实测 |
| 画板渲染浏览器 | Edge（`/Applications/Microsoft Edge.app`） | 没有时设 `BROWSER=<Chromium 系浏览器>` 再跑 `scripts/render-design.sh` |
| 审查执行器 | 未指定（由所有者在开发阶段指定） | 指定并实测后登记到 `docs/review-workflow.md` § 2 |
