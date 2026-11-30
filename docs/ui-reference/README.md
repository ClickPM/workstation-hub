# UI 参考规范与内置主题库（参考 Windows Rex）

> **目的**：归档 Windows Rex 客户端实拍界面作为 `workstation-hub`（`client-odin` + Dear ImGui 1.92+）的视觉与交互基线，并将内置的 `Default Light` 与 `Default Dark` 主题及界面默认参数结构化沉淀为可直接消费的配置文件。

---

## 一、已归档界面原图清单 (`rex-windows/` · 2879×1715 无损 PNG)

| 序号 | 文件 | 界面模块 | 对 Workstation Hub 的关键参考点 |
|---|---|---|---|
| 01 | [01-main-light.png](rex-windows/01-main-light.png) | 主窗口（浅色默认） | 无边框一体标题栏、左侧 `240px` 主机树（`CKROG14AIR`/`Arch Linux`/`Mac mini` + 异常告警主机 `openWrt Home`）、右侧主工作区、极简状态图标 |
| 02 | [02-main-dark.png](rex-windows/02-main-dark.png) | 主窗口（深色默认） | 同款三段式布局在深色主题（`surface=#262626`、`background=#14171e`）下的层级对比与边框柔和度 |
| 03 | [03-app-menu-light.png](rex-windows/03-app-menu-light.png) | 左上角一级应用菜单 | 圆角悬浮菜单、顶部全局 `Search` 框、功能分组分割线与右侧快捷键提示（`Ctrl+,`、`Ctrl+Shift+P`） |
| 04 | [04-app-menu-submenu-light.png](rex-windows/04-app-menu-submenu-light.png) | 应用菜单二级级联（View） | 级联子菜单交互（主题切换、自适应调色板、侧边栏切换 `Ctrl+/`、全屏 `F11`） |
| 05 | [05-command-palette-light.png](rex-windows/05-command-palette-light.png) | 命令面板（Command Palette） | 居中聚焦搜索框（`Type a command...`）、快捷键绑定展示、底部 `Edit Ctrl+↵` / `Run ↵` 操作提示 |
| 06 | [06-session-switcher-light.png](rex-windows/06-session-switcher-light.png) | 主机 / 会话快速切换面板 | `Filter or create...` 分组过滤窗（按 `CKROG14AIR` / `Arch Linux` / `Mac mini` 归组）+ 底部快捷创建项，适合直接复用为 Workstation Hub 快速切主机/显示器/串流浮层 |
| 07 | [07-settings-theme-light.png](rex-windows/07-settings-theme-light.png) | 设置弹窗 — Theme（浅色） | 居中模态弹窗（左分类导航 + 搜索框，右配置列表 + 开关控件 + 横向可视化主题预设卡片），`Appearance = Auto` 跟随系统浅色 |
| 08 | [08-settings-theme-dark.png](rex-windows/08-settings-theme-dark.png) | 设置弹窗 — Theme（深色） | 同一设置弹窗在深色主题下的半透明背景遮罩、控件高亮态与预设卡片展示 |

---

## 二、结构化主题配置文件 (`themes/`)

- 浅色内置主题：[themes/default-light.toml](themes/default-light.toml)
- 深色内置主题：[themes/default-dark.toml](themes/default-dark.toml)
- 统一机器可读全量包（含 `ui_defaults`、`presets` 与 `imgui_color_mapping`）：[themes/themes.json](themes/themes.json)

### 核心色板对照表（Interface & Terminal 精确 Hex）

