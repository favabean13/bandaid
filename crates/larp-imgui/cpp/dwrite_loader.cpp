// A Dear ImGui font loader (imgui_internal.h ImFontLoader) that rasterizes with DirectWrite: fonts by family from
// the system's collection or from bytes in memory, at any instance of a variable font (weight, width), which
// ImGui's own stb_truetype loader cannot choose. Glyphs in grayscale antialiasing, hinted the GDI way when the spec asks. Follows the shape of
// ImGui's stb_truetype loader (imgui_draw.cpp).
#include "dwrite_loader.h"

#include <dwrite_3.h>
#include <wrl/client.h>

#include "imgui_internal.h"

using Microsoft::WRL::ComPtr;

namespace {

ComPtr<IDWriteFactory6> g_factory;
ComPtr<IDWriteInMemoryFontFileLoader> g_memory;

struct SrcData {
    ComPtr<IDWriteFontFace5> face;
    DWRITE_FONT_METRICS1 metrics;
    float scale;  // pixels a design unit at a size of 1 pixel (ascent + descent = 1)
    UINT32 glyphs;
    bool hinted;
    float contrast;
};

bool factory() {
    if (g_factory) return true;
    if (FAILED(DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED, __uuidof(IDWriteFactory6),
                                   reinterpret_cast<IUnknown**>(g_factory.GetAddressOf()))))
        return false;
    if (FAILED(g_factory->CreateInMemoryFontFileLoader(&g_memory))) return false;
    return SUCCEEDED(g_factory->RegisterFontFileLoader(g_memory.Get()));
}

// The font file and face index of `spec`: its bytes, or the font of its family in the system's collection nearest
// its weight.
bool file_of(const LarpFontSpec* spec, ComPtr<IDWriteFontFile>& file, UINT32& index) {
    index = 0;
    if (spec->data) {
        return SUCCEEDED(g_memory->CreateInMemoryFontFileReference(g_factory.Get(), spec->data, (UINT32)spec->size,
                                                                   nullptr, &file));
    }
    ComPtr<IDWriteFontCollection> fonts;
    // (through the first interface: later ones add overloads that hide it in MinGW's headers)
    if (FAILED(static_cast<IDWriteFactory*>(g_factory.Get())->GetSystemFontCollection(&fonts, FALSE))) return false;
    UINT32 at = 0;
    BOOL found = FALSE;
    if (FAILED(fonts->FindFamilyName(spec->family, &at, &found)) || !found) return false;
    ComPtr<IDWriteFontFamily> family;
    ComPtr<IDWriteFont> font;
    ComPtr<IDWriteFontFace> face;
    if (FAILED(fonts->GetFontFamily(at, &family)) || FAILED(family->GetFirstMatchingFont((DWRITE_FONT_WEIGHT)(int)spec->weight, DWRITE_FONT_STRETCH_NORMAL,
                                             DWRITE_FONT_STYLE_NORMAL, &font)) ||
        FAILED(font->CreateFontFace(&face)))
        return false;
    UINT32 files = 1;
    if (FAILED(face->GetFiles(&files, file.GetAddressOf())) || files < 1) return false;
    index = face->GetIndex();
    return true;
}

bool src_init(ImFontAtlas*, ImFontConfig* src) {
    const LarpFontSpec* spec = (const LarpFontSpec*)src->FontData;
    if (!factory() || !spec) return false;
    ComPtr<IDWriteFontFile> file;
    UINT32 index = 0;
    if (!file_of(spec, file, index)) return false;
    ComPtr<IDWriteFontResource> resource;
    if (FAILED(g_factory->CreateFontResource(file.Get(), index, &resource))) return false;
    DWRITE_FONT_AXIS_VALUE axes[2] = {
        {DWRITE_FONT_AXIS_TAG_WEIGHT, spec->weight},
        {DWRITE_FONT_AXIS_TAG_WIDTH, spec->width},
    };
    SrcData* d = IM_NEW(SrcData)();
    // A font with no axes (not variable) is taken as it is.
    const UINT32 n_axes = resource->GetFontAxisCount() > 0 ? 2 : 0;
    if (FAILED(resource->CreateFontFace(DWRITE_FONT_SIMULATIONS_NONE, n_axes ? axes : nullptr, n_axes, &d->face))) {
        IM_DELETE(d);
        return false;
    }
    d->face->GetMetrics(&d->metrics);
    d->scale = 1.0f / (float)(d->metrics.ascent + d->metrics.descent);
    d->glyphs = d->face->GetGlyphCount();
    d->hinted = spec->hinted != 0;
    d->contrast = spec->contrast > 0.2f && spec->contrast <= 1.0f ? spec->contrast : 1.0f;
    src->FontLoaderData = d;
    if (src->MergeMode && src->SizePixels == 0.0f) src->SizePixels = src->DstFont->Sources[0]->SizePixels;
    return true;
}

