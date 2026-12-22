//! The title's stuck weather, build 1.0.2.1 only: the settings'
//! `weather_fix` row (`CLANCY_WEATHER_FIX`).
//!
//! The title picks each in-game day's weather from the active cycle of the
//! active season set (winter, spring, summer, autumn; two cycles each).
//! Three things of its own keep that schedule from being used, on the
//! consoles as here:
//!
//! 1. A timed weather hold is only cleared, once its end time is past, on
//!    the path of the weather update that runs with no weather forced
//!    (title+0x2371038: the test at +0x23710a0, the clear at +0x2371055).
//!    The update leaves before it while a type is forced or the weather is
//!    frozen, so an expired hold stays.
//! 2. Scripts force a weather type (missions, activities and menus do, on
//!    purpose) and some never let go of it.
//! 3. The season stays the first chapter's winter whatever the story's
//!    progress, and saves keep it, so the later seasons' weather (storms,
//!    heavy rain) never comes.
//!
//! One hook, at the entry of the title's weather update (+0x2370f50), on
//! the thread the title itself reads and writes this state on. About every
//! three seconds, while the option is on, it:
//!
//! - clears a hold the title's own test (+0x23710a0) says is past, writing
//!   what the title writes;
//! - lets go of a weather a script left forced or frozen, through the
//!   title's own release (+0x2370e70): one that is still on six in-game
//!   hours after a save, or that has been on for a whole in-game day. Never
//!   in a mission or under a mission's or cutscene's atmosphere
//!   ([`mission`]), whose time does not count either, and never while a
//!   timed transition or hold runs. A script that forces the same one again
//!   is still at work: nothing is let go of for a day then;
//! - asks for the season of the furthest story chapter reached through the
//!   title's own set-cycle-by-hash (+0x2370890) under the title's weather
//!   lock, as the title's callers at +0x4c39af0 do. Never one past that
//!   chapter's, and only forward (a later season is never taken back). Only
//!   once the same save, chapter and season have been seen for several looks
//!   of play with the clock running ([`Settled`]: while a save loads, the
//!   story and the season can be of two saves), only when first seen, after
//!   a load or a time skip or a new chapter, and never in a mission or while
//!   a script holds the weather or has since picked a season itself. The
//!   season before and after is said once a run.
//!
//! Since the saves made after it keep that season, the fix does nothing
//! before the saves of before it are copied, once for a data folder
//! ([`keep`]).
//!
//! The rain fix (`crate::rain`) runs from the same hook, right after the
//! title's update. The two write nothing in common: this one what the title
//! schedules, that one what the wet types among it are.
//!
//! Which weather a day gets stays the title's schedule. No title code is
//! changed but the hook's jump. The files written are the copy of the saves
//! and its record ([`keep`]), once; no save is edited. What the title's own
//! functions set here is state the title keeps in its saves as it keeps
//! any season or weather: a save made afterwards has the chapter's season.
//!
//! Before the hook is placed every address is compared with the operand of
//! an instruction of the title that uses it, and the hooked and called
//! functions with their first bytes; one difference, or another build,
//! places nothing. The title's tables behind pointers (the story flags, the
//! season sets and their cycles) are copied through the kernel
//! (`ReadProcessMemory` of our own process, which fails where a page is
//! gone, without a fault) and only the copies are looked at, with their
//! sizes capped.
//!
//! See `docs/weather.md`.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use clancy_loader::callhook::{self, Regs};

use crate::rain;

mod keep;

/// Whether the fix is on where the settings file and `CLANCY_WEATHER_FIX`
/// say nothing: `clancy_game::settings::WEATHER_FIX_ON`, the one place it
/// is decided. An `off` or an `on` in the file or the variable is kept to.
pub const DEFAULT_ON: bool = clancy_game::settings::WEATHER_FIX_ON;

/// The retail build these offsets are for (1.0.2.1, the BLAKE3 of the exe).
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// How often the hook looks (the weather update runs far more often).
const POLL: Duration = Duration::from_secs(3);
/// More in-game minutes than this between two looks: a save loaded or the
/// time skipped.
const JUMP_MINUTES: i64 = 15;
/// In-game minutes a forced weather may stay before it is taken for left
/// behind: a whole in-game day.
const STALE_PIN_MINUTES: i64 = 24 * 60;
/// In-game minutes a forced weather may stay after a save (six hours, some
/// twelve minutes of play). Players' logs of 1.x, with ten minutes and no
/// look at missions, had a script force the type it was let go of again, up
/// to six times in a row: the title saves while such a script goes on.
const SAVE_GRACE_MINUTES: i64 = 6 * 60;
/// In-game minutes nothing is let go of after a script has forced again what
/// was let go of: it is still at work.
const SCRIPT_ALIVE_MINUTES: i64 = 24 * 60;
/// Looks of play in a row that see the same save, chapter and season before
/// a season is asked for (three seconds each).
const SETTLED_LOOKS: u32 = 5;
/// Asks for a season the title did not take, before that chapter is left.
const MOST_ASKS: u32 = 8;

/// `CWeather::UpdateDynamic`: push rsi ; sub rsp, 0x50.
const WEATHER_UPDATE: usize = 0x237_0f50;
const WEATHER_UPDATE_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x50];
/// `hold_expired(clock: *const Clock) -> bool`: push rsi ; sub rsp, 0x40 ;
/// vmovups ymm0, [rcx]. True when a hold is set and its end is before the
/// clock with the weather's day and time offsets.
const HOLD_EXPIRED: usize = 0x237_10a0;
const HOLD_EXPIRED_ENTRY: [u8; 9] = [0x56, 0x48, 0x83, 0xec, 0x40, 0xc5, 0xfc, 0x10, 0x01];
/// `clear_forced_weather()`: sub rsp, 0x28 ; vxorps xmm1, xmm1, xmm1 ;
/// mov ecx, -1 ; mov r8b, 1 ; mov [forced type], -1 ; ... ; mov byte
/// [frozen], 0.
const CLEAR_FORCED: usize = 0x237_0e70;
const CLEAR_FORCED_ENTRY: [u8; 18] =
    [0x48, 0x83, 0xec, 0x28, 0xc5, 0xf0, 0x57, 0xc9, 0xb9, 0xff, 0xff, 0xff, 0xff, 0x41, 0xb0, 0x01, 0xc7, 0x05];
/// `set_cycle_by_hash(set: u32, cycle: u32)`: push rsi ; movzx r9d, word
/// [set count].
const SET_CYCLE_BY_HASH: usize = 0x237_0890;
const SET_CYCLE_BY_HASH_ENTRY: [u8; 5] = [0x56, 0x44, 0x0f, 0xb7, 0x0d];
/// The weather lock (recursive), its take and its release.
const WEATHER_LOCK: usize = 0xab4_5e60;
const LOCK: usize = 0x4b40;
const UNLOCK: usize = 0x4d9_dab0;

/// The weather type a timed transition heads for, -1 none.
pub(crate) const OVER_TYPE: usize = 0xab4_61b0;
/// The end of a timed hold, seconds since 1970 in game time, 0 none.
const HOLD_UNTIL: usize = 0xab4_61c8;
/// The weather type a script forced, -1 none.
pub(crate) const FORCED_TYPE: usize = 0xab4_61cc;
/// A byte: the weather frozen by a script.
const FROZEN: usize = 0xab4_61d0;
/// The type a scripted transition comes from, -1 none.
const TRANSITION_FROM: usize = 0xab4_61e8;
/// The season sets (24 bytes each: the hash, the cycles at +8, their count
/// at +0x10; a cycle is 40 bytes, the hash first), their count, and the
/// active set and cycle.
const SETS: usize = 0xab4_6538;
const SET_COUNT: usize = 0xab4_6540;
const ACTIVE_SET: usize = 0xab4_6548;
const ACTIVE_CYCLE: usize = 0xab4_654c;
/// The in-game clock: eight `i32` (weekday, day, month 0-11, year, hour,
/// minute, second, millisecond).
const CLOCK: usize = 0xab5_cdc0;
/// The story flags: the table's capacity (a power of two), the count used,
/// and its entries (12 bytes each, keyed by the flag's hash at `hash &
/// (capacity - 1)` and probed on, 0 empty; the title's lookup is +0x1ac6620).
const FLAGS_CAPACITY: usize = 0x9df_7a28;
const FLAGS_USED: usize = 0x9df_7a2c;
const FLAGS_ENTRIES: usize = 0x9df_7a30;
/// The flags' clear: every flag taken away (+0x3b26250: push r14 ; push
/// rsi ; push rdi ; push rbp ; push rbx). The session's end calls it (its
/// shutdown routine of mode 0x20, +0x3b26230, registered at +0x58a2b43),
/// and so does a script's native (+0x3ccf600, through +0x3ce9cc0).
const CLEAR_FLAGS: usize = 0x3b2_6250;
const CLEAR_FLAGS_PROLOGUE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// A byte: a script has said a mission is on (its native writes it,
/// +0x3e95de0).
const ON_MISSION: usize = 0x9e4_0e38;
/// The atmospheres missions and cutscenes put on: a pointer to their table,
/// whose word at +4 is how many are on; null before the first.
const ATMOSPHERES: usize = 0x856_e340;
const ATMOSPHERES_ON: usize = 4;

const SET_BYTES: usize = 0x18;
const CYCLE_BYTES: usize = 0x28;
const FLAG_BYTES: usize = 12;
const SEASONS: usize = 4;
const MAX_CYCLES: usize = 8;
/// The most slots a flag table is taken to have (512 were seen in game).
const MAX_FLAG_SLOTS: u32 = 65_536;

/// The season sets by their names' hashes, in the year's order.
const SEASON_HASHES: [u32; SEASONS] = [0x3eac_282a, 0x6a4f_dbc9, 0x91f6_d955, 0x6c51_f409];
const SEASON_NAMES: [&str; SEASONS] = ["winter", "spring", "summer", "autumn"];

/// The chapters, latest first: the story flag, the season set and its
/// cycle (by hash), and a name for the log.
const STORY: [(u32, u32, u32, &str); 5] = [
    (0x9817_5b29, 0x6c51_f409, 0xb0f3_4e0c, "autumn, cycle 0"),
    (0x47b0_3a5c, 0x91f6_d955, 0xe402_eeea, "summer, cycle 0"),
    (0x35c1_167e, 0x6a4f_dbc9, 0x6f9d_6d8a, "spring, cycle 1"),
    (0x63f7_f2eb, 0x6a4f_dbc9, 0x011c_fbc6, "spring, cycle 0"),
    (0x0161_2dbb, 0x3eac_282a, 0xd74c_17e3, "winter, cycle 1"),
];

/// The option's value (`crate::settings`).
static ON: AtomicBool = AtomicBool::new(DEFAULT_ON);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// How the hook stands: one of the `PLACED_*`.
static PLACED: AtomicU8 = AtomicU8::new(PLACED_NOT_ASKED);
pub(crate) const PLACED_NOT_ASKED: u8 = 0;
pub(crate) const PLACED_YES: u8 = 1;
const PLACED_OTHER_BUILD: u8 = 2;
const PLACED_DIFFERS: u8 = 3;
/// Game saves the title has committed in this run (`modules::xgamesave`).
static SAVES: AtomicU64 = AtomicU64::new(0);
/// Game saves the title has loaded in this run (`modules::xgamesave`), and
/// the times the story flags were cleared ([`CLEAR_FLAGS`]).
static LOADS: AtomicU64 = AtomicU64::new(0);
static CLEARS: AtomicU64 = AtomicU64::new(0);

static STATE: Mutex<State> = Mutex::new(State::new());

/// The routine that runs after the title's update returns there.
static AFTER: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Where the title's updates under way on this thread return to.
    static RETURNS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The option's value (`crate::settings`: the file, or `CLANCY_WEATHER_FIX`,
/// which wins); `None` is its default. A change in the menu holds from the
/// next look; a season already set stays.
pub fn set(on: Option<bool>) {
    ON.store(on.unwrap_or(DEFAULT_ON), Relaxed);
}

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// The option's line in the menu.
pub fn status() -> String {
    let placed = PLACED.load(Relaxed);
    let copying = if placed == PLACED_YES && on() { keep::status() } else { None };
    copying.unwrap_or_else(|| status_of(placed, on())).to_owned()
}

