# 02 — 技术栈可行性评估：Windows Odin 主控端与 Rust vs Zig 服务端

> 本文评估两项技术栈选型的真实工程成本，并给出最终裁决：
> - **协作服务端用 Rust 还是 Zig**；
> - **Windows 主控端采用 Odin** 时，在界面精致度、中文与 IME 输入、高 DPI、异步网络/TLS/QUIC、Win32 COM/OLE 剪贴板以及 Moonlight 零拷贝串流各方面的代价。
>
> **修订版 v2（2026-11-30，红队审计后）**：
> - Windows 端由“Odin 进程内链接 Rust `staticlib`”改为 **`ws-agent.exe`（Rust）+ `ws-ui.exe`（Odin）双进程**（审计 P0-6）；
> - 更正 ImGui 绑定与“MVP 零 C++”两处事实（U2、F9、F10）；
> - 更新 Zig 版本状态（F17）；
> - 新增 §四，用与 Zig 相同的标准审视 Odin（U5）。

---

## 一、协作服务端选型：Rust vs Zig

协作服务端需要长期常驻运行在 **macOS arm64（Mac mini M4）** 与 **Linux x86_64（Arch Linux 130）** 上，承担以下职责：
- QUIC/mTLS 服务端与信任库；
- OS 底层能力：IOKit `IOAVService`、`CGVirtualDisplay`、NSPasteboard、Linux D-Bus / Mutter / `i2c-dev`；
- Sunshine API 托管与大文件流式传输。

同时要求低内存占用，并能 7×24 稳定运行。

### 1.1 逐项对比（2025–2026 生态核验）

| 评估维度 | **Rust（1.8x 稳定版）** | **Zig（0.16.0，2026-04 发布）** | 胜出方 |
|---|---|---|---|
| **TLS / QUIC / 异步网络** | `tokio` + `quinn` + `rustls`：经过审计的 TLS 1.3、mTLS、多路复用流与背压，开箱可用 | **硬伤**：标准库 `std.crypto.tls` 只有客户端（`ziglang/zig#14171`；截至 0.16.0 仍未见服务端）；社区 TLS 与 QUIC 实现尚不成熟；0.16 刚把 I/O 改为 `std.Io` 接口 | **Rust（决定性）** |
| **mDNS / D-Bus / 剪贴板** | `mdns-sd`、`zbus`（纯 Rust 异步 D-Bus，可直接操作 Mutter、logind、systemd）、`libddcutil` 绑定 | 缺少成熟的纯 Zig 库，需要 `@cImport` 包装 C 库并手写异步胶水 | **Rust（决定性）** |
| **macOS 框架绑定** | `objc2`（`objc2-app-kit`、`objc2-foundation`、`objc2-core-graphics`），类型安全的 `Retained<T>` | `zig-objc` + `@cImport`，基于无类型的 `objc_msgSend` 派发 | **Rust（更安全）** |
| **Apple Silicon DDC 与虚拟屏** | 私有 `IOAVService`（约 150 行）与 `CGVirtualDisplay` 都需要 `dlsym` 或私有头文件 | 工作量相同 | 平手（受制于 OS） |
| **跨平台编译** | Linux 用 `cargo-zigbuild` 交叉编译；macOS 需要 Apple SDK 或在 Mac 本机编译；签名可在任意平台用 `rcodesign` 完成 | Linux 交叉编译很强；macOS 链接 AppKit/IOKit 同样需要 Apple SDK | Linux 略胜 / macOS 平手 |
| **常驻内存与稳定性** | `worker_threads(2)` + 有界通道 + 限制 `quinn` 窗口。**修订后的预算：空闲 ≤ 30MB，传输峰值 ≤ 80MB**（含 AppKit 等框架开销，以实测为准；v1 的“8–15MB 实测”没有依据）。编译期消除释放后使用（UAF）和数据竞争 | 1–5MB，分配器控制更细；但在高并发异步网络和分片传输场景下，悬垂指针与泄漏风险明显更高 | Zig 省内存 / Rust 工程更稳 |
| **生态稳定性与 AI 编程效率** | 1.x 向后兼容，资料与 crate 样例丰富，LLM 生成准确率高 | 0.15 的 “Writergate” 与 0.16 的 `std.Io` 重构让许多旧三方包失效，版本分裂，AI 容易写错 | **Rust（决定性）** |
| **与主控端共享协议与状态机** | 协议、QUIC 传输、信任、信道管理、剪贴板分片逻辑，**同一份 Rust 代码同时编译进 `ws-daemon` 和 `ws-agent`** | 需要两端分别实现，或维护脆弱的 C 封装 | **Rust（决定性）** |

