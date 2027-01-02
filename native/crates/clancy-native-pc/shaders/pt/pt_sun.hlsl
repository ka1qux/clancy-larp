// The sun's shadow (src/render/pt): two rays a pixel, spread over the sun's disc, through what is near the eye and then through what is far. Leaves,
// fences and decals are cut out of their triangles by their pictures. The mask is the square root of the light that arrives, as the title's is.
//
//   dxc -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect -Qstrip_debug -WX -Fo pt_sun.dxil pt_sun.hlsl

#include "pt_common.hlsli"
#include "pt_hits.hlsli"

Texture2D<float>          in_stock : register(t2);
RWTexture2D<unorm float>  mask_out : register(u0);
#define SUN_ROOT PT_BINDLESS_ROOT \
    ", SRV(t2, space=1, flags=DATA_VOLATILE), SRV(t3, space=1, flags=DATA_VOLATILE)" \
    ", SRV(t4, space=2, flags=DATA_VOLATILE), SRV(t5, space=2, flags=DATA_VOLATILE)" \
    ", SRV(t6, space=2, flags=DATA_VOLATILE), SRV(t7, space=2, flags=DATA_VOLATILE)" \
    ", SRV(t8, space=2, flags=DATA_VOLATILE), SRV(t9, space=2, flags=DATA_VOLATILE)" \
    ", StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP, maxLOD=12.0)" \
    ", StaticSampler(s1, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_WRAP, addressV=TEXTURE_ADDRESS_WRAP, addressW=TEXTURE_ADDRESS_WRAP)"

ByteAddressBuffer sun_constants : register(t4, space2);
ByteAddressBuffer sun_material : register(t5, space2);
ByteAddressBuffer sun_instances : register(t6, space2);
ByteAddressBuffer sun_projections : register(t7, space2);
ByteAddressBuffer sun_cloud_buf : register(t8, space2);
ByteAddressBuffer sun_cloud_proj : register(t9, space2);

static const float FAR_RAY = 4096.0;
static const uint NEAR_MASK = 0xE5u;
static const uint FAR_MASK = 0xA0u;
static const uint FAR_FACES = RAY_FLAG_CULL_FRONT_FACING_TRIANGLES;
static const float CUTOUT_FOOTPRINT = 0.00925;
static const uint SURFACE_MASKED = 3u;
static const uint SURFACE_TWO_SIDED = 0x100u;
static const uint SURFACE_NO_SHADOW = 0x200u;
static const uint SURFACE_LAYERED = 0x3C000u;

// What of the title's was found (`sun_bias_bound`; 1 and 2: how far rays keep from a surface, and what makes its height).
static const uint CLOUDS_THERE = 8u;
static const uint CLOUDS_WANTED = 16u;
static const uint MAX_CANDIDATES = 64u;
static const uint HIT_CLEAR = 0u;
static const uint HIT_BLOCKED = 1u;
static const uint HIT_UNKNOWN = 2u;

float CutoutMip(Texture2D<float4> image, float t) {
    uint width, height;
    image.GetDimensions(width, height);
    float coarsest = max(log2(float(min(width, height))) - 6.0, 0.0);
    return min(max(log2(t * CUTOUT_FOOTPRINT) + 7.0, 0.0), coarsest);
}