pub(crate) fn status_of(placed: u8, on: bool) -> &'static str {
    match (placed, on) {
        (PLACED_YES, true) => "active",
        (PLACED_YES, false) => "off",
        (PLACED_OTHER_BUILD, _) => "not for this game build (1.0.2.1 only)",
        (PLACED_DIFFERS, _) => "left out: the game's code is not as expected (see the log)",
        (_, true) => "on from the next start (its variable had it off at this one)",
        _ => "",
    }
}

/// The title has committed a save container of this name
/// (`modules::xgamesave`). Only the game's save slots count (`SARC...`),
/// not its profile and settings containers.
pub fn saved(container: &str) {
    if container.starts_with("SARC") {
        SAVES.fetch_add(1, Relaxed);
    }
}

/// The title has read a whole game save (`modules::xgamesave`): a load.
pub fn loaded(container: &str) {
    if container.starts_with("SARC") {
        LOADS.fetch_add(1, Relaxed);
    }
}

/// At the entry of the flags' clear.
unsafe extern "C" fn on_flags_cleared(_regs: *mut Regs) {
    CLEARS.fetch_add(1, Relaxed);
}

/// Hooks the weather update of the image (BLAKE3 `blake3_hex`, `size` bytes
/// at `base`) for the weather and the rain fix, if the image is the retail
/// build with every checked byte as expected: also where an option is off,
/// so that the menu turns it on and off while the title runs, but for one
/// that its variable turns off. One line in the log for each; on another
/// build nothing is read or written.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes; no title thread runs
/// yet.
pub unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    let asked = [!off_by("CLANCY_WEATHER_FIX"), !off_by("CLANCY_RAIN_FIX")];
    // SAFETY: the caller's promise.
    let [weather, rain] = unsafe { place(asked, blake3_hex, base, size) };
    if weather == PLACED_YES && on() {
        keep::begin();
    }
    PLACED.store(weather, Relaxed);
    rain::PLACED.store(rain, Relaxed);
}

/// Whether the variable `name` says off, as `crate::settings` reads it.
fn off_by(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| off_word(&v))
}

fn off_word(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
}

/// [`install`] with whether each fix is `asked` for (the weather's, the
/// rain's); how each stands after (one of the `PLACED_*`).
///
/// # Safety
/// As [`install`].
unsafe fn place(asked: [bool; 2], blake3_hex: &str, base: usize, size: usize) -> [u8; 2] {
    if asked == [false; 2] {
        tracing::info!("weather fix, rain fix: off (CLANCY_WEATHER_FIX=0, CLANCY_RAIN_FIX=0), nothing placed");
        return [PLACED_NOT_ASKED; 2];
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        tracing::info!("weather fix, rain fix: not for this game build (1.0.2.1 only), nothing placed");
        return asked.map(|a| if a { PLACED_OTHER_BUILD } else { PLACED_NOT_ASKED });
    }
    // SAFETY: the caller's image.
    let checked = unsafe {
        let shared = checks(base, size, &SHARED_USES, &SHARED_BYTES);
        let one = |asked: bool, uses: &[Use], bytes: &[Bytes]| {
            asked.then(|| shared.clone().and_then(|()| checks(base, size, uses, bytes)))
        };
        [one(asked[0], &USES, &ENTRIES), one(asked[1], &rain::USES, &rain::FIELDS)]
    };
    let hooked = if checked.iter().flatten().any(Result::is_ok) {
        BASE.store(base, Relaxed);
        callhook::after_stub(on_updated).and_then(|stub| {
            AFTER.store(stub, Relaxed);
            // SAFETY: the title's mapped code, its first bytes compared here
            // (whole instructions, position independent); no title thread
            // runs yet.
            unsafe { callhook::hook_entry(base + WEATHER_UPDATE, &WEATHER_UPDATE_PROLOGUE, on_update) }
        })
    } else {
        Ok(())
    };
    let hooked = hooked.map_err(|e| format!("the weather update not hooked: {e}"));
    // The weather fix's own: a story it can tell is the loaded save's.
    let checked = match checked {
        [Some(Ok(())), rain] if hooked.is_ok() => {
            // SAFETY: as the update's hook; its first bytes are in `ENTRIES`.
            let cleared = unsafe { callhook::hook_entry(base + CLEAR_FLAGS, &CLEAR_FLAGS_PROLOGUE, on_flags_cleared) };
            [Some(cleared.map_err(|e| format!("the story flags' clear not hooked: {e}"))), rain]
        }
        other => other,
    };
    let stands = |checked: Option<Result<(), String>>, name: &str, on: bool, what: &str| {
        let Some(checked) = checked else {
            tracing::info!("{name}: off (its variable), left out");
            return PLACED_NOT_ASKED;
        };
        match checked.and_then(|()| hooked.clone()) {
            Ok(()) => {
                tracing::info!(on, "{name}: for build 1.0.2.1: {what}; F10 turns it on and off");
                PLACED_YES
            }
            Err(why) => {
                tracing::warn!("{name}: left out: {why}");
                PLACED_DIFFERS
            }
        }
    };
    let [weather, rain] = checked;
    [
        stands(
            weather,
            "weather fix",
            on(),
            "expired weather holds, weather locks left behind, the season of the story's chapter",
        ),
        stands(rain, "rain fix", rain::on(), "wet weathers whose data has no rain get it, with their sky, outside missions"),
    ]
}

/// An instruction of the title that uses one of the addresses above: where
/// it is, its length, where its 32-bit displacement starts, its first
/// bytes, what the displacement must reach, and what it is.
pub(crate) type Use = (usize, usize, usize, &'static [u8], usize, &'static str);

/// Code at a place, its bytes, and what it is.
type Bytes = (usize, &'static [u8], &'static str);

/// What both fixes use: the hooked update, and how a mission is told.
const SHARED_USES: [Use; 4] = [
    (0x3e9_5de0, 6, 2, &[0x38, 0x0d], ON_MISSION, "the mission native's test"),
    (0x3e9_5de8, 6, 2, &[0x88, 0x0d], ON_MISSION, "the mission native's write"),
    (0x334_5fc5, 7, 3, &[0x48, 0x8b, 0x05], ATMOSPHERES, "an atmosphere lookup's table read"),
    (0x334_7025, 11, 3, &[0x48, 0xc7, 0x05], ATMOSPHERES, "the atmospheres' end's write"),
];
const SHARED_BYTES: [Bytes; 2] = [
    (WEATHER_UPDATE, &WEATHER_UPDATE_PROLOGUE, "the weather update"),
    // mov dword [rsi+4], 0, at the end of the atmospheres.
    (0x334_7004, &[0xc7, 0x46, 0x04, 0, 0, 0, 0], "the atmospheres' count"),
];

const USES: [Use; 27] = [
    (0x3b2_62e6, 6, 2, &[0x8b, 0x3d], FLAGS_CAPACITY, "the flags' clear's capacity read"),
    (0x3b2_6384, 6, 2, &[0x89, 0x05], FLAGS_USED, "the flags' clear's count write"),
    (0x3b2_6239, 5, 1, &[0xe8], CLEAR_FLAGS, "the session end's call of the flags' clear"),
    (0x3ce_9cc0, 5, 1, &[0xe9], CLEAR_FLAGS, "the native's way to the flags' clear"),
    (0x237_0f62, 7, 2, &[0x80, 0x3d], FROZEN, "the update's frozen test"),
    (0x237_0f9b, 7, 2, &[0x83, 0x3d], FORCED_TYPE, "the update's forced type test"),
    (0x237_0976, 6, 2, &[0x8b, 0x05], TRANSITION_FROM, "the scripted transition read"),
    (0x237_0fa8, 6, 2, &[0x8b, 0x05], ACTIVE_SET, "the update's active set read"),
    (0x237_0fae, 7, 3, &[0x48, 0x8b, 0x0d], SETS, "the update's season sets read"),
    (0x237_0fb5, 6, 2, &[0x8b, 0x15], ACTIVE_CYCLE, "the update's active cycle read"),
    (0x236_fb3c, 7, 3, &[0x0f, 0xb7, 0x15], SET_COUNT, "the season set count read"),
    (0x237_0891, 8, 4, &[0x44, 0x0f, 0xb7, 0x0d], SET_COUNT, "set-cycle-by-hash's set count read"),
    (0x237_089e, 7, 3, &[0x4c, 0x8b, 0x15], SETS, "set-cycle-by-hash's season sets read"),
    (0x237_1038, 8, 4, &[0xc5, 0xfc, 0x10, 0x05], CLOCK, "the update's clock read"),
    (0x237_104c, 5, 1, &[0xe8], HOLD_EXPIRED, "the update's expired hold test"),
    (0x237_1055, 10, 2, &[0xc7, 0x05], HOLD_UNTIL, "the update's expired hold clear"),
    (0x237_10df, 6, 2, &[0x8b, 0x35], HOLD_UNTIL, "the expired hold test's read"),
    (0x237_0e80, 10, 2, &[0xc7, 0x05], FORCED_TYPE, "the release's forced type write"),
    (0x237_0e8f, 7, 2, &[0xc6, 0x05], FROZEN, "the release's frozen write"),
    (0x237_1b69, 6, 2, &[0x8b, 0x0d], OVER_TYPE, "the timed transition's type read"),
    (0x1ac_662f, 7, 3, &[0x44, 0x8b, 0x05], FLAGS_CAPACITY, "the flag lookup's capacity read"),
    (0x1ac_6642, 7, 3, &[0x48, 0x8b, 0x05], FLAGS_ENTRIES, "the flag lookup's entries read"),
    (0x3b2_6d10, 6, 2, &[0xff, 0x05], FLAGS_USED, "the flag insert's count"),
    (0x4c3_9b00, 7, 3, &[0x48, 0x8d, 0x0d], WEATHER_LOCK, "the weather lock"),
    (0x4c3_9b07, 5, 1, &[0xe8], LOCK, "the lock call"),
    (0x4c3_9b46, 5, 1, &[0xe8], SET_CYCLE_BY_HASH, "the set-cycle-by-hash call"),
    // The unlock the title's caller leaves through (`jmp`).
    (0x4c3_9b59, 5, 1, &[0xe9], UNLOCK, "the unlock jump"),
];

/// The first bytes of the functions called, and what the release writes
/// (-1 and 0, as it is taken to).
const ENTRIES: [Bytes; 6] = [
    (CLEAR_FLAGS, &CLEAR_FLAGS_PROLOGUE, "the flags' clear"),
    (HOLD_EXPIRED, &HOLD_EXPIRED_ENTRY, "the expired hold test"),
    (CLEAR_FORCED, &CLEAR_FORCED_ENTRY, "the forced weather's release"),
    (SET_CYCLE_BY_HASH, &SET_CYCLE_BY_HASH_ENTRY, "set-cycle-by-hash"),
    (0x237_0e86, &[0xff; 4], "the release's forced type"),
    (0x237_0e95, &[0], "the release's frozen byte"),
];

/// Every address used, checked against the instructions of the title that
/// use it, and the code against its bytes.
///
/// # Safety
/// `size` bytes are mapped and readable at `base`.
unsafe fn checks(base: usize, size: usize, uses: &[Use], code: &[Bytes]) -> Result<(), String> {
    let bytes = |at: usize, len: usize| -> Option<&[u8]> {
        // SAFETY: inside the mapped image (checked against its size).
        (at.checked_add(len)? <= size).then(|| unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) })
    };
    for &(at, len, disp, op, want, what) in uses {
        let got = bytes(at, len).filter(|b| b.starts_with(op)).map(|b| {
            let d = i32::from_le_bytes([b[disp], b[disp + 1], b[disp + 2], b[disp + 3]]);
            (at as i64 + len as i64 + i64::from(d)) as usize
        });
        if got != Some(want) || want >= size {
            return Err(format!("{what} at title+{at:#x} does not reach title+{want:#x} ({got:x?})"));
        }
    }
    for &(at, expected, what) in code {
        if bytes(at, expected.len()) != Some(expected) {
            return Err(format!("{what} at title+{at:#x} is not as expected"));
        }
    }
    Ok(())
}

