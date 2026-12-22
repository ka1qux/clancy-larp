//! The keys at the wheel while one of the title's own screens is over it.
//!
//! With keyboard driving, W / S are gas / brake and Shift / Ctrl lean (the
//! left stick up / down). A vehicle workshop's menu opens without leaving
//! the seat and reads that same stick: a tap of Ctrl (back) also stepped to
//! the next option, and a held one scrolled the list. While such a menu
//! shows, the keys do what they do in any menu on foot ([`Place::Menu`]).
//!
//! The phone is another matter: it can be read while the vehicle moves, so
//! there the pedals, the steering, the handbrake and the vehicle's own keys
//! stay, and only a lean key bound to B (Ctrl in Classic PC) goes back at
//! once instead of leaning ([`Place::Phone`]).
//!
//! A key that was down before the change does not act in its new meaning
//! until it is pressed again ([`Carried`]); one that drives (gas, brake,
//! steering, the handbrake) acts at once when the vehicle is given back.
//!
//! `CLANCY_WHEEL_MENU_KEYS=0` turns all of it off.

use super::*;

/// `CLANCY_WHEEL_MENU_KEYS`: on unless set to an off word. Read once.
pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("CLANCY_WHEEL_MENU_KEYS").ok().as_deref()))
}

pub(super) fn wanted(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// What the keys work now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Place {
    /// On foot, a passenger, or with keyboard driving off.
    #[default]
    Foot,
    /// The pilot's seat, with flight keys bound.
    Flight,
    /// At the wheel.
    Wheel,
    /// At the wheel with the phone up.
    Phone,
    /// A menu of the title's opened at the wheel, or the pause menu or the
    /// map opened from it.
    Menu,
}

impl Place {
    /// The place of this poll. `hud` is the title's screen over the wheel
    /// (read only while `driving`), `playing` whether the title is in play
    /// (no front end, pause or map: out of play the seat reads as none).
    /// Anything that cannot be read leaves the keys as at the wheel.
    pub(super) fn next(self, driving: bool, flying: bool, hud: HudScreen, playing: bool) -> Place {
        if driving {
            match hud {
                HudScreen::None => Place::Wheel,
                HudScreen::Phone => Place::Phone,
                HudScreen::Menu => Place::Menu,
            }
        } else if flying {
            Place::Flight
        } else if !playing && self.from_the_wheel() {
            Place::Menu
        } else {
            Place::Foot
        }
    }

    pub(super) fn from_the_wheel(self) -> bool {
        matches!(self, Place::Wheel | Place::Phone | Place::Menu)
    }
}

/// What keys and mouse buttons press on the pad's buttons, triggers and left stick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Pressed {
    pub(super) buttons: u32,
    pub(super) left_trigger: f32,
    pub(super) right_trigger: f32,
    pub(super) left_x: f32,
    pub(super) left_y: f32,
}

impl Pressed {
    /// Presses something `before` did not.
    fn more_than(&self, before: &Pressed) -> bool {
        let stick = |now: f32, was: f32| now != 0.0 && now != was;
        self.buttons & !before.buttons != 0
            || self.left_trigger > before.left_trigger
            || self.right_trigger > before.right_trigger
            || stick(self.left_x, before.left_x)
            || stick(self.left_y, before.left_y)
    }

    /// At the wheel: gas, brake, steering or the handbrake (A there,
    /// whatever key a layout gives it).
    fn drives(&self) -> bool {
        self.left_trigger > 0.0 || self.right_trigger > 0.0 || self.left_x != 0.0 || self.buttons & A != 0
    }
}

/// Whether `key` leans at the wheel (either Shift or Ctrl) and is bound to B
/// (back), and to none of the vehicle's own jobs.
fn goes_back(cfg: &Bindings, key: &KeyState) -> bool {
    let one = std::slice::from_ref(key);
    let is = |vk: u8| key_held(one, vk);
    (is(0x10) || is(0x11))
        && cfg.buttons.iter().any(|&(vk, bit)| bit == B && is(vk))
        && !is(cfg.handbrake_vk)
        && ![&cfg.horn_vks, &cfg.radio_vks, &cfg.headlights_vks].iter().any(|vks| vks.iter().any(|&vk| is(vk)))
}

/// Whether one of the keys that keep their meaning at the wheel under the
/// phone (all but the ones that go back) is `vk`.
fn held_under_phone(cfg: &Bindings, keys: &[KeyState], vk: u8) -> bool {
    keys.iter().any(|k| !goes_back(cfg, k) && key_held(std::slice::from_ref(k), vk))
}

/// [`ctrl_bound_bits`] under the phone: of the keys that lean only.
pub(super) fn ctrl_bound_bits_under_phone(cfg: &Bindings, keys: &[KeyState]) -> u32 {
    cfg.buttons
        .iter()
        .filter(|&&(vk, _)| is_ctrl_vk(vk) && held_under_phone(cfg, keys, vk))
        .fold(0, |all, &(_, bit)| all | bit)
}

