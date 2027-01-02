//! How much of the card's memory the game may take, and what goes beside it when that is not enough (`docs/PC_RENDER.md`, "A limit for the card's
//! memory").
//!
//! Windows says what it gives us of the card. The player may want the game to stay under less ([`set_most`]). And with [`set_beside`] the textures of the
//! files go into ordinary memory where the card would come nearer than a tenth to that: the card reads them there over the bus, which is slow, but
//! what it draws into and its structures for rays keep their places. (Without it Windows chooses what goes, and brings it back late.)
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

/// Bytes the player lets the game have (0: what Windows gives).
static MOST: AtomicU64 = AtomicU64::new(0);
static BESIDE: AtomicBool = AtomicBool::new(false);
/// So much stays free under the limit at the least.
const FREE: u64 = 512 << 20;
/// So much of the PC's memory, and of what Windows can promise of it, is left to others.
const OTHERS: u64 = 2 << 30;
/// Bytes of the PC's memory that old pictures have by now ([`super::asleep`]).
static ASLEEP: AtomicU64 = AtomicU64::new(0);

/// The game is to stay under so many MiB of the card's memory; none: under what Windows gives it. Counts at once.
pub(crate) fn set_most(mib: Option<u64>) {
    let bytes = mib.unwrap_or(0) << 20;
    if MOST.swap(bytes, Relaxed) != bytes {
        tracing::info!("PC renderer: the card's memory: {}", mib.map_or("as much as Windows gives".into(), |mib| format!("{mib} MiB at the most")));
    }
}

/// Whether the player left the card budget to Windows.
pub(super) fn automatic() -> bool {
    MOST.load(Relaxed) == 0
}

/// Textures of the files go into ordinary memory when the card's comes near its limit. Counts at once.
pub(crate) fn set_beside(on: bool) {
    if BESIDE.swap(on, Relaxed) != on {
        tracing::info!("PC renderer: textures go beside the card when its memory comes near the limit: {}", if on { "yes" } else { "no" });
    }
}

pub(crate) fn beside() -> bool {
    BESIDE.load(Relaxed) || OVER.load(Relaxed)
}

/// The game has more on the card than there is room for, and that does not pass: textures go beside it unasked, as many as it takes.
///
/// Windows moves out what it likes then. On a player's card of 8 GB it was what the rays walk through, 384 MiB of it with 175 too many in use: three
/// passes took 255 ms of each frame, and as nothing of ours ever went, that stayed so for as long as the player looked on.
static OVER: AtomicBool = AtomicBool::new(false);
/// By so much more than there is room for. (Windows goes on for a while then: in players' logs from three PCs it moved something out in 1 look of 20 up to
/// 256 MiB over, at 28 fps, in 1 of 3 from there to 512, at 6 fps, and in 9 of 10 beyond.)
const MARGIN: u64 = 64 << 20;
/// It has to stay so for this long. (Every scene that begins goes over for a moment.)
const LASTS: Duration = Duration::from_secs(3);
/// By so much more than there is room for Windows does not wait either: for this long then. (Players' cards of 8 GB went over by 400 MiB and more in a
/// second, with the map or the binoculars; what it moved out in the next ones never came back, and the light took 100 ms of each frame from then on.)
pub(super) const FAR: u64 = 256 << 20;
const LASTS_FAR: Duration = Duration::from_millis(500);
/// It is over when there has been so much room for a while.
const ROOMY: u64 = 1 << 30;
const ROOMY_LASTS: Duration = Duration::from_secs(20);
/// So much is left free under the limit meanwhile: less than with [`set_beside`], for every texture out there costs time too. (What
/// the engine draws into comes at once, 170 MiB in a player's log: that ends 106 over, which Windows bears ([`MARGIN`]). With 192 MiB free 3 % of the frames a second
/// went to textures read over the bus. New structures for rays wait for their turn ([`super::rays_turns`]).)
const CLOSE: u64 = 64 << 20;
/// Of that, a texture that has just come and is read much may have so much until the next look, when others leave for it. (Two heaps.)
const LENT: i64 = 32 << 20;
/// What counts least on the card ([`super::stale`]) goes before anything of the picture does, so it is as good as free: that much less than [`CLOSE`] has to be.
/// So much stays free all the same, for what comes between two looks.
const CLOSEST: u64 = 64 << 20;
static BEHIND: AtomicU64 = AtomicU64::new(0);
/// Unasked, textures come back as soon as there is room for them and so much more. (A card of 8 GB never has the gigabyte free that those wait for who
/// asked to have them there. A player's had 276 MiB of them beside it with 500 free, for the rest of the session, 672 later, and drew 11 to 20 fps. They come one heap of 16 MiB after the other, with a look at the room before each: what
/// is asked for besides only has to be more than what comes and goes from one second to the next.)
const COMFORT_CLOSE: i64 = 64 << 20;

