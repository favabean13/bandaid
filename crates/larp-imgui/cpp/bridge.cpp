// The layer's ImGui: one context with its fonts (DirectWrite: Bahnschrift's condensed instances from the system for
// titles and tabs, Inter from the layer's own copy for text) and the menu (menu.cpp) drawn over a frame. What ImGui
// asks of its renderer is handed to larp-vk's (draw_data.cpp).
#include <string>
#include <vector>

#include "dwrite_loader.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "menu.h"

struct LarpUi {
    ImGuiContext* ctx = nullptr;
    bool backend = false;  // the renderer's part of the context set up (draw_data.cpp)
    double last = -1.0;
    bool drawn = false;
    LarpFontSpec specs[6];
    std::vector<uint8_t> inter;
};

namespace {

ImFont* add_font(LarpUi* ui, int slot, const void* data, size_t size, const wchar_t* family, float weight, float width,
                 float* cap, int hinted = 0, float contrast = 1.0f) {
    LarpFontSpec& spec = ui->specs[slot];
    spec = {data, size, family, weight, width, hinted, contrast};
    *cap = larp_font_cap(&spec);
    if (*cap <= 0.0f) return nullptr;
    ImFontConfig cfg;
    cfg.FontData = &spec;
    cfg.FontDataSize = (int)sizeof spec;
    cfg.FontDataOwnedByAtlas = false;
    cfg.FontLoader = larp_dwrite_loader();
    cfg.SizePixels = 20.0f;
    // Each glyph on a whole pixel: text drawn 1:1 stays sharp.
    cfg.PixelSnapH = true;
    return ImGui::GetIO().Fonts->AddFont(&cfg);
}

bool fonts(LarpUi* ui) {
    const void* inter = ui->inter.data();
    const size_t n = ui->inter.size();
    float body_cap, bold_cap, badge_cap, title_cap, tab_cap;
    // The text: Segoe UI hinted the GDI way, sharp at the small sizes the panels use (with a little contrast for
    // light text on the dark plates); without it, Inter.
    ImFont* body = add_font(ui, 0, nullptr, 0, L"Segoe UI", 600, 100, &body_cap, 1, 0.7f);
    ImFont* bold = add_font(ui, 1, nullptr, 0, L"Segoe UI", 700, 100, &bold_cap, 1, 0.7f);
    if (!body) body = add_font(ui, 0, inter, n, nullptr, 600, 100, &body_cap);
    if (!bold) bold = add_font(ui, 1, inter, n, nullptr, 700, 100, &bold_cap);
    ImFont* badge = add_font(ui, 2, nullptr, 0, L"Segoe UI", 700, 100, &badge_cap, 1, 0.7f);
    if (!badge) badge = add_font(ui, 2, inter, n, nullptr, 900, 100, &badge_cap);
    if (!body || !bold || !badge) return false;
    // DIN's condensed cut, as the series' menus have it; without Bahnschrift (before Windows 10 1709), Inter's bold.
    ImFont* title = add_font(ui, 3, nullptr, 0, L"Bahnschrift", 700, 82, &title_cap);
    ImFont* tab = add_font(ui, 4, nullptr, 0, L"Bahnschrift", 600, 78, &tab_cap);
    if (!title) { title = badge; title_cap = badge_cap; }
    if (!tab) { tab = bold; tab_cap = bold_cap; }
    larp_menu_fonts(title, title_cap, tab, tab_cap, body, body_cap, bold, bold_cap, badge, badge_cap);
    // The performance panel's text, each letter as wide: Cascadia Mono (Windows 11), else Consolas, else the body.
    float mono_cap;
    ImFont* mono = add_font(ui, 5, nullptr, 0, L"Cascadia Mono", 600, 100, &mono_cap, 1, 0.7f);
    if (!mono) mono = add_font(ui, 5, nullptr, 0, L"Consolas", 700, 100, &mono_cap, 1, 0.7f);
    if (!mono) { mono = body; mono_cap = body_cap; }
    larp_menu_mono(mono, mono_cap);
    return true;
}

}  // namespace

extern "C" LarpUi* larp_ui_new(const uint8_t* inter, size_t inter_len) {
    LarpUi* ui = new LarpUi();
    ui->inter.assign(inter, inter + inter_len);
    ImGuiContext* previous = ImGui::GetCurrentContext();
    ui->ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ui->ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.LogFilename = nullptr;
    io.ConfigFlags |= ImGuiConfigFlags_NoMouse | ImGuiConfigFlags_NoKeyboard;
    const bool ok = fonts(ui);
    ImGui::SetCurrentContext(previous);
    if (!ok) {
        larp_ui_free(ui);
        return nullptr;
    }
    return ui;
}

extern "C" void larp_ui_free(LarpUi* ui) {
    if (!ui) return;
    ImGui::DestroyContext(ui->ctx);
    delete ui;
}

extern "C" int32_t larp_ui_frame(LarpUi* ui, const LarpMenu* menu, const LarpPanel* panel, float width, float height,
                                 float scale, double now, const LarpKeys* keys) {
    ui->drawn = false;
    if (!menu && !panel && ui->last < 0) return 0;
    ImGui::SetCurrentContext(ui->ctx);
    const float dt = ui->last < 0 ? 1.0f / 60.0f : (float)ImClamp(now - ui->last, 1.0 / 1000.0, 0.1);
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(width, height);
    io.DeltaTime = dt;
    if (!ui->backend) {
        larp_ui_vulkan_backend();
        ui->backend = true;
    }
    ImGui::NewFrame();
    larp_panel_draw(panel);
    // The menu's clock runs while it shows or fades; the panel alone needs none.
    const bool menu_shown = (menu || ui->last >= 0) && larp_menu_draw(menu, keys, width, height, scale, dt);
    ImGui::Render();
    ui->last = menu_shown ? now : -1.0;
    ui->drawn = menu_shown || panel;
    return ui->drawn ? 1 : 0;
}

extern "C" int32_t larp_ui_activate(LarpUi* ui) {
    ImGui::SetCurrentContext(ui->ctx);
    return ui->drawn ? 1 : 0;
}

extern "C" int32_t larp_ui_hit(float x, float y, int32_t* index) {
    int i = 0;
    const int kind = larp_menu_hit(x, y, &i);
    if (index) *index = i;
    return kind;
}
