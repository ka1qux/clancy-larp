//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

use windows::Win32::Graphics::Direct3D12::*;

/// `CLANCY_ANISOTROPY` (default `16`; `0`/`off` disables override; `1..=16` sets target
/// MaxAnisotropy): upgrades world/anisotropic samplers so ground and oblique surfaces
/// stay sharp instead of inheriting the console's `1x..8x` caps.
fn parse_anisotropy(val: Option<&str>) -> u32 {
    let Some(raw) = val.map(str::trim).filter(|s| !s.is_empty()) else {
        return 16;
    };
    if matches!(raw.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no") {
        return 0;
    }
    if let Ok(n) = raw.parse::<u32>()
        && n >= 1
    {
        return n.min(16);
    }
    static WARNED: OnceLock<()> = OnceLock::new();
    WARNED.get_or_init(|| {
        tracing::warn!(value = raw, "samplers: invalid CLANCY_ANISOTROPY value, defaulting to 16");
    });
    16
}

fn target_anisotropy() -> u32 {
    static TARGET: OnceLock<u32> = OnceLock::new();
    *TARGET.get_or_init(|| {
        let target = parse_anisotropy(std::env::var("CLANCY_ANISOTROPY").ok().as_deref());
        tracing::info!(
            anisotropy = target,
            "samplers: anisotropic filtering override (CLANCY_ANISOTROPY)"
        );
        target
    })
}

/// Applies the `CLANCY_ANISOTROPY` override with an explicit target (`0`/`1` disables).
/// Leaves comparison/reduction filters (`(filter & 0x180) != 0`), point filters, and
/// non-mipmapped or clamped UI/effect trilinear samplers untouched.
pub(crate) fn apply_anisotropy_override_with(desc: &mut D3D12_SAMPLER_DESC, target: u32) {
    if target <= 1 {
        return;
    }
    let f = desc.Filter.0 as u32;
    if (f & 0x180) != 0 {
        return;
    }
    let aniso_filter = D3D12_FILTER_ANISOTROPIC.0 as u32;
    let trilinear_filter = D3D12_FILTER_MIN_MAG_MIP_LINEAR.0 as u32;
    if f == aniso_filter {
        desc.MaxAnisotropy = desc.MaxAnisotropy.max(target).clamp(1, 16);
    } else if f == trilinear_filter
        && desc.MaxLOD > desc.MinLOD
        && (matches!(desc.AddressU.0, 1 | 2) || matches!(desc.AddressV.0, 1 | 2))
    {
        desc.Filter = D3D12_FILTER_ANISOTROPIC;
        desc.MaxAnisotropy = desc.MaxAnisotropy.max(target).clamp(1, 16);
    }
}

/// Upgrades anisotropic and wrapped/mirrored mipmapped trilinear samplers to `CLANCY_ANISOTROPY`.
pub(crate) fn apply_anisotropy_override(desc: &mut D3D12_SAMPLER_DESC) {
    apply_anisotropy_override_with(desc, target_anisotropy());
}

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    /// The host's description, every field within what the host takes
    /// (a value out of its range is undefined behaviour to the driver, or
    /// a refused sampler, and the console's words may hold any bits).
    /// `aniso_point_mip`: the host filters anisotropically with point mips
    /// ([`aniso_point_mip`]).
    fn host(&self, aniso_point_mip: bool) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            // Anisotropic with the console's point mips (0x54) where the
            // host has that filter; else, and for linear mips, with linear
            // mips (0x55), the one every host has.
            0x54 | u32::from(self.mip == 2 || !aniso_point_mip)
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        let min_lod = lod(self.min_lod, 0.0);
        // Without a mip filter the console samples the level at the least
        // LOD only; else the most is never below the least.
        let max_lod = if self.mip == 0 { min_lod } else { lod(self.max_lod, min_lod).max(min_lod) };
        let mut desc = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: address(self.address[0]),
            AddressV: address(self.address[1]),
            AddressW: address(self.address[2]),
            MipLODBias: if self.bias.is_nan() {
                0.0
            } else {
                self.bias.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
            },
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            // (Read by comparison samplers only.)
            ComparisonFunc: if reduction == 1 {
                D3D12_COMPARISON_FUNC(self.compare as i32)
            } else {
                D3D12_COMPARISON_FUNC_NEVER
            },
            // The host takes border components from 0 to 1.
            BorderColor: self.border.map(|c| {
                if c.is_nan() {
                    0.0
                } else {
                    c.clamp(D3D12_MIN_BORDER_COLOR_COMPONENT, D3D12_MAX_BORDER_COLOR_COMPONENT)
                }
            }),
            MinLOD: min_lod,
            MaxLOD: max_lod,
        };
        apply_anisotropy_override(&mut desc);
        desc
    }
}

