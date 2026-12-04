# 画板索引

> **设计稿是 `ws-ui` 的功能边界**（[`AGENTS.md`](../AGENTS.md) 规则 3）：设计稿没有的界面功能一律不做。清单与计数以本文为准。
> 设计工具是 **Claude Design**。产物是每画板一个 `.dc.html` 文件加一份 `canvas.json` 布局清单，**源文件与每画板一张 PNG 快照都入库**：
> `.dc.html` 是设计的唯一事实来源，PNG 是审查与验收的基准。画布上的后续改动不影响已开工的轮次 / 迭代；改设计走「先拉回 `.dc.html`、重渲 PNG、更新本文」。
> **画板编号只增不改、不重排**；废弃的画板留「已废弃」占位。
> **看画板之前先看 [`DIVERGENCE.md`](DIVERGENCE.md)**：那里逐条记着实现与画板不一致的地方，列到的那几处以实现为准、PNG 不再是它们的验收基准。

## 约定

- 每个设计版本一个目录 `design/<版本目录>/`（首版为 `ws-ui-v2.1/`，与 README「修订记录」的 v2.1 架构同期）：
  - `<Name>.dc.html`：画板源，一画板一文件。**文件名保持 Claude Design 导出时的原名、不加编号前缀**——画板之间用 `<dc-import name="Main">` 按文件名互相引用（02–06 都导入 `Main`），改名会让引用失效。编号只在下表里维护。
  - `<Name>.png`：画板快照，由 [`scripts/render-design.sh`](../scripts/render-design.sh) 从同名 `.dc.html` 渲染（headless Edge / Chrome，scale 1，尺寸 = 文件内的 `$preview`）。画布自带的 PNG 导出件不作基准。
  - `canvas.json`：画布布局清单（各画板位置、frame 尺寸、标题）。桌面画板 frame 统一 **1440 × 900**。
  - `_runtime/`：Claude Design 的画板运行时（React + `support.js`），与 `.dc.html` 同目录才能在浏览器里打开；**不是设计内容**，不审、不改。
  - `EXPORT.md`：导出包自带的说明（原名 `README.md`，入库时改名以免与本索引混淆，内容未改）。
  - 本地查看：`python3 -m http.server -d design/ws-ui-v2.1` 后打开 `http://127.0.0.1:8000/Main.dc.html`（`file://` 会被浏览器拦脚本）。
- **改了 `.dc.html` 必须重跑 `scripts/render-design.sh` 并把 PNG 一起提交**；不在画布与仓库两边各改一份。
- 修订简报（给既有画板补一态 / 新增单张画板）放 `design/<版本目录>/input/revision-NN.md`，编号只增；出稿后同样走「拉回 → 重渲 → 更新下表与变更记录」。
- `.dc.html` 是 HTML 加内联样式，**只作设计源，不复用为代码**：`ws-ui` 是 Odin + Dear ImGui，组件从画板手写。
- **样式取值**：画板的色值集中在 `Main.dc.html` 末尾 `renderVals()` 的 `light` / `darkT` 两个主题对象里（`{{t.*}}`）。
  其中 `surface` / `hover` / `divider` / `text` / `muted` / `accent` / `bg` / `mono` 与 [`docs/ui-reference/themes/`](../docs/ui-reference/themes/)（`themes.json`，含 `imgui_color_mapping`）的 Interface / Terminal 色板逐值一致；
  `faint` / `card` / `line` / `ok` / `warn` / `err` / `track` / `onAccent` / `*Soft` / `shadow` 是画板**新增**、主题文件里还没有的 token。
  实现期（首个 `ws-ui` 轮）把两者合并成 `client-odin/ui/` 下唯一的主题模块，并把新增 token 回写主题文件；页面代码不写颜色 / 尺寸字面量（规则 3）。两边取值冲突时先记 [`DIVERGENCE.md`](DIVERGENCE.md) 再交所有者裁定。
- [`docs/ui-reference/rex-windows/`](../docs/ui-reference/rex-windows/) 的 Rex 截图是**视觉参考，不是功能边界**；功能只认本目录的画板。
- 每张画板的实现轮次见仓库根 [`ROUNDS.md`](../ROUNDS.md) § 2；实现收口时把下表「状态」改为 `已实现（R<N> / iteration-NN）`。

## 画板

