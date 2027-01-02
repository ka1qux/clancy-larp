// What the raw forms of the sun's two blurs (sun_blur_raw.hlsli) read: the tables, a pass's constants, and a pixel's normal and depth.
cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint NULL_SLOT = 999999u;
static const uint HEAP_VIEW_SLOT = 606783u;

uint table_entry(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }
uint table_slot(uint table, uint b) { return min(table_entry(table, b), NULL_SLOT); }

// A table's buffer of constants: the slot of its raw view and the byte its constants begin at.
// `structured`: a structured buffer's view, which may begin up to 12 bytes into the raw view (t253).
struct Constants { uint slot; uint first; };
Constants constants_of(uint entry, bool structured)
{
    bool placed = (entry >> 31u) != 0u;
    Constants c;
    c.slot = min(placed ? HEAP_VIEW_SLOT : entry, NULL_SLOT);
    c.first = placed ? (entry << 4u) : 0u;
    if (structured && !placed)
    {
        c.first = view_shifts.Load(min(entry, 2097151u) << 2u);
    }
    return c;
}
float constant(Constants c, uint off)
{
    ByteAddressBuffer b = ResourceDescriptorHeap[c.slot];
    return asfloat(b.Load(c.first + off));
}
float2 constant2(Constants c, uint off)
{
    ByteAddressBuffer b = ResourceDescriptorHeap[c.slot];
    return asfloat(b.Load2(c.first + off));
}
float3 constant3(Constants c, uint off)
{
    ByteAddressBuffer b = ResourceDescriptorHeap[c.slot];
    return asfloat(b.Load3(c.first + off));
}

// A pixel's normal: two 12-bit octahedral coordinates in the last three bytes of its texel.
float3 decode_normal(float4 texel)
{
    uint3 b = uint3(255.0f * texel.gba);
    uint bits = b.x | (b.y << 8u) | (b.z << 16u);
    float2 e = float2(bits & 0xfffu, (bits >> 12u) & 0xfffu) * asfloat(0x39800801u) * 2.0f - 1.0f;  // 1 / 4095
    float z = 1.0f - abs(e.x) - abs(e.y);
    float t = saturate(-z);
    e.x += e.x >= 0.0f ? -t : t;
    e.y += e.y >= 0.0f ? -t : t;
    float3 n = float3(e, z);
    return n * rsqrt(dot(n, n));
}

// The depth as the filter compares it: abs(1 + c - depth), which is a constant / the view distance. `base` is 1 + c.
float inverse_distance(Texture2D<float4> depths, float base, int2 at) { return abs(base - depths.Load(int3(at, 0)).x); }