/// Whether a mission is on, or an atmosphere a mission or a cutscene put on:
/// the weather is theirs then. `known` keeps the atmospheres' table once it
/// was found readable (looked at through the kernel when it is another one
/// only); one that is not readable counts as theirs.
///
/// # Safety
/// The shared checks passed for the image at `base`; called on the thread
/// of the title's weather update.
pub(crate) unsafe fn mission(base: usize, known: &mut usize) -> bool {
    // SAFETY: checked globals of the image.
    let (on, table) = unsafe {
        (
            std::ptr::read_volatile((base + ON_MISSION) as *const u8) != 0,
            std::ptr::read_volatile((base + ATMOSPHERES) as *const usize),
        )
    };
    if on {
        return true;
    }
    if table == 0 {
        return false;
    }
    if table != *known {
        if !table.is_multiple_of(8) || !copy(table, &mut [0u8; 8]) {
            return true;
        }
        *known = table;
    }
    // SAFETY: the title's table, found readable; the title makes it once and
    // ends it with its session, when no weather is updated.
    unsafe { std::ptr::read_volatile((table + ATMOSPHERES_ON) as *const u32) != 0 }
}

/// The in-game clock as the title keeps it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Clock {
    weekday: i32,
    day: i32,
    /// 0 to 11.
    month: i32,
    year: i32,
    hour: i32,
    minute: i32,
    second: i32,
    ms: i32,
}

const _: () = assert!(size_of::<Clock>() == 32);

fn clock_valid(c: &Clock) -> bool {
    (0..12).contains(&c.month)
        && (1..=31).contains(&c.day)
        && (0..24).contains(&c.hour)
        && (0..60).contains(&c.minute)
        && (1901..2600).contains(&c.year)
}

/// Minutes that only grow with the clock, for comparing (31-day months).
fn clock_minutes(c: &Clock) -> i64 {
    (((i64::from(c.year) * 12 + i64::from(c.month)) * 31 + i64::from(c.day)) * 1440)
        + i64::from(c.hour) * 60
        + i64::from(c.minute)
}

/// Copies `out.len()` bytes at `addr` of our own process, through the
/// kernel: false, with no fault, where they are not all readable.
#[cfg(windows)]
pub(crate) fn copy(addr: usize, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if addr == 0 || out.is_empty() || addr.checked_add(out.len()).is_none() {
        return false;
    }
    let mut done = 0;
    // SAFETY: the destination is `out`; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as _, out.as_mut_ptr().cast(), out.len(), &mut done) };
    ok != 0 && done == out.len()
}

#[cfg(not(windows))]
pub(crate) fn copy(_addr: usize, _out: &mut [u8]) -> bool {
    false
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Why a look at the title's tables came to nothing.
#[derive(Debug, PartialEq, Eq)]
enum Skip {
    /// Not loaded yet, being replaced, or not readable just now: look again.
    NotNow,
    /// Not the tables this was written for: leave the title alone for good.
    Differs(&'static str),
}

/// Whether `hash` is in the flag table copied to `table` (`capacity`
/// entries of 12 bytes), probed as the title probes it.
fn flag_set(table: &[u8], capacity: u32, hash: u32) -> bool {
    let mask = capacity - 1;
    let mut slot = hash & mask;
    for _ in 0..capacity {
        let key = u32_at(table, slot as usize * FLAG_BYTES);
        if key == 0 {
            return false;
        }
        if key == hash {
            return true;
        }
        slot = (slot + 1) & mask;
    }
    false
}

/// The index into [`STORY`] of the furthest chapter whose flag is set,
/// `STORY.len()` with none, from the flag table's header and `read`, which
/// copies the title's memory. `buf` is kept between looks.
fn story_step(
    capacity: u32,
    used: u32,
    entries: usize,
    buf: &mut Vec<u8>,
    read: &dyn Fn(usize, &mut [u8]) -> bool,
) -> Result<usize, Skip> {
    if capacity == 0 || entries == 0 {
        return Ok(STORY.len());
    }
    // A header that is being replaced (a save loading) or is not a table's:
    // nothing is read by it.
    if !capacity.is_power_of_two() || capacity > MAX_FLAG_SLOTS || used > capacity {
        return Err(Skip::NotNow);
    }
    buf.resize(capacity as usize * FLAG_BYTES, 0);
    if !read(entries, buf) {
        return Err(Skip::NotNow);
    }
    Ok(STORY.iter().position(|c| flag_set(buf, capacity, c.0)).unwrap_or(STORY.len()))
}

/// The season sets as the title has them loaded: each set's hash and its
/// cycles' hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seasons {
    sets: [(u32, [u32; MAX_CYCLES], usize); SEASONS],
}

impl Seasons {
    /// Copies and checks the title's sets (`count` of them at `sets`):
    /// four, each a season known by its hash, each with one to eight cycles.
    fn read(sets: usize, count: u16, read: &dyn Fn(usize, &mut [u8]) -> bool) -> Result<Self, Skip> {
        if count == 0 || sets == 0 {
            return Err(Skip::NotNow);
        }
        if usize::from(count) != SEASONS {
            return Err(Skip::Differs("the season sets are not four"));
        }
        let mut raw = [0u8; SEASONS * SET_BYTES];
        if !read(sets, &mut raw) {
            return Err(Skip::NotNow);
        }
        let mut out = Seasons { sets: [(0, [0; MAX_CYCLES], 0); SEASONS] };
        for (s, set) in raw.chunks_exact(SET_BYTES).enumerate() {
            let hash = u32_at(set, 0);
            let cycles = u64::from_le_bytes(set[8..16].try_into().unwrap_or_default()) as usize;
            let n = usize::from(u16::from_le_bytes([set[0x10], set[0x11]]));
            if !SEASON_HASHES.contains(&hash) {
                return Err(Skip::Differs("a season set is not one of the four known"));
            }
            if n == 0 || n > MAX_CYCLES {
                return Err(Skip::Differs("a season set's cycle count is not 1 to 8"));
            }
            let mut copied = [0u8; MAX_CYCLES * CYCLE_BYTES];
            let copied = &mut copied[..n * CYCLE_BYTES];
            if !read(cycles, copied) {
                return Err(Skip::NotNow);
            }
            out.sets[s].0 = hash;
            out.sets[s].2 = n;
            for (i, cycle) in copied.chunks_exact(CYCLE_BYTES).enumerate() {
                out.sets[s].1[i] = u32_at(cycle, 0);
            }
        }
        Ok(out)
    }

    /// Whether `[set, cycle]` are indices of a set and one of its cycles.
    fn has(&self, at: [u32; 2]) -> bool {
        self.sets.get(at[0] as usize).is_some_and(|s| (at[1] as usize) < s.2)
    }

    /// The indices of the set and cycle with these hashes.
    fn find(&self, set: u32, cycle: u32) -> Option<[u32; 2]> {
        let s = self.sets.iter().position(|s| s.0 == set)?;
        let c = self.sets[s].1[..self.sets[s].2].iter().position(|&h| h == cycle)?;
        Some([s as u32, c as u32])
    }

    /// How far on in the year `[set, cycle]` is: the season's place, then
    /// the cycle's.
    /// The season of `[set, cycle]`, its place in the year, whatever its cycle.
    fn season(&self, at: [u32; 2]) -> Option<usize> {
        self.rank(at).map(|r| r / MAX_CYCLES)
    }

    fn rank(&self, at: [u32; 2]) -> Option<usize> {
        if !self.has(at) {
            return None;
        }
        let season = SEASON_HASHES.iter().position(|&h| h == self.sets[at[0] as usize].0)?;
        Some(season * MAX_CYCLES + at[1] as usize)
    }

    /// A set and cycle for the log.
    fn name(&self, at: [u32; 2]) -> String {
        let season = self
            .sets
            .get(at[0] as usize)
            .and_then(|s| SEASON_HASHES.iter().position(|&h| h == s.0))
            .map_or("unknown", |i| SEASON_NAMES[i]);
        format!("{season}, cycle {}", at[1])
    }

    /// The season of chapter `step` of [`STORY`] if it is later in the year
    /// than the `active` one: `Ok(None)` with no chapter yet, or the title
    /// already there or further on.
    fn ahead(&self, step: usize, active: [u32; 2]) -> Result<Option<[u32; 2]>, Skip> {
        let Some(&(_, set, cycle, _)) = STORY.get(step) else { return Ok(None) };
        let want = self.find(set, cycle).ok_or(Skip::Differs("a chapter's season is not in the season sets"))?;
        let now = self.rank(active).ok_or(Skip::NotNow)?;
        Ok(self.rank(want).filter(|&r| r > now).map(|_| want))
    }
}

/// The type that stands for a weather a script froze without forcing one.
const FROZEN_ALONE: i32 = i32::MAX;

/// Whether what a look sees is one save being played: the story flags'
/// table, the chapter and the season the same, with the clock going forward
/// a little at a time and no mission on, [`SETTLED_LOOKS`] looks in a row.
/// While a save loads (or a new game starts over an old one), the story can
/// still be the last save's and the season the next one's: a season asked
/// for then would be one the story of that save has not reached, for good.
#[derive(Debug, Default)]
struct Settled {
    seen: Option<(usize, [u32; 2], usize, u32, u32)>,
    minutes: i64,
    looks: u32,
}

impl Settled {
    /// One look: `story` the chapter, the flag table, its capacity and the
    /// flags in it.
    fn look(&mut self, minutes: i64, active: [u32; 2], story: (usize, usize, u32, u32), busy: bool) -> bool {
        let now = Some((story.0, active, story.1, story.2, story.3));
        let since = minutes - self.minutes;
        self.minutes = minutes;
        if busy || self.seen != now || !(0..=JUMP_MINUTES).contains(&since) {
            self.seen = now;
            self.looks = 0;
        } else if since > 0 {
            // (No minute gone: the title is paused, or loading.)
            self.looks = self.looks.saturating_add(1);
        }
        self.looks >= SETTLED_LOOKS
    }
}

/// Whether the story flags are the loaded save's own, from the loads and the
/// flags' clears seen. The title fills the flags from a save as it loads it;
/// if it did not clear them before, a save of an early chapter loaded after
/// one of a later chapter would show the later one's, and the season asked
/// for would be one its story has not reached. So after a load the story is
/// trusted only at the run's first load or where the flags were cleared
/// since the load before, and a clear with no load (a new game) leaves flags
/// of the game begun. A game that goes back with no load and no clear seen
/// (an earlier date or season, many flags fewer: a new game or a load not
/// counted) counts as a load with no clear. Only outside missions and
/// cutscenes, and against the last look outside them: those set the hour back,
/// repeat checkpoints and pick a season of their own. Nor the hour alone, nor
/// a cycle of the same season.
#[derive(Debug)]
struct Story {
    seen: (u64, u64),
    /// The clears counted at the last load, or at the last look of a save
    /// in play.
    in_play: Option<u64>,
    /// Where the last look found the game: its clock, its season's place in
    /// the year and its flags.
    was: Option<Where>,
    trusted: bool,
    /// What made the game go back, for the log.
    why: Option<&'static str>,
}

/// Where a look finds the game ([`Story`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Where {
    /// The clock (`clock_minutes`): only its date counts.
    minutes: i64,
    /// The season (not its cycle).
    season: Option<usize>,
    flags: u32,
    /// A mission or a cutscene has the weather.
    busy: bool,
}

/// Flags fewer than at the look before that are not taken for a new game:
/// scripts take a few away as they go.
const FLAGS_GONE: u32 = 8;

impl Where {
    /// What makes `self` earlier in a story than `was`, if anything.
    fn behind(&self, was: &Where) -> Option<&'static str> {
        if self.minutes.div_euclid(24 * 60) < was.minutes.div_euclid(24 * 60) {
            Some("an earlier date")
        } else if matches!((self.season, was.season), (Some(now), Some(then)) if now < then) {
            Some("an earlier season")
        } else if self.flags.saturating_add(FLAGS_GONE) < was.flags {
            Some("story flags fewer")
        } else {
            None
        }
    }
}

impl Story {
    const fn new() -> Self {
        Self { seen: (0, 0), in_play: None, was: None, trusted: true, why: None }
    }

