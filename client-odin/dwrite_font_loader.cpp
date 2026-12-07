// SPDX-License-Identifier: GPL-3.0-or-later
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dwrite.h>
#include <math.h>
#include <stdint.h>
#include <string.h>

#include "imgui.h"
#include "imgui_internal.h"

namespace {

typedef HRESULT (WINAPI *PFN_DWriteCreateFactory)(
    DWRITE_FACTORY_TYPE factoryType,
    REFIID iid,
    IUnknown** factory);

struct MemFontKey {
    const void* data;
    UINT64 size;
};

class MemFontFileStream final : public IDWriteFontFileStream {
public:
    MemFontFileStream(const void* data, UINT64 size)
        : ref_count_(1), data_(static_cast<const uint8_t*>(data)), size_(size) {}

    ULONG STDMETHODCALLTYPE AddRef() override {
        return InterlockedIncrement(&ref_count_);
    }

    ULONG STDMETHODCALLTYPE Release() override {
        ULONG count = InterlockedDecrement(&ref_count_);
        if (count == 0) {
            delete this;
        }
        return count;
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IDWriteFontFileStream)) {
            *ppv = static_cast<IDWriteFontFileStream*>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }

    HRESULT STDMETHODCALLTYPE ReadFileFragment(
        void const** fragmentStart,
        UINT64 fileOffset,
        UINT64 fragmentSize,
        void** fragmentContext) override {
        if (!fragmentStart || !fragmentContext) return E_POINTER;
        if (fileOffset > size_ || fragmentSize > size_ - fileOffset) {
            *fragmentStart = nullptr;
            *fragmentContext = nullptr;
            return E_FAIL;
        }
        *fragmentStart = data_ + fileOffset;
        *fragmentContext = nullptr;
        return S_OK;
    }

    void STDMETHODCALLTYPE ReleaseFileFragment(void*) override {}

    HRESULT STDMETHODCALLTYPE GetFileSize(UINT64* fileSize) override {
        if (!fileSize) return E_POINTER;
        *fileSize = size_;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetLastWriteTime(UINT64* lastWriteTime) override {
        if (!lastWriteTime) return E_POINTER;
        *lastWriteTime = 0;
        return E_NOTIMPL;
    }

private:
    LONG ref_count_;
    const uint8_t* data_;
    UINT64 size_;
};

class MemFontFileLoader final : public IDWriteFontFileLoader {
public:
    MemFontFileLoader() : ref_count_(1) {}

    ULONG STDMETHODCALLTYPE AddRef() override {
        return InterlockedIncrement(&ref_count_);
    }

    ULONG STDMETHODCALLTYPE Release() override {
        ULONG count = InterlockedDecrement(&ref_count_);
        if (count == 0) {
            delete this;
        }
        return count;
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IDWriteFontFileLoader)) {
            *ppv = static_cast<IDWriteFontFileLoader*>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }

    HRESULT STDMETHODCALLTYPE CreateStreamFromKey(
        void const* fontFileReferenceKey,
        UINT32 fontFileReferenceKeySize,
        IDWriteFontFileStream** fontFileStream) override {
        if (!fontFileStream) return E_POINTER;
        *fontFileStream = nullptr;
        if (!fontFileReferenceKey || fontFileReferenceKeySize != sizeof(MemFontKey)) {
            return E_INVALIDARG;
        }
        MemFontKey key{};
        memcpy(&key, fontFileReferenceKey, sizeof(key));
        if (!key.data || key.size == 0) {
            return E_INVALIDARG;
        }
        *fontFileStream = new MemFontFileStream(key.data, key.size);
        return S_OK;
    }

private:
    LONG ref_count_;
};

struct DWriteLoaderData {
    HMODULE dll = nullptr;
    IDWriteFactory* factory = nullptr;
    IDWriteRenderingParams* rendering_params = nullptr;
    MemFontFileLoader* file_loader = nullptr;
    ImVector<unsigned char> rgb_buf;
    ImVector<unsigned char> alpha_buf;
};

struct DWriteFontSrcData {
    IDWriteFontFile* font_file = nullptr;
    IDWriteFontFace* font_face = nullptr;
    DWRITE_FONT_METRICS metrics{};
    float size_scale = 1.0f;
};

