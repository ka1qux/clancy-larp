//! Shared plumbing for every clancy crate and tool.
//!
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`logging`]: one tracing setup for all binaries.
//! * [`out`]: console lines that never panic when they cannot be written.
//! * [`runinfo`]: facts about the run that the log's summaries repeat.
//! * [`processors`]: the processors the process may run on, and whether
//!   they make a small processor.

pub mod config;
pub mod cpusets;
pub mod exitcode;
pub mod i18n;
pub mod lockboost;
pub mod logging;
pub mod out;
pub mod pad;
pub mod policy;
pub mod processors;
pub mod runinfo;
pub mod switch;

pub use config::{Config, StoreConfig};
pub use policy::{PolicyError, ensure_outside_repo};

/// The title's output size this run, where the settings file or the launch names one (set by
/// the runner before the GPU starts; unset where the title keeps its own).
pub static OUTPUT_SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

/// Native ultrawide output selected and verified by the runner before GPU startup.
pub static NATIVE_OUTPUT: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
