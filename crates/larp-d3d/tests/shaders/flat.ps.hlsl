// The color the root constants give (the pixel stage's user data).
[[vk::binding(1, 0)]] cbuffer User : register(b0) {
    float4 color;
};

float4 main() : SV_Target {
    return color;
}
