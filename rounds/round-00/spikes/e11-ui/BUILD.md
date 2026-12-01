# e11-ui spike build notes

Requires: Odin dev-2026-11a, the built odin-imgui tree (with imgui_windows_x64.lib).
The imports are relative (`./odin-imgui`), so create a directory junction once:

    mklink /J rounds\round-00\spikes\e11-ui\odin-imgui D:\target\e11-deps\odin-imgui

Build (compile only - do not run without the owner present):

    odin build . -o:speed -debug -out:D:\target\release\e11-ui.exe

Produces e11-ui.exe + e11-ui.pdb. Verified dependent DLLs: KERNEL32, bcrypt,
ADVAPI32, dbghelp, PSAPI, SHELL32, USER32, d3d11, D3DCOMPILER_47, GDI32 -
no VCRUNTIME / api-ms-win-crt.

Runtime args: `--agent-path <path to e11-agent.exe>` `--crash-av-after-ms N`
`--inject-device-lost-after-ms N`. F9 injects device loss. Close button hides
to tray; tray left-click restores; tray right-click menu Exit.

## odin-imgui lib must carry /Z7 (added 2026-12-01)

The archived ws-ui PDB only covers imgui if the static lib is built with embedded
debug info. In D:\target\e11-deps\odin-imgui edit the release flags in premake5.lua
(the build.bat generator) AND the generated build\build.bat:
    set CFLAGS=!CFLAGS! /O2 /Z7 /D "NDEBUG"   (was /O2 without /Z7; /MT unchanged)
then rebuild via vcvars64. Proof: '.debug$S' sections present in imgui_windows_x64.lib;
cdb `x e11_ui!ImGui_ImplDX11_*` resolves exact function symbols.
