// The layer's ImGui: one context with its fonts (DirectWrite: Bahnschrift's condensed instances from the system for
// titles and tabs, Inter from the layer's own copy for text), ImGui's DX12 renderer on the layer's device with
// descriptor heaps of its own and a queue of its own for its texture uploads, and the menu (menu.cpp) drawn over a
// frame. Plus previews: the same on a device of its own, read back, for the tests.
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>

#include <chrono>
#include <string>
#include <vector>

#include "backends/imgui_impl_dx12.h"
#include "dwrite_loader.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "menu.h"

using Microsoft::WRL::ComPtr;

struct LarpUi {
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;  // ImGui's texture uploads
    ComPtr<ID3D12DescriptorHeap> srv, rtv;
    UINT srv_step = 0;
    std::vector<bool> srv_used;
    ImGuiContext* ctx = nullptr;
    DXGI_FORMAT format = DXGI_FORMAT_UNKNOWN;
    int frames = 8;
    double last = -1.0;
    bool drawn = false;
    LarpFontSpec specs[6];
    std::vector<uint8_t> inter;
    bool vulkan = false;  // made with no D3D12 device: drawn by larp-vk (draw_data.cpp)
};

namespace {

void srv_alloc(ImGui_ImplDX12_InitInfo* info, D3D12_CPU_DESCRIPTOR_HANDLE* cpu, D3D12_GPU_DESCRIPTOR_HANDLE* gpu) {
    LarpUi* ui = (LarpUi*)info->UserData;
    size_t i = 0;
    while (i < ui->srv_used.size() && ui->srv_used[i]) i++;
    if (i == ui->srv_used.size()) i = 0;  // full: reuse the first (never with one atlas)
    ui->srv_used[i] = true;
    cpu->ptr = ui->srv->GetCPUDescriptorHandleForHeapStart().ptr + i * ui->srv_step;
    gpu->ptr = ui->srv->GetGPUDescriptorHandleForHeapStart().ptr + i * ui->srv_step;
}

void srv_free(ImGui_ImplDX12_InitInfo* info, D3D12_CPU_DESCRIPTOR_HANDLE cpu, D3D12_GPU_DESCRIPTOR_HANDLE) {
    LarpUi* ui = (LarpUi*)info->UserData;
    const size_t i = (cpu.ptr - ui->srv->GetCPUDescriptorHandleForHeapStart().ptr) / ui->srv_step;
    if (i < ui->srv_used.size()) ui->srv_used[i] = false;
}

bool renderer(LarpUi* ui, DXGI_FORMAT format) {
    if (ui->vulkan) {
        // (the format only marks the backend set up: larp-vk's renderer takes any target)
        if (ui->format == DXGI_FORMAT_UNKNOWN) larp_ui_vulkan_backend();
        ui->format = DXGI_FORMAT_R8G8B8A8_UNORM;
        return true;
    }
    if (ui->format == format) return true;
    if (ui->format != DXGI_FORMAT_UNKNOWN) ImGui_ImplDX12_Shutdown();
    ImGui_ImplDX12_InitInfo info;
    info.Device = ui->device.Get();
    info.CommandQueue = ui->queue.Get();
    info.NumFramesInFlight = ui->frames;
    info.RTVFormat = format;
    info.DSVFormat = DXGI_FORMAT_UNKNOWN;
    info.UserData = ui;
    info.SrvDescriptorHeap = ui->srv.Get();
    info.SrvDescriptorAllocFn = srv_alloc;
    info.SrvDescriptorFreeFn = srv_free;
    if (!ImGui_ImplDX12_Init(&info)) {
        ui->format = DXGI_FORMAT_UNKNOWN;
        return false;
    }
    ui->format = format;
    return true;
}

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

extern "C" LarpUi* larp_ui_new(void* device, int32_t frames_in_flight, const uint8_t* inter, size_t inter_len) {
    LarpUi* ui = new LarpUi();
    ui->device = (ID3D12Device*)device;
    ui->frames = frames_in_flight > 0 ? frames_in_flight : 8;
    ui->inter.assign(inter, inter + inter_len);
    D3D12_COMMAND_QUEUE_DESC q = {};
    q.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    D3D12_DESCRIPTOR_HEAP_DESC srv = {D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 16, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, 0};
    D3D12_DESCRIPTOR_HEAP_DESC rtv = {D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, 0};
    ui->vulkan = !device;
    if (!ui->vulkan &&
        (FAILED(ui->device->CreateCommandQueue(&q, IID_PPV_ARGS(&ui->queue))) ||
         FAILED(ui->device->CreateDescriptorHeap(&srv, IID_PPV_ARGS(&ui->srv))) ||
         FAILED(ui->device->CreateDescriptorHeap(&rtv, IID_PPV_ARGS(&ui->rtv))))) {
        delete ui;
        return nullptr;
    }
    if (!ui->vulkan) ui->srv_step = ui->device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    ui->srv_used.assign(16, false);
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
    ImGui::SetCurrentContext(ui->ctx);
    if (ui->format != DXGI_FORMAT_UNKNOWN && !ui->vulkan) ImGui_ImplDX12_Shutdown();
    ImGui::DestroyContext(ui->ctx);
    delete ui;
}

extern "C" int32_t larp_ui_frame(LarpUi* ui, const LarpMenu* menu, const LarpPanel* panel, float width, float height,
                                 float scale, double now, uint32_t format, const LarpKeys* keys) {
    ui->drawn = false;
    if (!menu && !panel && ui->last < 0) return 0;
    ImGui::SetCurrentContext(ui->ctx);
    const float dt = ui->last < 0 ? 1.0f / 60.0f : (float)ImClamp(now - ui->last, 1.0 / 1000.0, 0.1);
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(width, height);
    io.DeltaTime = dt;
    if (!renderer(ui, (DXGI_FORMAT)format)) return 0;
    if (!ui->vulkan) ImGui_ImplDX12_NewFrame();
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

extern "C" int32_t larp_ui_record(LarpUi* ui, void* list_, void* target_) {
    if (!ui->drawn || ui->vulkan) return 0;
    ImGui::SetCurrentContext(ui->ctx);
    ID3D12GraphicsCommandList* list = (ID3D12GraphicsCommandList*)list_;
    ID3D12Resource* target = (ID3D12Resource*)target_;
    D3D12_CPU_DESCRIPTOR_HANDLE rtv = ui->rtv->GetCPUDescriptorHandleForHeapStart();
    D3D12_RENDER_TARGET_VIEW_DESC view = {};
    view.Format = ui->format;
    view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
    ui->device->CreateRenderTargetView(target, &view, rtv);
    list->OMSetRenderTargets(1, &rtv, FALSE, nullptr);
    ID3D12DescriptorHeap* heaps[] = {ui->srv.Get()};
    list->SetDescriptorHeaps(1, heaps);
    ImGui_ImplDX12_RenderDrawData(ImGui::GetDrawData(), list);
    return 1;
}

extern "C" int32_t larp_ui_hit(float x, float y, int32_t* index) {
    int i = 0;
    const int kind = larp_menu_hit(x, y, &i);
    if (index) *index = i;
    return kind;
}

// ---- previews ------------------------------------------------------------------------------------------------

extern "C" int32_t larp_ui_preview(const LarpMenu* const* menus, const LarpPanel* const* panels, const double* times, const uint8_t* keep,
                                   int32_t count, uint32_t width, uint32_t height, const uint8_t* background,
                                   const uint8_t* inter, size_t inter_len, uint8_t* out, const LarpKeys* keys) {
    ComPtr<ID3D12Device> device;
    if (FAILED(D3D12CreateDevice(nullptr, D3D_FEATURE_LEVEL_11_0, IID_PPV_ARGS(&device)))) return 0;
    LarpUi* ui = larp_ui_new(device.Get(), 2, inter, inter_len);
    if (!ui) return 0;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> alloc;
    ComPtr<ID3D12GraphicsCommandList> list;
    ComPtr<ID3D12Fence> fence;
    ComPtr<ID3D12Resource> target, upload, readback;
    D3D12_COMMAND_QUEUE_DESC q = {};
    q.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    device->CreateCommandQueue(&q, IID_PPV_ARGS(&queue));
    device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&alloc));
    device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc.Get(), nullptr, IID_PPV_ARGS(&list));
    list->Close();
    device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence));
    UINT64 fence_value = 0;
    D3D12_HEAP_PROPERTIES def = {D3D12_HEAP_TYPE_DEFAULT}, up = {D3D12_HEAP_TYPE_UPLOAD}, rb = {D3D12_HEAP_TYPE_READBACK};
    D3D12_RESOURCE_DESC tex = {};
    tex.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    tex.Width = width;
    tex.Height = height;
    tex.DepthOrArraySize = 1;
    tex.MipLevels = 1;
    tex.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    tex.SampleDesc.Count = 1;
    tex.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    device->CreateCommittedResource(&def, D3D12_HEAP_FLAG_NONE, &tex, D3D12_RESOURCE_STATE_COPY_DEST, nullptr,
                                    IID_PPV_ARGS(&target));
    const UINT pitch = (width * 4 + 255) & ~255u;
    D3D12_RESOURCE_DESC buf = {};
    buf.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    buf.Width = (UINT64)pitch * height;
    buf.Height = 1;
    buf.DepthOrArraySize = 1;
    buf.MipLevels = 1;
    buf.SampleDesc.Count = 1;
    buf.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    device->CreateCommittedResource(&up, D3D12_HEAP_FLAG_NONE, &buf, D3D12_RESOURCE_STATE_GENERIC_READ, nullptr,
                                    IID_PPV_ARGS(&upload));
    device->CreateCommittedResource(&rb, D3D12_HEAP_FLAG_NONE, &buf, D3D12_RESOURCE_STATE_COPY_DEST, nullptr,
                                    IID_PPV_ARGS(&readback));
    {
        uint8_t* p = nullptr;
        upload->Map(0, nullptr, (void**)&p);
        for (UINT y = 0; y < height; y++)
            for (UINT x = 0; x < width; x++) {
                uint8_t* d = p + (size_t)y * pitch + x * 4;
                if (background) memcpy(d, background + ((size_t)y * width + x) * 4, 4);
                else { d[0] = (uint8_t)(40 + 60 * x / width); d[1] = 60; d[2] = (uint8_t)(70 + 50 * y / height); d[3] = 255; }
            }
        upload->Unmap(0, nullptr);
    }
    D3D12_TEXTURE_COPY_LOCATION tl = {target.Get(), D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    tl.SubresourceIndex = 0;
    D3D12_TEXTURE_COPY_LOCATION fl = {};
    fl.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
    fl.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, width, height, 1, pitch};
    auto barrier = [&](D3D12_RESOURCE_STATES a, D3D12_RESOURCE_STATES b) {
        D3D12_RESOURCE_BARRIER r = {};
        r.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
        r.Transition.pResource = target.Get();
        r.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
        r.Transition.StateBefore = a;
        r.Transition.StateAfter = b;
        list->ResourceBarrier(1, &r);
    };
    int kept = 0;
    for (int i = 0; i < count; i++) {
        larp_ui_frame(ui, menus[i], panels ? panels[i] : nullptr, (float)width, (float)height, 0.0f, times[i], DXGI_FORMAT_R8G8B8A8_UNORM, keys);
        if (!keep[i]) continue;
        alloc->Reset();
        list->Reset(alloc.Get(), nullptr);
        fl.pResource = upload.Get();
        list->CopyTextureRegion(&tl, 0, 0, 0, &fl, nullptr);
        barrier(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET);
        larp_ui_record(ui, list.Get(), target.Get());
        barrier(D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE);
        fl.pResource = readback.Get();
        list->CopyTextureRegion(&fl, 0, 0, 0, &tl, nullptr);
        barrier(D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
        list->Close();
        ID3D12CommandList* lists[] = {list.Get()};
        queue->ExecuteCommandLists(1, lists);
        queue->Signal(fence.Get(), ++fence_value);
        HANDLE done = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        fence->SetEventOnCompletion(fence_value, done);
        WaitForSingleObject(done, INFINITE);
        CloseHandle(done);
        uint8_t* p = nullptr;
        readback->Map(0, nullptr, (void**)&p);
        for (UINT y = 0; y < height; y++)
            memcpy(out + ((size_t)kept * height + y) * width * 4, p + (size_t)y * pitch, (size_t)width * 4);
        readback->Unmap(0, nullptr);
        kept++;
    }
    larp_ui_free(ui);
    return kept;
}
