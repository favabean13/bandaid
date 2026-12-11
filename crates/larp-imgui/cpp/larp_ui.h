// The layer's ImGui drawing (crates/larp-imgui): the settings menu, in the C interface src/lib.rs calls.
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    LARP_ROW_SELECTED = 1,   // the cursor's row
    LARP_ROW_EDITING = 2,    // its value is being chosen
    LARP_ROW_FIXED = 4,      // fixed by a variable of the environment
    LARP_ROW_SWITCH = 8,     // an off/on option: drawn as a switch
    LARP_ROW_ON = 16,        // the switch is on
    LARP_ROW_LATER = 32,     // a change takes effect at the next start
    LARP_ROW_DEFAULT = 64,   // the value is the default (the title's own)
    LARP_ROW_ACTION = 128,   // an action (the launcher's): its value and an arrow, no place among values
};

enum { LARP_TONE_DIM = 0, LARP_TONE_NOW = 1, LARP_TONE_LATER = 2, LARP_TONE_FIXED = 3 };

typedef struct {
    const char* label;
    const char* value;
    int32_t index;   // the value's place among the option's values, from 1
    int32_t count;   // how many values the option has
    uint32_t flags;  // LARP_ROW_*
} LarpMenuRow;

typedef struct {
    const char* title;            // "SETTINGS"
    const char* const* tabs;      // the pages' names
    int32_t tab_count;
    int32_t tab_shown;
    const char* section;          // the heading over the list
    const LarpMenuRow* rows;      // every option of the page shown
    int32_t row_count;
    int32_t cursor;               // the selected row
    const char* about;            // the selected option's description
    const char* effect;           // when its change takes effect
    int32_t effect_tone;          // LARP_TONE_*
    const char* note;             // a line under it (a refused change), or ""
    int32_t editing;              // a value is being chosen
} LarpMenu;

// A panel in a corner (the performance panel): the plate between (x0, y0) and (x1, y1) in pixels, rectangles over
// it, then text. The caller lays it out; the drawing gives it the menu's plate and fonts.
typedef struct LarpRect {
    float x0, y0, x1, y1;
    uint32_t rgba;                // red in the low byte
} LarpRect;

enum { LARP_FONT_BODY = 0, LARP_FONT_BOLD = 1, LARP_FONT_HEAD = 2, LARP_FONT_MONO = 3 };
enum { LARP_ALIGN_LEFT = 0, LARP_ALIGN_RIGHT = 1, LARP_ALIGN_AFTER = 2 };

typedef struct LarpText {
    const char* text;
    float x;                      // LEFT: its left; RIGHT: its right; AFTER: the gap after the text before it
    float baseline;               // the foot of its capitals
    float cap;                    // its capitals' height, pixels
    uint32_t rgba;
    int32_t font;                 // LARP_FONT_*
    int32_t align;                // LARP_ALIGN_*
} LarpText;

typedef struct LarpPanel {
    float x0, y0, x1, y1;
    const LarpRect* rects;
    int32_t rect_count;
    const LarpText* texts;
    int32_t text_count;
} LarpPanel;

// The keys the menu shows (the launcher's; NULL: the game's own): the key at the title's right and what it does,
// and the foot's keys, each one to three caps and what they do. `about_lines` the rows of the description (0: 2).
typedef struct LarpHint {
    const char* keys[3];
    int32_t key_count;
    const char* text;
} LarpHint;

typedef struct LarpKeys {
    const char* corner_key;       // NULL: F10
    const char* corner_text;      // NULL: Hide
    const LarpHint* hints;        // NULL: the game's
    int32_t hint_count;
    int32_t about_lines;
    int32_t fill;                 // 1: the panel fills the frame (the launcher's window); 0: centred
} LarpKeys;

// What lies at a point of the menu drawn last (for a mouse): LARP_HIT_*, `index` the tab, row or foot key.
enum {
    LARP_HIT_NONE = 0,
    LARP_HIT_TAB = 1,
    LARP_HIT_ROW = 2,
    LARP_HIT_ROW_LEFT = 3,   // a row's left arrow
    LARP_HIT_ROW_RIGHT = 4,  // a row's right arrow
    LARP_HIT_HINT = 5,       // a key of the foot
    LARP_HIT_CORNER = 6,     // the key at the title's right
    LARP_HIT_PREV_TAB = 7,   // the LB cap
    LARP_HIT_NEXT_TAB = 8,   // the RB cap
};

typedef struct LarpUi LarpUi;

