// stabilise.hlsl: the pass `crate::stabilise` records after DLSS super resolution. It takes out the fine
// stipple of the title's half-size ray-traced reflections and shadows that DLSS keeps: a notch of the luma that
// alternates every pixel (only where the render size is the output's), then a temporal blend where a pixel
// flickers. Both work in a tone-mapped YCoCg, so linear HDR and SDR go through the same numbers. The tuning comes
// ahead of this text as defines (`stabilise.rs` `source`): one place for every number.
//
// The motion vectors are the title's, as DLSS takes them: pixels of their grid times the dispatch's scale, from
// this frame to the last. `to_uv` (scale over the grid) takes one to a step in UV towards the last frame.

cbuffer Constants : register(b0)
{
    uint2 size;        // the output, in pixels
    uint2 grid;        // the motion vectors' texture, in pixels
    float2 to_uv;      // a motion vector to a step in UV
    float notch;       // the notch's strength, 0 (none) to 1
    float temporal;    // the temporal blend's strength, 0 (none) to 1
    uint flags;
};

static const uint FOLLOWS = 1; // the history holds the frame before, at this output
static const uint LINEAR = 2;  // linear HDR output: not held to 1
static const uint WIDE = 4;    // the wider thresholds (`Mode::Strong`)

#define SIDE 16                      // a group's tile, in pixels
#define REACH 4                      // the notch's half window (3) and the neighbourhood (1)
#define LOADED (SIDE + 2 * REACH)    // 24: the tile with its border
#define RING (SIDE + 2)              // 18: the tile with the ring of neighbours the blend looks at

Texture2D<float4> picture : register(t0);  // our copy of DLSS's output
Texture2D<float4> earlier : register(t1);  // the history: tone-mapped YCoCg, the flicker in alpha
Texture2D<float4> motion : register(t2);
RWTexture2D<float4> output : register(u0);
RWTexture2D<float4> later : register(u1);  // the history for the next frame
SamplerState clamped : register(s0);

// The 7-tap binomial window (1 6 15 20 15 6 1) / 64.
static const float W[7] = { 0.015625, 0.09375, 0.234375, 0.3125, 0.234375, 0.09375, 0.015625 };

groupshared float s_luma[LOADED * LOADED];
groupshared float s_co[LOADED * LOADED];
groupshared float s_cg[LOADED * LOADED];
// Each loaded row filtered along x at the RING columns: the low-pass, the alternating sum and the low-pass of
// the squares.
groupshared float s_low[LOADED * RING];
groupshared float s_alt[LOADED * RING];
groupshared float s_sq[LOADED * RING];
// The notched luma and how much the notch took, for the tile and its ring.
groupshared float s_notched[RING * RING];
groupshared float s_taken[RING * RING];

float largest(float3 v) { return max(v.x, max(v.y, v.z)); }

// c / (1 + max(c)) and back: invertible, so a pixel the pass leaves alone comes back as it went.
float3 compress(float3 c)
{
    c = clamp(c, 0.0, 65504.0);
    return c / (1.0 + largest(c));
}

float3 expand(float3 t)
{
    t = max(t, 0.0);
    return t / max(1.0 - largest(t), 1.0 / 65504.0);
}

float3 ycocg(float3 c)
{
    return float3(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * (c.r - c.b), 0.5 * c.g - 0.25 * (c.r + c.b));
}

float3 rgb(float3 c)
{
    float base = c.x - c.z;
    return float3(base + c.y, c.x + c.z, base - c.y);
}

// +1 at the window's centre (tap 3) and every other tap, -1 between.
float sign_of(int tap) { return (tap & 1) != 0 ? 1.0 : -1.0; }

