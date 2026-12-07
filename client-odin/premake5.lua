-- SPDX-License-Identifier: GPL-3.0-or-later
local output = assert(os.getenv("WSUI_OUT"))
local imgui = assert(os.getenv("WSUI_IMGUI"))
local bindings = assert(os.getenv("WSUI_BINDINGS"))

workspace "ws-ui"
    location(path.join(output, "vs"))
    configurations { "Release" }
    architecture "x86_64"

project "odin-imgui"
    kind "StaticLib"
    language "C++"
    cppdialect "C++17"
    system "windows"
    systemversion "latest"
    runtime "Release"
    staticruntime "On"
    symbols "Off"
    optimize "Speed"
    targetdir(path.join(output, "odin/imgui"))
    objdir(path.join(output, "obj"))
    targetname "imgui_windows_x86_64"
    includedirs { imgui, path.join(imgui, "backends"), bindings }
    defines { "NDEBUG", "IMGUI_DISABLE_OBSOLETE_FUNCTIONS", "IMGUI_DISABLE_OBSOLETE_KEYIO" }
    buildoptions { "/Z7" }
    files {
        path.join(imgui, "imgui.cpp"),
        path.join(imgui, "imgui_draw.cpp"),
        path.join(imgui, "imgui_tables.cpp"),
        path.join(imgui, "imgui_widgets.cpp"),
        path.join(imgui, "imgui_demo.cpp"),
        path.join(imgui, "backends/imgui_impl_dx11.cpp"),
        path.join(imgui, "backends/imgui_impl_win32.cpp"),
        path.join(bindings, "dcimgui.cpp"),
        "imgui_backends.cpp",
        "dwrite_font_loader.cpp",
    }
