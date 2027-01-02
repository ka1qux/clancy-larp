//! Screens of the game that want a stick or a trigger moved by degrees, as a thumb or a finger does, by mouse and keys (`CLANCY_HAND_SCREENS`, on unless
//! `0` or `off`): weights lifted and let down slowly, the two marks of meditating, how deep the grinder goes and how much gas a scene wants, the swing of
//! mini golf, a stick turned round, and one held at an angle, as the left ring of a hotwired car.
//!
//! Which screen it is, the title's own actions say ([`found`]): each has some on, and others off, that no other has. [`look`] asks for them on the title's
//! input thread, and [`crate::mnk`] gives the keys and the mouse to [`step`] as long as there is one. A screen that is none of these has what it had.
//!
//! (Origin: NOTICE.md.)
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::native_actions::joaat;
use crate::pad::PadState;

static ON: LazyLock<bool> = LazyLock::new(|| !std::env::var("CLANCY_HAND_SCREENS").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Task {
    /// Weights: both triggers together.
    Gym = 1,
    Meditate,
    Grind,
    /// Gas in a scene, not in a car that is driven.
    Rev,
    Golf,
    /// A stick turned round and round.
    Dial,
    /// A stick held at an angle.
    Glide,
}

const TASKS: [Task; 7] = [Task::Gym, Task::Meditate, Task::Grind, Task::Rev, Task::Golf, Task::Dial, Task::Glide];

const MOVE_LR: u32 = joaat("INPUT_MOVE_LR");
/// On wherever the player has the character or a vehicle, off in a menu and on a screen of its own.
const MOVE_UP_ONLY: u32 = joaat("INPUT_MOVE_UP_ONLY");
const CAR_GAS: u32 = joaat("INPUT_VEH_CAR_ACCELERATE");
const DRIVING: [u32; 3] = [joaat("INPUT_VEH_BRAKE"), joaat("INPUT_VEH_CAR_BRAKE"), joaat("INPUT_VEH_MOVE_LR")];
const SCRIPT_TRIGGERS: [u32; 3] = [joaat("INPUT_SCRIPT_LT"), joaat("INPUT_SCRIPT_RT"), joaat("INPUT_MINIGAME_QUIT")];
const SCRIPT_RIGHT: u32 = joaat("INPUT_SCRIPT_RIGHT_AXIS_X");
const SCRIPT_SHOULDERS: [u32; 2] = [joaat("INPUT_SCRIPT_LB"), joaat("INPUT_SCRIPT_RB")];
const GOLF: [u32; 4] = [
    joaat("INPUT_SPORTS_LEFT_AXIS_X"),
    joaat("INPUT_SPORTS_LEFT_AXIS_Y"),
    joaat("INPUT_GAME_MENU_RS"),
    joaat("INPUT_MINIGAME_QUIT"),
];
const SPORTS_RIGHT: u32 = joaat("INPUT_SPORTS_RIGHT_AXIS_X");
const SNAP_GUN: u32 = joaat("INPUT_SNAPGUN_LR");
const LEFT_RINGS: [u32; 2] = [joaat("INPUT_LOCKPICK_LEFT_LR"), joaat("INPUT_MINIGAME_ROTATE_LEFT_STICK_X")];
const GRINDER: [u32; 3] = [joaat("INPUT_ATTACK"), joaat("INPUT_AIM"), joaat("INPUT_LOOK_LR")];
const MELEE: u32 = joaat("INPUT_MELEE_ATTACK");
const DIAL: [u32; 2] = [joaat("INPUT_MINIGAME_MOVE_LR"), joaat("INPUT_MINIGAME_MOVE_UD")];
const NO_DIAL: [u32; 4] = [SCRIPT_TRIGGERS[0], SCRIPT_RIGHT, joaat("INPUT_CONTEXT_LT"), joaat("INPUT_CONTEXT_RT")];
/// One of these on: a menu lies over it all. (Another, the cursor's accept, the screens here have on themselves.)
const MENUS: [u32; 11] = [
    joaat("INPUT_FRONTEND_ACCEPT"),
    joaat("INPUT_FRONTEND_CANCEL"),
    joaat("INPUT_FRONTEND_UP"),
    joaat("INPUT_FRONTEND_DOWN"),
    joaat("INPUT_GAME_MENU_ACCEPT"),
    joaat("INPUT_GAME_MENU_CANCEL"),
    joaat("INPUT_GAME_MENU_UP"),
    joaat("INPUT_GAME_MENU_DOWN"),
    joaat("INPUT_MAP_MENU_ACCEPT"),
    joaat("INPUT_MAP_MENU_CANCEL"),
    joaat("INPUT_FRONTEND_MAP_MOVE_LR"),
];

/// Whether the title's action of this name is one that is asked for here.
pub(crate) fn asks(action: u32) -> bool {
    let one = [MOVE_LR, MOVE_UP_ONLY, CAR_GAS, SCRIPT_RIGHT, SPORTS_RIGHT, SNAP_GUN, MELEE];
    [&one[..], &DRIVING, &SCRIPT_TRIGGERS, &SCRIPT_SHOULDERS, &GOLF, &LEFT_RINGS, &GRINDER, &DIAL, &NO_DIAL, &MENUS].concat().contains(&action)
}

/// The screen there is, by the actions that are `on`; `weights`: a screen for both triggers says to lift or to let down.
fn found(on: impl Fn(u32) -> bool, weights: impl FnOnce() -> bool) -> Option<Task> {
    let all = |ids: &[u32]| ids.iter().all(|&id| on(id));
    let any = |ids: &[u32]| ids.iter().any(|&id| on(id));
    if on(MOVE_UP_ONLY) || any(&MENUS) {
        return None;
    }
    if all(&SCRIPT_TRIGGERS) {
        // (A shop's menu has the triggers too, and the shoulders beside them.)
        let meditates = on(SCRIPT_RIGHT) && !all(&SCRIPT_SHOULDERS);
        return if meditates { Some(Task::Meditate) } else { weights().then_some(Task::Gym) };
    }
    if on(CAR_GAS) {
        return (!any(&DRIVING)).then_some(Task::Rev);
    }
    if all(&GOLF) && !on(SPORTS_RIGHT) {
        return Some(Task::Golf);
    }
    if !on(MOVE_LR) {
        if on(SNAP_GUN) || any(&LEFT_RINGS) {
            return Some(Task::Glide);
        }
        if all(&GRINDER) && !on(MELEE) {
            return Some(Task::Grind);
        }
    }
    (all(&DIAL) && !any(&NO_DIAL)).then_some(Task::Dial)
}

/// The pointer to what the title has on the screen to press: in it where the prompts that show are (8 bytes each) and how many (u16), and in a prompt the
/// name of its text.
const PROMPTS: usize = 0x9E2_5800;
const SHOWN: usize = 0x118;
const SHOWN_COUNT: usize = 0x120;
const TEXT: usize = 0xB60;
/// "Pull", "Lift" and "Push", and "Return" and "Lower", of the machines where a weight let go of at once drops. (Those for pull-ups and dips have texts of
/// their own: there a click counts.)
const WAYS: [u32; 5] = [0x9D78_F1A8, 0x6335_312A, 0x8D6B_6E6E, 0x8B54_8AC6, 0x82D7_AD42];
/// "Put Down", of dumbbells: each arm has a trigger and a prompt of its own, and clicks count.
const PUT_DOWN: u32 = 0x10D3_78CC;

fn are_weights(texts: &[u32]) -> bool {
    !texts.contains(&PUT_DOWN) && texts.iter().any(|text| WAYS.contains(text))
}

/// What is at `at`, which may be gone already.
fn read<const N: usize>(at: usize) -> Option<[u8; N]> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let (mut out, mut got) = ([0u8; N], 0);
    // SAFETY: `out` has room for N bytes; an address that cannot be read is an error.
    let ok = at > 0x1_0000 && unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), N, &mut got) } != 0;
    (ok && got == N).then_some(out)
}