// The drawing for one device: `device` an ID3D12Device* (NULL: for Vulkan, below), `inter` the Inter variable font's bytes (kept alive by
// the caller for the drawing's life). NULL if it cannot be made.
LarpUi* larp_ui_new(void* device, int32_t frames_in_flight, const uint8_t* inter, size_t inter_len);
void larp_ui_free(LarpUi* ui);
// The next frame of `width` x `height` pixels at `now` seconds, for a target of DXGI format `format`: `menu` NULL
// while the menu is closed, `panel` NULL with no panel shown; the menu at `scale` (the screen's: its DPI over 96 times
// how much the frame is stretched into the window), or 0 for whole steps of the frame's height. 1 if there is
// something to draw (the menu, or its fade as it closes, or the panel). `keys` NULL: the game's keys.
int32_t larp_ui_frame(LarpUi* ui, const LarpMenu* menu, const LarpPanel* panel, float width, float height, float scale,
                      double now, uint32_t format, const LarpKeys* keys);
// What lies at (x, y) in the menu drawn last: LARP_HIT_*, with its index.
int32_t larp_ui_hit(float x, float y, int32_t* index);
// Records the frame's drawing into `list` (an ID3D12GraphicsCommandList*), over `target` (an ID3D12Resource* in
// the render target state, of the frame's format). 1 when recorded.
int32_t larp_ui_record(LarpUi* ui, void* list, void* target);

// ---- Vulkan: the frame handed to larp-vk's renderer (draw_data.cpp) in place of ImGui's DX12 backend ----------
// A drawing made with `device` NULL draws for Vulkan: larp_ui_frame builds the frame as for D3D12 (its `format`
// unused), then larp_ui_activate makes its context current and the calls below hand over what ImGui asks of its
// renderer: textures to make, update and destroy, and the frame's draw lists.

typedef struct LarpDrawVertex {
    float pos[2];
    float uv[2];
    uint32_t rgba;
} LarpDrawVertex;  // ImDrawVert

typedef struct LarpDrawCommand {
    float clip[4];                // left, top, right, bottom, in the display's coordinates
    uint64_t texture;             // the texture's id, as larp_ui_texture_done gave it
    uint32_t vertex_offset, index_offset, count;
} LarpDrawCommand;

typedef struct LarpDrawList {
    const LarpDrawVertex* vertices;
    int32_t vertex_count;
    const uint16_t* indices;
    int32_t index_count;
    int32_t first_command;        // its commands among the frame's
    int32_t command_count;
} LarpDrawList;

typedef struct LarpDrawFrame {
    float pos[2], size[2], scale[2];
    int32_t list_count, command_count;
} LarpDrawFrame;

enum { LARP_TEXTURE_CREATE = 1, LARP_TEXTURE_UPDATE = 2, LARP_TEXTURE_DESTROY = 3 };

// A texture ImGui wants made (its whole), updated (a rectangle) or destroyed.
typedef struct LarpTextureRequest {
    void* handle;                 // ImGui's, for larp_ui_texture_done
    int32_t want;                 // LARP_TEXTURE_*
    int32_t alpha8;               // coverage alone (1 byte a texel), else RGBA
    int32_t width, height;        // the texture's
    int32_t x, y, w, h;           // the texels to copy
    const uint8_t* pixels;        // the rectangle's first texel
    int32_t pitch;                // bytes from one row to the next
    uint64_t id;                  // the texture's id (updates, destroys)
} LarpTextureRequest;

// Makes `ui`'s context current: 1 if its last frame drew something.
int32_t larp_ui_activate(LarpUi* ui);
// The current context's texture requests into `out` (up to `cap`); how many there are.
int32_t larp_ui_textures(LarpTextureRequest* out, int32_t cap);
// A request done: the id of a made texture (0 once destroyed).
void larp_ui_texture_done(void* handle, uint64_t id);
// The frame's size and counts; 0 if there is nothing to draw.
int32_t larp_ui_draw_frame(LarpDrawFrame* frame);
// The frame's lists and commands (arrays of the frame's counts).
void larp_ui_draw_lists(LarpDrawList* lists, LarpDrawCommand* commands);
// For draw_data.cpp's backend: the renderer's flags on the current context.
void larp_ui_vulkan_backend(void);

// Previews (tests): pictures of the menu drawn on a device of their own over `background` (RGBA, or NULL), each
// `menu[i]` at `times[i]` seconds, the ones with `keep[i]` read into `out` (RGBA, one picture after another).
int32_t larp_ui_preview(const LarpMenu* const* menus, const LarpPanel* const* panels, const double* times, const uint8_t* keep, int32_t count,
                        uint32_t width, uint32_t height, const uint8_t* background, const uint8_t* inter,
                        size_t inter_len, uint8_t* out, const LarpKeys* keys);

#ifdef __cplusplus
}
#endif
