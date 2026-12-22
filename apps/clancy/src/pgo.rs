//! The training run of a profile-guided build (`tools/pgo.ps1`, `docs/pgo.md`).
//!
//! Built only into the instrumented program (`--cfg clancy_pgo_gen` with
//! `-Cprofile-generate`); a release build has none of it. The profiler's
//! runtime writes its counters when the process exits normally, but a run
//! of the game ends by `TerminateProcess` (the title's own end, a removed
//! device, a test script that stops it), which runs no exit handler. So a
//! thread writes them every [`EVERY`] and sets them back to zero: the file's
//! name has `%m`, the runtime adds what it holds to what the file already
//! has, and each part of the run is counted once. A run that is stopped
//! loses at most its last [`EVERY`].

use std::time::Duration;

/// Between two writes of the counters.
const EVERY: Duration = Duration::from_secs(20);

unsafe extern "C" {
    // Both from the profiler runtime rustc links with `-Cprofile-generate`.
    fn __llvm_profile_write_file() -> i32;
    fn __llvm_profile_reset_counters();
}

/// Writes the counters now (added to the file) and starts them again from zero.
pub(crate) fn write() -> bool {
    // SAFETY: linked in by `-Cprofile-generate` (this module exists only in
    // such a build); the runtime locks the file while it adds to it.
    let failed = unsafe { __llvm_profile_write_file() } != 0;
    if !failed {
        // SAFETY: as above. Counts made by other threads between the write
        // and this line are lost; they are a few out of millions.
        unsafe { __llvm_profile_reset_counters() };
    }
    !failed
}

/// Starts the thread that writes the counters for the rest of the run.
pub(crate) fn start() {
    tracing::info!(every_s = EVERY.as_secs(), "pgo: instrumented build, counters written on a timer");
    let spawned = std::thread::Builder::new().name("clancy-pgo".into()).spawn(|| {
        loop {
            std::thread::sleep(EVERY);
            if !write() {
                tracing::warn!("pgo: the counters could not be written");
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(%e, "pgo: no thread to write the counters; only a normal exit writes them");
    }
}
