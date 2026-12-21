//! A made pipeline nobody asked for is let go, and a frame is presented,
//! one at a time, on NVIDIA's driver 610.74 under Windows.
//!
//! In that driver a present takes the lock of the driver's jobs and waits
//! for a shader's job; letting go the last reference of a pipeline takes
//! the shader's job first and then waits for that lock. When the two meet,
//! both wait for good and the game stands still. The workers that make
//! pipelines ahead let each one go that no draw asked for
//! (`crate::pipeline`, once its blob is on disk), at any moment of a frame.
//!
//! Only that pair is kept apart: pipelines are still made on all workers
//! at once, and a present waits for the end of one release at most. On any
//! other driver, card or system there is no lock at all. Presents made by
//! a library in our process's place (frame generation's own pacer) are not
//! seen here.
//!
//! `CLANCY_PRESENT_RELEASE_TURN`: `0` never, `1` on any driver, unset as
//! above.

use std::sync::{Mutex, OnceLock};

/// The driver with the fault, as `Host::nvidia_driver_version` gives it.
const FAULTY: u32 = 61_074;

/// The turn, where there is one.
static TURN: OnceLock<Turn> = OnceLock::new();

struct Turn(Option<Mutex<()>>);

impl Turn {
    fn new(taken: bool) -> Self {
        Self(taken.then(Mutex::default))
    }

    /// Runs `what` while nothing else runs under the turn.
    fn alone<R>(&self, what: impl FnOnce() -> R) -> R {
        let _alone = self.0.as_ref().map(|turn| turn.lock().unwrap_or_else(|e| e.into_inner()));
        what()
    }
}

/// Whether the turn is taken: `asked` by the switch, else on the faulty
/// driver (`None`: no NVIDIA card, or not under Windows).
fn wanted(asked: Option<bool>, driver: Option<u32>) -> bool {
    asked.unwrap_or(driver == Some(FAULTY))
}

fn turn() -> &'static Turn {
    TURN.get_or_init(|| {
        const SWITCH: &str = "CLANCY_PRESENT_RELEASE_TURN";
        let asked = std::env::var_os(SWITCH).filter(|v| !v.is_empty()).map(|_| clancy_core::switch::on(SWITCH));
        let driver = crate::host::host_if_initialized().and_then(|h| h.nvidia_driver_version());
        let taken = wanted(asked, driver);
        if taken {
            tracing::info!("present: pipelines nobody asked for are not let go during a present (NVIDIA's driver 610.74 stops for good when they are; {SWITCH}=0 turns this off)");
        }
        Turn::new(taken)
    })
}

/// A present of the swap chain.
pub(crate) fn present<R>(call: impl FnOnce() -> R) -> R {
    turn().alone(call)
}

/// Lets go a made pipeline that was never recorded into a list.
pub(crate) fn release<T>(made: T) {
    turn().alone(|| drop(made));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[test]
    fn only_the_faulty_driver_takes_turns_unasked() {
        for driver in [None, Some(61_073), Some(61_075), Some(58_157)] {
            assert!(!wanted(None, driver), "{driver:?}");
            assert!(wanted(Some(true), driver));
        }
        assert!(wanted(None, Some(61_074)));
        assert!(!wanted(Some(false), Some(61_074)));
    }

    /// Says when it is dropped.
    struct Pipeline(Arc<AtomicBool>);
    impl Drop for Pipeline {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_release_waits_for_the_present_under_way() {
        let turn = Arc::new(Turn::new(true));
        let gone = Arc::new(AtomicBool::new(false));
        let worker = turn.alone(|| {
            let (other, made) = (turn.clone(), Pipeline(gone.clone()));
            let worker = std::thread::spawn(move || other.alone(|| drop(made)));
            std::thread::sleep(Duration::from_millis(50));
            assert!(!gone.load(Ordering::SeqCst), "let go inside the present");
            worker
        });
        worker.join().unwrap();
        assert!(gone.load(Ordering::SeqCst));
    }

    #[test]
    fn without_a_turn_neither_waits() {
        let turn = Turn::new(false);
        let gone = Arc::new(AtomicBool::new(false));
        let made = Pipeline(gone.clone());
        turn.alone(|| turn.alone(|| drop(made)));
        assert!(gone.load(Ordering::SeqCst));
    }
}
