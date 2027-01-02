// What the raw traces of the lamps' shadows (lamp_trace.hlsli) share: which random numbers a ray takes, and the word of a tile of one value.
#ifndef RAW_LAMP_WORDS_HLSLI
#define RAW_LAMP_WORDS_HLSLI

// The index of a pixel's light-sample noise word, in the table the programs read it from (table 0 +1312: 8 slices of
// 128 x 128 words). The programs take a slice for 2, 4 or 8 frames running, and frame 0's slice in a tile that came in
// flagged; that is fine for one traced pixel in a cell whose choice of pixel moves, but a pixel that traces every frame
// would take the same sample frame after frame. Here the slice is the frame's own (frame mod 8), and every 8 frames the
// whole table moves by an odd step on each axis, so a pixel's sample comes back after 8 x 128 = 1024 frames. The light
// moves it by another odd step, so two lights at one pixel take different samples unless their record numbers differ by
// a multiple of 128. Pixels of one cell take their own coordinates, so they never share a word within 128 pixels.
uint lamp_noise_index(uint2 pixel, uint light, uint frame)
{
    uint k = frame >> 3u;
    uint x = (pixel.x + k * 97u + light * 59u) & 127u;
    uint y = (pixel.y + k * 73u + light * 37u) & 127u;
    return ((frame & 7u) << 14u) | (y << 7u) | x;
}

// The word a tile stores when the program makes it constant. The programs make a tile constant when its 64 values are
// equal, or when their spread is below a threshold, or when no page is left; with raw rays the threshold is 0 (the
// callers), so `agree` says the tile's rays this frame all agreed on 0 or 1.
//
// When `agree` is true, return `value` (0u or 255u) directly without encoding a multi-frame counter into vtable_out
// (any non-zero value 1..15 is read by lighting as real shadow visibility, leaking up to 15/255 linear across newly
// shadowed 8x8 tiles during camera motion). Premature false-0 on soft penumbra edges is prevented at the caller by
// running Pass 1 (all 64 rays) whenever the tile was paged last frame.
//
// Where `agree` is false the tile was made constant for want of a page: it stores its mean clamped to 1..254 so
// overflowed mixed tiles stay off constant 0 and 255.
uint lamp_constant(bool agree, uint value, float mean, uint prev, uint rays)
{
    if (!agree)
    {
        return clamp(uint(mad(mean, 255.0f, 0.5f)), 1u, 254u);
    }
    return value;
}

#endif
