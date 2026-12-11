// Typed buffer views from the view heap: slot 0 reads R8G8B8A8_UNORM texels, slot 1 writes
// R32_UINT words: each texel's channels times 255, packed back, plus one.
[[vk::binding(0, 2)]] Buffer<float4> texels[];
[[vk::binding(0, 2)]] RWBuffer<uint> words[];

[numthreads(4, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint4 c = uint4(round(texels[0][id.x] * 255.0));
    words[1][id.x] = (c.r | (c.g << 8) | (c.b << 16) | (c.a << 24)) + 1;
}