| 编号 | 名称（`canvas.json` 标题） | 页面 | 设计版本 | .dc.html | PNG | 状态 |
|---|---|---|---|---|---|---|
| 01 | 主窗口 · 主机概览（浅色） | 主窗口 | ws-ui-v2.1 | [`Main.dc.html`](ws-ui-v2.1/Main.dc.html) | [`Main.png`](ws-ui-v2.1/Main.png) | 已实现（R4 / R5 / R6） |
| 02 | 主窗口 · 主机概览（深色） | 主窗口 | ws-ui-v2.1 | [`MainDark.dc.html`](ws-ui-v2.1/MainDark.dc.html) | [`MainDark.png`](ws-ui-v2.1/MainDark.png) | 已实现（R4 / R5 / R6） |
| 03 | 快速切换浮层 Ctrl+K | 主窗口浮层 | ws-ui-v2.1 | [`Switcher.dc.html`](ws-ui-v2.1/Switcher.dc.html) | [`Switcher.png`](ws-ui-v2.1/Switcher.png) | 已实现（R5 / R6） |
| 04 | 添加主机 · SSH 引导（确认主机密钥） | 添加主机（模态） | ws-ui-v2.1 | [`AddHost.dc.html`](ws-ui-v2.1/AddHost.dc.html) | [`AddHost.png`](ws-ui-v2.1/AddHost.png) | 已实现（R5 / R6） |
| 05 | 添加主机 · 现场清单与端点建议 | 添加主机（模态） | ws-ui-v2.1 | [`AddHostDone.dc.html`](ws-ui-v2.1/AddHostDone.dc.html) | [`AddHostDone.png`](ws-ui-v2.1/AddHostDone.png) | 已实现（R5 / R6） |
| 06 | 设置 · 剪贴板 | 设置（模态） | ws-ui-v2.1 | [`Settings.dc.html`](ws-ui-v2.1/Settings.dc.html) | [`Settings.png`](ws-ui-v2.1/Settings.png) | 已实现（R5 / R6） |
| 07 | 添加主机 · 局域网发现与 CPace 配对 | 添加主机（模态） | ws-ui-v2.1 | [`AddHostDiscover.dc.html`](ws-ui-v2.1/AddHostDiscover.dc.html) | [`AddHostDiscover.png`](ws-ui-v2.1/AddHostDiscover.png) | 已实现（R6） |
| 08 | 设置 · 环境策略编辑器 | 设置（模态） | ws-ui-v2.1 | [`SettingsPolicies.dc.html`](ws-ui-v2.1/SettingsPolicies.dc.html) | [`SettingsPolicies.png`](ws-ui-v2.1/SettingsPolicies.png) | 已实现（R6） |
| 09 | 添加主机 · 添加端点（展开态） | 添加主机（模态） | ws-ui-v2.1 | [`AddHostEndpoint.dc.html`](ws-ui-v2.1/AddHostEndpoint.dc.html) | [`AddHostEndpoint.png`](ws-ui-v2.1/AddHostEndpoint.png) | 已实现（R5 / R6） |

画布：Claude Design 项目「Workstation Hub · ws-ui 设计稿 v2.1」（导出包 `Workstation Hub · ws-ui 设计稿 v2.1-project.zip`，画布 URL 未随导出包提供，拿到后补在此处）。

### 画板要点（只记边界，细节看 PNG）

- **01 / 02**：同一主窗口的浅 / 深两态（02 以 `dark` 参数导入 01）。左侧 240px 主机树（本机 CKROG14AIR、Mac mini M4、Arch Linux 130；主机图标带在线点、行尾雷电图标标当前信道；子项概览 / 显示器 / 串流 / 剪贴板 / 现场清单，现场清单带待处理计数徽章）；页头为连接状态点 + 主机名 + 系统版本，右侧「测试全部端点」「更多操作」两个图标按钮。
  右侧「概览」六张卡：信道（本机 ↔ 主机拓扑：Active 雷电实线、Standby 有线虚线，各带地址与 RTT；「编辑端点」入口）、显示器（以显示器名为标题：当前视频源示意 + 输入源单选 本机 USB-C / Mac mini M4 HDMI-1、「我手动切过输入」重同步按钮）、串流（预览缩略图上的播放按钮即开始串流；分辨率 / 刷新率、Sunshine 版本、moonlight-qt；窗口 / 无边框全屏切换）、剪贴板（文本 / 图片 / 文件三个同步类型开关，「文件」= 小文件自动落盘 ≤ 8 MB、默认关；最近条目带方向与时间，文件条目带拉取按钮）、环境策略（3 条「触发 → 动作」规则带开关，「本机熄屏 → Mac 熄屏」带锁标记、默认关；「新建规则」入口）、事件流（「打开诊断」入口）；底部状态栏（ws-agent 连接点 + 雷电 / 有线 / Wi‑Fi 出口网卡图标）。
