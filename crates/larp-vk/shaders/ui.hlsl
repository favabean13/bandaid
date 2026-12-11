// The menu's and panels' draws (Dear ImGui's draw lists): positions in pixels of the display,
// texture coordinates, and a color each vertex; the texture is a slot of the renderer's own view
// heap, sampled linearly and clamped (`larp_vk::ui`).
[[vk::binding(0, 0)]] cbuffer User : register(b0) {
    float2 scale;
    float2 translate;
    uint texture;
};
[[vk::binding(0, 2)]] Texture2D views[];
[[vk::binding(0, 3)]] SamplerState samplers[];

struct Vertex {
    float2 pos : POSITION;
    float2 uv : TEXCOORD0;
    float4 color : COLOR0;
};

struct Pixel {
    float4 pos : SV_Position;
    float4 color : COLOR0;
    float2 uv : TEXCOORD0;
};

Pixel vs(Vertex v) {
    Pixel p;
    p.pos = float4(v.pos * scale + translate, 0, 1);
    p.color = v.color;
    p.uv = v.uv;
    return p;
}

float4 ps(Pixel p) : SV_Target0 {
    return p.color * views[texture].Sample(samplers[0], p.uv);
}