/// So many bytes on the card count least.
pub(super) fn set_behind(bytes: u64) {
    BEHIND.store(bytes, Relaxed);
}

/// How much room there has to be besides for textures to come back to the card, if `asked` is what those want who chose it.
pub(super) fn comfort(asked: i64) -> i64 {
    comfort_by(asked, BESIDE.load(Relaxed), OVER.load(Relaxed))
}

/// How far a texture that has just come and is read much may go below what is to stay free ([`LENT`]). Who asked for more room gets all of it.
pub(super) fn lent() -> i64 {
    lent_by(BESIDE.load(Relaxed), OVER.load(Relaxed))
}

fn lent_by(asked: bool, over: bool) -> i64 {
    if over && !asked { LENT } else { 0 }
}

fn comfort_by(most: i64, asked: bool, over: bool) -> i64 {
    if over && !asked { COMFORT_CLOSE } else { most }
}

/// Since when the card has been too full, or roomy again.
#[derive(Clone, Copy, Default)]
pub(super) struct Fullness {
    over: bool,
    since: Option<Instant>,
}

impl Fullness {
    /// `used` bytes of a limit of `room`, now. Whether textures are to go beside the card.
    fn step(&mut self, [used, room]: [u64; 2], now: Instant) -> bool {
        let far = used > room + FAR;
        let (turns, lasts) = if self.over { (used + ROOMY <= room, ROOMY_LASTS) } else { (used > room + MARGIN, if far { LASTS_FAR } else { LASTS }) };
        if !turns {
            self.since = None;
        } else if now.saturating_duration_since(*self.since.get_or_insert(now)) >= lasts {
            *self = Fullness { over: !self.over, since: None };
        }
        self.over
    }

    /// The same for the whole game. (`CLANCY_CARD_RELIEF=0`: never.)
    pub(super) fn look(&mut self, memory: [u64; 2]) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| !std::env::var("CLANCY_CARD_RELIEF").is_ok_and(|v| matches!(v.trim(), "0" | "off"))) {
            return;
        }
        let over = self.step(memory, Instant::now());
        if OVER.swap(over, Relaxed) != over {
            let [used, room] = memory.map(|bytes| bytes >> 20);
            tracing::info!("PC renderer: the card is {} ({used} of {room} MiB): the files' textures {}", if over { "too full" } else { "roomy again" }, if over { "go beside it, a few at a time, until the rest fits" } else { "stay on it" });
        }
    }
}

/// What Windows gave us of a card of 8 GB while a window of ours was in front.
///
/// As soon as another one is, it gives some 750 MiB less, also with memory free all over the card; and it need not take anything away. The textures went by
/// that. So what there was in front counts on, unless memory of ours lies outside the card: then Windows wants it for somebody, and what it says counts until
/// the game has been in front for a while. (Origin: NOTICE.md.)
#[derive(Default)]
struct Front {
    room: u64,
    /// When another window was last seen in front.
    away: Option<Instant>,
    /// Something was moved out since, or nobody can say.
    moved: bool,
}

const EIGHT: std::ops::RangeInclusive<u64> = 7680 << 20..=8704 << 20;
/// Windows takes a moment to give all of it back.
const BACK: Duration = Duration::from_secs(5);

impl Front {
    /// `outside`: bytes of ours that were moved out of the card, if anybody knows.
    fn sees(&mut self, room: u64, in_front: bool, outside: Option<u64>, now: Instant) {
        if !in_front {
            self.away = Some(now);
        }
        if self.away.is_none_or(|at| now.saturating_duration_since(at) >= BACK) {
            *self = Front { room, away: None, moved: false };
        } else {
            self.moved |= outside.is_none_or(|bytes| bytes >= super::strayed::WORTH_A_WORD);
        }
    }

