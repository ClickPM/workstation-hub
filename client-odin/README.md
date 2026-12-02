# ws-ui (Odin)

From the repository root, first run `scripts/fetch-imgui.sh` when the pinned vendor checkout is absent. Builds require Windows MSVC Build Tools, Odin, premake5, Git and Python (compile/generation prerequisite only; no runtime dependency) on PATH:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File client-odin/build.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File client-odin/build.ps1 -Diagnostics
```

The build pins ImGui/Dear Bindings inputs, generates C bindings only under ignored `client-odin/out`, and never writes the vendored source tree. Python/venv/PLY are build-time only. Persistent ImGui ini/log/configuration output is disabled.

Diagnostics builds accept probe controls such as `--smoke-recovery --probe-dir <existing-dir>` and `--ime`; production ignores them. Crash dumps are local-only minidumps under `%LOCALAPPDATA%\WorkstationHub\Dumps` (or the explicit probe directory) and may contain process memory/handles; do not export or share them without review.

Development-only mock flags are `--mock-offline` (fixed unavailable ws-agent placeholder only; it never launches a process) and `--dark` for ephemeral appearance. No mock or appearance state is persisted.