// The history at `uv`, by a Catmull-Rom filter taken in five bilinear reads (its four corners left out),
// over the weight those five carry.
float4 history_at(float2 uv)
{
    float2 at = uv * float2(size);
    float2 centre = floor(at - 0.5) + 0.5;
    float2 f = at - centre;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 middle = w1 + w2;
    float2 texel = 1.0 / float2(size);
    float2 before = (centre - 1.0) * texel;
    float2 after = (centre + 2.0) * texel;
    float2 between = (centre + w2 / middle) * texel;
    float4 sum = 0.0;
    float weight = 0.0;
    float4 read;
    read = earlier.SampleLevel(clamped, float2(between.x, before.y), 0);  sum += read * (middle.x * w0.y); weight += middle.x * w0.y;
    read = earlier.SampleLevel(clamped, float2(before.x, between.y), 0);  sum += read * (w0.x * middle.y); weight += w0.x * middle.y;
    read = earlier.SampleLevel(clamped, between, 0);                      sum += read * (middle.x * middle.y); weight += middle.x * middle.y;
    read = earlier.SampleLevel(clamped, float2(after.x, between.y), 0);   sum += read * (w3.x * middle.y); weight += w3.x * middle.y;
    read = earlier.SampleLevel(clamped, float2(between.x, after.y), 0);   sum += read * (middle.x * w3.y); weight += middle.x * w3.y;
    return sum / weight;
}

// `h` pulled toward the box's centre along the line to it until it is inside.
float3 into_box(float3 h, float3 lo, float3 hi)
{
    float3 centre = 0.5 * (lo + hi);
    float3 half_size = 0.5 * (hi - lo) + 1e-6;
    float3 away = h - centre;
    float most = largest(abs(away / half_size));
    return most > 1.0 ? centre + away / most : h;
}

