// What the programs of traced light share (src/render/pt): the frame's constants, where a pixel stands, and the directions of its rays.
//
// Everything is counted from the eye, in the title's axes (z up), as its structures for rays are.

cbuffer PtFrame : register(b0, space0) {
    float3 ray_x;       float depth_num;
    float3 ray_y;       float depth_mul;
    float3 ray_z;       float depth_add;
    float2 inv_size;    float2 jitter;
    float3 to_sun;      float cone_height;
    uint2  size;        uint  frame_index;  uint flags;
    uint   spp;         float gi_radius;    float gi_strength;      float bounce_strength;
    float  glossy_roughness; float bounce_albedo; float gi_bounce_radius; uint exposure_shift;
    uint   ic_consts_shift; uint ic_sh_shift; float live_fade_begin; float live_fade_end;
    uint   sun_hit_record_count; uint sun_slot_count; uint sun_bias_bound; uint sun_surface_depth_slot;
    uint   sun_height_slot; uint sun_flags_slot; uint sun_instance_bytes; uint sun_projection_bytes;
    uint   sun_cloud_tex_slot;
};

static const uint DEPTH_INVERTED = 1u;
static const uint FAR_BOUND      = 2u;
static const uint IC_BOUND       = 4u;
static const uint NEAR_POSITIONS = 8u;
static const uint FAR_POSITIONS  = 16u;

static const float SKY_HIT       = 65504.0;
static const float NEAR_RAY      = 10000.0;
static const float RAY_START     = 0.02;
static const float TWO_PI        = 6.28318530718;

#define VIEW_FLAGS "flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE"
#define SCENE_ROOT "CBV(b0), SRV(t0, space=1, flags=DATA_VOLATILE), SRV(t1, space=1, flags=DATA_VOLATILE), "
#define TEXTURE_ROOT "DescriptorTable(SRV(t0, " VIEW_FLAGS ")), DescriptorTable(SRV(t1, " VIEW_FLAGS ")), DescriptorTable(SRV(t2, " VIEW_FLAGS ")), DescriptorTable(UAV(u0, " VIEW_FLAGS "))"
#define PT_ROOT SCENE_ROOT TEXTURE_ROOT
#define PT_BINDLESS_FLAGS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), "
#define PT_BINDLESS_ROOT PT_BINDLESS_FLAGS PT_ROOT

RaytracingAccelerationStructure near_scene : register(t0, space1);
RaytracingAccelerationStructure far_scene  : register(t1, space1);
Texture2D<float>    in_depth : register(t0);
Texture2D<float4>   in_normal : register(t1);

bool  Has(uint flag)     { return (flags & flag) != 0u; }
float DepthAt(int2 px)   { return abs(in_depth.Load(int3(px, 0))); }
float LinearZ(float d)   { return depth_num / (depth_mul * d + depth_add); }
bool  IsSky(float d)     { return Has(DEPTH_INVERTED) ? !(d > 0.0) : !(d < 1.0); }

float3 ViewRay(int2 px) {
    float2 uv = (float2(px) + 0.5 - jitter) * inv_size;
    return ray_x * (2.0 * uv.x - 1.0) + ray_y * (1.0 - 2.0 * uv.y) + ray_z;
}

float3 Position(int2 px, float z) { return ViewRay(px) * z; }

float3 NearestStep(int2 px, int2 axis, float z, float3 P) {
    int2 before = px - axis;
    int2 after = px + axis;
    float z_before = all(before >= 0) ? LinearZ(DepthAt(before)) : 1e30;
    float z_after = all(after < int2(size)) ? LinearZ(DepthAt(after)) : 1e30;
    return abs(z_after - z) < abs(z_before - z) ? Position(after, z_after) - P : P - Position(before, z_before);
}

float3 GeometricNormal(int2 px, float z, float3 P, float3 fallback) {
    float3 dx = NearestStep(px, int2(1, 0), z, P);
    float3 dy = NearestStep(px, int2(0, 1), z, P);
    float3 n = cross(dx / max(length(dx), 1e-12), dy / max(length(dy), 1e-12));
    float len = length(n);
    n = len > 1e-4 ? n / len : fallback;
    return dot(n, P) > 0.0 ? -n : n;
}

float3 DecodeTitleNormal(float3 packed) {
    uint3 bytes = uint3(255.0 * packed + 0.5);
    uint bits = bytes.x | (bytes.y << 8u) | (bytes.z << 16u);
    float2 oct = float2(bits & 0xFFFu, (bits >> 12u) & 0xFFFu) * (2.0 / 4095.0) - 1.0;
    float3 n = float3(oct, 1.0 - abs(oct.x) - abs(oct.y));
    float t = saturate(-n.z);
    n.xy += select(n.xy >= 0.0, -t, t);
    return normalize(n);
}

float3 BiasedOrigin(float3 P, float3 Ng, float z) {
    return P * 0.9995 + Ng * max(0.015, 0.0018 * z);
}

float LiveNearRadius() {
    return isfinite(live_fade_end) && live_fade_end > 0.0 ? live_fade_end : 0.0;
}

float SphereExit(float3 origin, float3 dir) {
    float radius = LiveNearRadius();
    float along = dot(origin, dir);
    float inside = radius * radius - dot(origin, origin);
    return isfinite(inside) && inside > 0.0 ? max(sqrt(along * along + inside) - along, RAY_START) : RAY_START;
}