/// The texts of the prompts that show.
fn texts(base: usize) -> Option<Vec<u32>> {
    let pointer = |at: usize| read(at).map(usize::from_le_bytes).filter(|&p| p != 0);
    let manager = pointer(base + PROMPTS)?;
    let count = usize::from(u16::from_le_bytes(read(manager + SHOWN_COUNT)?)).min(64);
    let shown = pointer(manager + SHOWN)?;
    Some((0..count).filter_map(|i| read(pointer(shown + 8 * i)? + TEXT).map(u32::from_le_bytes)).collect())
}

static TASK: AtomicU8 = AtomicU8::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The screen there is now.
pub(crate) fn task() -> Option<Task> {
    TASKS.into_iter().find(|&task| task as u8 == TASK.load(Acquire))
}

/// Looks which screen there is, on the title's input thread once a frame; `on`: whether an action is, of those [`asks`] names. `there`: in the world, with
/// no menu over it, and no drill, which has a way of its own.
pub(crate) fn look(base: usize, there: bool, on: impl Fn(u32) -> bool) {
    BASE.store(base, Relaxed);
    let before = task();
    // The weights' texts change as they go up and down, and some moments have none: what was found stays for as long as the screen does.
    let weights = || before == Some(Task::Gym) || texts(base).is_some_and(|texts| are_weights(&texts));
    let now = if there && *ON { found(on, weights) } else { None };
    if now != before {
        TASK.store(now.map_or(0, |task| task as u8), Release);
        tracing::info!(?now, "input: a screen for mouse and keys by degrees");
    }
}

