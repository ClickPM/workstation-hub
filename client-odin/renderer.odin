// SPDX-License-Identifier: GPL-3.0-or-later
package ws_ui

import win32 "core:sys/windows"
import "vendor:directx/d3d11"
import "vendor:directx/dxgi"
import im "wsui_deps:imgui"
import imdx11 "wsui_deps:imgui/backends/dx11"

Renderer :: struct {
    device: ^d3d11.IDevice,
    device_context: ^d3d11.IDeviceContext,
    swap: ^dxgi.ISwapChain2,
    target: ^d3d11.IRenderTargetView,
    latency: win32.HANDLE,
}

renderer_release_target :: proc(r: ^Renderer) {
    if r.device_context != nil {
        r.device_context->OMSetRenderTargets(0, nil, nil)
    }
    if r.target != nil {
        r.target->Release()
        r.target = nil
    }
}

renderer_make_target :: proc(r: ^Renderer) -> win32.HRESULT {
    backbuffer: rawptr
    hr := r.swap->GetBuffer(0, d3d11.ITexture2D_UUID, &backbuffer)
    if hr < 0 {
        return hr
    }
    texture := (^d3d11.ITexture2D)(backbuffer)
    defer texture->Release()
    return r.device->CreateRenderTargetView((^d3d11.IResource)(texture), nil, &r.target)
}

renderer_open :: proc(r: ^Renderer, hwnd: win32.HWND) -> win32.HRESULT {
    r^ = {}
    levels := [4]d3d11.FEATURE_LEVEL{._11_1, ._11_0, ._10_1, ._10_0}
    feature_level: d3d11.FEATURE_LEVEL
    ok := false
    defer if !ok {
        renderer_close(r)
    }
    hr := d3d11.CreateDevice(nil, .HARDWARE, nil, {}, &levels[0], len(levels), d3d11.SDK_VERSION, &r.device, &feature_level, &r.device_context)
    if hr < 0 {
        return hr
    }

    dxgi_device: ^dxgi.IDevice
    hr = r.device->QueryInterface(dxgi.IDevice_UUID, cast(^rawptr)&dxgi_device)
    if hr < 0 {
        return hr
    }
    defer dxgi_device->Release()

    adapter: ^dxgi.IAdapter
    hr = dxgi_device->GetAdapter(&adapter)
    if hr < 0 {
        return hr
    }
    defer adapter->Release()

    factory: ^dxgi.IFactory2
    hr = adapter->GetParent(dxgi.IFactory2_UUID, cast(^rawptr)&factory)
    if hr < 0 {
        return hr
    }
    defer factory->Release()

    width, height := window_client_size(hwnd)
    if width == 0 || height == 0 {
        width, height = 2, 2
    }
    desc := dxgi.SWAP_CHAIN_DESC1{
        Width = width,
        Height = height,
        Format = .R8G8B8A8_UNORM,
        Stereo = win32.FALSE,
        SampleDesc = {Count = 1, Quality = 0},
        BufferUsage = {.RENDER_TARGET_OUTPUT},
        BufferCount = 2,
        Scaling = .STRETCH,
        SwapEffect = .FLIP_DISCARD,
        AlphaMode = .UNSPECIFIED,
        Flags = {.FRAME_LATENCY_WAITABLE_OBJECT},
    }
    base_swap: ^dxgi.ISwapChain1
    hr = factory->CreateSwapChainForHwnd(cast(^win32.IUnknown)r.device, hwnd, &desc, nil, nil, &base_swap)
    if hr < 0 {
        return hr
    }
    swap_ok := false
    defer if !swap_ok && base_swap != nil {
        base_swap->Release()
    }

    hr = factory->MakeWindowAssociation(hwnd, {.NO_ALT_ENTER})
    if hr < 0 {
        return hr
    }
    hr = base_swap->QueryInterface(dxgi.ISwapChain2_UUID, cast(^rawptr)&r.swap)
    if hr < 0 {
        return hr
    }
    base_swap->Release()
    base_swap = nil
    swap_ok = true

    hr = r.swap->SetMaximumFrameLatency(1)
    if hr < 0 {
        return hr
    }
    r.latency = r.swap->GetFrameLatencyWaitableObject()
    if r.latency == nil || r.latency == win32.INVALID_HANDLE_VALUE {
        return win32.HRESULT(-2147467259)
    }
    hr = renderer_make_target(r)
    if hr < 0 {
        return hr
    }
    ok = true
    return 0
}

renderer_close :: proc(r: ^Renderer) {
    renderer_release_target(r)
    if r.device_context != nil {
        r.device_context->ClearState()
    }
    if r.swap != nil {
        r.swap->Release()
        r.swap = nil
    }
    if r.latency != nil && r.latency != win32.INVALID_HANDLE_VALUE {
        win32.CloseHandle(r.latency)
        r.latency = nil
    }
    if r.device_context != nil {
        r.device_context->Flush()
        r.device_context->Release()
        r.device_context = nil
    }
    if r.device != nil {
        r.device->Release()
        r.device = nil
    }
    r^ = {}
}

renderer_resize :: proc(r: ^Renderer, width, height: u32) -> win32.HRESULT {
    if r.swap == nil || width == 0 || height == 0 {
        return 0
    }
    renderer_release_target(r)
    hr := r.swap->ResizeBuffers(2, width, height, .R8G8B8A8_UNORM, {.FRAME_LATENCY_WAITABLE_OBJECT})
    if hr < 0 {
        return hr
    }
    return renderer_make_target(r)
}

renderer_present :: proc(r: ^Renderer, clear_color: [4]f32) -> win32.HRESULT {
    if r.device_context == nil || r.swap == nil || r.target == nil {
        return win32.HRESULT(-2147467261)
    }
    target := r.target
    targets := [1]^d3d11.IRenderTargetView{target}
    r.device_context->OMSetRenderTargets(1, &targets[0], nil)
    color := clear_color
    r.device_context->ClearRenderTargetView(target, &color)
    imdx11.RenderDrawData(im.GetDrawData())
    return r.swap->Present(1, {})
}

renderer_is_device_loss :: proc(hr: win32.HRESULT, r: ^Renderer) -> bool {
    if hr == dxgi.ERROR_DEVICE_REMOVED || hr == dxgi.ERROR_DEVICE_RESET {
        return true
    }
    if hr < 0 && r != nil && r.device != nil {
        reason := r.device->GetDeviceRemovedReason()
        return reason < 0
    }
    return false
}
