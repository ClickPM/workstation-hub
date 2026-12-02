// SPDX-License-Identifier: GPL-3.0-or-later
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include "imgui.h"
#include "imgui_impl_dx11.h"
#include "imgui_impl_win32.h"

extern IMGUI_IMPL_API LRESULT ImGui_ImplWin32_WndProcHandler(HWND, UINT, WPARAM, LPARAM);

namespace odin_imgui_abi {
extern "C" bool ImGui_ImplWin32_Init(void* hwnd) { return ::ImGui_ImplWin32_Init(hwnd); }
extern "C" void ImGui_ImplWin32_Shutdown() { ::ImGui_ImplWin32_Shutdown(); }
extern "C" void ImGui_ImplWin32_NewFrame() { ::ImGui_ImplWin32_NewFrame(); }
extern "C" LRESULT ImGui_ImplWin32_WndProcHandler(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
    return ::ImGui_ImplWin32_WndProcHandler(hwnd, message, wparam, lparam);
}
extern "C" bool ImGui_ImplDX11_Init(ID3D11Device* device, ID3D11DeviceContext* context) {
    return ::ImGui_ImplDX11_Init(device, context);
}
extern "C" void ImGui_ImplDX11_Shutdown() { ::ImGui_ImplDX11_Shutdown(); }
extern "C" void ImGui_ImplDX11_NewFrame() { ::ImGui_ImplDX11_NewFrame(); }
extern "C" void ImGui_ImplDX11_RenderDrawData(ImDrawData* data) { ::ImGui_ImplDX11_RenderDrawData(data); }
}
