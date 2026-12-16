//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set CLANCY_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// Owned host copies placed together in 16 MiB heaps (`crate::ownedslab`)
/// rather than each committed on its own (`CLANCY_COPY_SLAB`, on by default,
/// `=0` commits each). The heaps keep room for copies to come, so off can
/// leave more of a small card's memory free; a switch to try where the card
/// runs short.
#[inline]
pub(crate) fn copy_slab() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_COPY_SLAB", "owned host copies placed together in shared heaps")
}

/// An indirect dispatch the host runs in parts goes in as many parts of
/// 65,535 groups in x as the output size needs, up to eight (524,280
/// groups), in place of two (131,070) (`CLANCY_INDIRECT_PARTS`, on by
/// default, `=0` for two; `crate::indirect` `parts`). The title's final gather of indirect light asks 8 groups
/// for each 16x16 tile of its render size: 115,200 at 2560x1440, 154,800
/// at 3440x1440, 259,200 at 3840x2160. Past two parts the clamp ran 65,535
/// of them, and the tiles past those kept what they showed before.
#[inline]
pub(crate) fn indirect_parts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_INDIRECT_PARTS", "an indirect dispatch in parts: eight parts in place of two")
}

/// The title's threads that record command lists run at least at the
/// priority of its highest job threads (`CLANCY_RECORD_PRIORITY`, on by
/// default, `0` turns it off; `crate::list` `raise_recording_thread`). On the console the
/// title keeps them on cores of their own; here they share the host's
/// cores with the job threads, which the title runs a step higher and
/// which then take the processor from them while a frame's recording
/// waits. Never lowers a priority.
#[inline]
pub(crate) fn record_priority() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_RECORD_PRIORITY", "the title's recording threads run as high as its job threads")
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "CLANCY_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// The title's graphics heap fed straight into card memory the CPU maps
/// (`CLANCY_FED_MAPPED`, on unless `0` / `off`): where the host has
/// CPU-visible card heaps (`GPUUploadHeapSupported`, a large BAR), the fed
/// heap's card buffer lies in one, and an announcement's bytes go from
/// title memory into it at once (`crate::heapfeed`), with no copy on the
/// copy queue and no host queue waiting for one. Elsewhere the copies stay.
/// Measured on an RX 7800 XT, the first two minutes in the world, three
/// runs without and two with, same scene: median the same (29.7-29.95 ms
/// against 29.55-29.77), P95 37.3-39.2 against 36.6 ms, P99 45.7-53.6
/// against 43.3-44.4 ms, frames over 50 ms 15-23 against 14; preparing
/// 2.4 against 1.4 ms a frame; working set 0.4 GB less, card memory
/// 70 MB more; captures the same.
#[inline]
pub(crate) fn fed_mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("CLANCY_FED_MAPPED").as_deref());
        tracing::info!(on, "perf: the fed graphics heap in card memory the CPU maps (CLANCY_FED_MAPPED)");
        on
    })
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_OPT_FENCE_WAIT", "title fence wait")
}

/// Buffer objects' and taken buffers' copies in card memory the CPU maps,
/// written at the title's events (`CLANCY_BUFOBJ_MAPPED`, on unless `0` /
/// `off`; `crate::shadow` `upload_mapped_for`): no upload memory, no copy
/// on the copy queue, no host queue waiting for one. Where the host has no
/// such memory the copies stay. Measured on an RX 7800 XT, the first two
/// minutes in the world (10/12): the card idle behind the copy queue 0.33
/// -> 0.003 ms a frame, preparing 1.65 -> 1.22 ms a frame; at 1280x720 fps
/// 37.70-38.22 against 38.66-39.83, P99 41.6-42.3 against 37.9-39.9; at
/// 2560x1440 median 34.1-34.9 against 33.5-33.6 ms; debug layer clean,
/// captures the same; ~700 MB of card memory.
#[inline]
pub(crate) fn bufobj_mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("CLANCY_BUFOBJ_MAPPED").as_deref());
        tracing::info!(
            on,
            "perf: buffer objects' and taken buffers' copies in card memory the CPU maps (CLANCY_BUFOBJ_MAPPED)"
        );
        on
    })
}

