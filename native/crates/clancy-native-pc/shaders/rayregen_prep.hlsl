// What AMD's Ray Regeneration takes of traced reflections, made of the engine's own textures (src/render/rayregen.rs): from Clancy.
//
//   dxc -T cs_6_0 -E main -Fo rayregen_prep.dxil rayregen_prep.hlsl
cbuffer Constants : register(b0) {
    uint2 size;
    // From the engine's vectors to parts of the picture.
    float2 to_uv;
    // Half the picture's width and height at a distance of one, and how depth becomes a distance: -scale / (depth + bias).
    float2 reach;
    float depth_scale;
    float depth_bias;
    // By how many pixels the picture is moved, and the one before it was.
    float2 jitter;
    float2 jitter_before;
    // How far away the camera before would have seen a point: dot(its place for this camera, xyz) + w.
    float4 before;
    // 1: there is a picture before. 2: the rays are one for each pixel, not one for four. 4: the engine's vectors have the jitter in them.
    uint flags;
    // What the engine multiplies its samples by, if no memory of the card's has it.
    uint scale_known;
    float scale_const;
    uint unused;
};
Texture2D<float> depth_in : register(t0);
Texture2D<float2> vectors_in : register(t1);
// The stencil: what a surface takes of traced light, in green.
Texture2D<uint2> takes_in : register(t2);
// The way surfaces face and how rough they are; what they mirror of each colour (`guides.hlsl`).
Texture2D<float4> normals_in : register(t3);
Texture2D<float4> specular_in : register(t4);
// The engine's samples, how far their rays went, whose they are, and what its own filters made of them.
Texture2D<float4> samples : register(t5);
Texture2D<float2> far_in : register(t6);
Texture2D<uint> whose : register(t7);
Texture2D<uint> filtered : register(t8);
Texture2D<float> depth_before : register(t9);
ByteAddressBuffer scales : register(t0, space1);
RWTexture2D<float> depth_out : register(u0);
RWTexture2D<float4> motion_out : register(u1);
RWTexture2D<float4> normals_out : register(u2);
RWTexture2D<float4> specular_out : register(u3);
RWTexture2D<float4> light_out : register(u4);

static const float MOST = 65504.0;
static const float FAR = 1.0e30;

// Where the camera looks it is less than nought.
float distance_of(float depth) {
    float z = -depth_scale / (depth + depth_bias);
    return isfinite(z) ? clamp(z, -FAR, 0.0) : -FAR;
}

float2 octahedron(float3 n) {
    n.xy /= max(abs(n.x) + abs(n.y) + abs(n.z), 1e-6);
    float2 k = float2(n.x >= 0.0 ? 1.0 : -1.0, n.y >= 0.0 ? 1.0 : -1.0);
    if (n.z < 0.0) {
        n.xy = (1.0 - abs(n.yx)) * k;
    }
    return saturate(n.xy * 0.5 + 0.5);
}

// R9G9B9E5.
float3 unpacked(uint w) {
    return float3(w & 511u, (w >> 9) & 511u, (w >> 18) & 511u) * exp2(float(w >> 27) - 24.0);
}

// Whether a ray of this picture is behind it: there is one, and it is not one the engine left out for its budget.
bool sent(uint word) {
    return word != 0xffffffffu && ((flags & 2u) != 0u ? (word & 0xa0000000u) != 0xa0000000u : (word & 0x20000000u) == 0u);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) {
        return;
    }
    int2 at = int2(id.xy);
    float z = distance_of(depth_in[at]);
    depth_out[at] = z;

    // Where it was, without the jitter of either picture.
    float2 uv = vectors_in[at] * to_uv;
    if ((flags & 4u) != 0u) {
        uv -= (jitter_before - jitter) / float2(size);
    }
    uv = all(isfinite(uv)) ? uv : 0.0;
    // How much farther it was. The picture before says so only where it shows the same surface: where that was hidden it has another's depth, and
    // the library would take another's light for its past. There it gets what a thing that stands still would have.
    float moved = 0.0;
    if ((flags & 1u) != 0u) {
        float2 ndc = (float2(at) + 0.5 - jitter) / float2(size) * float2(2.0, -2.0) + float2(-1.0, 1.0);
        float was = dot(float3(ndc * reach * -z, z), before.xyz) + before.w;
        float2 there = float2(at) + 0.5 + uv * float2(size) + jitter_before - jitter;
        if (all(there >= 0.0) && all(there < float2(size))) {
            float seen = depth_before[int2(there)];
            float near = 0.03 * abs(z);
            if (abs(seen - was) < near || abs(seen - z) < near) {
                was = seen;
            }
        }
        moved = isfinite(was) ? clamp(was - z, -MOST, MOST) : 0.0;
    }
    motion_out[at] = float4(uv, moved, 0.0);

    float4 n = normals_in[at];
    float3 facing = dot(n.xyz, n.xyz) > 1e-8 ? normalize(n.xyz) : float3(0.0, 0.0, 1.0);
    normals_out[at] = float4(octahedron(facing), saturate(n.w), 0.0);
    specular_out[at] = float4(max(saturate(specular_in[at].rgb), 1e-3), 1.0);

    uint takes = takes_in[at].g;
    if (takes == 0u || (takes & 4u) != 0u) {
        light_out[at] = float4(0.0, 0.0, 0.0, MOST);
        return;
    }
    // Its own ray, or the nearest of the same depth: one ray of four pixels says which of them it is from.
    int2 from = at;
    bool found = false;
    if ((flags & 2u) != 0u) {
        found = sent(whose[at]);
    } else {
        int2 grid = int2((size + 1u) / 2u);
        int2 around = int2((at.x & 1) != 0 ? 1 : -1, (at.y & 1) != 0 ? 1 : -1);
        float best = 1e9;
        [unroll]
        for (uint i = 0u; i < 4u; ++i) {
            int2 cell = at / 2 + int2(i & 1u, i >> 1) * around;
            if (any(cell < 0) || any(cell >= grid)) {
                continue;
            }
            uint word = whose[cell];
            int2 owner = cell * 2 + int2((word >> 24) & 1u, (word >> 25) & 1u);
            if (!sent(word) || any(owner >= int2(size))) {
                continue;
            }
            float2 way = float2(owner - at);
            float beside = dot(way, way);
            if (beside < best && abs(distance_of(depth_in[owner]) - z) <= 0.05 * abs(z)) {
                best = beside;
                from = cell;
                found = true;
            }
        }
    }
    float3 light;
    float far = MOST;
    if (found) {
        light = samples[from].rgb;
        light = select(isfinite(light), clamp(light, 0.0, MOST), select(light > 0.0, MOST.xxx, 0.0));
        // (Less than nought: it left the scene.)
        float went = far_in[from].x;
        far = isfinite(went) && went >= 0.0 ? min(went, MOST) : MOST;
    } else {
        // No ray went from here: what the engine made of those around it and before it is nearer than black.
        float scale = scale_known != 0u ? scale_const : asfloat(scales.Load(0u)) * asfloat(scales.Load(4u));
        light = unpacked(filtered[at]) / (isfinite(scale) && scale > 0.0 ? scale : 1.0);
        light = min(light, MOST);
    }
    light_out[at] = float4(light, far);
}
