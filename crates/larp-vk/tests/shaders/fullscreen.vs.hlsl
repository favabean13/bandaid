// One triangle over the whole target.
float4 main(uint id : SV_VertexID) : SV_Position {
    const float2 corners[3] = { float2(-1, 1), float2(3, 1), float2(-1, -3) };
    return float4(corners[id], 0.5, 1);
}