/// A host address mode for the console's (the host's numbers, wrap 1 to
/// mirror once 5); clamp for any other value.
fn address(mode: u32) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),
        _ => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    }
}

/// An LOD bound the host takes: `nan` gives `fallback`, the infinities the
/// largest finite values.
fn lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() { fallback } else { value.clamp(-D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX) }
}

/// Whether the host device filters anisotropically with point mips
/// (`D3D12_OPTIONS19`), asked once. A runtime that does not know the query
/// answers no.
pub(crate) fn aniso_point_mip(device: &ID3D12Device) -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
        // SAFETY: a live device; the structure is the one the query
        // fills, given with its size.
        let asked = unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS19,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
        };
        let has = asked.is_ok() && options.AnisoFilterWithPointMipSupported.as_bool();
        tracing::info!(has, "samplers: anisotropic filtering with point mips on the host (D3D12_OPTIONS19)");
        has
    })
}

static SECONDARY_SEEN: AtomicBool = AtomicBool::new(false);

/// Whether any console sampler with a non-zero finite secondary LOD bias
/// (`words[12]`) has been observed in this run.
pub fn secondary_seen() -> bool {
    SECONDARY_SEEN.load(Ordering::Acquire)
}

fn parse_secondary_bias_enabled(val: Option<&str>) -> bool {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// `CLANCY_SECONDARY_BIAS` (default OFF; `1`/`on`/`true`/`yes` enables): adds the console
/// sampler's secondary LOD bias (`words[12]`).
pub fn secondary_bias_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| parse_secondary_bias_enabled(std::env::var("CLANCY_SECONDARY_BIAS").ok().as_deref()))
}

