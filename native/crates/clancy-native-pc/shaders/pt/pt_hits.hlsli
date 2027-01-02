// What the title says of the triangles of its structures: a record of 116 bytes for each geometry, with the places of its buffers and its picture in the
// title's own heap. What lies at a place is asked of `pt_slots` first, a line of three words for each place that the processor writes every frame: the
// kind of view and whether its memory is there, where its bytes begin, and how many they are.

static const uint PT_STATUS_HIT     = 0u;
static const uint PT_STATUS_MISS    = 1u;
static const uint PT_STATUS_UNKNOWN = 2u;

static const uint PT_SLOT_RAW_BUFFER  = 1u;
static const uint PT_SLOT_TEXTURE     = 2u;
static const uint PT_SLOT_TYPED_UINT  = 3u;
static const uint PT_SLOT_THERE       = 1u << 16u;

static const uint PT_HIT_RECORD_BYTES = 116u;
static const uint PT_HIT_CORNER_SWAP_BIT = 0x40u;
// The corners' numbers are packed in blocks (shaders/rays.hlsl says how).
static const uint PT_HIT_PACKED_TAG = 0x80000000u;
static const uint PT_HIT_SLOT_MASK = 0x07FFFFFFu;
static const uint PT_HIT_CONTRIBUTION_MASK = 0x3FFFu;

ByteAddressBuffer pt_hit_records : register(t2, space1);
ByteAddressBuffer pt_slots       : register(t3, space1);

SamplerState pt_linear_clamp : register(s0);
SamplerState pt_linear_wrap  : register(s1);

struct HitKey {
    uint instanceID;
    uint contribution;
    uint geometry;
    uint primitive;
};

// Whether three places show views of these kinds, with one round of reads.
bool PtValidateSlots(uint3 slots, uint3 kinds, out uint3 raw_bias, out uint3 byte_length) {
    raw_bias = 0u;
    byte_length = 0u;
    if (any(slots == 0u) || any(slots >= sun_slot_count)) return false;
    uint3 a = pt_slots.Load3(12u * slots.x);
    uint3 b = pt_slots.Load3(12u * slots.y);
    uint3 c = pt_slots.Load3(12u * slots.z);
    raw_bias = uint3(a.y, b.y, c.y);
    byte_length = uint3(a.z, b.z, c.z);
    uint3 heads = uint3(a.x, b.x, c.x) & (0xFF000000u | PT_SLOT_THERE);
    return all(heads == (kinds << 24u | PT_SLOT_THERE));
}

uint PtLoadU16Raw(ByteAddressBuffer buf, uint bias, uint byte_off) {
    uint a = bias + byte_off;
    uint w = buf.Load(a & ~3u);
    return (w >> ((a & 2u) * 8u)) & 0xFFFFu;
}

// The numbers of a triangle's corners. `slot`: a place that was looked at, 0 for corners in their order.
bool PtReadCorners(uint slot, uint bias, uint len, uint dw1, uint dw6, uint primitive, out uint3 verts) {
    verts = 0u;
    bool swap_corners = (dw1 & PT_HIT_CORNER_SWAP_BIT) != 0u;
    if ((dw6 & PT_HIT_PACKED_TAG) != 0u) {
        ByteAddressBuffer ib = ResourceDescriptorHeap[NonUniformResourceIndex(slot)];
        if (len < 12u) return false;
        uint2 hdr = ib.Load2(bias);
        uint blocks = hdr.x & 0x1FFFFu;
        uint words = hdr.y;
        uint F = 12u + 16u * blocks;
        if (F > len || primitive >= words || words > (len - F) / 4u) return false;
        uint T = ib.Load(bias + F + 4u * primitive);
        uint blk = T >> 21u;
        if (blk >= blocks) return false;
        uint2 d = ib.Load2(bias + 12u + 16u * blk);
        uint3 c = (T >> uint3(0u, 7u, 14u)) & 0x7Fu;
        c = (((d.x >> 14u) & 1u) << 16u | (d.y & 0xFFFFu)) + (swap_corners ? c.zyx : c);
        uint idx_base = F + 4u * words;
        if (any(c >= (len - idx_base) / 2u)) return false;
        verts = uint3(PtLoadU16Raw(ib, bias, idx_base + 2u * c.x),
                      PtLoadU16Raw(ib, bias, idx_base + 2u * c.y),
                      PtLoadU16Raw(ib, bias, idx_base + 2u * c.z));
        return true;
    }
    uint first_idx = dw6 & 0x7FFFFFFFu;
    if (primitive > 0x2AAAAAA9u || first_idx > (0x7FFFFFFDu - 3u * primitive)) return false;
    uint3 at = first_idx + 3u * primitive + (swap_corners ? uint3(2u, 1u, 0u) : uint3(0u, 1u, 2u));
    if (slot == 0u) {
        verts = at;
        return true;
    }
    if (bias == 0u || len == 0u || any(at >= len / bias)) return false;
    Buffer<uint> typed = ResourceDescriptorHeap[NonUniformResourceIndex(slot)];
    verts = uint3(typed.Load(at.x), typed.Load(at.y), typed.Load(at.z));
    return true;
}