static bool DWrite_LoaderInit(ImFontAtlas* atlas) {
    IM_ASSERT(atlas->FontLoaderData == nullptr);
    HMODULE dll = LoadLibraryW(L"dwrite.dll");
    if (!dll) return false;

    auto create_factory = reinterpret_cast<PFN_DWriteCreateFactory>(
        GetProcAddress(dll, "DWriteCreateFactory"));
    if (!create_factory) {
        FreeLibrary(dll);
        return false;
    }

    IDWriteFactory* factory = nullptr;
    HRESULT hr = create_factory(
        DWRITE_FACTORY_TYPE_SHARED,
        __uuidof(IDWriteFactory),
        reinterpret_cast<IUnknown**>(&factory));
    if (FAILED(hr) || !factory) {
        FreeLibrary(dll);
        return false;
    }

    IDWriteRenderingParams* params = nullptr;
    (void)factory->CreateRenderingParams(&params);

    MemFontFileLoader* file_loader = new MemFontFileLoader();
    hr = factory->RegisterFontFileLoader(file_loader);
    if (FAILED(hr)) {
        file_loader->Release();
        if (params) params->Release();
        factory->Release();
        FreeLibrary(dll);
        return false;
    }

    DWriteLoaderData* ld = IM_NEW(DWriteLoaderData)();
    ld->dll = dll;
    ld->factory = factory;
    ld->rendering_params = params;
    ld->file_loader = file_loader;
    atlas->FontLoaderData = ld;
    return true;
}

static void DWrite_LoaderShutdown(ImFontAtlas* atlas) {
    DWriteLoaderData* ld = static_cast<DWriteLoaderData*>(atlas->FontLoaderData);
    if (!ld) return;
    if (ld->factory && ld->file_loader) {
        ld->factory->UnregisterFontFileLoader(ld->file_loader);
    }
    if (ld->file_loader) ld->file_loader->Release();
    if (ld->rendering_params) ld->rendering_params->Release();
    if (ld->factory) ld->factory->Release();
    if (ld->dll) FreeLibrary(ld->dll);
    IM_DELETE(ld);
    atlas->FontLoaderData = nullptr;
}

static bool DWrite_FontSrcInit(ImFontAtlas* atlas, ImFontConfig* src) {
    DWriteLoaderData* ld = static_cast<DWriteLoaderData*>(atlas->FontLoaderData);
    if (!ld || !ld->factory || !src->FontData || src->FontDataSize <= 0) {
        return false;
    }

    MemFontKey key{src->FontData, static_cast<UINT64>(src->FontDataSize)};
    IDWriteFontFile* font_file = nullptr;
    HRESULT hr = ld->factory->CreateCustomFontFileReference(
        &key, sizeof(key), ld->file_loader, &font_file);
    if (FAILED(hr) || !font_file) {
        return false;
    }

    BOOL is_supported = FALSE;
    DWRITE_FONT_FILE_TYPE file_type = DWRITE_FONT_FILE_TYPE_UNKNOWN;
    DWRITE_FONT_FACE_TYPE face_type = DWRITE_FONT_FACE_TYPE_UNKNOWN;
    UINT32 num_faces = 0;
    hr = font_file->Analyze(&is_supported, &file_type, &face_type, &num_faces);
    if (FAILED(hr) || !is_supported || src->FontNo >= num_faces) {
        font_file->Release();
        return false;
    }

    IDWriteFontFace* font_face = nullptr;
    hr = ld->factory->CreateFontFace(
        face_type, 1, &font_file, src->FontNo, DWRITE_FONT_SIMULATIONS_NONE, &font_face);
    if (FAILED(hr) || !font_face) {
        font_file->Release();
        return false;
    }

    DWriteFontSrcData* sd = IM_NEW(DWriteFontSrcData)();
    sd->font_file = font_file;
    sd->font_face = font_face;
    font_face->GetMetrics(&sd->metrics);

    const float ref_size = src->DstFont->Sources[0]->SizePixels;
    if (src->MergeMode && src->SizePixels == 0.0f) {
        src->SizePixels = ref_size;
    }
    sd->size_scale = 1.0f;
    if (src->MergeMode && src->SizePixels != 0.0f && ref_size != 0.0f) {
        sd->size_scale *= src->SizePixels / ref_size;
    }
    sd->size_scale *= src->ExtraSizeScale;

    src->FontLoaderData = sd;
    return true;
}

static void DWrite_FontSrcDestroy(ImFontAtlas*, ImFontConfig* src) {
    DWriteFontSrcData* sd = static_cast<DWriteFontSrcData*>(src->FontLoaderData);
    if (!sd) return;
    if (sd->font_face) sd->font_face->Release();
    if (sd->font_file) sd->font_file->Release();
    IM_DELETE(sd);
    src->FontLoaderData = nullptr;
}