### 1.2 服务端结论
**协作服务端选定 Rust。** 主控端的 `ws-agent` 同样用 Rust 编写，与 `ws-daemon` 共享 `ws-proto` / `ws-core`，协议和状态机都不用重复实现。

---

## 二、Windows 主控端采用 Odin 的审计

### 2.1 Odin 的 Windows 内置生态（`github.com/odin-lang/Odin`）
- **图形与窗口（强项）**：`vendor:directx` 自带 `d3d11`、`d3d12`、`dxgi`、`d3d_compiler`；另有 `sdl3`、`glfw`、`microui`、`stb`。缺少 Direct2D、DirectWrite、DirectComposition 的绑定。
- **Win32 API（`core:sys/windows`）**：覆盖了 user32、kernel32、gdi32、shell32 等基础部分。修订后，DDC、会话、电源、网卡这类硬件 API 改由 Rust 的 `ws-agent` 通过 `windows` crate 调用，**Odin 不再需要为它们补写 `foreign import`**。
- **网络与异步（短板）**：只有 `core:net` 和 `core:nbio`（Windows 下基于 IOCP），没有 TLS、QUIC、mDNS。修订后 Odin 只需要实现命名管道的重叠 I/O 加 CBOR 编解码，网络栈全部在 agent 里。
- **C ABI 互操作（强项）**：直接使用 MSVC `link.exe`，`foreign import` 可以链接 `.lib`/`.dll`。这是它链接 Dear ImGui 与 V1 `libwsstream` 的基础。

### 2.2 Odin 下的 UI 方案横评

| 方案 | 绑定与构建 | 中文与 IME | 精致度与 DPI | 串流视口融合 | 评价 |
|---|---|---|---|---|---|
| **(a1) Dear ImGui 1.92+** | **`Capati/odin-imgui`**（目前绑定 **1.92.9b-docking**，上游最新 **1.93.1**，2026-11-26，绑定有滞后；v1 引用的 `L-4/odin-imgui` 已经 404）。需要 **premake + Python + MSVC** 编译 C++ 源码，**所以 MVP 阶段就已经需要 C++ 工具链**，v1 的“MVP 零 C++”不成立 | **部分满足**：1.92 起支持按需动态加载字形（`msyh.ttc`），不再需要预烘焙几十 MB 的字库纹理；候选窗可以定位到光标附近；但 `InputText` 仍不支持内联下划线预编辑（`ocornut/imgui#5878` 至今未关闭），由系统 IMM 弹出一个跟随光标的预编辑小窗代替。彩色 emoji 需要 FreeType 后端 | 偏工具风。建议只用单视口；处理 `WM_DPICHANGED`；托盘态与空闲时自己实现事件驱动重绘 | V1 中通过共享纹理接入 `ImGui::Image`，不存在遮挡问题 | **在不用 WebView2 的前提下，唯一实用的原生 UI 方案** |
| (a2) Clay / microui / 自绘 | `nicbarker/clay`、`vendor:microui` | 极差，需要全部自研（Clay 只是排版计算库） | 取决于数月自研 | 极佳 | 性价比不可接受 |
| (b) Odin 宿主 WebView2 | 手写 `WebView2Loader` COM vtable | 满分 | 满分 | 有遮挡问题（airspace），需要 DComp 合成胶水 | 会导致“空心 Odin”（见 §三） |
| (c) WinUI 3 / 原生控件 | WinRT / `core:sys/windows` | 原生满分 | 控件陈旧，或强绑定 XAML | 复杂 | 不现实 |

