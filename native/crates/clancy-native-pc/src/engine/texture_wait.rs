//! How far the textures in the picture are behind what the title wants of them, for the log, build 1.0.2.1 only (`CLANCY_TEXTURE_WAIT`, on unless `0` or
//! `off`). Nothing in the picture changes by it.
//!
//! The title has its textures in groups, and goes through all of them again and again: which detail each is wanted in, by who looks at it, and which it has.
//! Where the two differ it asks for a change; the changes wait in four lists, and go from there into jobs, which are done one behind the other. Four times a
//! second one such round is counted, and right after it what waits, under the title's own lock for that.
//!
//! (Origin: native/NOTICE.md.)
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SWITCH: &str = "CLANCY_TEXTURE_WAIT";

/// The call that says in which detail a group is wanted (0 to 3, the finest; 4: by nobody), for groups that are settled.
const WANTS: (usize, [u8; 5]) = (0x4DA_B6BD, [0xE8, 0x5E, 0x00, 0x00, 0x00]);
/// The call that fills the next job from the lists, right after the round; `(all at once)`.
const FILLS: (usize, [u8; 5]) = (0x1B_2B56, [0xE8, 0x65, 0x00, 0x00, 0x00]);
const WANT: usize = WANTS.0 + 5 + 0x5E;
const FILL: usize = FILLS.0 + 5 + 0x65;
/// In a group: what it has at bits 4 to 6, and the finest there is of it at bits 1 to 3.
const HAS: usize = 0xD;
const FINEST: usize = 0xE;
const NOBODY: u8 = 4;

/// The first of the jobs that wait; each begins with the address of the next.
const JOBS: usize = 0x9C3_D808;
/// The last node of each of the four lists, every four bytes, and where the nodes are: 16 bytes each, the one before at +2, counted from 1.
const LISTS: usize = 0x98D_26A8;
const NODES: usize = 0x98C_C2D0;
/// Whether the player rides, how fast, and from when on that is fast.
pub(crate) const RIDES: usize = 0x98D_781D;
pub(crate) const SPEED: usize = 0x98D_7810;
const FAST: usize = 0x98D_7830;

const EVERY: Duration = Duration::from_millis(250);
const TOLD_EVERY: Duration = Duration::from_secs(30);

static BASE: AtomicUsize = AtomicUsize::new(0);
/// This round counts.
static COUNTS: AtomicBool = AtomicBool::new(false);
static AT_SPEED: AtomicBool = AtomicBool::new(false);

/// What was counted since the last line, slow and fast: groups somebody looks at, those with less than wanted, those with less by two or more.
static GROUPS: [[AtomicU64; 3]; 2] = [const { [const { AtomicU64::new(0) }; 3] }; 2];
/// How often was looked, and the jobs and the changes that waited: all together, and the most.
static LOOKS: AtomicU64 = AtomicU64::new(0);
static WAITED: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];

/// By how much a group has less than is wanted of it; nothing if nobody looks at it.
fn behind(wanted: u8, has: u8, finest: u8) -> Option<u8> {
    let has = if has >= NOBODY { 0 } else { has };
    (wanted < NOBODY).then(|| wanted.min(finest).saturating_sub(has))
}

extern "system" fn wants(group: usize) -> u8 {
    // SAFETY: the title's own function and group.
    let wanted = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u8>(BASE.load(Relaxed) + WANT) }(group);
    if COUNTS.load(Relaxed) {
        // SAFETY: the same group, whose two bytes the title reads next.
        let [has, finest] = unsafe { [((group + HAS) as *const u8).read() >> 4 & 7, ((group + FINEST) as *const u8).read() >> 1 & 7] };
        if let Some(behind) = behind(wanted, has, finest) {
            let counts = &GROUPS[usize::from(AT_SPEED.load(Relaxed))];
            counts.iter().take(1 + usize::from(behind.min(2))).for_each(|count| _ = count.fetch_add(1, Relaxed));
        }
    }
    wanted
}