/// Off by default (`CLANCY_OPT_SKIP_UNTOUCHED_LISTS=1` turns it on): on the
/// standard script on an RX 7800 XT, the first two minutes in the world ran at
/// 39.1 to 40.6 ms a frame with it and 35.5 to 36.4 ms without, in the same
/// scene (6,200 to 6,900 draws a frame); 1.3.2 ran at 36.0 to 38.4 ms there.
#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = skip_untouched_asked(std::env::var_os("CLANCY_OPT_SKIP_UNTOUCHED_LISTS").as_deref());
        tracing::info!(on, "perf: skip submitting untouched title command lists (CLANCY_OPT_SKIP_UNTOUCHED_LISTS)");
        on
    })
}

/// `CLANCY_OPT_SKIP_UNTOUCHED_LISTS`: on only with `1` or `on`.
fn skip_untouched_asked(value: Option<&std::ffi::OsStr>) -> bool {
    value.and_then(|v| v.to_str()).map(str::trim).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

/// Bitmask constants for `CLANCY_NARROW_BARRIERS` (Wave 3.3).
pub(crate) const NARROW_PLACE: u8 = 1 << 0;
pub(crate) const NARROW_GROUPS: u8 = 1 << 1;
pub(crate) const NARROW_LEGACY: u8 = 1 << 2;
pub(crate) const NARROW_SYNC: u8 = 1 << 3;
pub(crate) const NARROW_DEFAULT: u8 = NARROW_PLACE | NARROW_GROUPS | NARROW_LEGACY;
pub(crate) const NARROW_ALL: u8 = NARROW_PLACE | NARROW_GROUPS | NARROW_LEGACY | NARROW_SYNC;

/// Parses `CLANCY_NARROW_BARRIERS`:
/// - Unset or empty -> `NARROW_DEFAULT` (`place | groups | legacy`, `0x7`)
/// - `0` / `off` / `false` / `none` -> `0`
/// - `1` / `on` / `true` / `all` -> `NARROW_ALL` (`0xF`)
/// - Hex (`0x..`) or decimal integer -> `val & 0xF`
/// - Comma/plus-separated tokens (`place`, `groups`, `legacy`, `sync`)
fn parse_narrow_barriers(value: Option<&std::ffi::OsStr>) -> u8 {
    let Some(raw) = value.and_then(|v| v.to_str()).map(str::trim) else {
        return NARROW_DEFAULT;
    };
    if raw.is_empty() {
        return NARROW_DEFAULT;
    }
    if raw == "0"
        || raw.eq_ignore_ascii_case("off")
        || raw.eq_ignore_ascii_case("false")
        || raw.eq_ignore_ascii_case("none")
    {
        return 0;
    }
    if raw == "1"
        || raw.eq_ignore_ascii_case("on")
        || raw.eq_ignore_ascii_case("true")
        || raw.eq_ignore_ascii_case("all")
    {
        return NARROW_ALL;
    }
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))
        && let Ok(n) = u8::from_str_radix(hex, 16)
    {
        return n & NARROW_ALL;
    }
    if let Ok(n) = raw.parse::<u8>() {
        return n & NARROW_ALL;
    }
    let mut mask = 0u8;
    for tok in raw.split([',', '+', '|', ' ']) {
        match tok.trim().to_ascii_lowercase().as_str() {
            "" => {}
            "place" => mask |= NARROW_PLACE,
            "groups" => mask |= NARROW_GROUPS,
            "legacy" => mask |= NARROW_LEGACY,
            "sync" => mask |= NARROW_SYNC,
            "all" => mask |= NARROW_ALL,
            _ => {}
        }
    }
    mask
}