[numthreads(SIDE, SIDE, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    const int2 corner = int2(group.xy * SIDE) - REACH;
    const int2 edge = int2(size) - 1;
    uint i;
    for (i = index; i < LOADED * LOADED; i += SIDE * SIDE)
    {
        int2 q = clamp(corner + int2(i % LOADED, i / LOADED), int2(0, 0), edge);
        float3 c = ycocg(compress(picture.Load(int3(q, 0)).rgb));
        s_luma[i] = c.x;
        s_co[i] = c.y;
        s_cg[i] = c.z;
    }
    GroupMemoryBarrierWithGroupSync();

    const bool wide = (flags & WIDE) != 0;
    const float from = wide ? WIDE_NOTCH_FROM : NOTCH_FROM;
    const float full = wide ? WIDE_NOTCH_FULL : NOTCH_FULL;
    if (notch > 0.0)
    {
        // Along x: loaded columns 3 to 20 are the RING columns 0 to 17.
        for (i = index; i < LOADED * RING; i += SIDE * SIDE)
        {
            uint row = i / RING;
            uint col = i % RING;
            float low = 0.0, alt = 0.0, sq = 0.0;
            [unroll] for (int t = 0; t < 7; t++)
            {
                float y = s_luma[row * LOADED + col + t];
                low += W[t] * y;
                sq += W[t] * y * y;
                alt += sign_of(t) * W[t] * y;
            }
            s_low[i] = low;
            s_alt[i] = alt;
            s_sq[i] = sq;
        }
        GroupMemoryBarrierWithGroupSync();
    }
    for (i = index; i < RING * RING; i += SIDE * SIDE)
    {
        uint row = i / RING;
        uint col = i % RING;
        float y = s_luma[(row + 3) * LOADED + col + 3];
        float taken = 0.0;
        if (notch > 0.0)
        {
            // Along y: the window's mean and mean square, and its period-2 parts along x, along y and diagonal.
            float mean = 0.0, square = 0.0, along_x = 0.0, along_y = 0.0, diagonal = 0.0;
            [unroll] for (int t = 0; t < 7; t++)
            {
                uint at = (row + t) * RING + col;
                float s = sign_of(t) * W[t];
                mean += W[t] * s_low[at];
                square += W[t] * s_sq[at];
                along_x += W[t] * s_alt[at];
                along_y += s * s_low[at];
                diagonal += s * s_alt[at];
            }
            float spread = max(square - mean * mean, 0.0);
            // How much of the window's variance is the period-2 pattern: 1 for a pure checker or stripes.
            float share = (along_x * along_x + along_y * along_y + diagonal * diagonal) / (spread + NOTCH_FLOOR);
            taken = notch * smoothstep(from, full, share);
            y -= taken * (along_x + along_y + diagonal);
        }
        s_notched[i] = y;
        s_taken[i] = taken;
    }
    GroupMemoryBarrierWithGroupSync();

    const uint2 p = group.xy * SIDE + thread.xy;
    if (any(p >= size))
    {
        return;
    }
    const uint here = (thread.y + 1) * RING + thread.x + 1;
    const uint loaded_here = (thread.y + REACH) * LOADED + thread.x + REACH;
    const float3 now = float3(s_notched[here], s_co[loaded_here], s_cg[loaded_here]);
    const float taken = s_taken[here];

    float3 result = now;
    float keep = 1.0;  // the weight of this frame against the history
    float flicker = 0.0;
    if ((flags & FOLLOWS) != 0 && temporal > 0.0)
    {
        // The 3x3 neighbourhood: its mean and deviation, and the box the history is held to.
        float3 sum = 0.0, sum_sq = 0.0, lo = now, hi = now;
        [unroll] for (int dy = -1; dy <= 1; dy++)
        {
            [unroll] for (int dx = -1; dx <= 1; dx++)
            {
                uint n = (thread.y + 1 + dy) * RING + thread.x + 1 + dx;
                uint l = (thread.y + REACH + dy) * LOADED + thread.x + REACH + dx;
                float3 s = float3(s_notched[n], s_co[l], s_cg[l]);
                sum += s;
                sum_sq += s * s;
                lo = min(lo, s);
                hi = max(hi, s);
            }
        }
        const float3 mean = sum / 9.0;
        const float3 deviation = sqrt(max(sum_sq / 9.0 - mean * mean, 0.0));
        const float3 box_lo = max(lo, mean - deviation);
        const float3 box_hi = min(hi, mean + deviation);

        // This pixel's vector, and how far its neighbours' part from it (an edge being uncovered).
        const int2 grid_edge = int2(grid) - 1;
        const int2 g = min(int2((float2(p) + 0.5) * float2(grid) / float2(size)), grid_edge);
        const float2 to_pixels = to_uv * float2(size);
        const float2 v = motion.Load(int3(g, 0)).xy;
        float parting = 0.0;
        [unroll] for (int vy = -1; vy <= 1; vy++)
        {
            [unroll] for (int vx = -1; vx <= 1; vx++)
            {
                int2 q = clamp(g + int2(vx, vy), int2(0, 0), grid_edge);
                parting = max(parting, length((motion.Load(int3(q, 0)).xy - v) * to_pixels));
            }
        }
        const float2 uv = (float2(p) + 0.5) / float2(size);
        const float2 last = uv + v * to_uv;
        // (A vector that is no number fails both tests.)
        if (all(last >= 0.0) && all(last <= 1.0))
        {
            const float4 h = history_at(last);
            // isfinite: Wine's compiler has no isnan.
            if (all(isfinite(h)))
            {
                const float moved = length(v * to_pixels);
                const float change = now.x - h.x;
                const float still = wide ? WIDE_STILL_PIXELS : STILL_PIXELS;
                const float gone = wide ? WIDE_MOVING_PIXELS : MOVING_PIXELS;
                // The flicker follows a still pixel's squared change of luma; on a moving one it fades.
                flicker = moved < still ? lerp(max(h.a, 0.0), change * change, FLICKER_FOLLOW) : max(h.a, 0.0) * FLICKER_KEPT;
                const float over = wide ? WIDE_FLICKER_OVER : FLICKER_OVER;
                const float flickers = saturate(flicker / (deviation.x * deviation.x + FLICKER_FLOOR) - over);
                keep = lerp(1.0, LEAST_KEPT, saturate(max(2.0 * taken, flickers)) * temporal);
                keep = max(keep, saturate(moved / gone));
                keep = max(keep, saturate((parting - PARTING_FROM) / PARTING_RANGE));
                result = lerp(into_box(h.rgb, box_lo, box_hi), now, keep);
            }
        }
    }
    later[p] = float4(result, flicker);
    // A pixel neither part changed keeps DLSS's value, bit for bit: it is not written.
    if (keep < 1.0 || taken > 0.0)
    {
        float3 colour = expand(rgb(result));
        if ((flags & LINEAR) == 0)
        {
            colour = min(colour, 1.0);
        }
        output[p] = float4(colour, picture.Load(int3(p, 0)).a);
    }
}