// Whether a triangle that lets light through somewhere stops the ray where it meets it. The record first, then the places, then the corners: each round
// reads all it can at once.
uint SunCandidate(HitKey key, float3 hit_pos, float2 bary, float t, bool front_face) {
    uint index = (key.contribution & PT_HIT_CONTRIBUTION_MASK) + (key.geometry & 0x00FFFFFFu);
    if (((key.contribution | key.geometry) >> 24u) != 0u || index >= sun_hit_record_count) return PT_STATUS_UNKNOWN;
    uint at = PT_HIT_RECORD_BYTES * index;
    uint4 r0 = pt_hit_records.Load4(at);       // dw0..dw3
    uint3 r1 = pt_hit_records.Load3(at + 16u); // dw4..dw6
    uint image_slot = pt_hit_records.Load(at + 52u) & PT_HIT_SLOT_MASK;
    float4 placement = asfloat(pt_hit_records.Load4(at + 68u));
    float threshold = asfloat(pt_hit_records.Load(at + 84u));

    if ((r0.y & 32u) != 0u) {
        uint instance = (key.instanceID >> 10u) & 8191u;
        if (sun_projection_bytes < 32u || instance >= sun_instance_bytes / 68u) return PT_STATUS_UNKNOWN;
        uint4 words = sun_instances.Load4(instance * 68u + 48u);
        uint slot = words.x & PT_HIT_SLOT_MASK;
        uint projection = (words.w >> 16u) + (key.instanceID & 1023u);
        if (projection >= sun_projection_bytes / 32u || slot == 0u || slot >= sun_slot_count) return PT_STATUS_UNKNOWN;
        uint head = pt_slots.Load(12u * slot);
        float4 row0 = asfloat(sun_projections.Load4(projection * 32u));
        float4 row1 = asfloat(sun_projections.Load4(projection * 32u + 16u));
        float4 position = float4(hit_pos, 1.0);
        float2 uv = float2(dot(row0, position), dot(row1, position));
        if ((head >> 24u) != PT_SLOT_TEXTURE || (head & PT_SLOT_THERE) == 0u
            || !all(isfinite(uv)) || !isfinite(threshold)) return PT_STATUS_UNKNOWN;
        Texture2D<float4> image = ResourceDescriptorHeap[NonUniformResourceIndex(slot)];
        float coverage = image.SampleLevel(pt_linear_clamp, uv, 0.0).g;
        return f16tof32(f32tof16(coverage)) >= threshold ? PT_STATUS_HIT : PT_STATUS_MISS;
    }

    uint surface = r0.x;
    bool masked = (surface & 7u) == SURFACE_MASKED;
    if ((surface & SURFACE_LAYERED) != 0u || !(threshold > 0.0)) return masked ? PT_STATUS_HIT : PT_STATUS_MISS;
    bool culled = (surface & SURFACE_NO_SHADOW) != 0u || (!front_face && (surface & SURFACE_TWO_SIDED) == 0u);
    if (!masked && culled) return PT_STATUS_MISS;

    float2 uv0, uv1, uv2;
    if (!PtReadCornersUV0(r1.x & PT_HIT_SLOT_MASK, r0.w & PT_HIT_SLOT_MASK, image_slot, r0.y, r1.z, key.primitive,
                          uv0, uv1, uv2)) return PT_STATUS_UNKNOWN;
    float2 uv = (uv0 * (1.0 - bary.x - bary.y) + uv1 * bary.x + uv2 * bary.y) * placement.xy + placement.zw;
    if (!all(isfinite(uv))) return PT_STATUS_UNKNOWN;
    Texture2D<float4> image = ResourceDescriptorHeap[NonUniformResourceIndex(image_slot)];
    float coverage = image.SampleLevel(pt_linear_wrap, frac(uv), CutoutMip(image, t)).a;
    return coverage >= threshold ? PT_STATUS_HIT : PT_STATUS_MISS;
}

float CutoutHits(inout RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query, RayDesc ray, inout bool unknown) {
    float last_commit = -1.0;
    for (uint candidate = 0u; candidate < MAX_CANDIDATES; ++candidate) {
        if (!query.Proceed()) return last_commit;
        HitKey key;
        key.instanceID = query.CandidateInstanceID();
        key.contribution = query.CandidateInstanceContributionToHitGroupIndex();
        key.geometry = query.CandidateGeometryIndex();
        key.primitive = query.CandidatePrimitiveIndex();
        float t = query.CandidateTriangleRayT();
        uint result = SunCandidate(key, ray.Origin + ray.Direction * t, query.CandidateTriangleBarycentrics(), t,
                                   query.CandidateTriangleFrontFace());
        if (result == PT_STATUS_HIT) {
            query.CommitNonOpaqueTriangleHit();
            last_commit = query.CommittedRayT();
        } else if (result != PT_STATUS_MISS) {
            unknown = true;
        }
    }
    query.Abort();
    unknown = true;
    return last_commit;
}