float NearWeight(float3 P) {
    float radius = LiveNearRadius();
    if (!(isfinite(live_fade_begin) && live_fade_begin >= 0.0 && live_fade_begin < radius)) return 0.0;
    return 1.0 - smoothstep(live_fade_begin, radius, length(P));
}

RayDesc MakeRay(float3 origin, float3 dir, float least, float most) {
    RayDesc ray;
    ray.Origin = origin;
    ray.Direction = dir;
    ray.TMin = least;
    ray.TMax = most;
    return ray;
}

uint XxHash32(uint p) {
    const uint P2 = 2246822519u, P3 = 3266489917u, P4 = 668265263u, P5 = 374761393u;
    uint h = p + P5;
    h = P4 * ((h << 17u) | (h >> 15u));
    h = P2 * (h ^ (h >> 15u));
    h = P3 * (h ^ (h >> 13u));
    return h ^ (h >> 16u);
}

uint SeedPixel(uint2 pixel, uint frame) {
    return XxHash32(pixel.x + XxHash32(pixel.y + XxHash32(frame)));
}

uint NextUint(inout uint state) {
    state = XxHash32(state);
    return state;
}

float ToUnit(uint bits) { return float(bits >> 8u) * (1.0 / 16777216.0); }

uint OwenScramble(uint reversed, uint seed) {
    reversed += seed;
    reversed ^= reversed * 0x6C50B47Cu;
    reversed ^= reversed * 0xB82F1E52u;
    reversed ^= reversed * 0xC7AFE638u;
    reversed ^= reversed * 0x8D22F6E6u;
    return reversebits(reversed);
}

// The second dimension of Sobol's sequence, its bits in reverse: bit k of the index adds the polynomial (x + 1)^k, so all together are the index with
// x + 1 put in for x.
uint SobolSecondReversed(uint index) {
    index ^= index >> 16u;
    index ^= (index >> 8u) & 0x00FF00FFu;
    index ^= (index >> 4u) & 0x0F0F0F0Fu;
    index ^= (index >> 2u) & 0x33333333u;
    return index ^ ((index >> 1u) & 0x55555555u);
}

float2 OwenSobol2(uint index, uint2 seeds) {
    return float2(ToUnit(OwenScramble(index, seeds.x)), ToUnit(OwenScramble(SobolSecondReversed(index), seeds.y)));
}

// One scrambled Sobol sequence for the 8x8 pixels of a block and all its frames. Pixels that draw on their own leave clumps, whose mean wanders from
// frame to frame: a denoiser keeps that as light, and it boils. `place` is in Morton order, so every 2x2, 4x4 and 8x8 of a frame has an even set. The
// xor only shifts the sequence: what a pixel draws from frame to frame is as even, so none keeps an error of its own.
struct BlockSequence {
    uint  first;
    uint2 seeds;
};

BlockSequence MakeBlockSequence(uint2 px, uint frame, uint samples, uint salt) {
    BlockSequence s;
    uint state = SeedPixel(px >> 3u, salt);
    uint seed_x = NextUint(state);
    s.seeds = uint2(seed_x, NextUint(state));
    uint2 at = px & 7u;
    at = (at & 1u) | ((at & 2u) << 1u) | ((at & 4u) << 2u);
    uint place = at.x | (at.y << 1u);
    s.first = (place ^ frame) * samples;
    return s;
}

// The same with the frame's six low bits turned by two, so that each 2x2 of pixels has another part of the sequence in each of 16 frames, and none
// twice within 64.
BlockSequence MakeSteadyBlockSequence(uint2 px, uint frame, uint samples, uint salt) {
    BlockSequence s;
    uint state = SeedPixel(px >> 3u, salt);
    uint seed_x = NextUint(state);
    s.seeds = uint2(seed_x, NextUint(state));
    uint2 at = px & 7u;
    at = (at & 1u) | ((at & 2u) << 1u) | ((at & 4u) << 2u);
    uint place = at.x | (at.y << 1u);
    uint lo = frame & 63u;
    uint shift = ((lo << 2u) | (lo >> 4u)) & 63u;
    s.first = ((place ^ shift) | (frame & ~63u)) * samples;
    return s;
}

float2 BlockSample(BlockSequence s, uint i) { return OwenSobol2(s.first + i, s.seeds); }

void Basis(float3 n, out float3 t, out float3 bt) {
    float s = n.z >= 0.0 ? 1.0 : -1.0;
    float k = -1.0 / (s + n.z);
    float m = n.x * n.y * k;
    t  = float3(1.0 + s * n.x * n.x * k, s * m, -s * n.x);
    bt = float3(m, s + n.y * n.y * k, -n.y);
}

float3 CosineHemisphere(float3 n, float3 t, float3 bt, float2 u) {
    float r = sqrt(u.x);
    float phi = TWO_PI * u.y;
    return normalize(t * (r * cos(phi)) + bt * (r * sin(phi)) + n * sqrt(max(1.0 - u.x, 0.0)));
}

float MultiBounce(float open, float albedo) {
    float a = 2.0404 * albedo - 0.3324;
    float b = -4.7951 * albedo + 0.6417;
    float c = 2.7552 * albedo + 0.6903;
    return max(open, ((open * a + b) * open + c) * open);
}
