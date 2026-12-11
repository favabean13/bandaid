// The user data block, where the translated programs read theirs (set 0, binding 0).
[[vk::binding(0, 0)]] cbuffer User : register(b0) {
    float4 color;
    float depth;
};
