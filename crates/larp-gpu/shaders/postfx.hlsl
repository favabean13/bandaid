
cbuffer Constants : register(b0) {
    float sharp_strength;
    float sharp_clamp;
    float vibrance;
    float pad;
    float3 balance;
    float pad2;
    int2 last;
};
Texture2D<float4> picture : register(t0);

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

void vs(uint id : SV_VertexID, out float4 position : SV_Position) {
    // One triangle over the whole target.
    float2 at = float2((id << 1) & 2, id & 2);
    position = float4(at * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float luma_at(int2 p) {
    return dot(picture.Load(int3(clamp(p, int2(0, 0), last), 0)).rgb, LUMA);
}

float4 ps(float4 position : SV_Position) : SV_Target {
    int2 p = int2(position.xy);
    float4 colour = picture.Load(int3(p, 0));
    float3 rgb = colour.rgb;
    if (sharp_strength > 0.0) {
        float corners = luma_at(p + int2(-1, -1)) + luma_at(p + int2(1, -1)) + luma_at(p + int2(-1, 1)) + luma_at(p + int2(1, 1));
        float edges = luma_at(p + int2(0, -1)) + luma_at(p + int2(-1, 0)) + luma_at(p + int2(1, 0)) + luma_at(p + int2(0, 1));
        float luma = dot(rgb, LUMA);
        float blur = (corners + 2.0 * edges + 4.0 * luma) / 16.0;
        rgb += clamp((luma - blur) * sharp_strength, -sharp_clamp, sharp_clamp);
    }
    if (vibrance != 0.0) {
        float luma = dot(rgb, LUMA);
        float saturation = max(rgb.r, max(rgb.g, rgb.b)) - min(rgb.r, min(rgb.g, rgb.b));
        rgb = luma + (rgb - luma) * (1.0 + vibrance * balance * (1.0 - saturate(saturation)));
    }
    return float4(max(rgb, 0.0), colour.a);
}
