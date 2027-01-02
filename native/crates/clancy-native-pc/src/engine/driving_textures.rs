//! Textures keep their detail while the player drives fast, as long as the card has room, build 1.0.2.1 only (`CLANCY_DRIVING_TEXTURES`, on unless `0` or
//! `off`).
//!
//! From 28 m/s on (about 100 km/h) the title turns down whoever asks for finer levels of a texture than there are (title+0x4fcab50): it gives none for
//! what is small in the picture, and the second level, or the first, for the rest. Who asks takes the answer for what it is to have. So a texture that wants
//! one level more than it has loses those it has, and a road that was sharp becomes the coarsest there is for as long as the ride is fast. For the console's
//! disk and memory that may have been worth it.
//!
//! Here the title's rule is asked as before, at each of the nine places that do; but while the card has room ([`Room`]) whoever asks gets what they ask for.
//! Without room the answer is the title's, whatever it is.
//!
//! (Origin: native/NOTICE.md.)
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SWITCH: &str = "CLANCY_DRIVING_TEXTURES";

/// `(the level wanted, the level there is, what it is for or nothing) -> the level to have`. (0: none besides the texture's own coarse ones.)
const RULE: usize = 0x4FC_AB50;
const ASKS: [(usize, [u8; 5]); 9] = [
    (0x25_454E, [0xE8, 0xFD, 0x65, 0xD7, 0x04]),
    (0x25_4676, [0xE8, 0xD5, 0x64, 0xD7, 0x04]),
    (0x62_BF40, [0xE8, 0x0B, 0xEC, 0x99, 0x04]),
    (0x62_C170, [0xE8, 0xDB, 0xE9, 0x99, 0x04]),
    (0x21F_AEB2, [0xE8, 0x99, 0xFC, 0xDC, 0x02]),
    (0x4FC_A73C, [0xE8, 0x0F, 0x04, 0x00, 0x00]),
    (0x4FC_A7CB, [0xE8, 0x80, 0x03, 0x00, 0x00]),
    (0x548_E7AD, [0xE8, 0x9E, 0xC3, 0xB3, 0xFF]),
    (0x548_E81E, [0xE8, 0x2D, 0xC3, 0xB3, 0xFF]),
];
const _: () = {
    let mut i = 0;
    while i < ASKS.len() {
        let (at, b) = ASKS[i];
        assert!((at + 5).wrapping_add_signed(i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as isize) == RULE);
        i += 1;
    }
};

type Rule = extern "system" fn(u32, u32, usize) -> u32;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ROOMY: AtomicBool = AtomicBool::new(false);
/// Requests the title would have turned down: those that got what they asked for here, and those that did not.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

extern "system" fn asked(wanted: u32, now: u32, object: usize) -> u32 {
    // SAFETY: the title's own function with its own arguments.
    let title = unsafe { std::mem::transmute::<usize, Rule>(BASE.load(Acquire) + RULE) }(wanted, now, object);
    if title as u8 >= wanted as u8 {
        return title;
    }
    let roomy = ROOMY.load(Relaxed);
    COUNTS[usize::from(!roomy)].fetch_add(1, Relaxed);
    if roomy { wanted } else { title }
}

const MIB: u64 = 1 << 20;
/// What the card has to have left, and for so many seconds, before textures get what they ask for; and with how little it is over at once. (The first is what
/// [`super::texture_relief`] wants before it gives anything back, the other what the engine's budgets want before they grow.)
const ROOM: i64 = 640 << 20;
const LEAST: i64 = 128 << 20;
const RESTS: u32 = 5;
/// The engine takes 200 MiB off the budget for textures before it compares, and over it all of them get coarser.
const OFF: u64 = 200 * MIB;
const NEAR: u64 = 250 * MIB;

/// Whether the card has room.
#[derive(Debug, Default)]
struct Room {
    open: bool,
    calm: u32,
}

impl Room {
    /// A second has passed. `left`: what the card has before it is near its limit, without some of the textures it keeps for later; `textures`: what those of the
    /// engine's pool have, and may have; `relieved`: far ones are held coarser already, for the card was full.
    fn second(&mut self, left: Option<i64>, [used, most]: [u64; 2], relieved: bool) -> bool {
        let left = left.unwrap_or(i64::MIN);
        if relieved || left < LEAST || used + OFF > most {
            *self = Room::default();
        } else if left >= ROOM && used + NEAR <= most {
            self.calm = (self.calm + 1).min(RESTS);
            self.open |= self.calm == RESTS;
        } else {
            self.calm = 0;
        }
        self.open
    }
}