/// The keys and buttons that are held, by what they are for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Held {
    /// Right and up, each from -1 to 1: the movement keys and the arrows.
    pub moves: [f32; 2],
    pub arrows: [f32; 2],
    /// What aims, and what fires.
    pub pull: bool,
    pub fire: bool,
}

/// Less than this is no push.
const LEAST: f32 = 0.02;
/// What the other axis of a pushed stick is at the least: some scripts take a 0 there for no stick at all.
const BESIDE: f32 = 0.005;

fn pushed(at: [f32; 2]) -> [f32; 2] {
    if at[0].hypot(at[1]) < LEAST { [0.0; 2] } else { at.map(|v| if v.abs() < BESIDE { BESIDE } else { v }) }
}

fn within(at: [f32; 2]) -> [f32; 2] {
    let len = at[0].hypot(at[1]);
    if len > 1.0 { at.map(|v| v / len) } else { at }
}

/// Both triggers. A lift counts once they were all the way for about a second, the next begins once they are back, and a weight let go of at once drops.
/// The mouse pushed up with the button held lifts, and pulled back lets down; so do the keys.
#[derive(Debug, Default)]
struct Weights {
    level: f32,
    /// How far the mouse is above where the button was pressed, in its counts.
    place: f32,
    pulled: bool,
    /// The keys had it last: it stays where they leave it.
    keyed: bool,
}

impl Weights {
    const REACH: f32 = 120.0;
    const START: f32 = 0.1;
    /// Seconds all the way up, and down.
    const RISE: f32 = 0.3;
    const FALL: f32 = 1.5;
    const DROP: f32 = 0.2;

    fn step(&mut self, pull: bool, way: f32, up: f32, dt: f32) -> f32 {
        if pull && !self.pulled {
            (self.place, self.keyed) = (0.0, false);
            self.level = self.level.max(Self::START);
        } else if pull {
            self.place = (self.place + up).clamp(-Self::REACH, Self::REACH);
        }
        self.pulled = pull;
        self.keyed |= way != 0.0;
        let speed = match () {
            () if way > 0.0 => way / Self::RISE,
            () if way < 0.0 => way / Self::FALL,
            () if pull && self.place > 0.0 => 1.0 / Self::RISE,
            () if pull && self.place <= -Self::REACH => -1.0 / Self::DROP,
            () if pull && self.place < 0.0 => -1.0 / Self::FALL,
            () if pull || self.keyed => 0.0,
            () => -1.0 / Self::DROP,
        };
        self.level = (self.level + speed * dt).clamp(0.0, 1.0);
        self.level
    }
}

/// A stick that leans and comes back as under a thumb.
#[derive(Debug, Default)]
struct Lean([f32; 2]);

impl Lean {
    const REACH: f32 = 50.0;
    /// The time in which a push of the mouse falls to about a third.
    const REST: f32 = 0.25;
    /// The time in which the keys push it all the way.
    const PUSH: f32 = 0.2;

    fn step(&mut self, counts: [f32; 2], keys: [f32; 2], dt: f32) -> [f32; 2] {
        if keys != [0.0; 2] || counts == [0.0; 2] {
            let to = within(keys);
            for (at, to) in self.0.iter_mut().zip(to) {
                *at += (to - *at).clamp(-dt / Self::PUSH, dt / Self::PUSH);
            }
        } else {
            let kept = (-dt / Self::REST).exp();
            self.0 = within([0, 1].map(|n| self.0[n] * kept + counts[n] / Self::REACH));
        }
        pushed(self.0)
    }
}

/// A stick at an angle: held keys push it out and then round the rim, and let go it stays.
#[derive(Debug, Default)]
struct Ring {
    at: [f32; 2],
    keys: [f32; 2],
    held: f32,
}