/// The jobs and the changes that wait.
///
/// # Safety
/// `base` is where the title is, and the caller has its lock for these, or nothing of it runs.
unsafe fn waiting(base: usize) -> [u64; 2] {
    /// Far more than there are. (Should one be changed meanwhile after all, this still ends.)
    const MOST_JOBS: u64 = 4096;
    const MOST: u64 = 1 << 16;
    // SAFETY: by contract: the title's own lists, as it goes through them itself.
    unsafe {
        let (mut jobs, mut job) = (0, ((base + JOBS) as *const usize).read());
        while job != 0 && jobs < MOST_JOBS {
            jobs += 1;
            job = (job as *const usize).read();
        }
        let nodes = ((base + NODES) as *const usize).read();
        let mut changes = 0;
        for list in 0..4 {
            let mut node = ((base + LISTS + 4 * list) as *const u16).read();
            while nodes != 0 && node != 0 && changes < MOST {
                changes += 1;
                node = ((nodes + 16 * (usize::from(node) - 1) + 2) as *const u16).read();
            }
        }
        [jobs, changes]
    }
}

extern "system" fn fills(all: u8) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let base = BASE.load(Relaxed);
    if COUNTS.swap(false, Relaxed) {
        // SAFETY: the title calls this with its lock for them.
        let waiting = unsafe { waiting(base) };
        LOOKS.fetch_add(1, Relaxed);
        for ([all, most], now) in WAITED.iter().zip(waiting) {
            all.fetch_add(now, Relaxed);
            most.fetch_max(now, Relaxed);
        }
    } else if let Ok(mut last) = LAST.try_lock()
        && last.is_none_or(|last| last.elapsed() >= EVERY)
    {
        *last = Some(Instant::now());
        // SAFETY: three numbers of the title's own.
        let fast = unsafe {
            let number = |at: usize| ((base + at) as *const f32).read();
            ((base + RIDES) as *const u8).read() == 1 && number(SPEED) >= number(FAST)
        };
        AT_SPEED.store(fast, Relaxed);
        COUNTS.store(true, Relaxed);
    }
    // SAFETY: the title's own function with its own argument.
    unsafe { std::mem::transmute::<usize, extern "system" fn(u8)>(base + FILL)(all) };
}

fn share([all, coarser, far]: [u64; 3]) -> String {
    if all == 0 {
        return "none".into();
    }
    let part = |of: u64| of as f64 * 100.0 / all as f64;
    format!("{:.2} % ({:.2} % by two levels or more)", part(coarser), part(far))
}

/// What was counted since the last time; nothing if nothing was.
fn take() -> Option<String> {
    let looks = LOOKS.swap(0, Relaxed);
    let groups = GROUPS.each_ref().map(|counts| counts.each_ref().map(|count| count.swap(0, Relaxed)));
    let [jobs, changes] = WAITED.each_ref().map(|[all, most]| {
        let (all, most) = (all.swap(0, Relaxed), most.swap(0, Relaxed));
        format!("{:.1} (most {most})", all as f64 / looks.max(1) as f64)
    });
    (looks != 0).then(|| {
        format!(
            "textures: groups in use coarser than wanted: {}, at speed {}; waiting: {jobs} jobs, {changes} changes{}",
            share(groups[0]),
            share(groups[1]),
            super::driving_textures::line()
        )
    })
}

/// Once a frame.
pub(crate) fn frame() {
    static TOLD: Mutex<Option<Instant>> = Mutex::new(None);
    if BASE.load(Relaxed) == 0 {
        return;
    }
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.get_or_insert_with(Instant::now).elapsed() < TOLD_EVERY {
        return;
    }
    *told = Some(Instant::now());
    if let Some(line) = take() {
        tracing::info!("{line}");
    }
}

/// The last of it, as the game ends in a crash. (Nobody is waited for here.)
pub(crate) fn last_line() -> Option<String> {
    take()
}