- **03**：Ctrl+K 快速切换浮层：输入框筛选或添加主机；按主机分组、每项带图标的动作（显示器切到本机 / Mac mini M4、串流、拉取 设计评审.pdf、现场清单带待处理计数）；底部「添加主机」Ctrl+Shift+N。
- **04**：添加主机 · SSH 引导页签：`ssh://` 目标输入 +「安装 ws-daemon」「配对 Sunshine」两个勾选；横向八步进度（解析 / 主机密钥 / 探测 / 安装 / 注册服务 / 信任交换 / 端点 / 自检），当前第 2 步——known_hosts 无记录时对照服务端 `ssh-keygen -lf` 人工核对 ED25519 指纹，选「一致，继续」/「不一致」；左侧页签 SSH 引导 / 端点 / 局域网发现（标 M3）；下方是同构 CLI `ws hosts bootstrap` 的实时输出。
- **05**：引导完成后的「端点」页签：主机名 + SPKI / Sunshine 状态徽章；端点表（拖动排序、地址、出口、经由 `via_host`、绑定本机 IP、RTT、Active / Standby，「添加端点」入口）；现场清单（6/8 进度，只检测不修改，待处理项带复制命令按钮，可重新检测）；底部「测试端点」「保存」。展开态见画板 09。
- **06**：设置弹窗 · 剪贴板页（左侧搜索 + 10 个分类，本版只画了「剪贴板」一页）：本机 ⇄ Mac mini M4 总开关；文本 / 图片开关；文件传输方式下拉（按需拉取 / ≤ 8 MB 自动落盘，默认按需拉取）；敏感条目、落地文件来源标记为锁定项；主机列表（Mac mini M4：E7 粘贴授权待实测警示 + 已同步类型 + 进入调整；Arch Linux 130 不支持）。
- **07**：添加主机 · 局域网发现与 CPace 配对页签：监听 `_workstation-hub._udp.local.`（仅允许接口、不暴露未信任设备 OS/主机名，仅显示 SPKI 前 8 字节与合并后的候选端点地址）；未绑定设备带「配对」入口，已绑定主机发现新地址带「合并到端点」入口；展开的 CPace 配对卡片含 3/3 尝试限流徽章、服务端 `ws pair open --ttl 120` 复制命令、8 位 base32 配对码（带倒计时）与备注名输入、「确认配对」/「取消」。
- **08**：设置弹窗 · 环境策略编辑器页：右上「重载配置」「+ 新建规则」；规则列表（沿用触发胶囊 → 动作胶囊、最近触发时间、启用开关与删除；`display_sleep` 带锁警示、`custom_hook` 标 `at_most_once`）；下方规则编辑表单含规则 ID、启用开关、校验通过徽章、5 种触发器（`master_usb_arrived` / `master_display_off` / `master_session_unlocked` / `master_session_locked` / `master_lid_closed`）与防抖或 VID/PID 条件、动作列表（`ddc_switch` / `display_wake` / `display_sleep` / `custom_hook`，严禁远程锁屏）、`display_sleep` 熄屏不锁屏安全警示条、「还原」「保存并热生效」。
- **09**：画板 05 的「添加端点」展开态：端点表末行内联编辑（地址、固定端口提示、运行时出口、经由主机、绑定本机 IP、RTT / SPKI 探测状态、添加 / 取消）；底部保留「测试端点」「保存」。

> **未画的页面**（设置的其余 8 个分类、显示器 / 串流 / 剪贴板子页、诊断页、现场清单页，以及页头「更多操作」菜单、剪贴板主机行「调整」打开的内容等）按规则 3 **不在功能边界内**；
> 需要时先出修订简报补画板，再进轮次 / 迭代。

## 变更记录

| 日期 | 变更 |
|---|---|
| 2026-11-30 | 首版入库：`ws-ui-v2.1` 六张画板（01–06）+ `canvas.json` + `_runtime/`，PNG 由 `scripts/render-design.sh` 渲染（headless Edge，1440 × 900） |
| 2026-12-01 | 画板修订（同一导出包新版，原地替换 `ws-ui-v2.1/`）：01 / 03 / 04 / 05 / 06 的 `.dc.html` 更新——整体精简为图标化布局，信道卡改拓扑图、显示器卡改输入源单选、串流卡改预览缩略图（「开始串流」并入播放按钮）、剪贴板改同步类型开关、页头去掉 host_id / PresenceLease 行，新增「更多操作」「新建规则」「添加端点」入口；06 的小文件自动落盘并入文件传输方式下拉、E7 提示改为主机行警示；02 源未变、随 01 重渲。`canvas.json` / `_runtime/` / `EXPORT.md` 未变；六张 PNG 全部重渲（headless Edge，1440 × 900） |
| 2026-12-03 | 补齐 R6（M3）画板 07 / 08：`AddHostDiscover.dc.html`（局域网发现与 CPace 配对）与 `SettingsPolicies.dc.html`（设置 · 环境策略编辑器）入库；同步更新 `canvas.json`、`_runtime/support.js` 与 `EXPORT.md`，并用 `scripts/render-design.sh` 重渲全部 8 张 PNG（headless Edge，1440 × 900） |
| 2026-12-03 | 归档所有者提供的画板 09 展开态；继续复用 Main 与现有运行时，新增同名 PNG，01–08 不变 |
| 2026-12-04 | R6 批次 4B 完成画板 01–09 的 `ws-local` 接线：局域网发现 / CPace、文件剪贴板与快速拉取、环境策略编辑器；状态列更新为已实现，布局与主题 token 未改 |