impl Ring {
    /// Whole pushes a second out from the middle, or across it.
    const OUT: f32 = 15.0;
    /// Radians a second round the rim as a key goes down (about 5 degrees for a tap), and once it was held for so long.
    const SLOW: f32 = 1.5;
    const FAST: f32 = 14.0;
    const RAMP: f32 = 0.2;
    const RIM: f32 = 0.9;
    /// Keys further round than this (150 degrees) go across the middle.
    const ACROSS: f32 = 2.6;

    fn step(&mut self, keys: [f32; 2], dt: f32) -> [f32; 2] {
        if keys != self.keys {
            (self.keys, self.held) = (keys, 0.0);
        }
        let len = keys[0].hypot(keys[1]);
        if len > 0.0 {
            self.held += dt;
            self.push(keys.map(|k| k / len), dt);
        }
        pushed(self.at)
    }

    fn push(&mut self, way: [f32; 2], dt: f32) {
        let [x, y] = self.at;
        let turn = (x * way[1] - y * way[0]).atan2(x * way[0] + y * way[1]);
        if x.hypot(y) >= Self::RIM && turn.abs() < Self::ACROSS {
            let ramp = (self.held / Self::RAMP).min(1.0);
            let by = (Self::SLOW + (Self::FAST - Self::SLOW) * ramp * ramp) * dt;
            let (y, x) = (y.atan2(x) + turn.clamp(-by, by)).sin_cos();
            self.at = [x, y];
            return;
        }
        let (dx, dy) = (way[0] - x, way[1] - y);
        let part = (Self::OUT * dt / dx.hypot(dy).max(f32::EPSILON)).min(1.0);
        self.at = [x + dx * part, y + dy * part];
    }
}

/// A stick that the mouse, moved in an arc, turns round; the keys do too.
#[derive(Debug, Default)]
struct Dial {
    at: [f32; 2],
    keys: Lean,
}

impl Dial {
    const REACH: f32 = 120.0;

    fn step(&mut self, counts: [f32; 2], keys: [f32; 2], dt: f32) -> [f32; 2] {
        let keyed = self.keys.step([0.0; 2], keys, dt);
        if keys != [0.0; 2] {
            self.at = [0.0; 2];
            return keyed;
        }
        self.keys = Lean::default();
        self.at = within([0, 1].map(|n| self.at[n] + counts[n] / Self::REACH));
        let len = self.at[0].hypot(self.at[1]);
        if len < 0.25 { [0.0; 2] } else { pushed(self.at.map(|v| v / len)) }
    }
}

/// How deep the grinder goes while its button is held: with the mouse pulled towards the player, or the keys. It begins at a third: all the way at once went
/// too deep within a second.
#[derive(Debug)]
struct Grind(f32);

impl Grind {
    const REACH: f32 = 1500.0;
    const START: f32 = 1.0 / 3.0;
    const KEYS: f32 = 2.0;

    fn step(&mut self, held: bool, down: f32, way: f32, dt: f32) -> f32 {
        if !held {
            return 0.0;
        }
        self.0 = (self.0 + down / Self::REACH - way * dt / Self::KEYS).clamp(0.0, 1.0);
        self.0
    }
}

/// Gas in a scene: the key held gives more and more and let go less and less, so that it can be kept in the ring; the mouse moved while it is held sets it
/// instead, up for more.
#[derive(Debug, Default)]
struct Rev {
    bar: f32,
    by_mouse: bool,
}

impl Rev {
    const REACH: f32 = 200.0;
    const RISE: f32 = 2.2;
    const FALL: f32 = 3.0;
    /// How far the trigger fills the scene's ring, and where that is on the way up. Behind it the gas goes on to all of it, which only starting a car wants.
    const RING: f32 = 0.35;
    const RING_AT: f32 = 0.85;
    /// Counts of one frame that are meant, and not a hand that shakes.
    const MEANT: f32 = 3.0;

    fn step(&mut self, held: bool, up: f32, way: f32, dt: f32) -> f32 {
        if held {
            self.by_mouse |= up.abs() >= Self::MEANT || way != 0.0;
            let by = if self.by_mouse { up / Self::REACH + way * dt } else { dt / Self::RISE };
            self.bar = (self.bar + by).clamp(0.0, 1.0);
        } else {
            self.by_mouse = false;
            self.bar = (self.bar - dt / Self::FALL).max(0.0);
        }
        Self::trigger(self.bar)
    }

    fn trigger(bar: f32) -> f32 {
        if bar <= Self::RING_AT {
            bar / Self::RING_AT * Self::RING
        } else {
            Self::RING + (bar - Self::RING_AT) / (1.0 - Self::RING_AT) * (1.0 - Self::RING)
        }
    }
}

