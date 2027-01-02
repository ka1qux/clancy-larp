//! Loops of the engine's own jobs in fewer steps: the same results in the bytes of the loops they stand in.
//!
//! In a full street the update of the world takes as long as the picture, and the frame waits for it. Its jobs spend their time in a few loops. Some of them
//! are changed here, each by itself, and only where the whole function around it is the one these were written for:
//!
//! * **Weights** ([`weights`], `CLANCY_NATIVE_JOB_WEIGHTS`): of triples of weights for a direction the best is picked. What does not change from triple to
//!   triple is not made again for each, and how many are below nought is counted by their signs.
//! * **Short lists and boxes** ([`world`], `CLANCY_NATIVE_JOB_LISTS`): lists of up to 32 records are sorted with the key in registers and no call for each
//!   comparison, and the box of a child further on is asked for while this one is added.
//! * **What is seen, and what is loaded** ([`visible`], `CLANCY_NATIVE_JOB_SEEN`): the object three records on is asked for, and two questions are not asked
//!   whose answer stands in the record.
//!
//! With `0` the engine's own loop runs, as it does on a processor without AVX2. (origin: NOTICE.md)
mod visible;
mod weights;
mod world;

/// # Safety
/// As [`super::install`].
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("fma") || !is_x86_feature_detected!("popcnt") {
        return Ok(());
    }
    // SAFETY: by contract.
    unsafe {
        put("CLANCY_NATIVE_JOB_WEIGHTS", "weights for a direction", || weights::place(base));
        put("CLANCY_NATIVE_JOB_LISTS", "short lists", || world::place_sort(base));
        put("CLANCY_NATIVE_JOB_LISTS", "boxes of children", || world::place_bounds(base));
        visible::install(base)
    }
}

/// One that stands alone: where it does not fit the engine's own stays, and the game starts.
fn put(switch: &str, what: &str, place: impl FnOnce() -> Result<(), String>) {
    if !super::stays_on(switch) {
        return tracing::info!("the engine: {what}: by its own loop ({switch})");
    }
    match place() {
        Ok(()) => tracing::info!("the engine: {what}: in fewer steps ({switch})"),
        Err(why) => tracing::warn!("the engine: {what}: by its own loop: {why}"),
    }
}

/// For the tests: the game's program laid out anew, or none on this PC.
#[cfg(test)]
fn program() -> Option<usize> {
    let file = super::title_code::player_copy()?;
    assert_eq!(blake3::hash(&file).to_hex().as_str(), crate::title::BUILD, "another build of the game");
    Some(super::title_exe::laid_out(&file))
}
