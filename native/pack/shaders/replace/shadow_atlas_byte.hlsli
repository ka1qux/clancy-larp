// The byte of a pixel in the local lights' ray-traced shadow atlas that the lighting reads (origin: NOTICE.md).
//
// There are two atlases of 8 x 8 tiles. The one the denoisers read (table 1 +0x240 of the tracers) holds the packed
// byte, here round(63 sqrt(v)) << 2 | class (the console: class << 6 | round(63 sqrt(v))), where the class is the
// frames the value was gathered over, 0 to 3. The other (+0x260; +0x120 of the two filters) is the frame's result:
// the lighting reads it as byte / 255, and the next frame's tracers read it back as their history (+0xe0).
//
// The packed byte in the second atlas is wrong for the lighting twice over: it reads sqrt(v) for v, and a pixel in
// full shadow reads its class, up to 3/255, where a tile of one value, which has no place in the atlas, reads 0. In
// the light of a near lamp that difference draws the edges of the tiles.
//
// So the second atlas holds v over 255, and the class in which bytes are used:
//   classes 2 and 3: the even bytes, and 255 (the tracers count min(3, 1 + class) next: the two are one to them);
//   class 0: the bytes 1 mod 4;
//   class 1: 3 mod 8 from 11 on; below, the byte of class 3.
// A black pixel is byte 0, as a tile of one value is, but keeps class 0 (byte 1). The tracers give class 0 to every
// pixel of a tile whose shadow is cast by something that moves, so that the next frame starts anew; taken for settled
// it leaves dark patches behind what moves.
//
// All of that only with CLANCY_NATIVE_PLAIN_LAMPS. A pack is compiled without, and its programs come out as they did
// before this file, byte for byte: nobody's pack has to be made again. The renderer has the set compiled with it, and
// runs that in the place of the pack's (render/renewed.rs).
//
// The writers of that atlas use lit_byte and the tracers' history reads packed_byte: 96ccb14ef981fd85,
// 0e64f14fae060d04, 002e93a6cc2aa355, dbdbf36298727135, 07c93bfb77fecebb, b1eb5db361c10621 and c07823591d4c66c0.
// Change them together.
//
// The two translated writers for lights whose shadows come from the screen alone (e6ac855a4cddb16d, eb9a057a81d18c42)
// store the packed byte in the first atlas and, in the second, one of class 0 by a rule of the converter's
// (`LAMP_BYTES` in emit/by_hash.rs; CLANCY_NATIVE_SHADER_LAMP_BYTE=0 leaves the packed byte in both). That is in the
// pack, whatever CLANCY_NATIVE_PLAIN_LAMPS says: to compare with the lamps' shadows as they were, a pack made with that
// switch off goes with CLANCY_NATIVE_LAMP_SHADOWS=0.

#ifndef CLANCY_NATIVE_SHADOW_ATLAS_BYTE_HLSLI
#define CLANCY_NATIVE_SHADOW_ATLAS_BYTE_HLSLI

#ifdef CLANCY_NATIVE_PLAIN_LAMPS

// From the packed byte to the lighting's.
uint lit_byte(uint p)
{
    uint q = (p >> 2u) & 63u, k = p & 3u;
    const uint one = 3969u;
    uint n = q * q * 255u; // 255 v, times 63 * 63
    if (k == 0u)
        return 4u * min((n + one) / (4u * one), 63u) + 1u;
    if (k == 1u && n >= 7u * one)
        return 8u * min((n + one) / (8u * one), 31u) + 3u;
    return q == 63u ? 255u : 2u * ((n + one) / (2u * one));
}

// Back to the packed byte, for the code that decodes it.
uint packed_byte(uint b)
{
    bool young = (b & 1u) != 0u && b != 255u;
    uint k = !young ? 3u : (b & 3u) == 1u ? 0u : 1u;
    uint q = uint(63.0f * sqrt(float(b) / 255.0f) + 0.5f);
    if (young)
        q = b == 1u ? 0u : b >= 247u ? 63u : q;
    return (q << 2u) | k;
}

#else

#define lit_byte(p) (p)
#define packed_byte(b) (b)

#endif
#endif