/// The swing of mini golf: the title takes of the stick only when it strikes; the power goes up and down by itself. The button held swings back, and let go,
/// or the mouse pushed forward, it strikes.
#[derive(Debug, Default)]
struct Putt {
    held: Option<f32>,
    rate: f32,
    pushed: f32,
    /// Seconds since it struck.
    struck: Option<f32>,
}

impl Putt {
    const SWING: f32 = 1.0;
    /// Counts a second forward that are a push, how many of them strike, and how long the jolt of the press itself is left out.
    const RATE: f32 = 600.0;
    const ENOUGH: f32 = 40.0;
    const JOLT: f32 = 0.1;
    const STRIKE: f32 = 0.12;

    /// The left stick up or down, as long as the swing has it.
    fn step(&mut self, fire: bool, up: f32, dt: f32) -> Option<f32> {
        if let Some(since) = &mut self.struck {
            *since += dt;
        }
        if fire {
            if self.held.is_none() {
                *self = Self { held: Some(-dt), ..Self::default() };
            }
            let held = self.held.unwrap_or(0.0) + dt;
            self.held = Some(held);
            self.rate += (up.max(0.0) / dt.max(0.004) - self.rate) * 0.5;
            self.pushed = if self.rate >= Self::RATE { self.pushed + up.max(0.0) } else { 0.0 };
            if self.struck.is_none() {
                if self.pushed < Self::ENOUGH || held < Self::JOLT {
                    let phase = held / Self::SWING % 2.0;
                    return Some(-if phase < 1.0 { phase } else { 2.0 - phase });
                }
                self.struck = Some(0.0);
            }
        } else if self.held.take().is_some() {
            self.struck.get_or_insert(0.0);
        }
        if self.struck.is_some_and(|since| since < Self::STRIKE) { Some(1.0) } else { fire.then_some(0.0) }
    }
}

#[derive(Debug)]
struct Hands {
    task: Option<Task>,
    last: Option<Instant>,
    weights: Weights,
    left: Lean,
    right: Lean,
    ring: Ring,
    dial: Dial,
    grind: Grind,
    rev: Rev,
    putt: Putt,
}

/// What a screen gets: both sticks, right and up, and both triggers. What is none of its own stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    left: Option<[f32; 2]>,
    right: Option<[f32; 2]>,
    triggers: Option<[f32; 2]>,
}

impl Hands {
    fn of(task: Option<Task>) -> Self {
        Self {
            task,
            last: None,
            weights: Weights::default(),
            left: Lean::default(),
            right: Lean::default(),
            ring: Ring::default(),
            dial: Dial::default(),
            grind: Grind(Grind::START),
            rev: Rev::default(),
            putt: Putt::default(),
        }
    }

    /// `counts`: the mouse's, right and down.
    fn step(&mut self, task: Task, held: Held, counts: [i32; 2], now: Instant) -> Reading {
        if self.task != Some(task) {
            *self = Self::of(Some(task));
        }
        let dt = self.last.replace(now).map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32().min(0.05));
        let [right, down] = counts.map(|n| n as f32);
        let way = (held.moves[1] + held.arrows[1]).clamp(-1.0, 1.0);
        let mut out = Reading::default();
        match task {
            Task::Gym => out.triggers = Some([self.weights.step(held.pull, way, -down, dt); 2]),
            Task::Meditate => {
                out.triggers = Some([f32::from(u8::from(held.pull || held.fire)); 2]);
                out.left = Some(self.left.step([0.0; 2], held.moves, dt));
                out.right = Some(self.right.step([right, -down], held.arrows, dt));
            }
            Task::Grind => out.triggers = Some([f32::from(u8::from(held.pull)), self.grind.step(held.fire, down, way, dt)]),
            Task::Rev => out.triggers = Some([0.0, self.rev.step(held.moves[1] > 0.0, -down, held.arrows[1], dt)]),
            Task::Golf => out.left = self.putt.step(held.fire, -down, dt).map(|up| [0.0, up]),
            Task::Dial => out.left = Some(self.dial.step([right, -down], held.moves, dt)),
            Task::Glide => out.left = Some(self.ring.step(held.moves, dt)),
        }
        out
    }
}

/// Whether the screen has the mouse now, and the camera has not.
pub(crate) fn has_mouse(task: Task, held: Held) -> bool {
    match task {
        Task::Meditate | Task::Dial => true,
        Task::Gym => held.pull,
        Task::Grind | Task::Golf => held.fire,
        Task::Rev => held.moves[1] > 0.0,
        Task::Glide => false,
    }
}

