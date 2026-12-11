#include "user.hlsli"

struct Vertex {
    float4 position : SV_Position;
};

// The triangle of triangle.vs.hlsl, from a mesh program.
[numthreads(1, 1, 1)]
[outputtopology("triangle")]
void main(out vertices Vertex verts[3], out indices uint3 triangles[1]) {
    SetMeshOutputCounts(3, 1);
    verts[0].position = float4(-1, 1, depth, 1);
    verts[1].position = float4(1, 1, depth, 1);
    verts[2].position = float4(-1, -1, depth, 1);
    triangles[0] = uint3(0, 1, 2);
}
