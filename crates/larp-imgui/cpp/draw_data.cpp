// The frame ImGui built, handed to larp-vk's renderer (larp_vk::Ui) in place of ImGui's DX12 backend: the textures
// ImGui asks its renderer to make, update and destroy (ImGuiBackendFlags_RendererHasTextures), and its draw lists.
// ImGui alone: no Windows or D3D12 headers.
#include <string.h>

#include "imgui.h"
#include "larp_ui.h"

static_assert(sizeof(ImDrawVert) == sizeof(LarpDrawVertex), "ImDrawVert as LarpDrawVertex");
static_assert(sizeof(ImDrawIdx) == 2, "16-bit indices");

extern "C" void larp_ui_vulkan_backend(void) {
    ImGuiIO& io = ImGui::GetIO();
    io.BackendRendererName = "larp_vk";
    io.BackendFlags |= ImGuiBackendFlags_RendererHasVtxOffset | ImGuiBackendFlags_RendererHasTextures;
}

extern "C" int32_t larp_ui_textures(LarpTextureRequest* out, int32_t cap) {
    ImDrawData* data = ImGui::GetDrawData();
    if (!data || !data->Textures) return 0;
    int32_t n = 0;
    for (ImTextureData* tex : *data->Textures) {
        int32_t want = 0;
        switch (tex->Status) {
            case ImTextureStatus_WantCreate: want = LARP_TEXTURE_CREATE; break;
            case ImTextureStatus_WantUpdates: want = LARP_TEXTURE_UPDATE; break;
            // (the renderer keeps a destroyed texture until the frames in flight have run)
            case ImTextureStatus_WantDestroy: want = LARP_TEXTURE_DESTROY; break;
            default: continue;
        }
        if (n < cap) {
            LarpTextureRequest& r = out[n];
            memset(&r, 0, sizeof r);
            r.handle = tex;
            r.want = want;
            r.alpha8 = tex->Format == ImTextureFormat_Alpha8;
            r.width = tex->Width;
            r.height = tex->Height;
            r.id = (uint64_t)tex->TexID;
            if (want == LARP_TEXTURE_CREATE) {
                r.w = tex->Width;
                r.h = tex->Height;
            } else if (want == LARP_TEXTURE_UPDATE) {
                r.x = tex->UpdateRect.x;
                r.y = tex->UpdateRect.y;
                r.w = tex->UpdateRect.w;
                r.h = tex->UpdateRect.h;
            }
            if (want != LARP_TEXTURE_DESTROY && tex->Pixels) {
                r.pixels = (const uint8_t*)tex->GetPixelsAt(r.x, r.y);
                r.pitch = tex->GetPitch();
            }
        }
        n++;
    }
    return n;
}

extern "C" void larp_ui_texture_done(void* handle, uint64_t id) {
    ImTextureData* tex = (ImTextureData*)handle;
    if (id) {
        tex->SetTexID((ImTextureID)id);
        tex->SetStatus(ImTextureStatus_OK);
    } else {
        tex->SetTexID(ImTextureID_Invalid);
        tex->SetStatus(ImTextureStatus_Destroyed);
    }
}

extern "C" int32_t larp_ui_draw_frame(LarpDrawFrame* frame) {
    memset(frame, 0, sizeof *frame);
    ImDrawData* data = ImGui::GetDrawData();
    if (!data || !data->Valid || data->DisplaySize.x <= 0.0f || data->DisplaySize.y <= 0.0f) return 0;
    frame->pos[0] = data->DisplayPos.x;
    frame->pos[1] = data->DisplayPos.y;
    frame->size[0] = data->DisplaySize.x;
    frame->size[1] = data->DisplaySize.y;
    frame->scale[0] = data->FramebufferScale.x;
    frame->scale[1] = data->FramebufferScale.y;
    frame->list_count = data->CmdLists.Size;
    for (const ImDrawList* list : data->CmdLists) frame->command_count += list->CmdBuffer.Size;
    return frame->command_count > 0;
}

extern "C" void larp_ui_draw_lists(LarpDrawList* lists, LarpDrawCommand* commands) {
    ImDrawData* data = ImGui::GetDrawData();
    if (!data) return;
    int32_t at = 0;
    for (int i = 0; i < data->CmdLists.Size; i++) {
        const ImDrawList* list = data->CmdLists[i];
        LarpDrawList& l = lists[i];
        l.vertices = (const LarpDrawVertex*)list->VtxBuffer.Data;
        l.vertex_count = list->VtxBuffer.Size;
        l.indices = list->IdxBuffer.Data;
        l.index_count = list->IdxBuffer.Size;
        l.first_command = at;
        l.command_count = list->CmdBuffer.Size;
        for (const ImDrawCmd& cmd : list->CmdBuffer) {
            LarpDrawCommand& c = commands[at++];
            // (the menu sets no callbacks: a command with one draws nothing)
            const bool callback = cmd.UserCallback != nullptr;
            c.clip[0] = cmd.ClipRect.x;
            c.clip[1] = cmd.ClipRect.y;
            c.clip[2] = cmd.ClipRect.z;
            c.clip[3] = cmd.ClipRect.w;
            c.texture = callback ? 0 : (uint64_t)cmd.GetTexID();
            c.vertex_offset = cmd.VtxOffset;
            c.index_offset = cmd.IdxOffset;
            c.count = callback ? 0 : cmd.ElemCount;
        }
    }
}
