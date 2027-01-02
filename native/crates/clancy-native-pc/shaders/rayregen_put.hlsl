// Puts the reflections AMD's Ray Regeneration made where the engine's own filters left theirs (src/render/rayregen.rs): from Clancy.
//
//   dxc -T cs_6_0 -E main -Fo rayregen_put.dxil rayregen_put.hlsl
cbuffer Constants : register(b0) {
    uint2 size;
    // What the engine multiplies its samples by, if no memory of the card's has it.
    uint scale_known;
    float scale_const;
};
Texture2D<float4> light : register(t0);
Texture2D<uint2> takes_in : register(t1);
ByteAddressBuffer scales : register(t0, space1);
RWTexture2D<uint> lit : register(u0);

// R9G9B9E5.
uint packed(float3 colour) {
    colour = clamp(colour, 0.0, 65408.0);
    float top = max(colour.r, max(colour.g, colour.b));
    int exponent = max(-16, int(floor(log2(max(top, 1e-30))))) + 16;
    float unit = exp2(float(exponent) - 24.0);
    if (floor(top / unit + 0.5) >= 512.0) {
        exponent += 1;
        unit *= 2.0;
    }
    uint3 mantissa = uint3(floor(colour / unit + 0.5));
    return mantissa.r | (mantissa.g << 9) | (mantissa.b << 18) | (uint(exponent) << 27);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) {
        return;
    }
    uint takes = takes_in[id.xy].g;
    float3 colour = light[id.xy].rgb;
    // (Surfaces that take none, and what is no number, stay the engine's.)
    if (takes == 0u || (takes & 4u) != 0u || !all(isfinite(colour))) {
        return;
    }
    float scale = scale_known != 0u ? scale_const : asfloat(scales.Load(0u)) * asfloat(scales.Load(4u));
    lit[id.xy] = packed(colour * (isfinite(scale) && scale > 0.0 ? scale : 1.0));
}