/// The pad's buttons, triggers and left stick for the keys and mouse buttons
/// held at `place`.
pub(super) fn pressed(
    cfg: &Bindings,
    keys: &[KeyState],
    mb: u32,
    place: Place,
    wheel_open: bool,
    cinematic: bool,
    direct_active: bool,
) -> Pressed {
    let flying = place == Place::Flight;
    let driving = matches!(place, Place::Wheel | Place::Phone);
    let on_any = |vks: &[u8]| if any_bound_vk_held(keys, mb, vks) { 1.0 } else { 0.0 };
    let mut p = Pressed {
        buttons: if flying {
            eval_flight_buttons(cfg, keys, mb, direct_active)
        } else {
            eval_buttons(cfg, keys, mb, driving, cinematic, direct_active)
        },
        // Triggers: a mouse-button bind (e.g. `rt = Mouse4`) is read from the
        // mouse buttons; the hard LMB/RMB claims only stand while that trigger
        // is not itself bound to a mouse button and, in the pilot's seat, while no
        // flight binding (e.g. `flight_fire = Mouse1`) claims that key or button.
        left_trigger: trigger_for_seat(keys, mb, cfg.left_trigger_vk, MB_RIGHT, 0x02, flying, &cfg.flight),
        right_trigger: trigger_for_seat(keys, mb, cfg.right_trigger_vk, MB_LEFT, 0x01, flying, &cfg.flight),
        left_x: on_any(&cfg.move_right) - on_any(&cfg.move_left),
        left_y: on_any(&cfg.move_up) - on_any(&cfg.move_down),
    };
    if driving {
        apply_driving_overrides(
            cfg,
            keys,
            mb,
            wheel_open,
            cinematic,
            &mut p.buttons,
            &mut p.left_trigger,
            &mut p.right_trigger,
            &mut p.left_y,
        );
    } else if flying {
        apply_flight_overrides(
            cfg,
            keys,
            mb,
            &mut p.buttons,
            &mut p.left_trigger,
            &mut p.right_trigger,
            &mut p.left_x,
            &mut p.left_y,
        );
    }
    if place == Place::Phone && keys.iter().any(|k| goes_back(cfg, k)) {
        p.buttons |= B;
        p.left_y = f32::from(held_under_phone(cfg, keys, 0x10)) - f32::from(held_under_phone(cfg, keys, 0x11));
    }
    p
}

const MOUSE_BITS: [u32; 5] = [MB_LEFT, MB_RIGHT, MB_MIDDLE, MB_X1, MB_X2];

/// The keys and mouse buttons that were down when the place changed and
/// would press something else in the new one: kept from the title until let
/// go. So the W that drove into the workshop does not move its selection,
/// and the Ctrl that closed the menu neither leans nor goes back again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Carried {
    pub(super) place: Place,
    /// Virtual keys as the host reports them, one bit each.
    keys: [u64; 4],
    mb: u32,
}

impl Carried {
    pub(super) const fn new() -> Self {
        Carried { place: Place::Foot, keys: [0; 4], mb: 0 }
    }

    fn has(&self, vk: u8) -> bool {
        self.keys[usize::from(vk >> 6)] & (1 << (vk & 63)) != 0
    }

    /// One poll with everything held now; whether the place changed. `press`
    /// is [`pressed`] for one place, keys and mouse buttons.
    pub(super) fn step(
        &mut self,
        place: Place,
        keys: &[KeyState],
        mb: u32,
        press: impl Fn(Place, &[KeyState], u32) -> Pressed,
    ) -> bool {
        let was = std::mem::replace(&mut self.place, place);
        if was == place {
            // Let go: free again.
            if self.keys != [0; 4] || self.mb != 0 {
                let mut held = [0; 4];
                for k in keys.iter().filter(|k| self.has(k.virtual_key)) {
                    held[usize::from(k.virtual_key >> 6)] |= 1 << (k.virtual_key & 63);
                }
                self.keys = held;
                self.mb &= mb;
            }
            return false;
        }
        let before = std::mem::replace(self, Carried { place, ..Carried::new() });
        if !was.from_the_wheel() || !place.from_the_wheel() {
            return true;
        }
        let keep = |carried: bool, one: &[KeyState], bit: u32| {
            let now = press(place, one, bit);
            if place == Place::Menu {
                carried || now.left_x != 0.0 || now.more_than(&press(was, one, bit))
            } else {
                !now.drives() && (carried || now.more_than(&press(was, one, bit)))
            }
        };
        for k in keys {
            if keep(before.has(k.virtual_key), std::slice::from_ref(k), 0) {
                self.keys[usize::from(k.virtual_key >> 6)] |= 1 << (k.virtual_key & 63);
            }
        }
        for bit in MOUSE_BITS.into_iter().filter(|bit| mb & bit != 0) {
            if keep(before.mb & bit != 0, &[], bit) {
                self.mb |= bit;
            }
        }
        true
    }

    /// `keys` and `mb` without the ones held back.
    pub(super) fn free<'a>(&self, keys: &'a [KeyState], mb: u32) -> (std::borrow::Cow<'a, [KeyState]>, u32) {
        let keys = if self.keys == [0; 4] {
            keys.into()
        } else {
            keys.iter().filter(|k| !self.has(k.virtual_key)).copied().collect::<Vec<_>>().into()
        };
        (keys, mb & !self.mb)
    }
}

pub(super) static CARRIED: Mutex<Carried> = Mutex::new(Carried::new());

/// One log line per screen that opens or closes over the wheel.
pub(super) fn note(from: Place, to: Place) {
    if from.from_the_wheel() && to.from_the_wheel() {
        tracing::info!(?from, ?to, "keys at the wheel: the title's screen changed (CLANCY_WHEEL_MENU_KEYS)");
    }
}

#[cfg(test)]
mod tests;
