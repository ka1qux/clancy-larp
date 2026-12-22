//! Four changes to the title's own processor code, first for processors of
//! few or slow cores, build 1.0.2.1 only, each behind its own switch: three
//! on by default on every processor (`=0` turns each off), the fourth
//! ([`pso`]) on by default in its checking mode (see there). Each place is compared byte for byte with what was read in the
//! executable first and left as it is, with a line in the log, when
//! anything differs; each goes in on its own, before the title runs and
//! after clancy's other changes to the title's code, so that none of them
//! takes a place one of those wants.
//!
//! - [`cas`] (`CLANCY_TITLE_CAS_ADD`): 44 loops of `lock cmpxchg` that move a
//!   count of the graphics context are one `lock xadd` each.
//! - [`scan`] (`CLANCY_TITLE_FAST_SCAN`): the sweep of the context's 17,984
//!   bytes of slots reads 128 bytes at a time with AVX2 and calls the
//!   title's own code for each slot that holds something, as the title's
//!   loop does; on a processor without AVX2 the title's loop stays.
//! - [`pso`] (`CLANCY_TITLE_PSO_CACHE`): each thread keeps the pipeline
//!   objects the title's lookup gave it, by everything the lookup's hash is
//!   made of, until the title tears its table of pipelines down.
//! - [`ring`] (`CLANCY_TITLE_JOB_RING`): the job ring's next place is found
//!   without a 32-bit division.
//!
//! None of them changes what the title draws: the same results, the same
//! objects, the same order. Not yet measured in game. `CLANCY_AB=<seconds>,CLANCY_TITLE_PSO_CACHE` or
//! `CLANCY_TITLE_FAST_SCAN` turns those two on and off by phases in one run.

mod cas;
mod pso;
mod ring;
mod scan;

#[cfg(test)]
mod image;
#[cfg(test)]
mod run;

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// Whether the bytes at `rva` of the image at `base` are `expected`.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base`.
unsafe fn holds(base: usize, rva: usize, expected: &[u8]) -> bool {
    // SAFETY: inside the mapped image, by contract (the offsets are its own).
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// The phase bit of `switch` when `CLANCY_AB` names it.
fn phase_of(switch: &str) -> Option<u32> {
    clancy_gpu::ab_switch_bit(switch)
}

/// Places what the switches ask for in the image at `base`, if it is build
/// 1.0.2.1. Call before the title runs, after clancy's other hooks.
pub fn install(blake3_hex: &str, base: usize) {
    let cas = clancy_core::switch::on_by_default(cas::SWITCH);
    let scan_phase = phase_of(scan::SWITCH);
    let scan = clancy_core::switch::on_by_default(scan::SWITCH) || scan_phase.is_some();
    let pso_mode = pso::mode();
    let pso_phase = phase_of(pso::SWITCH);
    let pso = pso_mode.is_some() || pso_phase.is_some();
    let ring = clancy_core::switch::on_by_default(ring::SWITCH);
    if !(cas || scan || pso || ring) {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("title cpu: none for this build (CLANCY_TITLE_CAS_ADD, CLANCY_TITLE_FAST_SCAN, CLANCY_TITLE_PSO_CACHE, CLANCY_TITLE_JOB_RING)");
        return;
    }
    if cas {
        // SAFETY: the retail image (its hash), mapped at `base`; no title code runs yet.
        match unsafe { cas::install(base) } {
            Ok(n) => tracing::info!("title cpu: {n} loops of the graphics context's count are one locked add each ({})", cas::SWITCH),
            Err(e) => tracing::warn!("title cpu: the context's count left as it is: {e} ({})", cas::SWITCH),
        }
    }
    if scan {
        // SAFETY: as above.
        match unsafe { scan::install(base, scan_phase) } {
            Ok(()) => tracing::info!(
                by_phases = scan_phase.is_some(),
                "title cpu: the context's slots are swept 128 bytes at a time with AVX2 (title+{:#x}, {})",
                scan::AT,
                scan::SWITCH
            ),
            Err(e) => tracing::warn!("title cpu: the context's sweep left as it is: {e} ({})", scan::SWITCH),
        }
    }
    if pso {
        let verify = pso_mode == Some(pso::Mode::Verify);
        // SAFETY: as above.
        match unsafe { pso::install(base, verify, pso_phase) } {
            Ok(()) if verify => tracing::info!(
                by_phases = pso_phase.is_some(),
                "title cpu: each thread keeps the pipeline objects the title's lookup gave it, checked against the lookup's every time and counted every {} s; the lookup's are given ({}=verify)",
                pso::REPORT_EVERY.as_secs(),
                pso::SWITCH
            ),
            Ok(()) => tracing::info!(
                by_phases = pso_phase.is_some(),
                "title cpu: each thread keeps the pipeline objects the title's lookup gave it until the title tears its table down ({}=1)",
                pso::SWITCH
            ),
            Err(e) => tracing::warn!("title cpu: the pipeline lookup left as it is: {e} ({})", pso::SWITCH),
        }
    }
    if ring {
        // SAFETY: as above.
        match unsafe { ring::install(base) } {
            Ok(()) => tracing::info!("title cpu: the job ring's next place is found without a division ({})", ring::SWITCH),
            Err(e) => tracing::warn!("title cpu: the job ring left as it is: {e} ({})", ring::SWITCH),
        }
    }
}

#[cfg(test)]
mod tests {
    /// No branch of the executable lands inside what is rewritten but at its
    /// start (a loop's own `jne` back to its `lea` aside), nor does a
    /// function begin or end there.
    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn nothing_enters_what_is_rewritten_but_at_its_start() {
        let base = crate::title_exe::mapped();
        let mut spans: Vec<(usize, usize, Option<usize>)> =
            super::cas::SITES.iter().map(|&(rva, old)| (rva, rva + old.len(), Some(rva + old.len() - 2))).collect();
        for (rva, len) in [(super::scan::AT, 6), (0xB5_A5D0, 6), (0x248_2C70, 6)] {
            spans.push((rva, rva + len, None));
        }
        spans.extend(super::ring::SITES.iter().map(|&(rva, old, _)| (rva, rva + old.len(), None)));
        let found = super::image::entered(base, &spans);
        assert!(found.is_empty(), "{found:#?}");
    }
}