    /// One look: the loads and clears counted so far, and where the game is.
    /// Whether the game was loaded (or went back) since the last look, and
    /// whether the flags are trusted.
    fn look(&mut self, loads: u64, clears: u64, now: Where) -> (bool, bool) {
        let cleared = clears != self.seen.1;
        let why = (!cleared && !now.busy && loads == self.seen.0).then(|| self.was.and_then(|was| now.behind(&was))).flatten();
        let back = why.is_some();
        let load = loads != self.seen.0 || back;
        if load || cleared {
            // Another story from here: nothing to compare it with.
            self.was = None;
        }
        self.why = why;
        if load {
            self.trusted = !back && self.in_play.is_none_or(|before| clears > before);
            // From the next load on, a clear since this one is needed.
            self.in_play = Some(clears);
        } else if cleared {
            self.trusted = true;
        }
        self.seen = (loads, clears);
        if !now.busy {
            self.was = Some(now);
        }
        (load, self.trusted)
    }

    fn in_play(&mut self) {
        self.in_play = Some(self.seen.1);
    }
}

/// [`Story::look`], and what it starts over. A load: all seen of the save
/// before is of no use. A clear (with no load too): the save must settle
/// again, for the clear is counted as it begins, and a look on another
/// thread meanwhile could still read the flags it is taking away.
fn look_at_story(story: &mut Story, session: &mut Session, settled: &mut Settled, loads: u64, clears: u64, now: Where) -> (bool, bool) {
    let cleared = clears != story.seen.1;
    let (load, trusted) = story.look(loads, clears, now);
    if load {
        *session = Session::new();
    }
    if load || cleared {
        *settled = Settled::default();
    }
    (load, trusted)
}

/// What one look sees, for [`Session::decide`].
#[derive(Clone, Copy, Debug)]
struct Seen {
    clock: Clock,
    /// The title's set and cycle, and the chapter's where it is further on.
    active: [u32; 2],
    want: Option<[u32; 2]>,
    /// The chapter (an index into [`STORY`]).
    step: usize,
    /// The type a script forced, [`FROZEN_ALONE`], or -1 none.
    pin: i32,
    /// A timed transition or hold running.
    held: bool,
    /// The weather frozen by a script.
    frozen: bool,
    /// A mission or a cutscene has the weather ([`mission`]).
    busy: bool,
    /// [`Settled`].
    settled: bool,
    /// The game saves committed so far.
    saves: i64,
}

/// What the hook remembers between its looks.
#[derive(Debug)]
struct Session {
    have_last: bool,
    /// A season is to be asked for once nothing holds the weather.
    pending: bool,
    have_active: bool,
    /// The last look was of a save that had settled.
    settled: bool,
    step: usize,
    last_active: [u32; 2],
    /// The season last asked for and taken.
    written: [u32; 2],
    last_minutes: i64,
    pin_since: i64,
    saved_at: i64,
    last_save: i64,
    pin: i32,
    /// The forced weather last let go of, and when.
    let_go: Option<(i32, i64)>,
    /// Until when a script is taken to be at work ([`SCRIPT_ALIVE_MINUTES`]).
    script_until: i64,
}

/// What a look decides.
#[derive(Debug, PartialEq, Eq)]
struct Decision {
    /// Let go of the forced weather, and why.
    release_pin: Option<&'static str>,
    /// Ask for this set and cycle (indices), named for the log.
    set_season: Option<([u32; 2], &'static str)>,
}

impl Session {
    const fn new() -> Self {
        Self {
            have_last: false,
            pending: false,
            have_active: false,
            settled: false,
            step: usize::MAX,
            last_active: [0; 2],
            written: [u32::MAX; 2],
            last_minutes: 0,
            pin_since: 0,
            saved_at: -1,
            last_save: -1,
            pin: -1,
            let_go: None,
            script_until: i64::MIN,
        }
    }

    /// What to do about one look.
    fn decide(&mut self, seen: &Seen) -> Decision {
        let &Seen { ref clock, active, want, step, mut pin, held, frozen, busy, settled, saves } = seen;
        let minutes = clock_minutes(clock);
        let jumped = self.have_last && (minutes < self.last_minutes || minutes - self.last_minutes > JUMP_MINUTES);
        let changed = self.have_active && active != self.last_active;
        let ours = active == self.written;
        if !self.have_last || jumped || step != self.step {
            // First sight, a save loaded or the time skipped, or a new chapter.
            self.pending = true;
        } else if changed && !ours && self.settled {
            // A script picked this season on purpose: left until the next
            // load or chapter. (Before the save had settled it is the
            // load's own.)
            self.pending = false;
        }
        self.settled = settled;
        self.have_last = true;
        self.last_minutes = minutes;
        self.step = step;
        self.have_active = true;
        self.last_active = active;

        let saved = self.last_save >= 0 && saves > self.last_save;
        if saves > self.last_save {
            self.last_save = saves;
        }
        if jumped {
            (self.let_go, self.script_until) = (None, i64::MIN);
        }
        let mut release_pin = None;
        if pin < 0 || held || busy {
            // (A mission's own: its time does not count, nor its saves.)
            self.pin = -1;
        } else if pin != self.pin || jumped {
            if self.let_go.is_some_and(|(p, at)| p == pin && minutes - at <= SCRIPT_ALIVE_MINUTES) {
                self.script_until = minutes + SCRIPT_ALIVE_MINUTES;
            }
            self.pin = pin;
            self.pin_since = minutes;
            self.saved_at = if saved && !jumped { minutes } else { -1 };
        } else {
            if saved && self.saved_at < 0 {
                // A save while this weather is forced: no mission owns it.
                self.saved_at = minutes;
            }
            let why = if self.saved_at >= 0 && minutes - self.saved_at >= SAVE_GRACE_MINUTES {
                Some("still on after a save")
            } else if minutes - self.pin_since >= STALE_PIN_MINUTES {
                Some("on for a whole in-game day")
            } else {
                None
            };
            if let Some(why) = why.filter(|_| minutes >= self.script_until) {
                release_pin = Some(why);
                self.let_go = Some((pin, minutes));
                self.pin = -1;
                pin = -1;
            }
        }

        let mut set_season = None;
        if self.pending {
            match want {
                // (Of a save still loading, neither says anything yet.)
                _ if !settled => {}
                None => self.pending = false,
                Some(w) if w == active => self.pending = false,
                Some(w) if pin < 0 && !held && !frozen && !busy => set_season = Some((w, STORY[step].3)),
                // A script or a mission has the weather: wait.
                Some(_) => {}
            }
        }
        Decision { release_pin, set_season }
    }
}

struct State {
    session: Session,
    next: Option<Instant>,
    /// The title's tables were not the ones expected: nothing more is done.
    idle: bool,
    /// Asks the title did not take.
    failed: u32,
    flags: Vec<u8>,
    settled: Settled,
    /// The atmospheres' table ([`mission`]).
    atmospheres: usize,
    /// The season was said in the log, as it was and as it is.
    season_said: bool,
    story: Story,
    /// A story not trusted was said in the log.
    untrusted_said: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            session: Session::new(),
            next: None,
            idle: false,
            failed: 0,
            flags: Vec::new(),
            settled: Settled { seen: None, minutes: 0, looks: 0 },
            story: Story::new(),
            untrusted_said: false,
            atmospheres: 0,
            season_said: false,
        }
    }
}

/// A global of the title's image.
///
/// # Safety
/// The hook is placed (`checks` passed, [`BASE`] set); `rva` is one of the
/// checked globals.
unsafe fn at<T: Copy>(rva: usize) -> T {
    // SAFETY: the caller's promise.
    unsafe { std::ptr::read_volatile((BASE.load(Relaxed) + rva) as *const T) }
}

/// At the entry of the title's weather update: the weather fix's look, and
/// the return taken where the rain fix is to follow the update.
unsafe extern "C" fn on_update(regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    let test = rain::held::wanted() && rain::PLACED.load(Relaxed) == PLACED_YES;
    let began = test.then(Instant::now);
    if test {
        // SAFETY: the hook is placed and the rain's checks passed; the
        // title's weather thread, at its update's entry.
        unsafe { rain::held::before(base) };
    }
    // Never before the saves of before it are copied: the season it sets
    // goes into the next ones, for good.
    if on() && PLACED.load(Relaxed) == PLACED_YES && keep::begin() {
        look_now();
    }
    if rain::wanted() {
        // SAFETY: `callhook`'s saved registers, with the return's slot.
        let regs = unsafe { &mut *regs };
        RETURNS.with(|r| r.borrow_mut().push(regs.ret));
        regs.ret = AFTER.load(Relaxed) as u64;
    }
    if let Some(began) = began {
        rain::held::took(began.elapsed());
    }
}

/// The title's weather update has run, for the rain fix.
unsafe extern "C" fn on_updated(_rax: u64, slot: *mut u64) {
    let Some(ret) = RETURNS.with(|r| r.borrow_mut().pop()) else {
        crate::hook_return_lost("the weather update hook (rain)");
    };
    // SAFETY: the stub's slot for the return address.
    unsafe { *slot = ret };
    let began = rain::held::wanted().then(Instant::now);
    // SAFETY: the return is only taken with the rain's checks passed; the
    // title's weather thread, right after its update.
    unsafe { rain::updated(BASE.load(Relaxed)) };
    if let Some(began) = began {
        rain::held::took(began.elapsed());
    }
}

fn look_now() {
    // The update's own thread only; a second one would find it taken.
    let Ok(mut state) = STATE.try_lock() else { return };
    let now = Instant::now();
    if state.idle || state.next.is_some_and(|next| now < next) {
        return;
    }
    state.next = Some(now + POLL);
    // SAFETY: the hook is placed, on the thread that runs the title's
    // weather update.
    unsafe { look(&mut state) };
}