    /// What counts where Windows gives `room`. (With a quarter less than in front somebody else has the card.)
    fn gives(&self, room: u64) -> u64 {
        let counts_on = self.away.is_some() && !self.moved && room >= self.room / 4 * 3;
        if counts_on { room.max(self.room) } else { room }
    }
}

static FRONT: std::sync::Mutex<Option<Front>> = std::sync::Mutex::new(None);

fn front() -> std::sync::MutexGuard<'static, Option<Front>> {
    FRONT.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether this is a card for that. (Nobody says under Wine what was moved out. `CLANCY_NATIVE_CARD_BEHIND=0`: the limit as Windows says it.)
fn counts_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let Some(card) = super::card::get() else { return false };
    *ON.get_or_init(|| EIGHT.contains(&card.memory) && !super::card::shares_memory() && !crate::panels::on_wine() && super::stays_on("CLANCY_NATIVE_CARD_BEHIND"))
}

/// A frame ended, and Windows gives us so many bytes of the card now.
pub(super) fn given(room: u64) {
    if !counts_on() {
        return;
    }
    let (in_front, outside) = (crate::panels::in_front(), super::strayed::known().then(super::strayed::bytes));
    let mut front = front();
    let front = front.get_or_insert_default();
    let was = front.gives(room) > room;
    front.sees(room, in_front, outside, Instant::now());
    let counts = front.gives(room);
    if (counts > room) != was {
        let [room, counts] = [room, counts].map(|bytes| bytes >> 20);
        if was {
            tracing::info!("PC renderer: what Windows gives of the card counts again: {room} MiB{}", if front.moved { ", for some of ours was moved out" } else { "" });
        } else {
            tracing::info!("PC renderer: behind another window Windows gives {room} MiB of the card; the {counts} from before count while nothing of ours is moved out");
        }
    }
}

/// Of so many bytes that there are, those the game may have.
pub(crate) fn of(bytes: u64) -> u64 {
    let bytes = if counts_on() { front().as_ref().map_or(bytes, |front| front.gives(bytes)) } else { bytes };
    match MOST.load(Relaxed) {
        0 => bytes,
        most => bytes.min(most),
    }
}

/// What is left until textures go beside the card (below nought: what is over), with `used` bytes of a limit of `room`.
pub(super) fn left([used, room]: [u64; 2]) -> i64 {
    let line = room.saturating_sub((room / 10).max(FREE));
    line as i64 - used as i64
}

/// The same for the files' textures, which go by a nearer line where nobody asked for that ([`OVER`]).
pub(super) fn left_for_files(memory: [u64; 2]) -> i64 {
    left_by(memory, BEHIND.load(Relaxed), BESIDE.load(Relaxed), OVER.load(Relaxed))
}

fn left_by([used, room]: [u64; 2], behind: u64, asked: bool, over: bool) -> i64 {
    if over && !asked { room.saturating_sub(CLOSE.saturating_sub(behind).max(CLOSEST)) as i64 - used as i64 } else { left([used, room]) }
}

/// Memory of the PC's own that only the card uses.
pub(super) fn ordinary() -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_CUSTOM,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE,
        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
        ..Default::default()
    }
}

/// The PC's memory in bytes: all there is, what is free of it, and what Windows can still promise.
fn of_the_pc() -> Option<[u64; 3]> {
    // SAFETY: a plain question with a structure that says how large it is.
    let said = unsafe {
        let mut all: MEMORYSTATUSEX = std::mem::zeroed();
        all.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut all) != 0).then_some(all)
    };
    said.map(|all| [all.ullTotalPhys, all.ullAvailPhys, all.ullAvailPageFile])
}

/// Old pictures have so many bytes of it now.
pub(super) fn set_asleep(bytes: u64) {
    ASLEEP.store(bytes, Relaxed);
}

/// Whether the PC has so many bytes of its memory for the card, with enough left for everybody else.
pub(super) fn ordinary_has(bytes: u64) -> bool {
    of_the_pc().is_some_and(|pc| fits(pc, ASLEEP.load(Relaxed), bytes))
}

/// `asleep`: what old pictures have. They may go below [`OTHERS`], and as much as they may take of that counts as free here. Else nobody would have room for
/// anything more once they are there, and the files' textures would stay small on a card that has room again.
fn fits([all, free, promised]: [u64; 3], asleep: u64, bytes: u64) -> bool {
    (free + asleep.min(OTHERS - beside_asleep(all))).min(promised) >= bytes + OTHERS
}