/// Active `CLANCY_NARROW_BARRIERS` bitmask (`0x7` by default: `place|groups|legacy`).
#[inline]
pub(crate) fn narrow_barriers() -> u8 {
    static MASK: OnceLock<u8> = OnceLock::new();
    *MASK.get_or_init(|| {
        let mask = parse_narrow_barriers(std::env::var_os("CLANCY_NARROW_BARRIERS").as_deref());
        tracing::info!(
            mask = format_args!("0x{mask:x}"),
            place = mask & NARROW_PLACE != 0,
            groups = mask & NARROW_GROUPS != 0,
            legacy = mask & NARROW_LEGACY != 0,
            sync = mask & NARROW_SYNC != 0,
            "perf: narrow per-resource GPU barriers (CLANCY_NARROW_BARRIERS)"
        );
        mask
    })
}

#[inline]
pub(crate) fn narrow_place() -> bool {
    narrow_barriers() & NARROW_PLACE != 0
}

#[inline]
pub(crate) fn narrow_groups() -> bool {
    narrow_barriers() & NARROW_GROUPS != 0
}

#[inline]
pub(crate) fn narrow_legacy() -> bool {
    narrow_barriers() & NARROW_LEGACY != 0
}

#[inline]
pub(crate) fn narrow_sync() -> bool {
    narrow_barriers() & NARROW_SYNC != 0
}

/// Wave 3.1a: opt-in coalescing of consecutive identical-state unclamped
/// `ExecuteIndirect` calls into one multi-record `ExecuteIndirect`
/// (`CLANCY_INDIRECT_MERGE=1`, off by default: GTA 6 gameplay logged 0/7,515
/// joinable indirects/frame due to per-draw root rebinds and arg switches).
#[inline]
pub(crate) fn indirect_merge() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = skip_untouched_asked(std::env::var_os("CLANCY_INDIRECT_MERGE").as_deref());
        tracing::info!(on, "perf: in-place ExecuteIndirect merging (CLANCY_INDIRECT_MERGE)");
        on
    })
}

/// Wave 3.1b: opt-in bypass of `bound_split` for the 11 `OVER` indirect dispatch
/// shaders on hardware that accepts `>65,535` X thread groups (`CLANCY_INDIRECT_WIDE=1`, off by default).
#[inline]
pub(crate) fn indirect_wide() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = skip_untouched_asked(std::env::var_os("CLANCY_INDIRECT_WIDE").as_deref());
        tracing::info!(on, "perf: wide >65535 X indirect dispatch bypass (CLANCY_INDIRECT_WIDE)");
        on
    })
}

/// Wave 3.5a: `DriverHintX` copy-sync barrier coalescing (`CLANCY_DRIVER_HINTS`, on by default).
#[inline]
pub(crate) fn driver_hints() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_DRIVER_HINTS", "DriverHintX copy-sync coalescing")
}

/// Wave 3.5b: `CardWork` ring-buffer reuse of compare-result dwords (`CLANCY_RESULTS_RING`, on by default).
#[inline]
pub(crate) fn results_ring() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_RESULTS_RING", "CardWork results ring buffer")
}

/// Wave 3.5c: dual-queue GPU fence forwarding for queued `Held::Wait` (`CLANCY_NATIVE_FENCES`, on by default).
#[inline]
pub(crate) fn native_fences() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_NATIVE_FENCES", "native dual-queue GPU fence forwarding")
}

/// Wave 3.5d: 16-shard lock-free-path retirement queues (`CLANCY_RETIRE_SHARDS`, on by default).
#[inline]
pub(crate) fn retire_shards() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CLANCY_RETIRE_SHARDS", "sharded GPU retirement queues")
}

