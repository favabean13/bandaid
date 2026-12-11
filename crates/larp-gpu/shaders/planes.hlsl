
Texture2D<float4> plane : register(t0);
Texture2D<float4> interface_plane : register(t1);
SamplerState stretch : register(s0);
cbuffer Params : register(b0) {
    float exposure_mul;
    float paper_white_nits;
    uint flags;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float3 pq_to_linear(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / 78.84375);
    float3 num = max(p - 0.8359375, 0.0);
    float3 den = max(18.8515625 - 18.6875 * p, 1e-6);
    return pow(num / den, 1.0 / 0.1593017578125) * 10000.0;
}
float3 linear_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
float4 adjust_plane(float4 col, float exposure, uint mode) {
    // mode & 2: SDR UI plane over HDR10 PQ back buffer (un-premultiply before sRGB->PQ, then re-premultiply)
    if ((mode & 2u) != 0u) {
        float alpha = saturate(col.a);
        float3 straight = col.rgb / max(alpha, 1e-4);
        float3 lin709 = pow(saturate(straight), 2.2);
        float3 lin2020 = float3(
            0.6274039 * lin709.r + 0.3292830 * lin709.g + 0.0433131 * lin709.b,
            0.0690973 * lin709.r + 0.9195404 * lin709.g + 0.0113623 * lin709.b,
            0.0163914 * lin709.r + 0.0880133 * lin709.g + 0.8955953 * lin709.b
        );
        col.rgb = linear_to_pq(lin2020 * paper_white_nits) * alpha;
        col.a = alpha;
        return col;
    }
    if (exposure != 1.0) {
        if ((mode & 1u) != 0u) {
            col.rgb = linear_to_pq(pq_to_linear(col.rgb) * exposure);
        } else {
            float3 lin = pow(max(col.rgb, 0.0), 2.2) * exposure;
            col.rgb = pow(saturate(lin), 1.0 / 2.2);
        }
    }
    return col;
}
float4 texel(Corner c) : SV_Target {
    return adjust_plane(plane.Sample(stretch, c.uv), exposure_mul, flags);
}
// LARP_PLANE_COMPOSITE=1: the scene plane and the interface plane over it in one draw. The scene is
// rounded to the back buffer's levels first (flags & 4: 10 bits), as the two draws round it when the
// first writes the target, and the interface is blended as the second draw's blend state blends it.
float4 composite(Corner c) : SV_Target {
    float4 video = adjust_plane(plane.Sample(stretch, c.uv), exposure_mul, flags & 1u);
    float4 ui = adjust_plane(interface_plane.Sample(stretch, c.uv), 1.0, (flags & 1u) << 1);
    float4 levels = (flags & 4u) != 0u ? float4(1023.0, 1023.0, 1023.0, 3.0) : float4(255.0, 255.0, 255.0, 255.0);
    video = round(saturate(video) * levels) / levels;
    return ui + video * (1.0 - saturate(ui.a));
}
