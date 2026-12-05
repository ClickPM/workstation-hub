// SPDX-License-Identifier: GPL-3.0-or-later
package ws_ui

import "core:image/png"
import win32 "core:sys/windows"
import "vendor:directx/d3d11"
import "vendor:directx/dxgi"
import im "wsui_deps:imgui"
import imdx11 "wsui_deps:imgui/backends/dx11"
import ui "./ui"

ICONS_2X_PNG :: #load("assets/icons_2x.png")
LOGO_2X_PNG :: #load("assets/logo_2x.png")
STREAM_PREVIEW_2X_PNG :: #load("assets/stream_preview_2x.png")

Gpu_Texture :: struct {
    tex: ^d3d11.ITexture2D,
    srv: ^d3d11.IShaderResourceView,
}

Renderer :: struct {
    device: ^d3d11.IDevice,
    device_context: ^d3d11.IDeviceContext,
    swap: ^dxgi.ISwapChain2,
    target: ^d3d11.IRenderTargetView,
    latency: win32.HANDLE,
    icons_tex: Gpu_Texture,
    logo_tex: Gpu_Texture,
    stream_preview_tex: Gpu_Texture,
}

gpu_texture_release :: proc(t: ^Gpu_Texture) {
    if t.srv != nil {
        t.srv->Release()
        t.srv = nil
    }
    if t.tex != nil {
        t.tex->Release()
        t.tex = nil
    }
}

gpu_texture_upload_png :: proc(r: ^Renderer, png_bytes: []u8) -> (out: Gpu_Texture, ok: bool) {
    if r == nil || r.device == nil || r.device_context == nil || len(png_bytes) == 0 {
        return {}, false
    }
    img, err := png.load_from_bytes(png_bytes, {.alpha_add_if_missing})
    if err != nil || img == nil {
        return {}, false
    }
    defer png.destroy(img)
    if img.width <= 0 || img.height <= 0 || img.channels != 4 || len(img.pixels) < img.width * img.height * 4 {
        return {}, false
    }

    desc := d3d11.TEXTURE2D_DESC{
        Width = u32(img.width),
        Height = u32(img.height),
        MipLevels = 0,
        ArraySize = 1,
        Format = .R8G8B8A8_UNORM,
        SampleDesc = {Count = 1, Quality = 0},
        Usage = .DEFAULT,
        BindFlags = {.SHADER_RESOURCE, .RENDER_TARGET},
        CPUAccessFlags = {},
        MiscFlags = {.GENERATE_MIPS},
    }
    if r.device->CreateTexture2D(&desc, nil, &out.tex) < 0 || out.tex == nil {
        return {}, false
    }
    r.device_context->UpdateSubresource(cast(^d3d11.IResource)out.tex, 0, nil, &img.pixels[0], u32(img.width * 4), 0)

    srv_desc := d3d11.SHADER_RESOURCE_VIEW_DESC{
        Format = .R8G8B8A8_UNORM,
        ViewDimension = .TEXTURE2D,
    }
    srv_desc.Texture2D = {
        MostDetailedMip = 0,
        MipLevels = max(u32),
    }
    if r.device->CreateShaderResourceView(cast(^d3d11.IResource)out.tex, &srv_desc, &out.srv) < 0 || out.srv == nil {
        gpu_texture_release(&out)
        return {}, false
    }
    r.device_context->GenerateMips(out.srv)
    return out, true
}

renderer_ui_assets :: proc(r: ^Renderer) -> ui.Ui_Assets {
    if r == nil do return {}
    return ui.Ui_Assets{
        icons_tex = {_TexID = im.TextureID(uintptr(r.icons_tex.srv))},
        logo_tex = {_TexID = im.TextureID(uintptr(r.logo_tex.srv))},
        stream_preview_tex = {_TexID = im.TextureID(uintptr(r.stream_preview_tex.srv))},
    }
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
    r.icons_tex, _ = gpu_texture_upload_png(r, ICONS_2X_PNG)
    r.logo_tex, _ = gpu_texture_upload_png(r, LOGO_2X_PNG)
    r.stream_preview_tex, _ = gpu_texture_upload_png(r, STREAM_PREVIEW_2X_PNG)
    ok = true
    return 0
}

renderer_close :: proc(r: ^Renderer) {
    gpu_texture_release(&r.stream_preview_tex)
    gpu_texture_release(&r.logo_tex)
    gpu_texture_release(&r.icons_tex)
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
    when DIAGNOSTICS {
        if diagnostics_should_capture() {
            ok := renderer_capture_bmp(r, probe.capture_path)
            probe.capture_done = true
            if !ok {
                app.exit_code = 1
            }
        }
    }
    return r.swap->Present(1, {})
}