/// One look at the title's weather, and what the fix does about it.
///
/// # Safety
/// The hook is placed; called at the entry of the title's weather update,
/// on its thread.
unsafe fn look(state: &mut State) {
    let base = BASE.load(Relaxed);
    // SAFETY (the reads below): checked globals of the image.
    let clock = unsafe { at::<Clock>(CLOCK) };
    if !clock_valid(&clock) {
        return;
    }
    let date = format!("{}-{:02}-{:02} {:02}:{:02}", clock.year, clock.month + 1, clock.day, clock.hour, clock.minute);
    let mut hold = unsafe { at::<i32>(HOLD_UNTIL) };
    if hold > 0 {
        // SAFETY: the title's own test (its first bytes checked), which
        // only reads the clock it is given and the weather's offsets, as
        // the update calls it a little further on.
        let expired = unsafe {
            let hold_expired: unsafe extern "system" fn(*const Clock) -> u8 = std::mem::transmute(base + HOLD_EXPIRED);
            hold_expired(&clock) != 0
        };
        if expired {
            // SAFETY: the title's own write (+0x2371055), on its thread.
            unsafe { std::ptr::write_volatile((base + HOLD_UNTIL) as *mut i32, 0) };
            hold = 0;
            tracing::info!(%date, "weather fix: cleared an expired weather hold");
        }
    }
    let (forced, frozen, over, from) = unsafe {
        (at::<i32>(FORCED_TYPE), at::<u8>(FROZEN) != 0, at::<i32>(OVER_TYPE), at::<i32>(TRANSITION_FROM))
    };
    let active = unsafe { [at::<u32>(ACTIVE_SET), at::<u32>(ACTIVE_CYCLE)] };
    let (capacity, used, entries) =
        unsafe { (at::<u32>(FLAGS_CAPACITY), at::<u32>(FLAGS_USED), at::<usize>(FLAGS_ENTRIES)) };
    let (sets, set_count) = unsafe { (at::<usize>(SETS), at::<u16>(SET_COUNT)) };

    let tables = story_step(capacity, used, entries, &mut state.flags, &copy).and_then(|step| {
        let seasons = Seasons::read(sets, set_count, &copy)?;
        Ok((step, seasons.ahead(step, active)?, seasons))
    });
    let (step, mut want, seasons) = match tables {
        Ok(found) => found,
        Err(Skip::NotNow) => return,
        Err(Skip::Differs(why)) => {
            state.idle = true;
            tracing::warn!("weather fix: {why}; the title's weather is left as it is");
            return;
        }
    };

    // A timed transition or hold, or a scripted transition, under way.
    let held = over >= 0 || hold != 0 || from != -1;
    // SAFETY: the hook is placed, the title's weather thread.
    let busy = unsafe { mission(base, &mut state.atmospheres) };
    let (loads, clears) = (LOADS.load(Relaxed), CLEARS.load(Relaxed));
    let season = seasons.season(active);
    let now = Where { minutes: clock_minutes(&clock), season, flags: used, busy };
    let (load, trusted) = look_at_story(&mut state.story, &mut state.session, &mut state.settled, loads, clears, now);
    if let Some(why) = state.story.why {
        tracing::warn!(%date, why, loads, clears, "weather fix: the game went back with no load or clear seen; taken for a load");
    }
    if load {
        state.season_said = false;
    }
    let settled = state.settled.look(clock_minutes(&clock), active, (step, entries, capacity, used), busy);
    if settled {
        state.story.in_play();
    }
    if !trusted {
        want = None;
        if settled && !state.untrusted_said {
            state.untrusted_said = true;
            tracing::warn!(
                %date,
                loads,
                clears,
                "weather fix: this save's story flags were not seen cleared before it loaded; its season is left as it is"
            );
        }
    }
    let pin = match forced {
        0.. => forced,
        _ if frozen => FROZEN_ALONE,
        _ => -1,
    };
    let saves = SAVES.load(Relaxed).min(i64::MAX as u64) as i64;
    let seen = Seen { clock, active, want, step, pin, held, frozen, busy, settled, saves };
    let decision = state.session.decide(&seen);
    if settled && trusted && want.is_none() && !state.season_said {
        state.season_said = true;
        let story = STORY.get(step).map_or("no chapter yet", |c| c.3);
        tracing::info!(
            %date,
            before = %seasons.name(active),
            after = "the same",
            story,
            loads,
            clears,
            "weather fix: the save's season, already where the story is or further on"
        );
    }

    if let Some(why) = decision.release_pin {
        // SAFETY: the title's lock and its own release (first bytes
        // checked), on the thread of its weather update.
        unsafe {
            locked(base, || {
                let clear: unsafe extern "system" fn() = std::mem::transmute(base + CLEAR_FORCED);
                clear();
            });
        }
        tracing::info!(%date, forced, frozen, why, "weather fix: let go of a weather lock a script left behind");
    }
    if let Some((want, name)) = decision.set_season {
        let (set, cycle) = (STORY[step].1, STORY[step].2);
        // SAFETY: the title's lock and set-cycle-by-hash (checked), called
        // with the arguments its own callers pass, on the thread of its
        // weather update.
        unsafe {
            locked(base, || {
                let set_by_hash: unsafe extern "system" fn(u32, u32) = std::mem::transmute(base + SET_CYCLE_BY_HASH);
                set_by_hash(set, cycle);
            });
        }
        // SAFETY: as the reads above.
        let now = unsafe { [at::<u32>(ACTIVE_SET), at::<u32>(ACTIVE_CYCLE)] };
        if now == want {
            state.failed = 0;
            state.session.pending = false;
            state.session.written = want;
            state.session.last_active = want;
            state.season_said = true;
            tracing::info!(
                %date,
                before = %seasons.name(active),
                after = %seasons.name(now),
                story = name,
                loads,
                clears,
                "weather fix: the season set to the story's; saves made from here on have it"
            );
        } else {
            state.failed += 1;
            if state.failed >= MOST_ASKS {
                state.failed = 0;
                state.session.pending = false;
                tracing::warn!("weather fix: the title did not take the season {name}; left as it is");
            }
        }
    }
}

