// The title's indirect light with contact shadows and the light of one bounce (src/render/pt): two rays a pixel, and where they strike, the light of the
// title's cache.
//
//   dxc -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect -Qstrip_debug -WX -Fo pt_bounce.dxil pt_bounce.hlsl

#include "pt_common.hlsli"
#include "pt_contact_filter.hlsli"
#include "pt_irradiance_cache.hlsli"

Texture2D<float4>   in_stock : register(t2);
RWTexture2D<float4> gi_out   : register(u0);

#define STRIKE_RAY (RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES | RAY_FLAG_CULL_NON_OPAQUE)
static const uint DIFFUSE_MASK = 0x58u;
static const uint STOCK_FROM_SHADED = 4u;
static const uint SHADED_FROM_CACHE = 8u;

static const float NEAREST_STRIKE = 0.05;
static const float CONTACT_SHARE = 0.45;
static const float CONTACT_FLOOR = 0.68;
static const float BOUNCE_FIREFLY = 5.0;
static const float BOUNCE_LEAST_LIMIT = 1.0 / 32.0;
bool IsNumber(float v) { return (asuint(v) & 0x7F800000u) != 0x7F800000u; }
bool AreNumbers(float3 v) { return all((asuint(v) & 0x7F800000u) != 0x7F800000u); }

// Each of the two has to be a number by itself: two wrong signs would cancel in the product.
float Exposure(uint at) {
    float v = asfloat(in_exposure.Load(exposure_shift + at));
    return IsNumber(v) && v > 0.0 && v < 65504.0 ? v : 0.0;
}

float Max3(float3 v) { return max(v.x, max(v.y, v.z)); }

float Luma(float3 light) { return dot(light, float3(0.2126, 0.7152, 0.0722)); }

bool NearestOpaque(RaytracingAccelerationStructure scene, RayDesc ray, out Struck struck) {
    RayQuery<STRIKE_RAY> query;
    query.TraceRayInline(scene, RAY_FLAG_NONE, DIFFUSE_MASK, ray);
    query.Proceed(); // Nothing it could stop at: only opaque triangles are left.
    struck = (Struck)0;
    if (query.CommittedStatus() != COMMITTED_TRIANGLE_HIT) return false;
    struck.t = query.CommittedRayT();
    struck.instance = query.CommittedInstanceIndex();
    struck.geometry = query.CommittedGeometryIndex();
    struck.primitive = query.CommittedPrimitiveIndex();
    struck.to_object = query.CommittedWorldToObject3x4();
    return true;
}

bool Strikes(float3 origin, float3 dir, float reach, out Struck struck) {
    bool hit = NearestOpaque(near_scene, MakeRay(origin, dir, RAY_START, reach), struck);
    float leave = SphereExit(origin, dir);
    if (!hit && Has(FAR_BOUND) && leave < reach) {
        hit = NearestOpaque(far_scene, MakeRay(origin, dir, leave, reach), struck);
        struck.far = true;
    }
    return hit;
}

bool Bounced(float3 origin, float3 dir, Struck struck, out float3 light) {
    light = 0.0;
    float3 at = origin + dir * struck.t;
    float3 normal = -dir;
    if (struck.far) {
        if (Has(FAR_POSITIONS)) HitNormal(rt_far, struck, dir, normal);
    } else {
        if (Has(NEAR_POSITIONS)) HitNormal(rt_near, struck, dir, normal);
    }
    float3 irradiance;
    float3 lookup = at + normal * max(0.05, 0.0018 * length(at));
    if (IcSample(lookup, normal, irradiance) != IC_LIT) return false;
    light = Exposure(STOCK_FROM_SHADED) * Exposure(SHADED_FROM_CACHE) * irradiance * bounce_albedo * (2.0 / TWO_PI);
    return AreNumbers(light);
}

float3 ClampFirefly(float3 light, float limit) {
    float most = Max3(light);
    if (!(most > limit)) return light;
    return light * (limit / most);
}