static bool DWrite_FontSrcContainsGlyph(ImFontAtlas*, ImFontConfig* src, ImWchar codepoint) {
    DWriteFontSrcData* sd = static_cast<DWriteFontSrcData*>(src->FontLoaderData);
    if (!sd || !sd->font_face) return false;
    UINT32 cp = static_cast<UINT32>(codepoint);
    UINT16 glyph_index = 0;
    if (FAILED(sd->font_face->GetGlyphIndices(&cp, 1, &glyph_index))) {
        return false;
    }
    return glyph_index != 0;
}

static bool DWrite_FontBakedInit(ImFontAtlas*, ImFontConfig* src, ImFontBaked* baked, void*) {
    DWriteFontSrcData* sd = static_cast<DWriteFontSrcData*>(src->FontLoaderData);
    if (!sd || !sd->font_face) return false;
    if (!src->MergeMode) {
        // Place baseline so capital letters and CJK ideographs sit optically centered
        // inside [0, baked->Size], matching CSS flex align-items: center.
        const float upem = sd->metrics.designUnitsPerEm > 0
            ? static_cast<float>(sd->metrics.designUnitsPerEm)
            : 2048.0f;
        const float cap_ratio = sd->metrics.capHeight > 0
            ? (static_cast<float>(sd->metrics.capHeight) / upem)
            : 0.70f;
        baked->Ascent = floorf(baked->Size * (0.5f + 0.5f * cap_ratio) + 0.5f);
        baked->Descent = baked->Ascent - baked->Size;
    }
    return true;
}