renderer_is_occluded :: proc(hr: win32.HRESULT) -> bool {
    return hr == dxgi.STATUS_OCCLUDED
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

when DIAGNOSTICS {
bmp_put_le16 :: proc(buf: []u8, off: int, v: u16) {
    buf[off] = u8(v & 0xff)
    buf[off + 1] = u8((v >> 8) & 0xff)
}

bmp_put_le32 :: proc(buf: []u8, off: int, v: u32) {
    buf[off] = u8(v & 0xff)
    buf[off + 1] = u8((v >> 8) & 0xff)
    buf[off + 2] = u8((v >> 16) & 0xff)
    buf[off + 3] = u8((v >> 24) & 0xff)
}

bmp_write_all :: proc(handle: win32.HANDLE, data: []u8) -> bool {
    off := 0
    for off < len(data) {
        written: win32.DWORD
        chunk := win32.DWORD(min(len(data) - off, 1 << 20))
        if win32.WriteFile(handle, &data[off], chunk, &written, nil) == win32.FALSE || written == 0 {
            return false
        }
        off += int(written)
    }
    return true
}

renderer_capture_bmp :: proc(r: ^Renderer, path: string) -> bool {
    if r == nil || r.device == nil || r.device_context == nil || r.swap == nil || len(path) == 0 {
        return false
    }
    backbuffer_raw: rawptr
    if r.swap->GetBuffer(0, d3d11.ITexture2D_UUID, &backbuffer_raw) < 0 {
        return false
    }
    backbuffer := (^d3d11.ITexture2D)(backbuffer_raw)
    defer backbuffer->Release()

    desc: d3d11.TEXTURE2D_DESC
    backbuffer->GetDesc(&desc)
    if desc.Width == 0 || desc.Height == 0 {
        return false
    }

    staging_desc := desc
    staging_desc.MipLevels = 1
    staging_desc.ArraySize = 1
    staging_desc.SampleDesc = {Count = 1, Quality = 0}
    staging_desc.Usage = .STAGING
    staging_desc.BindFlags = {}
    staging_desc.CPUAccessFlags = {.READ}
    staging_desc.MiscFlags = {}

    staging: ^d3d11.ITexture2D
    if r.device->CreateTexture2D(&staging_desc, nil, &staging) < 0 {
        return false
    }
    defer staging->Release()

    r.device_context->CopyResource((^d3d11.IResource)(staging), (^d3d11.IResource)(backbuffer))

    mapped: d3d11.MAPPED_SUBRESOURCE
    if r.device_context->Map((^d3d11.IResource)(staging), 0, .READ, {}, &mapped) < 0 {
        return false
    }
    defer r.device_context->Unmap((^d3d11.IResource)(staging), 0)

    w := int(desc.Width)
    h := int(desc.Height)
    row_bytes := w * 4
    if int(mapped.RowPitch) < row_bytes {
        return false
    }
    image_bytes := u64(row_bytes) * u64(h)
    if image_bytes + 54 > u64(max(u32)) {
        return false
    }

    wide := win32.utf8_to_wstring(path)
    if wide == nil {
        return false
    }
    file := win32.CreateFileW(wide, win32.GENERIC_WRITE, 0, nil, win32.CREATE_ALWAYS, win32.FILE_ATTRIBUTE_NORMAL, nil)
    if file == win32.INVALID_HANDLE_VALUE {
        return false
    }
    defer win32.CloseHandle(file)

    header: [54]u8
    header[0] = 'B'
    header[1] = 'M'
    bmp_put_le32(header[:], 2, u32(54 + image_bytes))
    bmp_put_le32(header[:], 10, 54)
    bmp_put_le32(header[:], 14, 40)
    bmp_put_le32(header[:], 18, u32(w))
    bmp_put_le32(header[:], 22, u32(h))
    bmp_put_le16(header[:], 26, 1)
    bmp_put_le16(header[:], 28, 32)
    bmp_put_le32(header[:], 30, 0)
    bmp_put_le32(header[:], 34, u32(image_bytes))
    if !bmp_write_all(file, header[:]) {
        return false
    }

    row_buf := make([]u8, row_bytes, context.temp_allocator)
    base := ([^]u8)(mapped.pData)
    pitch := int(mapped.RowPitch)
    for y := h - 1; y >= 0; y -= 1 {
        src := base[y * pitch:]
        for x := 0; x < w; x += 1 {
            off := x * 4
            row_buf[off + 0] = src[off + 2]
            row_buf[off + 1] = src[off + 1]
            row_buf[off + 2] = src[off + 0]
            row_buf[off + 3] = 255
        }
        if !bmp_write_all(file, row_buf) {
            return false
        }
    }
    return true
}
}
