// Samples view heap slot 0 with sampler heap slot 1 over u in 0..2 (the right half of the
// target past the texture's edge) and v at the middle row.
[[vk::binding(0, 2)]] Texture2D views[];
[[vk::binding(0, 3)]] SamplerState samplers[];

float4 main(float4 pos : SV_Position) : SV_Target0 {
    float2 uv = float2(pos.x / 4.0, 0.5);
    return views[0].SampleLevel(samplers[1], uv, 0);
}
