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
| 01 | 主窗口 · 主机概览（浅色） | 主窗口 | ws-ui-v2.1 | [`Main.dc.html`](ws-ui-v2.1/Main.dc.html) | [`Main.png`](ws-ui-v2.1/Main.png) | 未实现 |
| 02 | 主窗口 · 主机概览（深色） | 主窗口 | ws-ui-v2.1 | [`MainDark.dc.html`](ws-ui-v2.1/MainDark.dc.html) | [`MainDark.png`](ws-ui-v2.1/MainDark.png) | 未实现 |
| 03 | 快速切换浮层 Ctrl+K | 主窗口浮层 | ws-ui-v2.1 | [`Switcher.dc.html`](ws-ui-v2.1/Switcher.dc.html) | [`Switcher.png`](ws-ui-v2.1/Switcher.png) | 未实现 |
| 04 | 添加主机 · SSH 引导（确认主机密钥） | 添加主机（模态） | ws-ui-v2.1 | [`AddHost.dc.html`](ws-ui-v2.1/AddHost.dc.html) | [`AddHost.png`](ws-ui-v2.1/AddHost.png) | 未实现 |
| 05 | 添加主机 · 现场清单与端点建议 | 添加主机（模态） | ws-ui-v2.1 | [`AddHostDone.dc.html`](ws-ui-v2.1/AddHostDone.dc.html) | [`AddHostDone.png`](ws-ui-v2.1/AddHostDone.png) | 未实现 |
| 06 | 设置 · 剪贴板 | 设置（模态） | ws-ui-v2.1 | [`Settings.dc.html`](ws-ui-v2.1/Settings.dc.html) | [`Settings.png`](ws-ui-v2.1/Settings.png) | 未实现 |

画布：Claude Design 项目「Workstation Hub · ws-ui 设计稿 v2.1」（导出包 `Workstation Hub · ws-ui 设计稿 v2.1-project.zip`，画布 URL 未随导出包提供，拿到后补在此处）。

### 画板要点（只记边界，细节看 PNG）

- **01 / 02**：同一主窗口的浅 / 深两态（02 以 `dark` 参数导入 01）。左侧 240px 主机树（本机 CKROG14AIR、Mac mini M4、Arch Linux 130，各挂概览 / 显示器 / 串流 / 剪贴板 / 现场清单子项与信道徽章）；右侧「概览」六张卡：信道（双连接热备 Active / Standby、升降档规则）、显示器（当前视频源推导 + 置信度、DDC 切换、「我手动切过输入」）、串流（常驻虚拟屏、官方签名校验、强制加密、窗口 / 无边框全屏）、剪贴板（Win↔Mac、小文件自动落盘默认关、文件按需拉取）、环境策略（3 条非锁屏策略，「熄屏不锁屏」需按主机开启）、事件流；底部状态栏（agent 管道连接、本机出口网卡、主机计数）。
- **03**：Ctrl+K 快速切换浮层：按主机分组的动作（DDC 切换、串流、拉取剪贴板文件、现场清单），可直接输入 `ssh://` 添加主机。
- **04**：添加主机向导第 2/8 步——known_hosts 无记录时人工核对 ED25519 指纹后才继续；左侧「局域网发现」标 M3；底部是同构 CLI `ws hosts bootstrap` 的实时输出。
- **05**：引导完成：端点表（优先级拖动排序、出口网卡、`via_host`、绑定本机 IP、RTT、Active / Standby）、现场一次性清单（只检测不修改）。
- **06**：设置弹窗 · 剪贴板页（左侧 10 个分类，本版只画了「剪贴板」一页）：文本 / 图片 / 敏感条目、文件按需拉取、小文件自动落盘（默认关、≤ 8MB）、来源标记始终开启、按主机覆盖（Arch 不支持）。

> **未画的页面**（设置的其余 9 个分类、显示器 / 串流 / 剪贴板子页、诊断页、现场清单页、局域网发现页等）按规则 3 **不在功能边界内**；
> 需要时先出修订简报补画板，再进轮次 / 迭代。

## 变更记录

| 日期 | 变更 |
|---|---|
| 2026-11-30 | 首版入库：`ws-ui-v2.1` 六张画板（01–06）+ `canvas.json` + `_runtime/`，PNG 由 `scripts/render-design.sh` 渲染（headless Edge，1440 × 900） |