**版本策略**：把 `Capati/odin-imgui` 的提交号和 Odin 编译器的发布版本（`dev-YYYY-MM`）同时固定在 `client-odin/vendor/`。升级 ImGui 时整体重新生成绑定并做回归测试，不追最新版。

---

## 三、“空心 Odin”减法检验与最终裁决

交叉评审揭示过一个矛盾：如果同时选择 WebView2、Rust 网络库和 C++ 串流库，Odin 在主控端还剩什么价值？这时它只剩约 600 行窗口外壳，外加繁琐的 WebView2 / DComp COM 胶水，却要引入 **4 种语言工具链**和 **3 道跨语言边界**。这种“空心 Odin 四语言缝合”方案予以否决。

Windows 主控端逻辑自洽的路线有两条：
1. **路线 A：全 Rust + Tauri v2 / WebView2**：UI 精致度与中文 IME 体验最好，单语言，零 FFI。
2. **路线 B′：Rust 后台进程 + Odin 原生界面进程（本项目选定）**
   - **`ws-agent.exe`（Rust）**：承载全部业务状态，包括网络、信道、主机注册表、策略引擎、Win32 感知、本地 DDC、剪贴板和串流编排，用户登录时自动启动。
   - **`ws-ui.exe`（Odin）**：负责 Win32 窗口与托盘、Per-Monitor V2 DPI、D3D11 Flip-Model 交换链、Dear ImGui 界面；V1 阶段承担 `libwsstream` 零拷贝合成、HUD 与键鼠捕获。
   - **边界**：两者之间只有 `ws-local` 进程间协议（命名管道 + CBOR，见 arch/02 §4.1）。**不存在 Rust↔Odin 的 C-ABI**，因此 CRT 冲突、跨分配器释放、panic 穿越 FFI、`cbindgen` 头文件还要再转换成 Odin 绑定，这些问题都不会出现。
   - **相比 v1 方案 B 的收益**：
     - 策略引擎在 UI 关闭时照常运行；
     - CLI 与 UI 访问同一个单写者，不会双写 `hosts.toml`；
     - 一个进程崩溃不会拖垮另一个；
     - 托盘态依靠管道事件即可唤醒，不会丢事件。
   - **代价**：多一个约 10–30MB 的后台进程；多一份本地协议需要维护。
   - **明确接受的取舍**：
     - UI 是高帧率的原生工具风，不是 Web 风格；
     - 中文显示正常，候选窗位置正常，但没有内联预编辑态；本项目的表单输入以主机名、IP、端口、VCP 数值、规则名为主，影响可控；
     - MVP 已经需要 MSVC C++ 工具链，用来编译 Dear ImGui。

---

## 四、用与 Zig 相同的标准审视 Odin（v2 新增）

v1 否决 Zig 的理由是：1.0 之前破坏性改动多、训练语料少导致 AI 生成质量差。**这两条同样适用于 Odin**：
- Odin 尚未发布 1.0，按月发布 `dev-YYYY-MM` 版本，核心库仍有调整；
- Odin 的公开代码量和 LLM 训练语料比 Rust 少得多，AI 辅助的准确率更低；
- ImGui 绑定依赖社区维护者，存在滞后（见 §2.2）；
- “Rex 的 Windows 客户端用 Odin 编写”只来自第三方站点，Rex Windows 客户端是否已经发布，各方说法也不一致，**不能作为选型背书**（审计 F18）。

**为什么仍然保留 Odin，以及如何控制成本**：
1. Odin 的核心价值在 **V1 内嵌零拷贝串流**：D3D11 交换链与视频纹理合成都在同一个进程内。MVP 阶段它只是一个状态面板。
2. 拆成双进程后，**Odin 被限制在可替换的纯 UI 层**。Odin 的问题或升级成本不会波及网络、信任、策略这些核心逻辑。
3. 固定编译器版本与绑定版本，CI 用固定版本构建。
4. **退出条件**：如果到 M2 结束时，Odin 侧的维护成本（绑定升级、IME/DPI 问题、构建故障）明显超过收益，可以把 `ws-ui.exe` 换成 Rust 实现（例如 egui，或 Rust + Dear ImGui），`ws-agent` 与 `ws-local` 协议都不用改。