fn console_with_secondary(words: &[u32; 27], aniso_point_mip: bool, secondary_enabled: bool) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    let secondary = if secondary_enabled {
        let s = f(12);
        if s.is_finite() { s.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX) } else { 0.0 }
    } else {
        0.0
    };
    let primary = f(11);
    let bias = (if primary.is_finite() { primary } else { 0.0 } + secondary)
        .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX);
    if secondary.abs() > 0.0 {
        if !SECONDARY_SEEN.load(Ordering::Acquire) {
            SECONDARY_SEEN.store(true, Ordering::Release);
        }
        static LOGGED_SECONDARY: AtomicBool = AtomicBool::new(false);
        if !LOGGED_SECONDARY.load(Ordering::Relaxed)
            && !LOGGED_SECONDARY.swap(true, Ordering::Relaxed)
        {
            tracing::info!(
                primary,
                secondary,
                bias,
                "samplers: first non-zero console secondary mip LOD bias (words[12]) observed"
            );
        }
    }
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias,
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host(aniso_point_mip)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
/// `aniso_point_mip`: as [`aniso_point_mip`] answers for the host.
pub(crate) fn console(words: &[u32; 27], aniso_point_mip: bool) -> D3D12_SAMPLER_DESC {
    console_with_secondary(words, aniso_point_mip, secondary_bias_enabled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_comparison_samplers() {
        let mut w = [0u32; 27];
        (w[1], w[2], w[3]) = (1, 0, 2); // bilinear magnification, point minification, linear mips
        w[6..9].copy_from_slice(&[3, 3, 3]);
        w[10] = 1000.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!(d.Filter.0, 0x5);
        assert_eq!(d.AddressW, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, 1000.0));
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);
        // A real test (less or equal) makes a comparison sampler with it;
        // never and always do not, and leave the function at never.
        w[16] = 4;
        let d = console(&w, true);
        assert_eq!((d.Filter.0, d.ComparisonFunc), (0x85, D3D12_COMPARISON_FUNC_LESS_EQUAL));
        for plain in [1, 8] {
            w[16] = plain;
            let d = console(&w, true);
            assert_eq!((d.Filter.0, d.ComparisonFunc), (0x5, D3D12_COMPARISON_FUNC_NEVER));
        }
    }

    #[test]
    fn anisotropy_is_between_1_and_16_and_1_without_an_anisotropic_filter() {
        let mut w = [0u32; 27];
        w[1] = 2;
        for (asked, given) in [(0, 1), (1, 1), (16, 16), (17, 16), (u32::MAX, 16)] {
            w[13] = asked;
            assert_eq!(console(&w, true).MaxAnisotropy, given);
        }
        w[1] = 1;
        assert_eq!(console(&w, true).MaxAnisotropy, 1);
    }

    #[test]
    fn anisotropic_point_mips_where_the_host_has_them() {
        let mut w = [0u32; 27];
        (w[1], w[2], w[13]) = (3, 3, 8);
        for (mip, has, filter) in
            [(1, true, 0x54), (1, false, 0x55), (2, true, 0x55), (2, false, 0x55), (0, true, 0x54), (0, false, 0x55)]
        {
            w[3] = mip;
            assert_eq!(console(&w, has).Filter.0, filter, "mip filter {mip}, point mips on the host {has}");
        }
        w[3] = 1;
        w[16] = 4; // comparison
        assert_eq!((console(&w, true).Filter.0, console(&w, false).Filter.0), (0xd4, 0xd5));
        (w[16], w[5]) = (0, 2); // maximum
        assert_eq!((console(&w, true).Filter.0, console(&w, false).Filter.0), (0x1d4, 0x1d5));
        w[5] = 1; // minimum
        assert_eq!((console(&w, true).Filter.0, console(&w, false).Filter.0), (0x154, 0x155));
    }

    #[test]
    fn values_out_of_the_hosts_ranges_are_brought_into_them() {
        let mut w = [0u32; 27];
        w[3] = 2;
        w[6..9].copy_from_slice(&[0, 6, 99]);
        w[9] = f32::NAN.to_bits();
        w[10] = f32::INFINITY.to_bits();
        w[11] = f32::NAN.to_bits();
        w[16] = u32::MAX;
        for (i, c) in [2.5f32, -1.0, f32::NAN, 0.25].into_iter().enumerate() {
            w[17 + i] = c.to_bits();
        }
        let d = console(&w, false);
        assert_eq!(
            (d.AddressU, d.AddressV, d.AddressW),
            (D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_TEXTURE_ADDRESS_MODE_CLAMP)
        );
        assert_eq!((d.MinLOD, d.MaxLOD, d.MipLODBias), (0.0, D3D12_FLOAT32_MAX, 0.0));
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);
        assert_eq!(d.BorderColor, [1.0, 0.0, 0.0, 0.25]);
        // A most below the least is raised to it; the bias is clamped.
        (w[9], w[10], w[11]) = (4.0f32.to_bits(), 2.0f32.to_bits(), 100.0f32.to_bits());
        let d = console(&w, false);
        assert_eq!((d.MinLOD, d.MaxLOD, d.MipLODBias), (4.0, 4.0, D3D12_MIP_LOD_BIAS_MAX));
        w[11] = (-100.0f32).to_bits();
        assert_eq!(console(&w, false).MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        // A legal mode is kept.
        w[6] = 5;
        assert_eq!(console(&w, false).AddressU, D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE);
    }

    fn sampler(filter: i32, u: i32, v: i32, aniso: u32, max_lod: f32) -> D3D12_SAMPLER_DESC {
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER(filter),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(u),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(v),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            MipLODBias: 0.0,
            MaxAnisotropy: aniso,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: max_lod,
        }
    }

    #[test]
    fn parse_anisotropy_defaults_and_bounds() {
        assert_eq!(parse_anisotropy(None), 16);
        assert_eq!(parse_anisotropy(Some("")), 16);
        assert_eq!(parse_anisotropy(Some("off")), 0);
        assert_eq!(parse_anisotropy(Some("0")), 0);
        assert_eq!(parse_anisotropy(Some("NO")), 0);
        assert_eq!(parse_anisotropy(Some("8")), 8);
        assert_eq!(parse_anisotropy(Some("32")), 16);
        assert_eq!(parse_anisotropy(Some("invalid")), 16);
    }

    #[test]
    fn aniso_override_upgrades_anisotropic_and_wrapped_trilinear_only() {
        // Existing anisotropic 4x sampler (even CLAMP) -> upgraded to 16x.
        let mut aniso_clamp = sampler(D3D12_FILTER_ANISOTROPIC.0, 3, 3, 4, 12.0);
        apply_anisotropy_override_with(&mut aniso_clamp, 16);
        assert_eq!(aniso_clamp.Filter, D3D12_FILTER_ANISOTROPIC);
        assert_eq!(aniso_clamp.MaxAnisotropy, 16);

        // Wrapped mipmapped trilinear -> upgraded to anisotropic 16x.
        let mut tri_wrap = sampler(D3D12_FILTER_MIN_MAG_MIP_LINEAR.0, 1, 1, 1, 12.0);
        apply_anisotropy_override_with(&mut tri_wrap, 16);
        assert_eq!(tri_wrap.Filter, D3D12_FILTER_ANISOTROPIC);
        assert_eq!(tri_wrap.MaxAnisotropy, 16);

        // Mirrored V mipmapped trilinear -> upgraded to anisotropic 16x.
        let mut tri_mirror = sampler(D3D12_FILTER_MIN_MAG_MIP_LINEAR.0, 3, 2, 1, 12.0);
        apply_anisotropy_override_with(&mut tri_mirror, 16);
        assert_eq!(tri_mirror.Filter, D3D12_FILTER_ANISOTROPIC);
        assert_eq!(tri_mirror.MaxAnisotropy, 16);

        // Clamped / border trilinear -> untouched.
        let mut tri_clamp = sampler(D3D12_FILTER_MIN_MAG_MIP_LINEAR.0, 3, 3, 1, 12.0);
        apply_anisotropy_override_with(&mut tri_clamp, 16);
        assert_eq!(tri_clamp.Filter, D3D12_FILTER_MIN_MAG_MIP_LINEAR);
        assert_eq!(tri_clamp.MaxAnisotropy, 1);

        // Non-mipmapped wrapped trilinear (MaxLOD == MinLOD) -> untouched.
        let mut tri_nomip = sampler(D3D12_FILTER_MIN_MAG_MIP_LINEAR.0, 1, 1, 1, 0.0);
        apply_anisotropy_override_with(&mut tri_nomip, 16);
        assert_eq!(tri_nomip.Filter, D3D12_FILTER_MIN_MAG_MIP_LINEAR);
        assert_eq!(tri_nomip.MaxAnisotropy, 1);

        // Point, comparison, and min/max reduction samplers -> untouched.
        for f in [0x00, 0x95, 0x115, 0x195] {
            let mut special = sampler(f, 1, 1, 4, 12.0);
            apply_anisotropy_override_with(&mut special, 16);
            assert_eq!(special.Filter.0, f);
            assert_eq!(special.MaxAnisotropy, 4);
        }

        // Disabled target (0) -> leaves everything verbatim.
        let mut off = sampler(D3D12_FILTER_ANISOTROPIC.0, 1, 1, 4, 12.0);
        apply_anisotropy_override_with(&mut off, 0);
        assert_eq!(off.MaxAnisotropy, 4);
    }

    fn console_words(primary_bias: f32, secondary_bias: f32) -> [u32; 27] {
        let mut words = [0u32; 27];
        words[1] = 1; // bilinear mag
        words[2] = 1; // bilinear min
        words[3] = 2; // linear mip
        words[6] = 3; // clamp U
        words[7] = 3; // clamp V
        words[8] = 3; // clamp W
        words[9] = 0.0f32.to_bits();
        words[10] = 12.0f32.to_bits();
        words[11] = primary_bias.to_bits();
        words[12] = secondary_bias.to_bits();
        words[13] = 1;
        words[16] = 1; // never
        words
    }

    #[test]
    fn secondary_bias_flag_defaults_off_and_opts_in_cleanly() {
        assert!(!parse_secondary_bias_enabled(None));
        assert!(!parse_secondary_bias_enabled(Some("")));
        assert!(!parse_secondary_bias_enabled(Some("0")));
        assert!(!parse_secondary_bias_enabled(Some("off")));
        assert!(!parse_secondary_bias_enabled(Some("FALSE")));
        assert!(!parse_secondary_bias_enabled(Some(" no ")));
        assert!(!parse_secondary_bias_enabled(Some("auto")));
        assert!(parse_secondary_bias_enabled(Some("1")));
        assert!(parse_secondary_bias_enabled(Some("on")));
        assert!(parse_secondary_bias_enabled(Some("true")));
        assert!(parse_secondary_bias_enabled(Some(" YES ")));
    }

    #[test]
    fn console_combines_secondary_bias_ignores_non_finite_and_clamps() {
        // Default OFF ignores words[12] and leaves secondary_seen false.
        let disabled = console_with_secondary(&console_words(-0.5, -1.588), true, false);
        assert!((disabled.MipLODBias - (-0.5)).abs() < 1e-6);
        assert!(!secondary_seen());

        // Zero and -0.0 secondary bias do not mark secondary_seen; non-zero finite does.
        let _ = console_with_secondary(&console_words(-0.5, -0.0), true, true);
        assert!(!secondary_seen());

        // words[12] added to words[11] when opt-in enabled.
        let combined = console_with_secondary(&console_words(-0.25, -0.75), true, true);
        assert!((combined.MipLODBias - (-1.0)).abs() < 1e-6);
        assert!(secondary_seen());

        // Non-finite words[12] (NaN, +inf, -inf) ignored; primary bias preserved.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let desc = console_with_secondary(&console_words(-0.5, bad), true, true);
            assert!((desc.MipLODBias - (-0.5)).abs() < 1e-6);
        }

        // Non-finite words[11] ignored; secondary bias preserved.
        let non_finite_primary = console_with_secondary(&console_words(f32::NAN, -0.75), true, true);
        assert!((non_finite_primary.MipLODBias - (-0.75)).abs() < 1e-6);

        // Clamped to D3D12 bounds [-16.0, 15.99].
        let low = console_with_secondary(&console_words(-10.0, -10.0), true, true);
        assert_eq!(low.MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        let high = console_with_secondary(&console_words(12.0, 8.0), true, true);
        assert_eq!(high.MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        let clamped_sec = console_with_secondary(&console_words(0.0, -25.0), true, true);
        assert_eq!(clamped_sec.MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
    }
}
