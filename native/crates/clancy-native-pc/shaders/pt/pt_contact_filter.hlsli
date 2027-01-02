// The noisy estimate is shared within 2x2 pixels, the stock picture never. All lanes come together before the reads, those beside the picture and of
// the sky as well. xyz: the way the surface faces, w: how far it is, nought for a lane without one.
float ContactWeight(float4 a, float4 b) {
    float normal = saturate((dot(a.xyz, b.xyz) - 0.9) * 10.0);
    float depth = saturate(1.0 - abs(a.w - b.w) / max(0.01, 0.02 * min(a.w, b.w)));
    return normal * depth;
}

// rgb: the light that came by one bounce, w: what the pixel's own stock light is multiplied by.
float4 FilterContact(float4 surface, float4 estimate) {
    float x = 0.5 * ContactWeight(surface, QuadReadAcrossX(surface));
    float y = 0.5 * ContactWeight(surface, QuadReadAcrossY(surface));
    float d = 0.25 * ContactWeight(surface, QuadReadAcrossDiagonal(surface));
    return (estimate + x * QuadReadAcrossX(estimate) + y * QuadReadAcrossY(estimate)
            + d * QuadReadAcrossDiagonal(estimate)) / (1.0 + x + y + d);
}