/// Whether the arrows are the screen's, left and right and up and down.
fn has_arrows(task: Task) -> [bool; 2] {
    match task {
        Task::Meditate => [true; 2],
        Task::Gym | Task::Grind | Task::Rev => [false, true],
        Task::Golf | Task::Dial | Task::Glide => [false; 2],
    }
}

static HANDS: Mutex<Option<Hands>> = Mutex::new(None);

/// No such screen: what was of the last one is forgotten.
pub(crate) fn rest() {
    *HANDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What `task` has of `pad`, which has the keys and buttons as they are anywhere else.
pub(crate) fn step(task: Task, held: Held, counts: [i32; 2], now: Instant, pad: PadState) -> PadState {
    let reading = HANDS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Hands::of(None)).step(task, held, counts, now);
    over(task, held, reading, pad)
}

fn over(task: Task, held: Held, reading: Reading, mut pad: PadState) -> PadState {
    use crate::pad::{A, DOWN, LEFT, RIGHT, UP};
    // What a key or a button is for here, it is for nothing else.
    match task {
        Task::Gym | Task::Grind => pad.left_y = 0.0,
        Task::Rev => (pad.left_x, pad.left_y) = (0.0, 0.0),
        Task::Golf => pad.right_trigger = 0.0,
        Task::Meditate | Task::Dial | Task::Glide => {}
    }
    for (taken, at, [back, forth]) in [(0, held.arrows[0], [LEFT, RIGHT]), (1, held.arrows[1], [DOWN, UP])].map(|(n, at, bits)| (has_arrows(task)[n], at, bits)) {
        if taken && at != 0.0 {
            pad.buttons &= !if at > 0.0 { forth } else { back };
        }
    }
    if let Some([x, y]) = reading.left {
        (pad.left_x, pad.left_y) = (x, y);
    }
    if let Some([x, y]) = reading.right {
        (pad.right_x, pad.right_y) = (x, y);
    }
    if let Some([left, right]) = reading.triggers {
        (pad.left_trigger, pad.right_trigger) = (left, right);
    }
    // (Weights: taps of A push harder.)
    if task == Task::Gym && held.fire {
        pad.buttons |= A;
    }
    pad
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const DT: f32 = 1.0 / 60.0;

    fn screen(ids: &[&str]) -> impl Fn(u32) -> bool {
        let ids: Vec<u32> = ids.iter().map(|id| joaat(&format!("INPUT_{id}"))).collect();
        assert!(ids.iter().all(|&id| asks(id)), "asked for");
        move |id| ids.contains(&id)
    }

    #[test]
    fn each_screen_is_told_by_its_actions() {
        let is = |ids: &[&str]| found(screen(ids), || false);
        let triggers = ["SCRIPT_LT", "SCRIPT_RT", "MINIGAME_QUIT"];
        assert_eq!(is(&triggers), None, "clicks stay clicks");
        assert_eq!(found(screen(&triggers), || true), Some(Task::Gym));
        assert_eq!(is(&[&triggers[..], &["SCRIPT_RIGHT_AXIS_X"]].concat()), Some(Task::Meditate));
        assert_eq!(is(&[&triggers[..], &["SCRIPT_RIGHT_AXIS_X", "SCRIPT_LB", "SCRIPT_RB"]].concat()), None, "a shop's menu");
        let grinder = ["ATTACK", "AIM", "LOOK_LR"];
        assert_eq!(is(&grinder), Some(Task::Grind));
        for other in ["MOVE_LR", "MELEE_ATTACK", "MOVE_UP_ONLY", "FRONTEND_ACCEPT"] {
            assert_eq!(is(&[&grinder[..], &[other]].concat()), None, "{other}");
        }
        assert_eq!(is(&[&grinder[..], &["SNAPGUN_LR"]].concat()), Some(Task::Glide));
        assert_eq!(is(&["LOCKPICK_LEFT_LR"]), Some(Task::Glide), "a car hotwired");
        assert_eq!(is(&["VEH_CAR_ACCELERATE"]), Some(Task::Rev));
        assert_eq!(is(&["VEH_CAR_ACCELERATE", "VEH_BRAKE", "VEH_MOVE_LR"]), None, "driving");
        assert_eq!(is(&["MINIGAME_MOVE_LR", "MINIGAME_MOVE_UD"]), Some(Task::Dial));
        assert_eq!(is(&["MINIGAME_MOVE_LR", "MINIGAME_MOVE_UD", "SCRIPT_RIGHT_AXIS_X"]), None);
        assert_eq!(is(&["SPORTS_LEFT_AXIS_X", "SPORTS_LEFT_AXIS_Y", "GAME_MENU_RS", "MINIGAME_QUIT"]), Some(Task::Golf));
        assert_eq!(is(&[]), None);
        assert_eq!(joaat("INPUT_LOCKPICK_LEFT_LR"), 0xF742_C141);
        assert_eq!(joaat("INPUT_MOVE_UP_ONLY"), 0x8FD0_15D8);
    }

    #[test]
    fn weights_are_told_by_their_prompts() {
        assert!(are_weights(&[1, 0x9D78_F1A8]) && are_weights(&[0x82D7_AD42]));
        assert!(!are_weights(&[1, 2]) && !are_weights(&[0x6335_312A, PUT_DOWN]) && !are_weights(&[]));
        assert_eq!(texts(0), None, "nothing to read");
    }

    /// The prompts as the title lays them out, and one that is gone.
    #[test]
    fn the_prompts_that_show_are_read() {
        let prompts = [0x9D78_F1A8u32, 5].map(|text| {
            let mut prompt = vec![0u32; TEXT / 4 + 1];
            prompt[TEXT / 4] = text;
            prompt
        });
        let shown = [prompts[0].as_ptr() as usize, 0x10, prompts[1].as_ptr() as usize, 0];
        let mut manager = vec![0usize; SHOWN_COUNT / 8 + 1];
        (manager[SHOWN / 8], manager[SHOWN_COUNT / 8]) = (shown.as_ptr() as usize, 0xFFFF_0003);
        let at = manager.as_ptr() as usize;
        assert_eq!(texts((&raw const at as usize).wrapping_sub(PROMPTS)), Some(vec![0x9D78_F1A8, 5]));
    }

    #[test]
    fn a_weight_goes_up_stays_and_comes_down_slowly() {
        let mut w = Weights::default();
        assert_eq!(w.step(true, 0.0, 900.0, DT), Weights::START, "what the mouse did before the press is left out");
        for _ in 0..30 {
            w.step(true, 0.0, 2.0, DT);
        }
        assert_eq!(w.level, 1.0);
        w.step(true, 0.0, -100.0, DT);
        for _ in 0..60 {
            w.step(true, 0.0, 0.0, DT);
        }
        assert!((0.2..0.4).contains(&w.level), "let down slowly: {}", w.level);
        for _ in 0..20 {
            w.step(false, 0.0, 0.0, DT);
        }
        assert_eq!(w.level, 0.0, "let go of, it drops");
        // By the keys, it stays where they leave it.
        (0..30).for_each(|_| _ = w.step(false, 1.0, 0.0, DT));
        (0..60).for_each(|_| _ = w.step(false, 0.0, 0.0, DT));
        assert_eq!(w.level, 1.0);
        (0..100).for_each(|_| _ = w.step(false, -1.0, 0.0, DT));
        assert_eq!(w.level, 0.0);
    }

    #[test]
    fn a_tap_turns_the_ring_a_little_and_a_hold_goes_all_the_way() {
        let mut g = Ring::default();
        (0..10).for_each(|_| _ = g.step([0.0, 1.0], DT));
        assert!(g.at[1] > 0.99);
        g.step([1.0, 0.0], DT);
        let tapped = g.at[0].atan2(g.at[1]).to_degrees();
        assert!((0.5..6.0).contains(&tapped), "{tapped}");
        let rests = g.step([0.0, 0.0], DT);
        assert!(rests[1] > 0.9 && rests == g.step([0.0, 0.0], DT), "let go it stays");
        (0..60).for_each(|_| _ = g.step([1.0, 0.0], DT));
        assert!(g.at[0] > 0.99);
    }

    #[test]
    fn a_dial_turns_with_the_mouse_all_the_way_out() {
        let mut d = Dial::default();
        assert_eq!(d.step([10.0, 0.0], [0.0; 2], DT), [0.0; 2], "a little is nothing");
        let out = d.step([60.0, 0.0], [0.0; 2], DT);
        assert!(out[0] > 0.99);
        (0..30).for_each(|_| _ = d.step([0.0; 2], [0.0, 1.0], DT));
        assert!(d.step([0.0; 2], [0.0, 1.0], DT)[1] > 0.99);
    }

    #[test]
    fn the_gas_rises_by_itself_or_follows_the_mouse() {
        let mut r = Rev::default();
        (0..60).for_each(|_| _ = r.step(true, 0.0, 0.0, DT));
        assert!((0.4..0.5).contains(&r.bar));
        r.step(true, -20.0, 0.0, DT);
        let set = r.bar;
        r.step(true, 0.0, 0.0, DT);
        assert_eq!(r.bar, set, "where the mouse left it");
        assert!((Rev::trigger(Rev::RING_AT) - Rev::RING).abs() < 1e-6 && Rev::trigger(1.0) > 0.999);
    }

    #[test]
    fn a_putt_swings_back_and_strikes_as_the_button_goes_up() {
        let mut p = Putt::default();
        for _ in 0..30 {
            assert!(p.step(true, 0.0, DT).unwrap() <= 0.0);
        }
        assert_eq!(p.step(false, 0.0, DT), Some(1.0));
        (0..10).for_each(|_| _ = p.step(false, 0.0, DT));
        assert_eq!(p.step(false, 0.0, DT), None);
        (0..12).for_each(|_| _ = p.step(true, 0.0, DT));
        assert!((0..10).filter_map(|_| p.step(true, 30.0, DT)).any(|up| up == 1.0), "pushed forward it strikes");
    }

    #[test]
    fn a_lean_comes_back() {
        let mut s = Lean::default();
        assert!(s.step([25.0, 0.0], [0.0; 2], DT)[0] > 0.4);
        (0..90).for_each(|_| _ = s.step([0.0; 2], [0.0; 2], DT));
        assert_eq!(s.step([0.0; 2], [0.0; 2], DT), [0.0; 2]);
        assert!((0.01..0.2).contains(&s.step([0.0; 2], [0.0, 1.0], DT)[1]));
    }

    /// A screen has its own of the pad, and its keys do nothing else; another screen begins anew.
    #[test]
    fn a_screen_has_its_keys_to_itself() {
        use crate::pad::{A, LEFT, UP};
        let start = Instant::now();
        let mut hands = Hands::of(None);
        let pad = PadState { left_y: 1.0, left_x: -1.0, right_trigger: 1.0, buttons: UP | LEFT, ..Default::default() };
        let held = Held { moves: [-1.0, 1.0], arrows: [-1.0, 1.0], pull: false, fire: true };
        let mut go = |task, held, ms| {
            let reading = hands.step(task, held, [0, 0], start + Duration::from_millis(ms));
            over(task, held, reading, pad)
        };
        go(Task::Gym, held, 0);
        let gym = go(Task::Gym, held, 30);
        assert!(gym.left_trigger > 0.05 && gym.left_trigger == gym.right_trigger);
        assert_eq!((gym.left_x, gym.left_y, gym.buttons), (-1.0, 0.0, LEFT | A));
        let golf = go(Task::Golf, held, 60);
        assert_eq!((golf.right_trigger, golf.left_y <= 0.0, golf.buttons), (0.0, true, UP | LEFT));
        let meditate = go(Task::Meditate, held, 90);
        assert_eq!((meditate.left_trigger, meditate.right_trigger, meditate.buttons), (1.0, 1.0, 0));
        let grind = go(Task::Grind, held, 120);
        assert_eq!((grind.left_trigger, grind.right_trigger), (0.0, Grind::START));
        assert!(!has_mouse(Task::Gym, held) && has_mouse(Task::Golf, held) && has_mouse(Task::Rev, held) && !has_mouse(Task::Glide, held));
    }

    /// Where the title's own code reads how many prompts show, in its program (`CLANCY_NATIVE_TEST_PROGRAM`, only read; skipped without).
    #[test]
    fn the_title_reads_its_prompts_there() {
        let Some(file) = std::env::var_os("CLANCY_NATIVE_TEST_PROGRAM").and_then(|at| std::fs::read(at).ok()) else { return };
        let info = clancy_native_pe::ImageInfo::parse(&file).unwrap();
        let at = 0x223_8253u32;
        let section = info.sections.iter().find(|s| (s.rva..s.rva + s.virtual_size).contains(&at)).unwrap();
        let code = &file[(section.file_offset + at - section.rva) as usize..][..16];
        // mov rax, [the pointer]; ..; movzx edx, word [rax + 120h]
        assert_eq!(code[..3], [0x48, 0x8B, 0x05]);
        assert_eq!((at as usize + 7).wrapping_add_signed(i32::from_le_bytes(code[3..7].try_into().unwrap()) as isize), PROMPTS);
        assert_eq!(code[9..16], [0x0F, 0xB7, 0x90, 0x20, 0x01, 0x00, 0x00]);
    }
}