uint NearBlocker(float3 origin, float3 dir, float least, inout bool unknown) {
    for (uint walk = 0u; walk < 2u; ++walk) {
        RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query;
        RayDesc ray = MakeRay(origin, dir, least, FAR_RAY);
        query.TraceRayInline(near_scene, RAY_FLAG_NONE, NEAR_MASK, ray);
        float cutout = CutoutHits(query, ray, unknown);
        if (query.CommittedStatus() != COMMITTED_TRIANGLE_HIT) return HIT_CLEAR;

        float t = query.CommittedRayT();
        if (t == cutout || query.CommittedTriangleFrontFace() || t >= 0.4) return HIT_BLOCKED;
        uint record = (query.CommittedInstanceContributionToHitGroupIndex() & 0x3FFFu)
                    + query.CommittedGeometryIndex();
        if (record >= sun_hit_record_count) return HIT_UNKNOWN;
        // (A thin sheet seen from behind, right at the surface: once it is passed.)
        if (walk == 1u || (pt_hit_records.Load(PT_HIT_RECORD_BYTES * record) & (1u << 13u)) == 0u) return HIT_BLOCKED;
        least = t + 0.001;
    }
    return HIT_UNKNOWN;
}

bool FarBlocker(RayDesc ray, inout bool unknown) {
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query;
    query.TraceRayInline(far_scene, RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | FAR_FACES, FAR_MASK, ray);
    CutoutHits(query, ray, unknown);
    return query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
}

float3 SampleCone(float2 u, float3 axis, float3 t, float3 bt) {
    float drop = u.x * cone_height;
    float sin_t = sqrt(saturate(drop * (2.0 - drop)));
    float phi = TWO_PI * u.y;
    return normalize(t * (sin_t * cos(phi)) + bt * (sin_t * sin(phi)) + axis * (1.0 - drop));
}

float SampleVisibility(float3 origin, float3 dir, float least, float stock, float cover) {
    bool unknown = false;
    uint near_hit = NearBlocker(origin, dir, least, unknown);
    bool blocked = near_hit == HIT_BLOCKED;
    unknown = unknown || near_hit == HIT_UNKNOWN;
    if (near_hit == HIT_CLEAR && Has(FAR_BOUND)) {
        RayDesc ray = MakeRay(origin, dir, SphereExit(origin, dir), FAR_RAY);
        blocked = FarBlocker(ray, unknown);
    }
    return blocked ? 0.0 : unknown ? stock * stock : cover;
}

float CloudCover(float3 P, out bool live) {
    live = false;
    if ((sun_bias_bound & CLOUDS_THERE) == 0u || sun_cloud_tex_slot == 0u) return 1.0;
    float2 k = asfloat(sun_cloud_buf.Load2(580u));
    float4 c0 = asfloat(sun_cloud_proj.Load4(528u));
    float4 c1 = asfloat(sun_cloud_proj.Load4(544u));
    float4 c2 = asfloat(sun_cloud_proj.Load4(560u));
    if (!all(isfinite(k)) || !all(isfinite(c0)) || !all(isfinite(c1)) || !all(isfinite(c2))) return 1.0;
    float3 c = float3(
        dot(c0.xyz, P) + c0.w,
        dot(c1.xyz, P) + c1.w,
        dot(c2.xyz, P) + c2.w
    );
    float2 s = abs(c.xy * 2.0 - 1.0);
    float3 cloud = 0.0;
    float edge = 1.0;
    [branch] if (s.x <= 1.0 && s.y <= 1.0) {
        Texture2D<float4> cloud_tex = ResourceDescriptorHeap[sun_cloud_tex_slot];
        cloud = cloud_tex.SampleLevel(pt_linear_clamp, c.xy, 1.0).xyz;
        edge = saturate(10.0 * (max(s.x, s.y) - 0.9));
    }
    float o = min(cloud.z, max(0.0, mad(cloud.y, c.z, -cloud.x)));
    float through = saturate(exp2(-1.442695 * o) + k.y);
    float cover = mad(k.x - through, edge, through);
    if (!isfinite(cover)) return 1.0;
    live = true;
    return saturate(cover);
}