/// Parses `CLANCY_ASYNC_COMPUTE`: off by default; `1`, `on`, `true`, or `yes`
/// (case-insensitive, trimmed) enables true `D3D12_COMMAND_LIST_TYPE_COMPUTE`.
fn parse_async_compute(value: Option<&std::ffi::OsStr>) -> bool {
    value.and_then(|v| v.to_str()).map(str::trim).is_some_and(|v| {
        v == "1"
            || v.eq_ignore_ascii_case("on")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
    })
}

/// Wave 3.4 Phase A: opt-in true async compute queue
/// (`D3D12_COMMAND_LIST_TYPE_COMPUTE`, `CLANCY_ASYNC_COMPUTE=1`, off by default).
#[inline]
pub(crate) fn async_compute() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_async_compute(std::env::var_os("CLANCY_ASYNC_COMPUTE").as_deref());
        tracing::info!(on, "perf: true async compute queue (CLANCY_ASYNC_COMPUTE)");
        on
    })
}

/// Wave 3.6: opt-in mesh/bindless `STREAM_HEADER` + `ResourceHeap` OMM join
/// (`CLANCY_RT_OMM_STREAM_HDR=1`, off by default).
#[inline]
pub(crate) fn rt_omm_stream_hdr() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_async_compute(std::env::var_os("CLANCY_RT_OMM_STREAM_HDR").as_deref());
        tracing::info!(
            on,
            "perf: mesh/bindless STREAM_HEADER OMM join (CLANCY_RT_OMM_STREAM_HDR)"
        );
        on
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn rt_omm_stream_hdr_is_off_unless_enabled() {
        use super::parse_async_compute;
        use std::ffi::OsStr;
        assert!(!parse_async_compute(None));
        assert!(!parse_async_compute(Some(OsStr::new("0"))));
        assert!(!parse_async_compute(Some(OsStr::new("off"))));
        assert!(parse_async_compute(Some(OsStr::new("1"))));
        assert!(parse_async_compute(Some(OsStr::new("on"))));
    }
    #[test]
    fn async_compute_is_off_unless_enabled() {
        use super::parse_async_compute;
        use std::ffi::OsStr;
        assert!(!parse_async_compute(None));
        for v in ["", "0", "off", "false", "no", "2", " 0 "] {
            assert!(!parse_async_compute(Some(OsStr::new(v))), "{v:?}");
        }
        for v in ["1", " 1 ", "on", "ON", "true", "TRUE", "yes", " Yes\r\n"] {
            assert!(parse_async_compute(Some(OsStr::new(v))), "{v:?}");
        }
    }
    #[test]
    fn skipping_untouched_lists_is_off_unless_asked() {
        use super::skip_untouched_asked;
        use std::ffi::OsStr;
        assert!(!skip_untouched_asked(None));
        for v in ["", "0", "off", "yes", "2"] {
            assert!(!skip_untouched_asked(Some(OsStr::new(v))), "{v:?}");
        }
        for v in ["1", " on ", "ON"] {
            assert!(skip_untouched_asked(Some(OsStr::new(v))), "{v:?}");
        }
    }

    use super::{NARROW_ALL, NARROW_DEFAULT, NARROW_GROUPS, NARROW_LEGACY, NARROW_PLACE, NARROW_SYNC, flag_on, parse_narrow_barriers};
    use std::ffi::OsStr;

    #[test]
    fn narrow_barriers_parsing() {
        assert_eq!(parse_narrow_barriers(None), NARROW_DEFAULT);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new(""))), NARROW_DEFAULT);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("0"))), 0);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("off"))), 0);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("1"))), NARROW_ALL);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("all"))), NARROW_ALL);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("place,groups"))), NARROW_PLACE | NARROW_GROUPS);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("legacy+sync"))), NARROW_LEGACY | NARROW_SYNC);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("0x5"))), NARROW_PLACE | NARROW_LEGACY);
        assert_eq!(parse_narrow_barriers(Some(OsStr::new("7"))), NARROW_DEFAULT);
    }

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}