/// Once a frame; `now` is asked once a second, for what [`Room::second`] wants to know.
pub(crate) fn frame(now: impl FnOnce() -> (Option<i64>, [u64; 2])) {
    static STATE: Mutex<(Room, Option<Instant>)> = Mutex::new((Room { open: false, calm: 0 }, None));
    if BASE.load(Relaxed) == 0 {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (room, last) = &mut *state;
    if last.is_some_and(|last| last.elapsed() < Duration::from_secs(1)) {
        return;
    }
    *last = Some(Instant::now());
    let (left, textures) = now();
    let roomy = room.second(left, textures, super::texture_relief::farther() > 1.0);
    if ROOMY.swap(roomy, Relaxed) != roomy {
        tracing::debug!("textures at speed: {}", if roomy { "the card has room, they get what they ask for" } else { "the card has no room, they get what the game gives them" });
    }
}

/// For the log, since the last one.
pub(super) fn line() -> String {
    if BASE.load(Relaxed) == 0 {
        return String::new();
    }
    let [given, held] = [0, 1].map(|i: usize| COUNTS[i].swap(0, Relaxed));
    let room = if ROOMY.load(Relaxed) { "room" } else { "no room" };
    format!("; at speed {given} requests got their detail and {held} were held back (the card has {room})")
}

/// Puts it in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    if !super::stays_on(SWITCH) {
        return tracing::info!("textures at speed: left as the game has it ({SWITCH})");
    }
    // SAFETY: the retail image mapped at `base`.
    if !ASKS.iter().all(|&(at, code)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, 5) } == code) {
        return tracing::warn!("textures at speed: the game's code is not the one read; left as it is ({SWITCH})");
    }
    BASE.store(base, Release);
    // SAFETY: as above, and nothing of it runs yet; each call is compared, and `asked` has the signature of what it stands in for. (Each works alone.)
    match ASKS.iter().try_for_each(|(at, code)| unsafe { clancy_native_loader::call_site(base + at, code, asked as *const () as usize) }) {
        Ok(()) => tracing::info!("textures at speed: they keep their detail while the card has room ({SWITCH})"),
        Err(e) => tracing::warn!("textures at speed: not everywhere ({SWITCH}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLENTY: [u64; 2] = [800 * MIB, 1855 * MIB];

    #[test]
    fn there_is_room_after_a_while_and_none_at_once() {
        let mut room = Room::default();
        let mut after = |seconds: u32, left: Option<i64>, textures, relieved| (0..seconds).map(|_| room.second(left, textures, relieved)).last().unwrap();
        assert!(!after(RESTS - 1, Some(ROOM), PLENTY, false));
        assert!(after(1, Some(ROOM), PLENTY, false));
        assert!(after(99, Some(LEAST), PLENTY, false), "what they take does not end it");
        for (left, textures, relieved) in [
            (Some(LEAST - 1), PLENTY, false),
            (None, PLENTY, false),
            (Some(ROOM), PLENTY, true),
            (Some(ROOM), [1656 * MIB, 1855 * MIB], false),
        ] {
            assert!(!after(1, left, textures, relieved), "{left:?} {textures:?} {relieved}");
            assert!(!after(RESTS - 1, Some(ROOM), PLENTY, false));
            assert!(after(1, Some(ROOM), PLENTY, false));
        }
    }

    /// A card that is full never has any, however long it takes, nor one that only has some now and then.
    #[test]
    fn a_full_card_has_what_the_game_gives_it() {
        let mut room = Room::default();
        for second in 0..1000 {
            let left = if second % RESTS == 0 { ROOM - 1 } else { 4 * ROOM };
            assert!(!room.second(Some(left), PLENTY, false));
        }
        assert!((0..1000).all(|i| !room.second(Some(i64::from(i % 600) * (1 << 20)), PLENTY, false)));
    }

    /// The title's own rule from the player's copy, by its nine calls of it: fast and slow, with room and without. With `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn the_titles_rule_holds_without_room_and_not_with_it() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        // SAFETY: the program laid out, of which nothing else runs; the three are what its rule reads (rides, how fast, from when on; and only the first level).
        let ride = |fast: f32, strict: u8| unsafe {
            ((base + 0x98D_781D) as *mut u8).write(1);
            ((base + 0x98D_7810) as *mut f32).write(fast);
            ((base + 0x98D_7830) as *mut f32).write(28.0);
            ((base + 0x98D_7820) as *mut u8).write(strict);
        };
        // How large the thing is in the picture is at 0xC8 of it.
        let (mut near, far) = ([0f32; 0x34], [0f32; 0x34]);
        near[0xC8 / 4] = 1.0e6;
        let objects = [near.as_ptr() as usize, far.as_ptr() as usize, 0];
        let all = || -> Vec<(u32, u32, usize)> { (0..=4).flat_map(|wanted| (0..=4).flat_map(move |now| (0..3).map(move |object| (wanted, now, object)))).collect() };
        // SAFETY: the title's own function, before anything is changed.
        let rule: Rule = unsafe { std::mem::transmute(base + RULE) };
        let titles = |fast, strict| -> Vec<u32> {
            ride(fast, strict);
            all().into_iter().map(|(wanted, now, object)| rule(wanted, now, objects[object]) & 0xFF).collect()
        };
        let kinds = [(40.0, 0), (40.0, 1), (10.0, 0)];
        let was = kinds.map(|(fast, strict)| titles(fast, strict));
        // What is wrong with it: one that has three levels and wants the fourth is left with two, or none.
        ride(40.0, 0);
        assert_eq!(objects.map(|object| rule(4, 3, object)), [2, 0, 0]);

        install(crate::title::BUILD, base);
        for (at, code) in ASKS {
            // SAFETY: five bytes of the program laid out, which are a call now; what it leads to has the rule's signature.
            let here: Rule = unsafe {
                let now = ((base + at) as *const [u8; 5]).read();
                assert!(now[0] == 0xE8 && now != code, "{at:#x}");
                std::mem::transmute((base + at + 5).wrapping_add_signed(i32::from_le_bytes([now[1], now[2], now[3], now[4]]) as isize))
            };
            for ((fast, strict), was) in kinds.into_iter().zip(&was) {
                ride(fast, strict);
                for ((wanted, now, object), &was) in all().into_iter().zip(was) {
                    ROOMY.store(false, Relaxed);
                    assert_eq!(here(wanted, now, objects[object]) & 0xFF, was, "without room as the title has it");
                    ROOMY.store(true, Relaxed);
                    assert_eq!(here(wanted, now, objects[object]) & 0xFF, wanted, "with room what is asked for: {wanted} {now} {object}");
                }
            }
        }
        let [given, held] = [0, 1].map(|i: usize| COUNTS[i].load(Relaxed));
        assert!(given != 0 && given == held);
    }
}
