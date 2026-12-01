# E11 — 构建与诊断

> 来源：[`03`](../../docs/architecture/03-phase0-validation-and-roadmap.md) § 一 G1　机器：ROG　状态：已完成（④ 限注入）　任务卡：[round-00](round-00.md)

## 步骤（照抄 03）

① 用 premake + MSVC 以 `/MT` 构建 `Capati/odin-imgui`（固定 1.92.9b-docking），链接进 `ws-ui`。② `ws-agent`（Rust，`+crt-static`）与 `ws-ui` 通过命名管道跑通 `ws-local` 的快照、增量和 `resync_required`。③ agent 内触发 panic、ui 内触发访问违例，验证日志、minidump 和用归档 PDB 还原符号。④ 用 `dxcap -forcetdr` 或 Win+Ctrl+Shift+B 模拟设备丢失

## 通过标准

四项全部可控；托盘态下 ui 能被管道事件及时唤醒

## 退路

ImGui 绑定构建失败时，改用 `dear_bindings` 自行生成

## 环境与版本

- ROG：Windows 11 26300。AMD Radeon 780M 驱动自带屏，NVIDIA RTX 4060 Laptop 驱动 USB‑C 外接屏；`ws-ui` 的设备建在默认适配器 AMD 上。
- 工具链：
  - rustc / cargo 1.98.1，`+crt-static`（`spikes/e11-agent/.cargo/config.toml`）；
  - MSVC 19.44.35229（VS 2022 BuildTools）；
  - Odin dev-2026-11a（`dev-2026-11-nightly:9a69916`）；
  - premake 5.0.0；
  - `Capati/odin-imgui` `5402a803`（2026-09-21），Dear ImGui `1.92.9b`（19291）docking；
  - cdb 10.0.29680（WinDbg Store 1.2611.4001.0，`cdbX64.exe`）。
- spike：
  - [`spikes/e11-agent/`](spikes/e11-agent/)：Rust 命名管道服务端 + `ctl` 客户端，含 `squat` 抢名测试、panic 和 minidump；
  - [`spikes/e11-ui/`](spikes/e11-ui/)：Odin + D3D11 + ImGui。事件驱动 `MsgWaitForMultipleObjectsEx`，带托盘、管道客户端、崩溃转储、设备丢失注入；构建方法见 [`BUILD.md`](spikes/e11-ui/BUILD.md)。
- 原始数据：[`data/e11-agent-2026-12-01.txt`](data/e11-agent-2026-12-01.txt)、[`data/e11-ui-2026-12-01.txt`](data/e11-ui-2026-12-01.txt)。

## 实测

### 2026-12-01 · ① 构建

- odin-imgui 用 premake 生成、MSVC 编译：`imgui_windows_x64.lib` 带 `/DEFAULTLIB:LIBCMT`、没有 MSVCRT，即 `/MT`。没用到退路 `dear_bindings`。
- 依赖检查（`dumpbin /dependents`）：
  - `e11-ui.exe`：只依赖系统 DLL（`KERNEL32`、`bcrypt`、`ADVAPI32`、`dbghelp`、`PSAPI`、`SHELL32`、`USER32`、`d3d11`、`D3DCOMPILER_47`、`GDI32`、`dwmapi`、`IMM32`）；
  - `e11-agent.exe`：同样只依赖系统 DLL；
  - 两者都**不依赖 VCRUNTIME 或 `api-ms-win-crt-*`**。
- **补充要求：imgui 静态库要加 `/Z7`**。不加的话 PDB 里没有 imgui 的符号，imgui 内部的栈帧只能解析到错误的近邻符号（如 `ImVector<wchar_t>::~ImVector+0x3ad`）。在 `premake5.lua` 和生成的 `build.bat` 的 release 编译选项里加 `/Z7`，`/MT` 不变。加上后 `x e11_ui!ImGui_ImplDX11_*` 能解析到准确的函数名。

### 2026-12-01 · ② 管道：快照、增量、`resync_required`

- 管道安全：
  - 管道名 `\\.\pipe\workstation-hub.<SID>`；
  - DACL `D:P(A;;GA;;;<SID>)`，读回与请求一致；
  - `PIPE_REJECT_REMOTE_CLIENTS` 加首个实例 `FILE_FLAG_FIRST_PIPE_INSTANCE`；
  - 客户端连上后，用 `GetNamedPipeServerProcessId` 加 `QueryFullProcessImageNameW` 核对服务端的可执行文件路径。

| 测试 | 结果 |
|---|---|
| T1 收敛 | 1 ms tick 约 1.5 s：订阅端 `FINAL hash=d3c2eb75a319eacd seq=1077` 与 `state-hash` 一致，resync 0 |
| T2 溢出 | `burst 5000`：慢订阅端（`--stall-ms 50`）resync 7 次，正常订阅端 15 次；两者都收敛到 `8615b627bcb09752 seq=5000`。正常端也会 resync，是因为同步突发 5000 条远超 256 深队列和 64 KB 管道缓冲，对任何消费速度都会溢出。agent RSS 6.8 → 7.1 MB |
| T3 抢名 | 已有实例时第二个 agent 退出码 3（`ERROR_ACCESS_DENIED`）；先由 `squat` 占名（DACL 为 `WD`）后，真 agent 拒绝启动，`ctl verify` 报 `server image mismatch` 失败 |
| T4 空闲 | 60 s 内 CPU 时间增量 0.000 s，RSS 6.75 MB（ticker 已从 5 ms 轮询改为 Condvar 等待） |

