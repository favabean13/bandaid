#include "user.hlsli"

// The top-left half of the target, in D3D12's clip space (y up), clockwise on the screen.
float4 main(uint id : SV_VertexID) : SV_Position {
    const float2 corners[3] = { float2(-1, 1), float2(1, 1), float2(-1, -1) };
    return float4(corners[id], depth, 1);
}