| 分组 | Token | Default Light | Default Dark | 在 Workstation Hub 中的语义用途 |
|---|---|---|---|---|
| **Interface** | `surface` | `#e6e6e9` | `#262626` | 左侧主机栏、标题栏、弹窗侧栏、卡片与输入控件底色 |
| **Interface** | `surface_hover` | `#d7d7dc` | `#333333` | 列表项悬停、当前选中主机/页面、次级按钮底色 |
| **Interface** | `divider` | `#00000033` | `#404040` | 面板分割线、模态窗及卡片描边 |
| **Interface** | `text` | `#111318` | `#ffffff` | 标题、主机名、正文与按钮主文字 |
| **Interface** | `muted_text` | `#464a52` | `#d1d1db` | 说明文案、信道延迟/速率副标题、快捷键提示 |
| **Interface** | `overlay` | `#000000` | `#ffffff` | 对比基准 / 遮罩叠加基准色 |
| **Interface** | `accent` | `#0969da` | `#5b9cff` | 开关激活态、主高亮、选中框与当前活动信道指示 |
| **Terminal** | `background` | `#fafafa` | `#14171e` | 右侧主画布、串流黑边外框、日志/配置面板主底色 |
| **Terminal** | `text` | `#1f2328` | `#d8dee9` | 右侧面板/日志默认正文文字 |
| **Terminal** | `cursor` | `#1f2328` | `#d8dee9` | 输入光标与焦点指示器 |
| **Terminal** | `cursor_text` | `#fafafa` | `#14171e` | 光标反白字符色 |
| **Terminal** | `selection` | `#b6d5fb` | `#3a588c` | 文本/多行日志选区底色 |
| **Terminal** | `selected_text` | `#1f2328` | `#d8dee9` | 选区内文字色 |

> **说明**：`Interface` 与 `Terminal` 色板均直接提取自 Rex 主题编辑器精确 Hex，并在保留其余预设默认值（如 `default_sidebar_width = 240`、`ui_font_family = "Segoe UI"` 等）后结构化沉淀于 `themes/`（编辑详情页原图未冗余归档）。`ANSI COLORS`（Normal 0–7 / Bright 8–15）因编辑窗未直接显示色值文本，已从主题编辑器色块逐格采样持久化至上述 TOML/JSON 中（标记 `ansi_precision = "sampled-from-screenshot-jpg"`），满足日志分级着色、状态绿/黄/红徽章与终端语义一致性需求。

---

## 三、Odin + Dear ImGui 1.92+ 界面设计借鉴要点

1. **三段式极简布局与主机树（对标图 01 / 图 02）**：
   - **自绘无边框标题栏**：融合菜单触发器、快捷操作图标（搜索/布局/新增/全屏）与当前视图标题，背景使用 `interface.surface`；
   - **左侧主机与显示拓扑栏（默认宽 `240px`）**：按主机分组展示在线态、活动信道徽章（如 `TB4 20G` / `LAN 1G`）、状态告警图标（如 `host_id_mismatch!` 橙/红感叹号，参考图中 `openWrt Home` 样式），子项挂载“显示器 DDC 输入”、“串流视口”、“剪贴板同步”快捷入口；
   - **右侧主工作区（`terminal.background`）**：用于承载主机详情仪表盘、Moonlight 零拷贝串流画布、或共享显示器拓扑视图。
2. **现代设置模态窗与快速浮层交互（对标图 05 / 图 06 / 图 07 / 图 08）**：
   - 保留 `Appearance = Auto | Light | Dark` 跟随 Windows 系统深浅色切换；
   - 保留系统托盘常驻、窗口位置记忆、`Minimize to Tray on Quit`、以及 `UI Scale Factor` 缩放控制；
   - **中文字体补充**：Rex 界面默认使用 `Segoe UI`，在 `client-odin` 中需通过 ImGui 1.92+ 动态字库为 `Segoe UI` 挂载 `Microsoft YaHei UI` (`msyh.ttc`) 汉字回退字形。
3. **Dear ImGui 颜色表直连规范**：
   - 初始化时加载 `themes.json` 中的 `imgui_color_mapping`，将 `ImGuiCol_WindowBg` 映射到 `terminal.background`，`ImGuiCol_ChildBg`/`ImGuiCol_FrameBg`/`ImGuiCol_TitleBg` 映射到 `interface.surface`，`ImGuiCol_CheckMark`/`ImGuiCol_SliderGrab`/`ImGuiCol_HeaderActive` 映射到 `interface.accent`，确保无需硬编码魔法颜色即可实现一键秒切浅色/深色主题。