void src_destroy(ImFontAtlas*, ImFontConfig* src) {
    IM_DELETE((SrcData*)src->FontLoaderData);
    src->FontLoaderData = nullptr;
}

int glyph_index(ImFontAtlas*, ImFontConfig* src, ImWchar codepoint) {
    SrcData* d = (SrcData*)src->FontLoaderData;
    UINT32 cp = codepoint;
    UINT16 index = 0;
    d->face->GetGlyphIndices(&cp, 1, &index);
    return index;
}

bool contains(ImFontAtlas*, ImFontConfig* src, int index) {
    SrcData* d = (SrcData*)src->FontLoaderData;
    return index > 0 && (UINT32)index < d->glyphs;
}

bool baked_init(ImFontAtlas*, ImFontConfig* src, ImFontBaked* baked, void*) {
    SrcData* d = (SrcData*)src->FontLoaderData;
    if (!src->MergeMode) {
        const float s = d->scale * baked->Size;
        baked->Ascent = ImCeil(d->metrics.ascent * s);
        baked->Descent = ImFloor(-(float)d->metrics.descent * s);
    }
    return true;
}

// How a font's glyphs are rasterized: its spec's, unless `LARP_UI_TEXT` (trials) says `natural` (smooth,
// symmetric), `gdi` (the hinted GDI way) or `aliased` (no smoothing) for every font, and `LARP_UI_TEXT_CONTRAST` a
// power for every font.
DWRITE_RENDERING_MODE1 text_mode(const SrcData* d) {
    const char* v = larp_env("LARP_UI_TEXT");
    if (v && !strcmp(v, "gdi")) return DWRITE_RENDERING_MODE1_GDI_CLASSIC;
    if (v && !strcmp(v, "aliased")) return DWRITE_RENDERING_MODE1_ALIASED;
    if (v && !strcmp(v, "natural")) return DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC;
    return d->hinted ? DWRITE_RENDERING_MODE1_GDI_CLASSIC : DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC;
}
float text_contrast(const SrcData* d) {
    const char* v = larp_env("LARP_UI_TEXT_CONTRAST");
    const float c = v ? (float)atof(v) : d->contrast;
    return c > 0.2f && c <= 1.0f ? c : 1.0f;
}

