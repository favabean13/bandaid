struct Out {
    float4 position : SV_Position;
    [[vk::location(0)]] float4 color : COLOR;
};

// Vertex positions (slot 0), and per instance a color and a shift (slot 1).
Out main([[vk::location(0)]] float2 position : POSITION,
         [[vk::location(1)]] float4 color : COLOR,
         [[vk::location(2)]] float2 shift : SHIFT) {
    Out o;
    o.position = float4(position + shift, 0.5, 1);
    o.color = color;
    return o;
}