float2 PtUnpackUV0(uint packed, float scale) {
    int sx = (int(packed << 16u)) >> 16;
    int sy = int(packed) >> 16;
    return clamp(float2(float(sx), float(sy)) * (1.0 / 32767.0), -1.0, 1.0) * scale;
}

// Where the corners lie on the picture. They share the head of their buffer and the scale.
bool PtDecodeCornersUV0(ByteAddressBuffer vb, uint bias, uint len, uint3 verts,
                        out float2 uv0, out float2 uv1, out float2 uv2) {
    uv0 = uv1 = uv2 = 0.0;
    if (len < 16u) return false;
    uint H = vb.Load(bias + 12u);
    uint3 addr = ((H >> 7u) & 0x01FFFFFCu) + verts * ((H >> 3u) & 60u);
    if ((H & 15u) == 2u) {
        if (any(addr + 8u > len)) return false;
        uv0 = asfloat(vb.Load2(bias + addr.x));
        uv1 = asfloat(vb.Load2(bias + addr.y));
        uv2 = asfloat(vb.Load2(bias + addr.z));
        return true;
    }
    if (any(addr + 4u > len) || len < 128u) return false;
    uint3 packed = uint3(vb.Load(bias + addr.x), vb.Load(bias + addr.y), vb.Load(bias + addr.z));
    float scale = asfloat(vb.Load(bias + 124u));
    uv0 = PtUnpackUV0(packed.x, scale);
    uv1 = PtUnpackUV0(packed.y, scale);
    uv2 = PtUnpackUV0(packed.z, scale);
    return true;
}

// The same out of the title's places, and whether its picture can be read as well.
bool PtReadCornersUV0(uint vertex_slot, uint index_slot, uint image_slot, uint dw1, uint dw6, uint primitive,
                      out float2 uv0, out float2 uv1, out float2 uv2) {
    uv0 = uv1 = uv2 = 0.0;
    bool packed = (dw6 & PT_HIT_PACKED_TAG) != 0u;
    // (Corners in their order have no place to look at: the vertices' is asked for twice.)
    bool in_order = index_slot == 0u && !packed;
    uint3 slots = uint3(vertex_slot, image_slot, in_order ? vertex_slot : index_slot);
    uint3 kinds = uint3(PT_SLOT_RAW_BUFFER, PT_SLOT_TEXTURE,
                        in_order || packed ? PT_SLOT_RAW_BUFFER : PT_SLOT_TYPED_UINT);
    uint3 bias, bytes, corners;
    if (!PtValidateSlots(slots, kinds, bias, bytes)
        || !PtReadCorners(index_slot, bias.z, bytes.z, dw1, dw6, primitive, corners)) return false;
    ByteAddressBuffer vertices = ResourceDescriptorHeap[NonUniformResourceIndex(vertex_slot)];
    return PtDecodeCornersUV0(vertices, bias.x, bytes.x, corners, uv0, uv1, uv2);
}