/// Puts it in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    if !super::stays_on(SWITCH) {
        return tracing::info!("textures: how far they are behind is not counted ({SWITCH})");
    }
    BASE.store(base, Release);
    let calls = [(FILLS, fills as *const () as usize), (WANTS, wants as *const () as usize)];
    // SAFETY: the retail image mapped at `base`, of which nothing runs yet; each call is compared, and what stands in has the signature of what it calls.
    if let Err(e) = calls.into_iter().try_for_each(|(call, ours)| unsafe { clancy_native_loader::call_site(base + call.0, &call.1, ours) }) {
        tracing::warn!("textures: how far they are behind is not counted ({SWITCH}): {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_behind_by_what_there_is_of_it() {
        assert_eq!([behind(3, 3, 3), behind(3, 1, 3), behind(3, 1, 2), behind(0, 2, 3)], [Some(0), Some(2), Some(1), Some(0)]);
        assert_eq!([behind(2, 4, 3), behind(4, 0, 3)], [Some(2), None], "one that has nothing yet, and one nobody looks at");
        assert_eq!(share([200, 3, 1]), "1.50 % (0.50 % by two levels or more)");
        assert_eq!(share([0; 3]), "none");
    }

    /// The title's own round over a group and its filling of a job, from the player's copy, with both calls led here. With `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn a_round_of_the_titles_is_counted() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        install(crate::title::BUILD, base);
        // SAFETY: a call of the program laid out, which leads to something with the signature it has.
        let led = |at: usize| unsafe { (base + at + 5).wrapping_add_signed(((base + at + 1) as *const i32).read_unaligned() as isize) };
        // SAFETY: the title's own functions, with what they take.
        let (fill, round, wanted) = unsafe {
            (
                std::mem::transmute::<usize, extern "system" fn(u8)>(led(FILLS.0)),
                std::mem::transmute::<usize, extern "system" fn(*mut u64)>(base + 0x4DA_B690),
                std::mem::transmute::<usize, extern "system" fn(*mut u64) -> u8>(led(WANTS.0)),
            )
        };
        // A settled group (2) somebody wants finest, which has `has` and has no finer than `finest`.
        let group = |has: u64, finest: u64| [1u64 << 40, (2 | has << 12 | finest << 17) << 32];
        // Two jobs, and three changes in one list and one in another.
        let (second, mut nodes) = (0usize, [[0u16; 8]; 5]);
        let first = &raw const second as usize;
        nodes[4][1] = 2;
        nodes[1][1] = 1;
        // SAFETY: variables of the program laid out. The lists are empty as long as the title itself fills from them.
        let set = |lists: [u16; 2]| unsafe {
            ((base + JOBS) as *mut usize).write(&raw const first as usize);
            ((base + NODES) as *mut usize).write(nodes.as_ptr() as usize);
            ((base + LISTS) as *mut u16).write(lists[0]);
            ((base + LISTS + 12) as *mut u16).write(lists[1]);
            ((base + RIDES) as *mut u8).write(1);
            ((base + SPEED) as *mut f32).write(30.0);
            ((base + FAST) as *mut f32).write(28.0);
        };
        set([5, 3]);
        // SAFETY: the variables above.
        assert_eq!(unsafe { waiting(base) }, [2, 4]);
        set([0, 0]);

        round(group(3, 3).as_mut_ptr());
        assert!(take().is_none(), "no round counts yet");
        fill(0);
        let mut full = group(3, 3);
        round(full.as_mut_ptr());
        assert_eq!(full[1] >> 41 & 7, 3, "the title notes what is wanted");
        round(group(2, 2).as_mut_ptr());
        for has in [2, 1] {
            assert_eq!(wanted(group(has, 3).as_mut_ptr()), 3);
        }
        fill(0);
        let said = take().unwrap();
        assert!(said.contains("wanted: none, at speed 50.00 % (25.00 % by two levels or more)"), "{said}");
        assert!(said.contains("waiting: 2.0 (most 2) jobs, 0.0 (most 0) changes"), "{said}");
        fill(0);
        wanted(group(1, 3).as_mut_ptr());
        assert!(take().is_none(), "the next one is a quarter of a second on");
    }
}