bool load_glyph(ImFontAtlas* atlas, ImFontConfig* src, ImFontBaked* baked, void*, int index, ImFontGlyph* out,
                float* out_advance) {
    SrcData* d = (SrcData*)src->FontLoaderData;
    const float s = d->scale * baked->Size;
    UINT16 g = (UINT16)index;
    DWRITE_GLYPH_METRICS gm = {};
    const float em = s * d->metrics.designUnitsPerEm;
    float advance;
    if (d->hinted) {
        // The hinted (GDI) advance at this pixel size, a whole pixel: the spacing the hinted shapes were made for.
        d->face->GetGdiCompatibleGlyphMetrics(em, 1.0f, nullptr, FALSE, &g, 1, &gm, FALSE);
        advance = (float)IM_ROUND(gm.advanceWidth * em / d->metrics.designUnitsPerEm);
    } else {
        d->face->GetDesignGlyphMetrics(&g, 1, &gm, FALSE);
        advance = gm.advanceWidth * s;
    }
    if (out_advance) {
        *out_advance = advance;
        return true;
    }
    out->AdvanceX = advance;
    const float density = src->RasterizerDensity * baked->RasterizerDensity;
    DWRITE_GLYPH_RUN run = {};
    run.fontFace = d->face.Get();
    run.fontEmSize = s * d->metrics.designUnitsPerEm * density;
    run.glyphCount = 1;
    run.glyphIndices = &g;
    ComPtr<IDWriteGlyphRunAnalysis> analysis;
    if (FAILED(g_factory->CreateGlyphRunAnalysis(&run, nullptr, text_mode(d),
                                                 DWRITE_MEASURING_MODE_NATURAL, DWRITE_GRID_FIT_MODE_ENABLED,
                                                 DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, 0.0f, 0.0f, &analysis)))
        return true;  // nothing drawn, the advance stands
    RECT b = {};
    if (FAILED(analysis->GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1, &b)) || b.right <= b.left ||
        b.bottom <= b.top)
        return true;
    const int w = b.right - b.left, h = b.bottom - b.top;
    ImFontAtlasRectId pack = ImFontAtlasPackAddRect(atlas, w, h);
    if (pack == ImFontAtlasRectId_Invalid) return false;
    ImTextureRect* r = ImFontAtlasPackGetRect(atlas, pack);
    ImFontAtlasBuilder* builder = atlas->Builder;
    builder->TempBuffer.resize(w * h);
    unsigned char* pixels = builder->TempBuffer.Data;
    if (FAILED(analysis->CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &b, pixels, (UINT32)(w * h)))) return true;
    if (const float c = text_contrast(d); c < 1.0f) {
        unsigned char curve[256];
        for (int i = 0; i < 256; i++) curve[i] = (unsigned char)IM_ROUND(255.0f * powf(i / 255.0f, c));
        for (int i = 0; i < w * h; i++) pixels[i] = curve[pixels[i]];
    }
    const float inv = 1.0f / density;
    const float top = (float)IM_ROUND(baked->Ascent);
    out->X0 = b.left * inv;
    out->Y0 = b.top * inv + top;
    out->X1 = b.right * inv;
    out->Y1 = b.bottom * inv + top;
    out->Visible = true;
    out->PackId = pack;
    ImFontAtlasBakedSetFontGlyphBitmap(atlas, baked, src, out, r, pixels, ImTextureFormat_Alpha8, w);
    return true;
}

}  // namespace

const ImFontLoader* larp_dwrite_loader() {
    static ImFontLoader loader;
    loader.Name = "DirectWrite";
    loader.FontSrcInit = src_init;
    loader.FontSrcDestroy = src_destroy;
    loader.FontSrcGetGlyphIndexFromCodepoint = glyph_index;
    loader.FontSrcContainsGlyph = contains;
    loader.FontBakedInit = baked_init;
    loader.FontBakedLoadGlyph = load_glyph;
    return &loader;
}

float larp_font_cap(const LarpFontSpec* spec) {
    if (!factory()) return 0.7f;
    ComPtr<IDWriteFontFile> file;
    UINT32 index = 0;
    ComPtr<IDWriteFontResource> resource;
    ComPtr<IDWriteFontFace5> face;
    DWRITE_FONT_AXIS_VALUE axes[2] = {{DWRITE_FONT_AXIS_TAG_WEIGHT, spec->weight},
                                      {DWRITE_FONT_AXIS_TAG_WIDTH, spec->width}};
    if (!file_of(spec, file, index) || FAILED(g_factory->CreateFontResource(file.Get(), index, &resource)) ||
        FAILED(resource->CreateFontFace(DWRITE_FONT_SIMULATIONS_NONE, axes, 2, &face)))
        return 0.0f;
    DWRITE_FONT_METRICS1 m;
    face->GetMetrics(&m);
    return (float)m.capHeight / (float)(m.ascent + m.descent);
}

const char* larp_env(const char* name) {
    thread_local char value[512];
    const DWORD n = GetEnvironmentVariableA(name, value, (DWORD)sizeof value);
    return n > 0 && n < sizeof value ? value : nullptr;
}