/// Runs `inside` with the title's weather lock held.
///
/// # Safety
/// The hook is placed (`base` the checked image), on a title thread.
unsafe fn locked(base: usize, inside: impl FnOnce()) {
    // SAFETY: the title's lock and unlock (checked in `checks`), as its
    // callers at +0x4c39af0 use them; the lock is recursive.
    unsafe {
        let lock: unsafe extern "system" fn(usize) = std::mem::transmute(base + LOCK);
        let unlock: unsafe extern "system" fn(usize) = std::mem::transmute(base + UNLOCK);
        lock(base + WEATHER_LOCK);
        inside();
        unlock(base + WEATHER_LOCK);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    impl Session {
        /// A look in free roam, of a save that has settled.
        #[allow(clippy::too_many_arguments)]
        fn free(
            &mut self,
            clock: &Clock,
            active: [u32; 2],
            want: Option<[u32; 2]>,
            step: usize,
            pin: i32,
            held: bool,
            frozen: bool,
            saves: i64,
        ) -> Decision {
            let clock = *clock;
            self.decide(&Seen { clock, active, want, step, pin, held, frozen, busy: false, settled: true, saves })
        }
    }

    fn mk_clock(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> Clock {
        Clock { weekday: 0, day, month, year, hour, minute, second: 0, ms: 0 }
    }

    /// A flag table of `capacity` slots with `keys` put where the title
    /// probes for them.
    fn flag_table(capacity: u32, keys: &[u32]) -> Vec<u8> {
        let mut table = vec![0u8; capacity as usize * FLAG_BYTES];
        for &key in keys {
            let mut slot = key & (capacity - 1);
            while u32_at(&table, slot as usize * FLAG_BYTES) != 0 {
                slot = (slot + 1) & (capacity - 1);
            }
            table[slot as usize * FLAG_BYTES..][..4].copy_from_slice(&key.to_le_bytes());
        }
        table
    }

    /// Memory for the tests: blocks by address; a read outside one fails,
    /// as the kernel's does.
    struct Memory(Vec<(usize, Vec<u8>)>);

    impl Memory {
        fn read(&self, addr: usize, out: &mut [u8]) -> bool {
            self.0.iter().any(|(at, bytes)| {
                let Some(from) = addr.checked_sub(*at) else { return false };
                let Some(src) = bytes.get(from..from + out.len()) else { return false };
                out.copy_from_slice(src);
                true
            })
        }
    }

    const SETS_AT: usize = 0x1000;

    /// The title's sets as loaded: every season with two cycles, the
    /// chapters' cycles where [`STORY`] has them, at `SETS_AT`.
    fn title_sets() -> Memory {
        let cycles: [[u32; 2]; SEASONS] =
            [[0x1111_0000, 0xd74c_17e3], [0x011c_fbc6, 0x6f9d_6d8a], [0xe402_eeea, 0x2222_0001], [0xb0f3_4e0c, 0x3333_0001]];
        let mut sets = vec![0u8; SEASONS * SET_BYTES];
        let mut blocks = Vec::new();
        for s in 0..SEASONS {
            let at = 0x2000 + s * 0x100;
            let set = &mut sets[s * SET_BYTES..][..SET_BYTES];
            set[..4].copy_from_slice(&SEASON_HASHES[s].to_le_bytes());
            set[8..16].copy_from_slice(&(at as u64).to_le_bytes());
            set[0x10..0x12].copy_from_slice(&2u16.to_le_bytes());
            let mut block = vec![0u8; 2 * CYCLE_BYTES];
            for (i, hash) in cycles[s].iter().enumerate() {
                block[i * CYCLE_BYTES..][..4].copy_from_slice(&hash.to_le_bytes());
            }
            blocks.push((at, block));
        }
        blocks.push((SETS_AT, sets));
        Memory(blocks)
    }

    fn seasons() -> Seasons {
        let memory = title_sets();
        Seasons::read(SETS_AT, 4, &|a, o| memory.read(a, o)).expect("the title's sets")
    }

    #[test]
    fn a_flag_is_found_where_the_title_probes_for_it() {
        // 0x0161_2dbb & 15 = 11; its slot taken, it is one further on.
        let table = flag_table(16, &[0x1000_000b, 0x0161_2dbb]);
        assert_eq!(u32_at(&table, 12 * FLAG_BYTES), 0x0161_2dbb);
        assert!(flag_set(&table, 16, 0x0161_2dbb));
        assert!(flag_set(&table, 16, 0x1000_000b));
        assert!(!flag_set(&table, 16, 0x9817_5b29));
        // A full table without the flag ends the probe.
        let full = flag_table(4, &[1, 2, 3, 4]);
        assert!(!flag_set(&full, 4, 0x9817_5b29));
    }

    #[test]
    fn the_furthest_chapter_whose_flag_is_set_is_the_step() {
        let table = flag_table(512, &[0x0161_2dbb, 0x63f7_f2eb, 0x47b0_3a5c, 0xdead_beef]);
        let memory = Memory(vec![(0x5000, table)]);
        let read = |a: usize, o: &mut [u8]| memory.read(a, o);
        let mut buf = Vec::new();
        // Summer is the furthest of the three set.
        assert_eq!(story_step(512, 4, 0x5000, &mut buf, &read), Ok(1));
        // No table yet: no chapter, the title's weather as it is.
        assert_eq!(story_step(0, 0, 0, &mut buf, &read), Ok(STORY.len()));
        assert_eq!(story_step(512, 0, 0, &mut buf, &read), Ok(STORY.len()));
    }

    #[test]
    fn a_flag_table_that_is_not_one_is_not_read() {
        let memory = Memory(vec![(0x5000, flag_table(512, &[0x9817_5b29]))]);
        let reads = std::cell::Cell::new(0);
        let read = |a: usize, o: &mut [u8]| {
            reads.set(reads.get() + 1);
            memory.read(a, o)
        };
        let mut buf = Vec::new();
        // An oversized capacity, one that is no power of two, more used than there is room for.
        assert_eq!(story_step(MAX_FLAG_SLOTS * 2, 4, 0x5000, &mut buf, &read), Err(Skip::NotNow));
        assert_eq!(story_step(u32::MAX, 4, 0x5000, &mut buf, &read), Err(Skip::NotNow));
        assert_eq!(story_step(500, 4, 0x5000, &mut buf, &read), Err(Skip::NotNow));
        assert_eq!(story_step(512, 513, 0x5000, &mut buf, &read), Err(Skip::NotNow));
        assert_eq!(reads.get(), 0, "nothing is read by a header that is not a table's");
        // The capacity says more than is mapped: the copy fails, nothing is decided.
        assert_eq!(story_step(1024, 4, 0x5000, &mut buf, &read), Err(Skip::NotNow));
        // Freed since: the same.
        assert_eq!(story_step(512, 4, 0x9000, &mut buf, &read), Err(Skip::NotNow));
        assert_eq!(story_step(512, 4, 0x5000, &mut buf, &read), Ok(0));
    }

    #[test]
    fn the_season_sets_are_read_as_the_title_has_them() {
        let s = seasons();
        assert_eq!(s.find(0x3eac_282a, 0xd74c_17e3), Some([0, 1]));
        assert_eq!(s.find(0x6c51_f409, 0xb0f3_4e0c), Some([3, 0]));
        assert_eq!(s.find(0x6c51_f409, 0xd74c_17e3), None);
        // Every chapter's season is in them, and each is later than the one before.
        let ranks: Vec<usize> =
            STORY.iter().map(|c| s.rank(s.find(c.1, c.2).expect("a chapter's season")).unwrap()).collect();
        assert!(ranks.windows(2).all(|w| w[0] > w[1]), "{ranks:?}");
    }

    #[test]
    fn season_sets_that_are_not_the_titles_leave_it_alone() {
        let good = title_sets();
        let read_good = |a: usize, o: &mut [u8]| good.read(a, o);
        // Not loaded yet.
        assert_eq!(Seasons::read(0, 4, &read_good), Err(Skip::NotNow));
        assert_eq!(Seasons::read(SETS_AT, 0, &read_good), Err(Skip::NotNow));
        // Another number of sets.
        assert!(matches!(Seasons::read(SETS_AT, 5, &read_good), Err(Skip::Differs(_))));
        // The sets' pointer reaches nothing.
        assert_eq!(Seasons::read(0x7000, 4, &read_good), Err(Skip::NotNow));

        let patched = |at: usize, bytes: &[u8]| {
            let mut m = title_sets();
            let sets = &mut m.0.iter_mut().find(|(a, _)| *a == SETS_AT).unwrap().1;
            sets[at..at + bytes.len()].copy_from_slice(bytes);
            Seasons::read(SETS_AT, 4, &|a, o| m.read(a, o))
        };
        // A set that is no season; a cycle count of none, and of too many.
        assert!(matches!(patched(SET_BYTES, &0xdead_beef_u32.to_le_bytes()), Err(Skip::Differs(_))));
        assert!(matches!(patched(0x10, &0u16.to_le_bytes()), Err(Skip::Differs(_))));
        assert!(matches!(patched(0x10, &9u16.to_le_bytes()), Err(Skip::Differs(_))));
        // A cycles pointer that is null, and one that reaches nothing.
        assert_eq!(patched(8, &0u64.to_le_bytes()), Err(Skip::NotNow));
        assert_eq!(patched(8, &0x7000_u64.to_le_bytes()), Err(Skip::NotNow));
        // More cycles than are mapped (8 of 40 bytes in a block of 80).
        assert_eq!(patched(0x10, &8u16.to_le_bytes()), Err(Skip::NotNow));
    }

    #[test]
    fn the_season_only_goes_forward() {
        let s = seasons();
        // Summer's chapter (step 1) from the winter the title loads with.
        assert_eq!(s.ahead(1, [0, 0]), Ok(Some([2, 0])));
        // Already there, or further on (autumn; summer's second cycle): left.
        assert_eq!(s.ahead(1, [2, 0]), Ok(None));
        assert_eq!(s.ahead(1, [3, 0]), Ok(None));
        assert_eq!(s.ahead(1, [2, 1]), Ok(None));
        // No chapter yet.
        assert_eq!(s.ahead(STORY.len(), [0, 0]), Ok(None));
        // The first chapter's winter is the second cycle of the first set.
        assert_eq!(s.ahead(4, [0, 0]), Ok(Some([0, 1])));
        // An active index at its count's boundary, or past it: nothing is decided.
        assert_eq!(s.ahead(1, [0, 2]), Err(Skip::NotNow));
        assert_eq!(s.ahead(1, [4, 0]), Err(Skip::NotNow));
        assert!(s.has([3, 1]) && !s.has([3, 2]) && !s.has([4, 0]));
    }

    #[test]
    fn a_script_s_season_is_left_until_a_load_or_a_new_chapter() {
        let mut s = Session::new();
        let c0 = mk_clock(2026, 0, 10, 12, 0);
        // First sight: the chapter's summer (set 2, cycle 0) is asked for.
        let d = s.free(&c0, [0, 0], Some([2, 0]), 1, -1, false, false, 0);
        assert_eq!(d, Decision { release_pin: None, set_season: Some(([2, 0], "summer, cycle 0")) });
        // As `look` does once the title took it.
        s.pending = false;
        s.written = [2, 0];
        s.last_active = [2, 0];

        // A script switches to another season on purpose: left alone.
        let c1 = mk_clock(2026, 0, 10, 12, 5);
        assert_eq!(s.free(&c1, [1, 0], Some([2, 0]), 1, -1, false, false, 0).set_season, None);
        let c2 = mk_clock(2026, 0, 10, 12, 10);
        assert_eq!(s.free(&c2, [1, 0], Some([2, 0]), 1, -1, false, false, 0).set_season, None);

        // After a load or a time skip (more than 15 minutes): asked for again.
        let c3 = mk_clock(2026, 0, 10, 14, 0);
        assert_eq!(s.free(&c3, [1, 0], Some([2, 0]), 1, -1, false, false, 0).set_season, Some(([2, 0], "summer, cycle 0")));
        // And at a new chapter.
        s.pending = false;
        let c4 = mk_clock(2026, 0, 10, 14, 5);
        assert_eq!(s.free(&c4, [2, 0], Some([3, 0]), 0, -1, false, false, 0).set_season, Some(([3, 0], "autumn, cycle 0")));
    }

    #[test]
    fn nothing_is_asked_while_a_script_holds_the_weather() {
        let mut s = Session::new();
        let c0 = mk_clock(2026, 0, 10, 12, 0);
        // A forced type, then a timed transition or hold: the season waits.
        assert_eq!(s.free(&c0, [0, 0], Some([2, 0]), 1, 3, false, false, 0), Decision { release_pin: None, set_season: None });
        let c1 = mk_clock(2026, 0, 10, 12, 3);
        assert_eq!(s.free(&c1, [0, 0], Some([2, 0]), 1, -1, true, false, 0), Decision { release_pin: None, set_season: None });
        // Frozen by a script: the season waits too.
        let c2 = mk_clock(2026, 0, 10, 12, 5);
        assert_eq!(s.free(&c2, [0, 0], Some([2, 0]), 1, -1, false, true, 0), Decision { release_pin: None, set_season: None });
        // Let go of: asked for now.
        let c2 = mk_clock(2026, 0, 10, 12, 6);
        assert_eq!(s.free(&c2, [0, 0], Some([2, 0]), 1, -1, false, false, 0).set_season, Some(([2, 0], "summer, cycle 0")));
    }

    /// Looks every ten in-game minutes from `from` until something is let go
    /// of, at most `most` of them: after how many minutes, and why.
    fn until_let_go(s: &mut Session, from: i32, most: i32, look: impl Fn(i32) -> Seen) -> Option<(i32, &'static str)> {
        (0..=most).map(|i| i * 10).find_map(|m| s.decide(&look(from + m)).release_pin.map(|why| (m, why)))
    }

    #[test]
    fn a_forced_weather_is_let_go_after_a_save_or_a_whole_day_but_not_while_held() {
        // A forced type 3 from 10:00, a save at 10:10 with it still on: six
        // hours are waited.
        let saved = |m| seen(m, 3, false, i64::from(m >= 610));
        assert_eq!(until_let_go(&mut Session::new(), 600, 500, saved), Some((370, "still on after a save")));
        // With no save, a whole in-game day.
        let none = |m| seen(m, 3, false, 0);
        assert_eq!(until_let_go(&mut Session::new(), 600, 500, none), Some((1440, "on for a whole in-game day")));
        // Under a timed transition or hold: not let go of, nor a season asked.
        let held = |m| Seen { held: true, ..seen(m, 3, false, i64::from(m >= 610)) };
        let mut s = Session::new();
        assert_eq!(until_let_go(&mut s, 600, 500, held), None);
        assert_eq!(s.decide(&held(5610)).set_season, None);
        // A load or a time skip counts from there.
        let mut s = Session::new();
        assert_eq!(until_let_go(&mut s, 600, 30, saved), None);
        assert_eq!(until_let_go(&mut s, 2000, 500, saved), Some((1440, "on for a whole in-game day")));
    }

    #[test]
    fn a_script_that_forces_its_weather_again_is_left_to_it() {
        let mut s = Session::new();
        let on = |pin: i32| move |m| seen(m, pin, false, i64::from(m >= 610));
        assert_eq!(until_let_go(&mut s, 600, 500, on(27)), Some((370, "still on after a save")));
        // Let go of, and forced again half an hour later, then others by the
        // same script, with a save every hour: none is let go of for a day.
        let saves = |m: i32| i64::from(m / 60);
        for m in (980..1010).step_by(10) {
            s.decide(&seen(m, -1, false, saves(m)));
        }
        for m in (1010..1010 + 1440).step_by(10) {
            let pin = if m < 1500 { 27 } else { 29 };
            assert_eq!(s.decide(&seen(m, pin, false, saves(m))).release_pin, None, "{m}");
        }
        // Left on by it after that day.
        assert!(until_let_go(&mut s, 2450, 200, |m| seen(m, 29, false, saves(m))).is_some());
        // Another type after the first was let go of is no sign of it.
        let mut s = Session::new();
        assert!(until_let_go(&mut s, 600, 500, on(27)).is_some());
        assert_eq!(until_let_go(&mut s, 980, 500, on(28)), Some((1440, "on for a whole in-game day")));
    }

    #[test]
    fn a_save_before_the_weather_was_forced_or_before_a_load_does_not_count() {
        let mut s = Session::new();
        let c0 = mk_clock(2026, 0, 10, 10, 0);
        s.free(&c0, [0, 0], None, STORY.len(), -1, false, false, 0);
        // A save with nothing forced, then a mission forces a type.
        let c1 = mk_clock(2026, 0, 10, 10, 5);
        s.free(&c1, [0, 0], None, STORY.len(), -1, false, false, 1);
        let c2 = mk_clock(2026, 0, 10, 10, 10);
        assert_eq!(s.free(&c2, [0, 0], None, STORY.len(), 7, false, false, 1).release_pin, None);
        let c3 = mk_clock(2026, 0, 10, 10, 25);
        assert_eq!(s.free(&c3, [0, 0], None, STORY.len(), 7, false, false, 1).release_pin, None);
        // Another type forced: the day is counted from there.
        let c4 = mk_clock(2026, 0, 10, 10, 30);
        assert_eq!(s.free(&c4, [0, 0], None, STORY.len(), 8, false, false, 1).release_pin, None);
    }

    #[test]
    fn only_the_games_save_slots_count_as_saves() {
        let before = SAVES.load(Relaxed);
        saved("Player");
        saved("SettingsProfileSettings");
        assert_eq!(SAVES.load(Relaxed), before);
        saved("SARC0004");
        assert_eq!(SAVES.load(Relaxed), before + 1);
    }

    /// The same play, in a mission.
    fn seen(minutes: i32, pin: i32, busy: bool, saves: i64) -> Seen {
        let clock = mk_clock(2026, 0, 10 + minutes / 1440, minutes / 60 % 24, minutes % 60);
        Seen {
            clock,
            active: [0, 0],
            want: Some([2, 0]),
            step: 1,
            pin,
            held: false,
            frozen: pin == FROZEN_ALONE,
            busy,
            settled: true,
            saves,
        }
    }

    #[test]
    fn a_missions_weather_and_the_season_are_left_for_as_long_as_it_is_on() {
        for pin in [3, FROZEN_ALONE] {
            let mut s = Session::new();
            // Three in-game days of a mission, with a save every hour.
            let end = 3 * 1440;
            for minutes in (0..=end).step_by(10) {
                let d = s.decide(&seen(minutes, pin, true, i64::from(minutes / 60)));
                assert_eq!(d, Decision { release_pin: None, set_season: None }, "{minutes}");
            }
            // It is over and left its weather on: counted from here, and the
            // saves made in it do not count.
            let saves = i64::from(end / 60);
            let mut at = None;
            for minutes in (end + 10..=end + 2000).step_by(10) {
                let d = s.decide(&seen(minutes, pin, false, saves));
                if d.release_pin.is_some() {
                    at = Some((minutes - end, d));
                    break;
                }
                assert_eq!(d.set_season, None, "the weather is still held");
            }
            let (after, d) = at.expect("let go of in the end");
            assert_eq!((after, d.release_pin), (1450, Some("on for a whole in-game day")));
        }
    }

    #[test]
    fn a_weather_frozen_with_no_type_forced_is_let_go_as_a_forced_one() {
        let saved = |m| seen(m, FROZEN_ALONE, false, i64::from(m >= 610));
        assert_eq!(until_let_go(&mut Session::new(), 600, 500, saved), Some((370, "still on after a save")));
        // A mission in between: the save before it does not count after it.
        let mission = |m| Seen { busy: (700..720).contains(&m), ..saved(m) };
        assert_eq!(until_let_go(&mut Session::new(), 600, 500, mission), Some((1560, "on for a whole in-game day")));
    }

    #[test]
    fn no_season_is_asked_for_before_the_save_has_settled() {
        let mut s = Session::new();
        let loading = Seen { settled: false, ..seen(600, -1, false, 0) };
        assert_eq!(s.decide(&loading).set_season, None);
        // Nor forgotten by then.
        assert_eq!(s.decide(&seen(601, -1, false, 0)).set_season, Some(([2, 0], "summer, cycle 0")));
    }

    #[test]
    fn a_save_has_settled_after_looks_of_one_story_with_the_clock_running() {
        let story = (1, 0x5000, 512, 40);
        let mut s = Settled::default();
        let at = |s: &mut Settled, minutes, active, story, busy| s.look(minutes, active, story, busy);
        assert!(!at(&mut s, 1000, [0, 0], story, false));
        for i in 1..5 {
            assert!(!at(&mut s, 1000 + i, [0, 0], story, false), "{i}");
        }
        assert!(at(&mut s, 1005, [0, 0], story, false));
        // A clock that stands (a loading screen, a pause) takes nothing on.
        let mut standing = Settled::default();
        for _ in 0..100 {
            assert!(!at(&mut standing, 1000, [0, 0], story, false));
        }
        // Anything of another save starts it over: the clock back or far on,
        // the chapter, the season, the story's table; so does a mission.
        type Look = (i64, [u32; 2], (usize, usize, u32, u32), bool);
        let other: [Look; 8] = [
            (900, [0, 0], story, false),
            (1100, [0, 0], story, false),
            (1006, [0, 0], (0, 0x5000, 512, 40), false),
            (1006, [0, 0], (1, 0x5000, 512, 41), false),
            (1006, [1, 0], story, false),
            (1006, [0, 0], (1, 0x6000, 512, 40), false),
            (1006, [0, 0], (1, 0x5000, 1024, 40), false),
            (1006, [0, 0], story, true),
        ];
        for (minutes, active, story, busy) in other {
            let mut s = Settled::default();
            for i in 0..=5 {
                at(&mut s, 1000 + i, [0, 0], (1, 0x5000, 512, 40), false);
            }
            assert!(!at(&mut s, minutes, active, story, busy), "{minutes} {active:?} {story:?} {busy}");
            assert!(!at(&mut s, minutes + 1, active, story, busy));
        }
    }

    /// Loading a save of an early chapter over one of a late chapter: the
    /// title's story and season change one after the other, in either order,
    /// with the old clock or the new. No look on the way asks for a season
    /// the loaded save's story has not reached.
    #[test]
    fn a_load_in_two_steps_never_takes_the_old_storys_season() {
        let seasons = seasons();
        let (late, early) = ((0usize, [3, 0]), (4usize, [0, 0]));
        for story_first in [true, false] {
            for new_clock in [true, false] {
                let (mut session, mut settled) = (Session::new(), Settled::default());
                let mut look = |minutes: i64, step: usize, active: [u32; 2]| {
                    let m = minutes as i32;
                    let settled = settled.look(minutes, active, (step, 0x5000, 512, 40), false);
                    let want = seasons.ahead(step, active).unwrap();
                    let d = session.decide(&Seen { active, want, step, settled, ..seen(m, -1, false, 0) });
                    d.set_season.map(|(w, _)| w)
                };
                for i in 0..10 {
                    assert_eq!(look(600 + i, late.0, late.1), None);
                }
                // The load's middle, a minute of a clock that stands: one of the two is new.
                let from = if new_clock { 8000 } else { 610 };
                for _ in 0..20 {
                    let (step, active) = if story_first { (early.0, late.1) } else { (late.0, early.1) };
                    assert_eq!(look(from, step, active), None);
                }
                // The early chapter's own, winter's second cycle, and no other.
                let asked: Vec<_> = (1..10).filter_map(|i| look(from + i, early.0, early.1)).collect();
                assert!(!asked.is_empty() && asked.iter().all(|a| *a == [0, 1]), "{asked:?}");
            }
        }
    }

    /// Where a save is, minute `m` of a day, in winter, with 40 flags.
    fn at(m: i64) -> Where {
        Where { minutes: 1_000_000 + m, season: Some(0), flags: 40, busy: false }
    }

    #[test]
    fn the_story_is_trusted_after_a_load_only_where_the_flags_were_cleared_since_a_save_in_play() {
        let mut s = Story::new();
        // The first load of the run: the flags were empty before it.
        assert_eq!(s.look(1, 0, at(0)), (true, true));
        s.in_play();
        // A second load with no clear: the flags may be the first save's too.
        assert_eq!(s.look(2, 0, at(1)), (true, false));
        s.in_play();
        assert_eq!(s.look(2, 0, at(2)), (false, false));
        // A clear, then a load (or the other way): the loaded save's own.
        assert_eq!(s.look(2, 1, at(3)), (false, true));
        assert_eq!(s.look(3, 1, at(4)), (true, true));
        s.in_play();
        assert_eq!(s.look(4, 1, at(5)), (true, false));
        assert_eq!(s.look(4, 2, at(6)), (false, true));
        // A clear and a load seen in one look.
        s.in_play();
        assert_eq!(s.look(5, 3, at(7)), (true, true));
        // A new game: a clear with no load.
        s.in_play();
        assert_eq!(s.look(5, 4, at(8)), (false, true));
    }

    /// The run opens on its last save (chapter 4) and the player loads
    /// another at once from the pause menu, before the first has settled.
    #[test]
    fn a_second_load_before_any_save_settled_needs_a_clear_too() {
        let mut s = Story::new();
        assert_eq!(s.look(1, 0, at(0)), (true, true));
        assert_eq!(s.look(2, 0, at(0)), (true, false));
        assert_eq!(s.look(2, 0, at(1)), (false, false));
        // With a clear between them, trusted.
        let mut s = Story::new();
        assert_eq!(s.look(1, 0, at(0)), (true, true));
        assert_eq!(s.look(1, 1, at(0)), (false, true));
        assert_eq!(s.look(2, 1, at(1)), (true, true));
    }

    /// A save in play, in autumn with 300 flags, at minute 600 of a day.
    fn late() -> (Story, Where) {
        let mut s = Story::new();
        let was = Where { minutes: 1_000_000 + 600, season: Some(3), flags: 300, busy: false };
        assert_eq!(s.look(1, 0, was), (true, true));
        s.in_play();
        (s, was)
    }

    /// A new game begun over a save in play (or a load not counted), with no
    /// clear seen: the game goes back, and it counts as a load with no clear.
    /// Each sign on its own.
    #[test]
    fn a_game_that_goes_back_with_no_load_and_no_clear_is_not_trusted() {
        let signs = |was: Where| {
            [
                (Where { minutes: was.minutes - 24 * 60, ..was }, "an earlier date"),
                (Where { minutes: was.minutes + 5, season: Some(2), ..was }, "an earlier season"),
                (Where { minutes: was.minutes + 5, flags: was.flags - 9, ..was }, "story flags fewer"),
            ]
        };
        let (_, was) = late();
        for (now, why) in signs(was) {
            let (mut s, _) = late();
            assert_eq!(s.look(1, 0, now), (true, false), "{why}");
            assert_eq!(s.why, Some(why));
            // Until a clear.
            assert_eq!(s.look(1, 0, Where { minutes: now.minutes + 1, ..now }), (false, false));
            assert_eq!(s.look(1, 1, Where { minutes: now.minutes + 2, ..now }), (false, true));
            assert_eq!(s.why, None);
        }
        // Eight flags fewer is not going back; nine is.
        let (mut s, was) = late();
        assert_eq!(s.look(1, 0, Where { minutes: was.minutes + 5, flags: was.flags - 8, ..was }), (false, true));
        assert_eq!(s.look(1, 0, Where { minutes: was.minutes + 6, flags: was.flags - 9, ..was }), (false, true));
        let (mut s, was) = late();
        assert_eq!(s.look(1, 0, Where { minutes: was.minutes + 5, flags: was.flags - 9, ..was }), (true, false));
    }

    /// What goes on in a save does not stop the season: the hour set back in
    /// a mission or out of one, a checkpoint played again, a mission's own
    /// season, a cycle back within a season, a few flags taken away.
    #[test]
    fn what_goes_on_in_a_save_is_not_going_back() {
        let (_, was) = late();
        let at = |minutes: i64, season, flags, busy| Where { minutes: was.minutes + minutes, season: Some(season), flags, busy };
        let cases: [(&str, Vec<Where>); 6] = [
            ("the hour set back the same day", vec![at(-300, 3, 300, false)]),
            ("the hour set back in a mission", vec![at(10, 3, 300, true), at(-500, 3, 300, true), at(-480, 3, 300, false)]),
            ("a checkpoint played again", vec![at(10, 3, 330, true), at(-200, 3, 290, true), at(30, 3, 300, true), at(60, 3, 320, false)]),
            ("a mission's own season", vec![at(10, 0, 300, true), at(20, 0, 300, true), at(30, 3, 300, false)]),
            ("a cycle back in the season", vec![at(10, seasons().season([3, 0]).unwrap(), 300, false)]),
            ("a few flags taken away", vec![at(10, 3, 296, false), at(20, 3, 292, false), at(30, 3, 288, false)]),
        ];
        for (what, looks) in cases {
            let (mut s, _) = late();
            for now in looks {
                assert_eq!(s.look(1, 0, now), (false, true), "{what}: {now:?}");
            }
        }
        // The cycle is not the season: autumn's two are one.
        let s = seasons();
        assert_eq!((s.season([3, 1]), s.season([3, 0]), s.season([2, 1])), (Some(3), Some(3), Some(2)));
        // The date and the season compared are of the look outside a mission
        // before it: a mission that ends a day later is not back either.
        let (mut s, _) = late();
        assert_eq!(s.look(1, 0, at(-1500, 0, 300, true)), (false, true));
        assert_eq!(s.look(1, 0, at(1500, 3, 300, false)), (false, true));
        // A load in a mission: the next look outside it is the new save's own.
        let (mut s, _) = late();
        assert_eq!(s.look(2, 1, at(-5000, 0, 40, true)), (true, true));
        assert_eq!(s.look(2, 1, at(-4990, 0, 40, false)), (false, true));
    }

    /// Back to the title's menu, then a save loaded: the session's end
    /// clears the flags (trusted); where it does not, the season stays.
    #[test]
    fn back_to_the_menu_and_a_save_loaded() {
        for (clears, trusted) in [(1, true), (0, false)] {
            let mut s = Story::new();
            assert_eq!(s.look(1, 0, at(0)), (true, true));
            s.in_play();
            // The menu: the clock stands.
            assert_eq!(s.look(1, clears, at(10)).1, true);
            assert_eq!(s.look(2, clears, at(500)), (true, trusted));
        }
    }

    /// A save of chapter 4 in play, then one of chapter 1 loaded: the flags
    /// still say chapter 4 if the title did not clear them. No look asks for
    /// chapter 4's season then, whatever comes, until a clear.
    #[test]
    fn a_save_of_an_early_chapter_loaded_after_a_late_one_never_gets_the_late_season() {
        let seasons = seasons();
        let (mut session, mut settled, mut story) = (Session::new(), Settled::default(), Story::new());
        let mut look = |minutes: i64, step: usize, active: [u32; 2], loads: u64, clears: u64| {
            let season = seasons.season(active);
            let now = Where { minutes, season, flags: 40, busy: false };
            let (_, trusted) = look_at_story(&mut story, &mut session, &mut settled, loads, clears, now);
            let settled = settled.look(minutes, active, (step, 0x5000, 512, 40), false);
            if settled {
                story.in_play();
            }
            let want = seasons.ahead(step, active).unwrap().filter(|_| trusted);
            let m = minutes as i32;
            session.decide(&Seen { active, want, step, settled, ..seen(m, -1, false, 0) }).set_season.map(|(w, _)| w)
        };
        // Chapter 4 (autumn's) in play, its season taken.
        for i in 0..10 {
            look(600 + i, 0, [3, 0], 1, 0);
        }
        // Chapter 1's save loaded, its season winter; the flags not cleared.
        for i in 0..200 {
            assert_eq!(look(5000 + i, 0, [0, 0], 2, 0), None, "{i}");
        }
        // Cleared and loaded again: its own story, its own season.
        let asked: Vec<_> = (0..20).filter_map(|i| look(9000 + i, 4, [0, 0], 3, 1)).collect();
        assert!(!asked.is_empty() && asked.iter().all(|a| *a == [0, 1]), "{asked:?}");
    }

    /// A save of the late chapter (autumn's) in play, settled; then a new
    /// game begun over it, or a load not counted, with no load and no clear
    /// seen: the flags still say the late chapter and the clock is days
    /// earlier. No look asks for autumn, whatever comes. With the season not
    /// read either, the date alone does it; and where nothing goes back, the
    /// same looks do ask for it (what holds it is the date).
    #[test]
    fn a_game_gone_back_with_no_load_and_no_clear_never_gets_the_late_season() {
        let seasons = seasons();
        for (season_read, new_game_at, asks) in [(true, 3_480, false), (false, 3_480, false), (false, 16_000, true)] {
            let (mut session, mut settled, mut story) = (Session::new(), Settled::default(), Story::new());
            let mut look = |minutes: i64, active: [u32; 2]| {
                let season = seasons.season(active).filter(|_| season_read);
                let now = Where { minutes, season, flags: 300, busy: false };
                let (_, trusted) = look_at_story(&mut story, &mut session, &mut settled, 1, 0, now);
                let settled = settled.look(minutes, active, (0, 0x5000, 512, 300), false);
                if settled {
                    story.in_play();
                }
                let want = seasons.ahead(0, active).unwrap().filter(|_| trusted);
                let m = minutes as i32;
                session.decide(&Seen { active, want, step: 0, settled, ..seen(m, -1, false, 0) }).set_season.map(|(w, _)| w)
            };
            // The late chapter in play, in its season, settled.
            for i in 0..10 {
                assert_eq!(look(15_000 + i, [3, 0]), None);
            }
            // The new game, in winter, its flags not cleared.
            let asked: Vec<_> = (0..200).filter_map(|i| look(new_game_at + i, [0, 0])).collect();
            if asks {
                assert!(!asked.is_empty() && asked.iter().all(|a| *a == [3, 0]), "{asked:?}");
            } else {
                assert!(asked.is_empty(), "season read {season_read}: {asked:?}");
            }
        }
    }

    /// A save not trusted (loaded with no clear) settling; at the look that
    /// would settle it, a clear is counted as it begins and the flags are
    /// still the late chapter's. That look asks for nothing: a clear starts
    /// the settling over, and the season asked for after it is the one of
    /// the flags the clear left.
    #[test]
    fn a_clear_counted_as_it_begins_starts_the_settling_over() {
        let seasons = seasons();
        let (mut session, mut settled, mut story) = (Session::new(), Settled::default(), Story::new());
        let mut look = |minutes: i64, step: usize, active: [u32; 2], loads: u64, clears: u64| {
            let now = Where { minutes, season: seasons.season(active), flags: 40, busy: false };
            let (_, trusted) = look_at_story(&mut story, &mut session, &mut settled, loads, clears, now);
            let settled = settled.look(minutes, active, (step, 0x5000, 512, 40), false);
            if settled {
                story.in_play();
            }
            let want = seasons.ahead(step, active).unwrap().filter(|_| trusted);
            let m = minutes as i32;
            session.decide(&Seen { active, want, step, settled, ..seen(m, -1, false, 0) }).set_season.map(|(w, _)| w)
        };
        // The late chapter (autumn's) in play, settled.
        for i in 0..10 {
            assert_eq!(look(600 + i, 0, [3, 0], 1, 0), None);
        }
        // An early save loaded with no clear: not trusted, settling.
        let at = 5000 + SETTLED_LOOKS as i64;
        for i in 0..SETTLED_LOOKS as i64 {
            assert_eq!(look(5000 + i, 0, [0, 0], 2, 0), None, "{i}");
        }
        // The look that would settle it: the clear counted, the flags not
        // yet taken away.
        assert_eq!(look(at, 0, [0, 0], 2, 1), None);
        // The flags the clear left (the early chapter's): its own season.
        let asked: Vec<_> = (1..20).filter_map(|i| look(at + i, 4, [0, 0], 2, 1)).collect();
        assert!(!asked.is_empty() && asked.iter().all(|a| *a == [0, 1]), "{asked:?}");
    }

    #[test]
    fn a_season_asked_for_is_the_chapters_own_and_never_one_past_it() {
        let s = seasons();
        for step in 0..=STORY.len() {
            for active in (0..4).flat_map(|set| (0..2).map(move |cycle| [set, cycle])) {
                let Some(want) = s.ahead(step, active).unwrap() else { continue };
                let (_, set, cycle, _) = STORY[step];
                assert_eq!(Some(want), s.find(set, cycle), "chapter {step}");
                assert!(s.rank(want) > s.rank(active), "only forward");
            }
        }
        // And a chapter counts by its own flag: with an early one's set, no
        // later one's season comes.
        let table = flag_table(512, &[STORY[3].0, 0xdead_beef]);
        let memory = Memory(vec![(0x5000, table)]);
        let step = story_step(512, 2, 0x5000, &mut Vec::new(), &|a, o| memory.read(a, o)).unwrap();
        assert_eq!(s.ahead(step, [0, 0]), Ok(Some([1, 0])));
        assert_eq!(s.name([1, 0]), "spring, cycle 0");
        assert_eq!(s.name([9, 0]), "unknown, cycle 0");
    }

    #[test]
    fn a_mission_is_its_flag_or_an_atmosphere_put_on() {
        // An image of the test's with the two globals, and a table.
        let image = vec![0u64; (ON_MISSION + 16) / 8];
        let table = [0u32, 0, 0, 0].map(AtomicU32::new);
        let table_at = table.as_ptr() as usize;
        assert!(table_at.is_multiple_of(4));
        let base = image.as_ptr() as usize;
        let put = |rva: usize, value: usize| {
            // SAFETY: inside the test's image, on this thread.
            unsafe { std::ptr::write_volatile((base + rva) as *mut usize, value) }
        };
        let mut known = 0;
        // SAFETY: the test's image and table, live through the calls.
        unsafe {
            assert!(!mission(base, &mut known));
            put(ON_MISSION, 1);
            assert!(mission(base, &mut known));
            put(ON_MISSION, 0);
            // A table that cannot be read: theirs, and not taken for known.
            put(ATMOSPHERES, 0x8);
            assert!(mission(base, &mut known));
            assert_eq!(known, 0);
            if table_at.is_multiple_of(8) {
                put(ATMOSPHERES, table_at);
                assert!(!mission(base, &mut known));
                assert_eq!(known, table_at);
                table[1].store(1, Relaxed);
                assert!(mission(base, &mut known));
                table[1].store(0, Relaxed);
                assert!(!mission(base, &mut known));
            }
        }
    }

    #[test]
    fn an_off_word_is_read_as_the_settings_read_it() {
        for off in ["0", "off", " OFF ", "false", "no"] {
            assert!(off_word(off), "{off}");
        }
        for not in ["", "1", "on", "yes", "true", "maybe"] {
            assert!(!off_word(not), "{not}");
        }
    }

    #[test]
    fn other_bytes_are_left_alone() {
        // Zeroes where the title's code would be: the first check fails.
        let image = vec![0u8; 0x539_0000];
        let (base, size) = (image.as_ptr() as usize, image.len());
        // SAFETY: the vector's bytes.
        unsafe {
            assert!(checks(base, size, &USES, &ENTRIES).is_err());
            assert!(checks(base, size, &SHARED_USES, &SHARED_BYTES).is_err());
            assert!(checks(base, size, &rain::USES, &rain::FIELDS).is_err());
            // An image too small to hold the code is not read past its end.
            assert!(checks(base, 16, &USES, &ENTRIES).is_err());
        }
        // Another build: nothing read, nothing placed, and said so. Off: the same.
        // SAFETY: nothing is read for another build's hash, or with both off.
        unsafe {
            assert_eq!(place([true; 2], "00", 0, 0), [PLACED_OTHER_BUILD; 2]);
            assert_eq!(place([true, false], "00", 0, 0), [PLACED_OTHER_BUILD, PLACED_NOT_ASKED]);
            assert_eq!(place([false; 2], RETAIL_BUILD, 0, 0), [PLACED_NOT_ASKED; 2]);
            // The retail build's hash over other bytes: the checks say no.
            assert_eq!(place([true; 2], RETAIL_BUILD, base, size), [PLACED_DIFFERS; 2]);
            assert_eq!(place([false, true], RETAIL_BUILD, base, size), [PLACED_NOT_ASKED, PLACED_DIFFERS]);
        }
        assert_eq!(BASE.load(Relaxed), 0);
        assert_eq!(status_of(PLACED_OTHER_BUILD, true), "not for this game build (1.0.2.1 only)");
        assert_eq!(status_of(PLACED_NOT_ASKED, false), "");
        assert_eq!(status_of(PLACED_YES, true), "active");
        assert_eq!(status_of(PLACED_YES, false), "off");
    }

    /// A stale table fails here, not at install: the sites are distinct,
    /// each displacement lies inside its instruction after its first
    /// bytes, and what is hooked and called is what the uses reach.
    #[test]
    fn the_checked_sites_are_consistent() {
        let uses = || USES.iter().chain(&SHARED_USES);
        let mut sites: Vec<usize> = uses().map(|u| u.0).collect();
        for &(at, len, disp, op, want, what) in uses() {
            assert!(disp >= op.len() && disp + 4 <= len, "{what}");
            assert!(at != 0 && want != 0, "{what}");
        }
        sites.sort_unstable();
        sites.dedup();
        assert_eq!(sites.len(), USES.len() + SHARED_USES.len(), "two uses at one place");
        for global in [
            OVER_TYPE, HOLD_UNTIL, FORCED_TYPE, FROZEN, TRANSITION_FROM, SETS, SET_COUNT, ACTIVE_SET, ACTIVE_CYCLE,
            CLOCK, FLAGS_CAPACITY, FLAGS_USED, FLAGS_ENTRIES, WEATHER_LOCK, LOCK, UNLOCK, HOLD_EXPIRED,
            SET_CYCLE_BY_HASH, ON_MISSION, ATMOSPHERES,
        ] {
            assert!(uses().any(|u| u.4 == global), "title+{global:#x} is used unchecked");
        }
        assert!(ENTRIES.iter().any(|e| e.0 == CLEAR_FLAGS) && uses().filter(|u| u.4 == CLEAR_FLAGS).count() == 2);
        assert!(ENTRIES.iter().any(|e| e.0 == CLEAR_FORCED) && SHARED_BYTES.iter().any(|e| e.0 == WEATHER_UPDATE));
        // The release's two writes are inside the function whose first bytes are checked.
        assert!((CLEAR_FORCED..CLEAR_FORCED + 0x30).contains(&0x237_0e80));
        assert!((CLEAR_FORCED..CLEAR_FORCED + 0x30).contains(&0x237_0e8f));
        // The atmospheres' count is the word its checked bytes write.
        assert_eq!(usize::from(SHARED_BYTES[1].1[2]), ATMOSPHERES_ON);
        // The chapters' flags and cycles differ.
        for (i, a) in STORY.iter().enumerate() {
            assert!(SEASON_HASHES.contains(&a.1));
            for b in &STORY[i + 1..] {
                assert_ne!(a.0, b.0);
                assert_ne!(a.2, b.2);
            }
        }
    }

    /// Against the title itself: `CLANCY_TITLE_EXE` its executable, whose
    /// sections are laid out as the loader does. Read, never run.
    #[test]
    #[ignore = "reads the title's executable (CLANCY_TITLE_EXE)"]
    fn every_checked_byte_is_the_titles() {
        let path = std::env::var_os("CLANCY_TITLE_EXE").expect("CLANCY_TITLE_EXE");
        let file = std::fs::read(path).expect("the title's executable");
        let u32_of = |at: usize| u32_at(&file, at) as usize;
        let pe = u32_of(0x3c);
        let sections = usize::from(u16::from_le_bytes([file[pe + 6], file[pe + 7]]));
        let optional = usize::from(u16::from_le_bytes([file[pe + 20], file[pe + 21]]));
        let mut image = vec![0u8; u32_of(pe + 24 + 56)];
        for i in 0..sections {
            let at = pe + 24 + optional + 40 * i;
            let (rva, raw_size, raw) = (u32_of(at + 12), u32_of(at + 16), u32_of(at + 20));
            let n = raw_size.min(image.len().saturating_sub(rva));
            image[rva..rva + n].copy_from_slice(&file[raw..raw + n]);
        }
        let (base, size) = (image.as_ptr() as usize, image.len());
        // SAFETY: the vector's bytes.
        unsafe {
            assert_eq!(checks(base, size, &SHARED_USES, &SHARED_BYTES), Ok(()));
            assert_eq!(checks(base, size, &USES, &ENTRIES), Ok(()));
            assert_eq!(checks(base, size, &rain::USES, &rain::FIELDS), Ok(()));
        }
    }

    #[test]
    fn the_default_is_the_one_the_settings_name() {
        let named = clancy_game::settings::Target::WeatherFix.layer_default();
        assert_eq!(named, Some(if DEFAULT_ON { "on" } else { "off" }));
    }

    #[test]
    fn the_clock_is_checked_before_it_is_used() {
        assert!(clock_valid(&mk_clock(2026, 5, 15, 12, 30)));
        assert!(!clock_valid(&mk_clock(0, 0, 0, 0, 0)));
        assert!(!clock_valid(&mk_clock(2026, 12, 1, 0, 0)));
        assert!(clock_minutes(&mk_clock(2026, 0, 31, 23, 59)) < clock_minutes(&mk_clock(2026, 1, 1, 0, 0)));
    }
}
