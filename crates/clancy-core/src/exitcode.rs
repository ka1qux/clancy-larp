//! The code the process ends with when its orderly exit is cut short.
//!
//! `std::process::exit` runs the title images' detach first (`clancy-loader`
//! `threads.rs`), whose watchdog ends the process if they do not come back in
//! time: with 1, whatever code was given. A run whose work is done and saved
//! before it leaves (a preload, `clancy-gpu` `pipeline/make.rs`) says here
//! which code it is to end with all the same.

use std::sync::atomic::{AtomicU32, Ordering};

static CODE: AtomicU32 = AtomicU32::new(1);

/// From now on a cut exit ends with `code`.
pub fn set_if_cut(code: u32) {
    CODE.store(code, Ordering::SeqCst);
}

/// The code a cut exit ends with: 1 unless [`set_if_cut`] said another. One
/// atomic load: called where the heap and every lock may be held by a thread
/// that ended.
pub fn if_cut() -> u32 {
    CODE.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cut_exit_is_a_failure_unless_said_otherwise() {
        assert_eq!(super::if_cut(), 1);
        super::set_if_cut(0);
        assert_eq!(super::if_cut(), 0);
    }
}