float3 KeepsLuma(float3 light, float3 stock) {
    float3 safe_stock = max(stock, 0.0);
    float3 safe_light = max(light, 0.0);
    float stock_luma = Luma(safe_stock);
    float missing = CONTACT_FLOOR * stock_luma - Luma(safe_light);
    return missing > 0.0 && stock_luma > 1e-6 ? safe_light + safe_stock * (missing / stock_luma) : safe_light;
}

float4 ContactBounce(uint2 px, float depth, float3 stock, out float4 surface, out float reference) {
    surface = 0.0;
    reference = 0.0;
    const float4 unchanged = float4(0.0, 0.0, 0.0, 1.0);
    if (IsSky(depth)) return unchanged;
    float z = LinearZ(depth);
    float3 P = Position(px, z);
    float weight = NearWeight(P);
    float strength = gi_strength * weight * CONTACT_SHARE;
    float scale = Has(IC_BOUND) ? Exposure(SHADED_FROM_CACHE) * Exposure(STOCK_FROM_SHADED) : 0.0;
    float bounce = scale > 0.0 && scale < 65504.0 ? bounce_strength * weight : 0.0;
    if (!(strength > 0.0 || bounce > 0.0)) return unchanged;

    float3 Ns = DecodeTitleNormal(in_normal.Load(int3(px, 0)).yzw);
    surface = float4(Ns, z);
    float3 Ng = GeometricNormal(px, z, P, Ns);
    float3 origin = BiasedOrigin(P, Ng, z);
    float3 t, bt;
    Basis(Ns, t, bt);
    uint samples = clamp(spp, 1u, 8u);
    BlockSequence sequence = MakeSteadyBlockSequence(px, frame_index, samples, 0x9E3779B9u);
    float reach = bounce > 0.0 ? max(gi_bounce_radius, gi_radius) : gi_radius;
    // (What a ray brings is measured against the pixel's own light, so that a bright lamp does not spill into a dark neighbour.)
    reference = max(Max3(stock), saturate(scale) * BOUNCE_LEAST_LIMIT);
    float limit = BOUNCE_FIREFLY * reference;
    float open = 0.0;
    float replaced = 0.0;
    float3 light = 0.0;
    for (uint i = 0u; i < samples; ++i) {
        float3 dir = CosineHemisphere(Ns, t, bt, BlockSample(sequence, i));
        Struck struck;
        if (!(dot(dir, Ng) > 0.0) || !Strikes(origin, dir, reach, struck)) {
            open += 1.0;
            continue;
        }
        open += smoothstep(NEAREST_STRIKE, gi_radius, struck.t);
        float share = saturate(bounce * (1.0 - smoothstep(NEAREST_STRIKE, gi_bounce_radius, struck.t)));
        float3 bounced;
        if (!(share > 0.0) || !Bounced(origin, dir, struck, bounced)) continue;
        replaced += share;
        light += share * ClampFirefly(bounced, limit);
    }
    float per_sample = 1.0 / float(samples);
    float contact = max(lerp(1.0, MultiBounce(open * per_sample, bounce_albedo), strength), CONTACT_FLOOR);
    return float4(light * (per_sample / max(reference, 1e-8)), contact * (1.0 - replaced * per_sample));
}

[RootSignature(PT_ROOT IC_ROOT)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint2 px = id.xy;
    float4 surface = 0.0;
    float reference = 0.0;
    float4 estimate = 0.0;
    if (all(px < size)) {
        estimate = ContactBounce(px, DepthAt(px), in_stock.Load(int3(px, 0)).rgb, surface, reference);
    }
    estimate = FilterContact(surface, estimate);
    if (any(px >= size)) return;
    // Read again, so that the rays need not keep it.
    float4 stock = in_stock.Load(int3(px, 0));
    float3 lit = stock.rgb * estimate.w + estimate.rgb * reference;
    if (surface.w > 0.0) lit = min(KeepsLuma(lit, stock.rgb), 65504.0);
    gi_out[px] = float4(lit, stock.a);
}
