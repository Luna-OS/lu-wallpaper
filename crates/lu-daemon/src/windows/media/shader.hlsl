// One triangle that covers the viewport, with colour adjustment.
cbuffer Constants : register(b0) {
    float4 row0, row1, row2;
    float4 area;   // left, top, right, bottom of the visible source part
    float4 params; // x = 1 / gamma
};
Texture2D image : register(t0);
SamplerState samp : register(s0);

struct Vertex {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

Vertex vs(uint id : SV_VertexID) {
    float2 corner = float2((id << 1) & 2, id & 2);
    Vertex v;
    v.position = float4(corner * float2(2, -2) + float2(-1, 1), 0, 1);
    v.uv = lerp(area.xy, area.zw, corner);
    return v;
}

float4 ps(Vertex v) : SV_Target {
    float4 c = image.Sample(samp, v.uv);
    // Transparent parts of pictures are shown on black.
    float4 rgb = float4(c.rgb * c.a, 1);
    float3 o = saturate(float3(dot(row0, rgb), dot(row1, rgb), dot(row2, rgb)));
    return float4(pow(o, params.x), 1);
}
