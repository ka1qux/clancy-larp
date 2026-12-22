// The entries of `by_hash::CUBE_ARRAYS`: data only, read by the code there (which says what an
// entry means); not part of the translator's identity (`crate::sources`): each program's cache
// key takes what applies to it (`crate::emit::rules_for`).
//
// The far lamps: from about 80 m a lamp is drawn as a volume of light by these six. Each reads
// the lamps' light profiles with one `image_sample_lz` of the console's 2D array dimension, at
// the face coordinates and the face plus 8 times the lamp's profile, from a cube array of 26
// cubes (32x32, BC7) that the title's view names as such. Declared as a 2D array over that
// view, the sample read black: the light of every far lamp, and with it the ground and the mist
// under street lamps, went dark where the near light hands over to the far one.
&[
    // PSPointLight, PSCapsuleLight: on surfaces.
    0x55e5_2a40_b5d7_9b20,
    0xa885_ba5d_98ce_46bf,
    // PSPointLightAtmosphericVolumetric, PSCapsuleLightAtmosphericVolumetric: in the mist.
    0x5d43_8990_2b7a_1230,
    0x84d6_9062_8d0f_4d29,
    // PSPointLightUnderwaterVolumetric, PSCapsuleLightUnderwaterVolumetric: under water.
    0x3418_d12b_aef0_2f3c,
    0x9ef4_880c_6edb_2123,
]
