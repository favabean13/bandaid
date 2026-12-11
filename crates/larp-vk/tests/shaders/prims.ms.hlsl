// Two triangles over the target, each with a per-primitive color: the layout the translator
// gives a mesh program's per-primitive outputs (Location 16 + row, PerPrimitiveEXT).
struct Vertex {
    float4 position : SV_Position;
    [[vk::location(0)]] float4 shade : TEXCOORD0;
};

struct Primitive {
    [[vk::location(16)]] float4 color : COLOR0;
};

[numthreads(1, 1, 1)]
[outputtopology("triangle")]
void main(out vertices Vertex verts[4], out indices uint3 triangles[2],
          out primitives Primitive prims[2]) {
    SetMeshOutputCounts(4, 2);
    const float2 corners[4] = { float2(-1, 1), float2(1, 1), float2(-1, -1), float2(1, -1) };
    for (uint i = 0; i < 4; ++i) {
        verts[i].position = float4(corners[i], 0.5, 1);
        verts[i].shade = float4(1, 1, 1, 1);
    }
    // Top-left half, then bottom-right half (clockwise on the screen: front faces).
    triangles[0] = uint3(0, 1, 2);
    triangles[1] = uint3(1, 3, 2);
    prims[0].color = float4(1, 0, 0, 1);
    prims[1].color = float4(0, 1, 0, 1);
}