- ui 侧（所有者在场）：

| 场景 | 唤醒 / 帧 | 增量延迟（agent 打时间戳 → ui 应用） |
|---|---|---|
| 可见、空闲 | 每 10 s 2 次唤醒、0 帧 | — |
| 可见、100 ms tick | 按增量唤醒 | n=31，p50 92 µs，max 414 µs |
| 托盘、空闲 | 每 10 s 1 次唤醒（RSS 日志定时器），停止渲染 | — |
| 托盘、100 ms tick | 按增量唤醒，不渲染 | n=31，p50 84 µs，p95 224 µs，max 441 µs |
| 托盘中 `burst 5000` 后还原 | 所有者核对窗口显示 `seq=5062 hash=d5b700c6bf4f61b4`，与 agent 一致 | — |

### 2026-12-01 · ③ 崩溃与符号

- **agent panic**：`ctl panic` 后，`agent.log` 记下 `panic captured: … src\server.rs:177:13` 和 minidump 路径（66 KB），随后 abort。把构建目录里的 PDB 改名移走、只给 cdb 归档目录：触发 panic 的线程解析为 `crash::install::closure$1 [crash.rs @ 109]` ← `server::handle_debug [server.rs @ 177]` ← `handle_client [server.rs @ 153]`。
- **ui 访问违例**：用 `--crash-av-after-ms 3000` 让程序往非空的无效地址写入。日志记下 `unhandled exception code=c0000005 dump=…`；只用归档目录的 PDB，cdb 解析出 `e11ui::crash_av [main.odin @ 96]`（内联在 `main @ 544`）。
  - 先前用空指针写入时得到的是 `c000001d`：Odin `-debug` 会在空指针写入前插入断言（`ud2`）。所以测访问违例要写一个非空的无效地址。
- **首次运行就暴露了两个真实崩溃**，都靠这套转储链定位：
  1. 启动即崩：代码把 `ID3D11Device` 当成 `IDXGIObject` 去调 `GetParent`，实际调到了 `CreateTexture3D` 那一格。栈帧直接指到 `create_device main.odin @ 112`。改为 `IDXGIDevice → GetAdapter → GetParent(IDXGIFactory2)`。
  2. 注入设备丢失后崩溃，见 ④。
- dump 类型从 `WithFullMemory`（165 MB）改为 `WithThreadInfo | WithHandleData`（约 330 KB），足够还原栈。

### 2026-12-01 · ④ 设备丢失

- `dxcap -forcetdr`：Graphics Tools 在这个网络下装不上（DISM `0x800f081f`）。
- **Win+Ctrl+Shift+B 测不到设备丢失**：所有者在 17:21:19–17:21:44 按了几次，系统记下一批 `LiveKernelEvent` 和 `WindowsBlackScreenDiagnosticsV1`，但 ui 的 `Present` 一直成功，没有出现 `DEVICE_REMOVED`。同时有一个 NVIDIA 后台组件弹了错误框，ui 进程里并没有加载 NVIDIA 驱动。
- 因此改用注入（F9 / `--inject-device-lost-after-ms`），恢复路径与真实设备丢失相同。
  - 第一版恢复调了 imgui DX11 后端的 `Shutdown` / `Init`，下一帧在 `NewFrame` 里崩溃：该 `Shutdown` 会调用 `DestroyPlatformWindows`，主视口的平台数据被清空，win32 后端随后解引用了空指针。
  - 最终方案是**整机重启渲染端**：依次 `imdx11.Shutdown` → `imwin32.Shutdown` → 释放 RTV、交换链、上下文和设备（并关闭帧延迟等待句柄）→ `create_device` → `imwin32.Init` → `imdx11.Init`。
  - 同一进程连续注入 10 次：
    - 每次都是新建设备，进程存活，句柄数一直是 1085，私有内存 55–58 MB 平稳；
    - 之后 `tick 100` 约 2 s，ui 收敛到 `seq=21 hash=a900915aa5770dff`，与 agent 一致。

## 结论

**通过（④ 限注入）**：①②③ 全部可控，托盘态被管道事件唤醒的延迟在 0.1 ms 量级，空闲时不轮询。

- ④ 的恢复路径已用「丢弃设备、整机重建」的注入方式验证，没有泄漏。但本机的 Win+Ctrl+Shift+B 不会让应用的设备失效，`dxcap` 又装不上，所以**真实 TDR 下的表现尚未验证**，记为残余风险：
  - 产品化（R-UI）时，在能装 Graphics Tools 的网络下用 `dxcap -forcetdr` 补测；
  - 或在第二台机器上补测。
- 落到 `ws-ui` 的做法：
  1. imgui 静态库带 `/Z7`，与 ws-ui 的 PDB 一起归档；
  2. 设备丢失时整机重启两个 imgui 后端，不能只重启 DX11 后端；
  3. 交换链的帧延迟等待句柄由应用负责关闭；
  4. 测试访问违例要写非空的无效地址。
- 没用到退路 `dear_bindings`。