/// The same for an old picture ([`super::asleep`]), which may take what the textures kept in the PC's memory leave free.
pub(super) fn ordinary_has_for_asleep(bytes: u64) -> bool {
    of_the_pc().is_some_and(|pc| fits_asleep(pc, bytes))
}

fn fits_asleep([all, free, promised]: [u64; 3], bytes: u64) -> bool {
    // (What Windows can promise is another matter: at the end of that the game stops, however much is free.)
    free >= bytes + beside_asleep(all) && promised >= bytes + OTHERS
}

/// So much of a PC's memory stays free beside old pictures. The textures kept for later fill the memory until [`OTHERS`] are free, so by that line there
/// was next to never room on a PC with 16 GB, and old pictures stayed on a full card. `CLANCY_NATIVE_PICTURES_SLEEP_CLOSER=0`: [`OTHERS`] on every PC.
fn beside_asleep(all: u64) -> u64 {
    static CLOSER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *CLOSER.get_or_init(|| super::stays_on("CLANCY_NATIVE_PICTURES_SLEEP_CLOSER")) { sixteenth(all) } else { OTHERS }
}

/// 1 GiB of 16 and less, [`OTHERS`] from 32 on. (Windows says a little less than what is built in.)
fn sixteenth(all: u64) -> u64 {
    (all.next_multiple_of(4 << 30) / 16).clamp(1 << 30, OTHERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_behind_another_window_keeps_its_limit_while_nothing_is_moved_out() {
        const MIB: u64 = 1 << 20;
        assert!([7899, 8018, 8188].iter().all(|mib| EIGHT.contains(&(mib * MIB))) && [6141, 10_053, 12_282].iter().all(|mib| !EIGHT.contains(&(mib * MIB))));
        let begun = Instant::now();
        let at = |seconds| begun + Duration::from_secs(seconds);
        let mut front = Front::default();
        assert_eq!(front.gives(7041 * MIB), 7041 * MIB, "nothing was seen yet");
        front.sees(7041 * MIB, true, Some(0), at(0));
        assert_eq!([7041, 7300, 6309].map(|mib| front.gives(mib * MIB) / MIB), [7041, 7300, 6309], "in front it is what Windows says");
        // Another window, and back: until Windows has given all of it back.
        for second in 1..200 {
            front.sees(6309 * MIB, false, Some(0), at(second));
            assert_eq!([6309, 7300, 5000, 0].map(|mib| front.gives(mib * MIB) / MIB), [7041, 7300, 5000, 0]);
        }
        front.sees(6309 * MIB, true, Some(0), at(203));
        assert_eq!(front.gives(6309 * MIB), 7041 * MIB);
        front.sees(7050 * MIB, true, Some(0), at(204));
        assert_eq!(front.gives(6309 * MIB), 6309 * MIB, "in front for good");
        // Something was moved out, or nobody can say: what Windows says counts, until the game was in front for a while, also where it is back before.
        for (n, outside) in [Some(super::super::strayed::WORTH_A_WORD), None].into_iter().enumerate() {
            let from = 300 + 100 * n as u64;
            front.sees(7050 * MIB, true, Some(0), at(from - 10));
            front.sees(6309 * MIB, false, Some(0), at(from));
            assert_eq!(front.gives(6309 * MIB), 7050 * MIB);
            for (second, outside) in [(1, outside), (2, Some(0))] {
                front.sees(6309 * MIB, false, outside, at(from + second));
                assert_eq!(front.gives(6309 * MIB), 6309 * MIB);
            }
            front.sees(6309 * MIB, true, Some(0), at(from + 6));
            assert_eq!(front.gives(6309 * MIB), 6309 * MIB, "too soon");
        }
        // With something outside from before, it never counts on.
        front.sees(7050 * MIB, true, Some(300 * MIB), at(600));
        front.sees(6309 * MIB, false, Some(300 * MIB), at(601));
        assert_eq!(front.gives(6309 * MIB), 6309 * MIB);
    }

    #[test]
    fn a_pc_with_less_memory_keeps_less_of_it_free_beside_old_pictures() {
        const MIB: u64 = 1 << 20;
        for (built_in, stays) in [(8, 1024), (16, 1024), (24, 1536), (32, 2048), (64, 2048)] {
            let all = built_in * 1024 * MIB - 150 * MIB;
            let fits = |free: u64, promised: u64| fits_asleep([all, free * MIB, promised * MIB], 32 * MIB);
            assert_eq!([fits(stays + 31, 8192), fits(stays + 32, 8192)], [false, true], "{built_in} GB");
            assert_eq!([fits(6144, 2048 + 31), fits(6144, 2048 + 32)], [false, true], "{built_in} GB, by what Windows promises");
        }
    }

    /// What they have does not count against anybody else, down to where they stop themselves and no further.
    #[test]
    fn old_pictures_take_no_room_from_others() {
        const MIB: u64 = 1 << 20;
        for (built_in, asleep, stays) in [(16, 0, 2048), (16, 512, 1536), (16, 1024, 1024), (16, 4096, 1024), (24, 4096, 1536), (32, 4096, 2048)] {
            let has = |free: u64, promised: u64| fits([built_in * 1024 * MIB - 150 * MIB, free * MIB, promised * MIB], asleep * MIB, 32 * MIB);
            assert_eq!([has(stays + 31, 8192), has(stays + 32, 8192)], [false, true], "{built_in} GB, {asleep} MiB of them");
            assert_eq!([has(6144, 2048 + 31), has(6144, 2048 + 32)], [false, true], "{built_in} GB, by what Windows promises");
        }
    }

    #[test]
    fn a_card_that_stays_too_full_sends_textures_beside_it_until_there_is_room() {
        const MIB: u64 = 1 << 20;
        let (mut card, begins) = (Fullness::default(), Instant::now());
        let mut at = |used: u64, second: u64| card.step([used * MIB, 7219 * MIB], begins + Duration::from_secs(second));
        assert!(!at(7219, 0) && !at(7219, 30), "full is not too full");
        assert!(!at(7283, 31) && !at(7283, 60), "nor is a little over");
        assert!(!at(7394, 61) && !at(7394, 63));
        assert!(!at(7000, 64) && !at(7394, 65) && !at(7394, 67), "it passed: anew");
        assert!(at(7394, 68));
        assert!(at(6900, 100) && at(6900, 200), "it only just fits");
        // Far over it does not wait so long.
        let mut far = Fullness::default();
        let mut soon = |used: u64, ms: u64| far.step([used * MIB, 7219 * MIB], begins + Duration::from_millis(ms));
        assert!(!soon(7600, 0) && !soon(7600, 400) && !soon(7000, 450) && !soon(7600, 500) && !soon(7600, 900) && soon(7600, 1000));
        assert!(at(6000, 201) && at(6000, 220));
        assert!(!at(6000, 221));
    }

    #[test]
    fn unasked_no_more_goes_than_has_to() {
        const MIB: i64 = 1 << 20;
        let memory = [7394 << 20, 7219 << 20];
        assert_eq!(left_by(memory, 0, false, true) / MIB, -239);
        assert!(left_by(memory, 0, true, true) < left_by(memory, 0, false, true), "who asks for it gets more room");
        assert_eq!(left_by(memory, 0, false, false), left(memory));
    }

    #[test]
    fn what_counts_least_makes_room_and_never_all_of_it() {
        const MIB: u64 = 1 << 20;
        // A player's RX 7600 while it drew 13 fps.
        let memory = [6170 * MIB, 6426 * MIB];
        let left = |behind: u64| left_by(memory, behind * MIB, false, true) / MIB as i64;
        assert_eq!([0, 100, 128, 278, 5000].map(left), [192; 5]);
        assert_eq!(left_by(memory, 278 * MIB, true, true), left_by(memory, 0, true, true), "who asks for more room gets it");
        // They come back unasked sooner than for those who asked.
        assert_eq!([(false, true), (true, true), (true, false), (false, false)].map(|(asked, over)| comfort_by(7, asked, over)), [COMFORT_CLOSE, 7, 7, 7]);
        assert_eq!([(false, true), (true, true), (true, false), (false, false)].map(|(asked, over)| lent_by(asked, over)), [LENT, 0, 0, 0]);
        const { assert!((LENT as u64) < CLOSEST) };
    }

    #[test]
    fn a_tenth_stays_free_and_half_a_gigabyte_at_the_least() {
        const GIB: u64 = 1 << 30;
        assert_eq!(left([4 * GIB, 10 * GIB]), 5 * GIB as i64);
        assert_eq!(left([4 * GIB, 4 * GIB]), -(FREE as i64));
        assert_eq!(left([GIB, 0]), -(GIB as i64));
    }
}
