// A pixel program as the translator writes one: its inputs at its own signature's rows, with
// nothing saying which a mesh program writes per primitive (the pipeline links them).
float4 main(float4 position : SV_Position, float4 shade : TEXCOORD0,
            nointerpolation float4 color : COLOR0) : SV_Target0 {
    return color * shade;
}