static bool DWrite_FontBakedLoadGlyph(
    ImFontAtlas* atlas,
    ImFontConfig* src,
    ImFontBaked* baked,
    void*,
    ImWchar codepoint,
    ImFontGlyph* out_glyph,
    float* out_advance_x) {
    DWriteLoaderData* ld = static_cast<DWriteLoaderData*>(atlas->FontLoaderData);
    DWriteFontSrcData* sd = static_cast<DWriteFontSrcData*>(src->FontLoaderData);
    if (!ld || !ld->factory || !sd || !sd->font_face) return false;

    UINT32 cp = static_cast<UINT32>(codepoint);
    UINT16 glyph_index = 0;
    if (FAILED(sd->font_face->GetGlyphIndices(&cp, 1, &glyph_index)) || glyph_index == 0) {
        return false;
    }

    const float upem = sd->metrics.designUnitsPerEm > 0
        ? static_cast<float>(sd->metrics.designUnitsPerEm)
        : 2048.0f;
    const float em_layout = baked->Size * sd->size_scale;
    const float rasterizer_density = src->RasterizerDensity * baked->RasterizerDensity;
    const float em_raster = em_layout * rasterizer_density;

    DWRITE_GLYPH_METRICS gm{};
    if (FAILED(sd->font_face->GetDesignGlyphMetrics(&glyph_index, 1, &gm, FALSE))) {
        return false;
    }
    const float advance_x = static_cast<float>(gm.advanceWidth) * em_layout / upem;

    if (out_advance_x != nullptr) {
        IM_ASSERT(out_glyph == nullptr);
        *out_advance_x = advance_x;
        return true;
    }

    out_glyph->Codepoint = codepoint;
    out_glyph->AdvanceX = advance_x;
    out_glyph->Visible = false;

    FLOAT run_advance = advance_x * rasterizer_density;
    DWRITE_GLYPH_RUN run{};
    run.fontFace = sd->font_face;
    run.fontEmSize = em_raster;
    run.glyphCount = 1;
    run.glyphIndices = &glyph_index;
    run.glyphAdvances = &run_advance;
    run.glyphOffsets = nullptr;
    run.isSideways = FALSE;
    run.bidiLevel = 0;

    // At small pixel sizes (<16px, e.g. 100% DPI), CLEARTYPE_NATURAL keeps 1px horizontal stems
    // razor-sharp; at >=16px (HiDPI / headings), CLEARTYPE_NATURAL_SYMMETRIC combines TrueType
    // vertical hinting with smooth curves and 3x horizontal subpixel supersampling.
    DWRITE_RENDERING_MODE render_mode = (em_raster < 16.0f)
        ? DWRITE_RENDERING_MODE_CLEARTYPE_NATURAL
        : DWRITE_RENDERING_MODE_CLEARTYPE_NATURAL_SYMMETRIC;
    IDWriteGlyphRunAnalysis* analysis = nullptr;
    HRESULT hr = ld->factory->CreateGlyphRunAnalysis(
        &run,
        1.0f,
        nullptr,
        render_mode,
        DWRITE_MEASURING_MODE_NATURAL,
        0.0f,
        0.0f,
        &analysis);
    if (FAILED(hr) || !analysis) {
        return true;
    }

    RECT bounds{};
    hr = analysis->GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds);
    if (FAILED(hr)) {
        analysis->Release();
        return true;
    }

    const int w = bounds.right - bounds.left;
    const int h = bounds.bottom - bounds.top;
    if (w <= 0 || h <= 0) {
        analysis->Release();
        return true;
    }

    ld->rgb_buf.resize(w * h * 3);
    ld->alpha_buf.resize(w * h);
    hr = analysis->CreateAlphaTexture(
        DWRITE_TEXTURE_CLEARTYPE_3x1,
        &bounds,
        ld->rgb_buf.Data,
        static_cast<UINT32>(w * h * 3));
    analysis->Release();
    if (FAILED(hr)) {
        return true;
    }

    const unsigned char* rgb = ld->rgb_buf.Data;
    unsigned char* alpha = ld->alpha_buf.Data;
    const int count = w * h;
    for (int i = 0; i < count; ++i) {
        const unsigned int r = rgb[i * 3 + 0];
        const unsigned int g = rgb[i * 3 + 1];
        const unsigned int b = rgb[i * 3 + 2];
        alpha[i] = static_cast<unsigned char>((r + g + b + 1) / 3);
    }

    ImFontAtlasRectId pack_id = ImFontAtlasPackAddRect(atlas, w, h);
    if (pack_id == ImFontAtlasRectId_Invalid) {
        return false;
    }
    ImTextureRect* rect = ImFontAtlasPackGetRect(atlas, pack_id);

    const float ref_size = baked->OwnerFont->Sources[0]->SizePixels;
    const float offsets_scale = (ref_size != 0.0f) ? (baked->Size / ref_size) : 1.0f;
    const float font_off_x = ImFloor(src->GlyphOffset.x * offsets_scale + 0.5f);
    const float font_off_y = ImFloor(src->GlyphOffset.y * offsets_scale + 0.5f) + IM_ROUND(baked->Ascent);
    const float recip = 1.0f / rasterizer_density;

    out_glyph->X0 = static_cast<float>(bounds.left) * recip + font_off_x;
    out_glyph->Y0 = static_cast<float>(bounds.top) * recip + font_off_y;
    out_glyph->X1 = static_cast<float>(bounds.left + w) * recip + font_off_x;
    out_glyph->Y1 = static_cast<float>(bounds.top + h) * recip + font_off_y;
    out_glyph->Visible = true;
    out_glyph->PackId = pack_id;
    ImFontAtlasBakedSetFontGlyphBitmap(atlas, baked, src, out_glyph, rect, alpha, ImTextureFormat_Alpha8, w);
    return true;
}

static const ImFontLoader* GetDirectWriteFontLoader() {
    static ImFontLoader loader;
    loader.Name = "DirectWrite";
    loader.LoaderInit = DWrite_LoaderInit;
    loader.LoaderShutdown = DWrite_LoaderShutdown;
    loader.FontSrcInit = DWrite_FontSrcInit;
    loader.FontSrcDestroy = DWrite_FontSrcDestroy;
    loader.FontSrcContainsGlyph = DWrite_FontSrcContainsGlyph;
    loader.FontBakedInit = DWrite_FontBakedInit;
    loader.FontBakedDestroy = nullptr;
    loader.FontBakedLoadGlyph = DWrite_FontBakedLoadGlyph;
    return &loader;
}

} // namespace

namespace odin_imgui_abi {
extern "C" bool WsUi_EnableDirectWriteFonts(void* atlas_ptr) {
    ImFontAtlas* atlas = static_cast<ImFontAtlas*>(atlas_ptr);
    if (!atlas) return false;
    HMODULE probe = LoadLibraryW(L"dwrite.dll");
    if (!probe) return false;
    FARPROC fn = GetProcAddress(probe, "DWriteCreateFactory");
    FreeLibrary(probe);
    if (!fn) return false;
    atlas->SetFontLoader(GetDirectWriteFontLoader());
    return true;
}
}