float ReceiverParallax(uint2 px, float depth, float3 normal) {
    if ((sun_bias_bound & 2u) == 0u || min(sun_surface_depth_slot, min(sun_height_slot, sun_flags_slot)) == 0u) return 0.0;
    Texture2D<float4> surface_depth = ResourceDescriptorHeap[sun_surface_depth_slot];
    float flat_depth = surface_depth.Load(int3(px, 0)).x;
    if (!(abs(depth - flat_depth) >= 1e-5)) return 0.0;
    Texture2D<uint4> surface_flags = ResourceDescriptorHeap[sun_flags_slot];
    uint flags = surface_flags.Load(int3(px, 0)).y;
    if ((flags & 3u) == 1u || (flags & 7u) == 2u || (flags & 64u) != 0u) return 0.0;
    float height_limit = 0.5 * asfloat(sun_material.Load(308u));
    if (!isfinite(height_limit) || !(height_limit > 0.0)) return 0.0;
    Texture2D<float4> heights = ResourceDescriptorHeap[sun_height_slot];
    float height = heights.Load(int3(px, 0)).x * 2.0 - 1.0;
    float shift = abs(height) * height * 5.759041786 * height_limit;
    float along = -dot(normal, normalize(ViewRay(px)));
    return 0.5 * min(abs(shift), height_limit) + 1.5 * abs(clamp(shift * along, -height_limit, height_limit));
}

[RootSignature(SUN_ROOT)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint2 px = id.xy;
    if (any(px >= size)) return;
    float stock = in_stock.Load(int3(px, 0));
    float depth = DepthAt(px);
    mask_out[px] = stock;
    if (IsSky(depth)) return;
    float z = LinearZ(depth);
    float3 P = Position(px, z);
    float weight = NearWeight(P);
    if (!(weight > 0.0)) return;
    float3 N = DecodeTitleNormal(in_normal.Load(int3(px, 0)).yzw);
    if (!(dot(N, to_sun) > 0.0)) return;

    float live_k = (sun_bias_bound & 1u) != 0u ? asfloat(sun_constants.Load(208u)) : -1.0;
    bool live_bias = isfinite(live_k) && live_k >= 0.0;
    float parallax = ReceiverParallax(px, depth, N);
    bool live_clouds = false;
    float cover = CloudCover(P, live_clouds);
    if ((sun_bias_bound & CLOUDS_WANTED) != 0u && !live_clouds) return;
    float k = live_bias ? live_k : 0.0005;
    float lift = 0.0025 * abs(z);
    float3 origin = live_bias ? P + N * lift : P * 0.9995 + N * max(0.015, lift);
    float least = max(0.001, 2.0 * k * abs(z) + parallax);
    float3 t, bt;
    Basis(to_sun, t, bt);
    uint samples = clamp(spp, 1u, 16u);
    BlockSequence sequence = MakeBlockSequence(px, frame_index, samples, 0u);
    float visible = 0.0;
    for (uint i = 0u; i < samples; ++i) {
        visible += SampleVisibility(origin, SampleCone(BlockSample(sequence, i), to_sun, t, bt), least, stock, cover);
    }
    visible = lerp(stock * stock, visible / float(samples), weight);
    mask_out[px] = sqrt(saturate(visible));
}
