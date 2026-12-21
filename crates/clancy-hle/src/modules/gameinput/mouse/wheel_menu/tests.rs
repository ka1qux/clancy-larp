use super::*;

const W: u8 = b'W';
const S: u8 = b'S';
const D: u8 = b'D';
const SPACE: u8 = 0x20;
const LSHIFT: u8 = 0xA0;
const LCTRL: u8 = 0xA2;
const ENTER: u8 = 0x0D;

fn preset(profile: Profile) -> Bindings {
    build_bindings(&preset_entries(profile))
}

fn custom(text: &str) -> Bindings {
    build_bindings(&parse_ini_text(text))
}

fn keys(vks: &[u8]) -> Vec<KeyState> {
    vks.iter().map(|&virtual_key| KeyState { virtual_key, ..KeyState::default() }).collect()
}

/// The keys at a place, poll by poll, as `mnk_pad` reads them (the tap of
/// Ctrl apart).
struct Keyboard {
    cfg: Bindings,
    carried: Carried,
    cinematic: bool,
}

impl Keyboard {
    fn new(cfg: Bindings) -> Self {
        Keyboard { cfg, carried: Carried::new(), cinematic: false }
    }

    fn at(&mut self, place: Place, vks: &[u8], mb: u32) -> Pressed {
        let (cfg, cinematic) = (&self.cfg, self.cinematic);
        let keys = keys(vks);
        self.carried.step(place, &keys, mb, |place, keys, mb| {
            pressed(cfg, keys, mb, place, false, cinematic, true)
        });
        let (keys, mb) = self.carried.free(&keys, mb);
        pressed(cfg, &keys, mb, place, false, cinematic, true)
    }
}

const NOTHING: Pressed = Pressed { buttons: 0, left_trigger: 0.0, right_trigger: 0.0, left_x: 0.0, left_y: 0.0 };

#[test]
fn in_the_workshops_menu_ctrl_goes_back_without_stepping_the_list() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    // The defect: at the wheel Ctrl pushes the stick down, W and S press the triggers.
    assert_eq!(k.at(Place::Wheel, &[LCTRL], 0), Pressed { left_y: -1.0, ..NOTHING });
    k.at(Place::Wheel, &[], 0);
    // In the menu Ctrl is B alone, for as long as it is held.
    k.at(Place::Menu, &[], 0);
    for _ in 0..200 {
        assert_eq!(k.at(Place::Menu, &[LCTRL], 0), Pressed { buttons: B, ..NOTHING });
    }
    // W and S move the selection and press no trigger; Space and Enter confirm.
    assert_eq!(k.at(Place::Menu, &[W], 0), Pressed { left_y: 1.0, ..NOTHING });
    assert_eq!(k.at(Place::Menu, &[S], 0), Pressed { left_y: -1.0, ..NOTHING });
    assert_eq!(k.at(Place::Menu, &[SPACE], 0), Pressed { buttons: A, ..NOTHING });
    assert_eq!(k.at(Place::Menu, &[ENTER], 0), Pressed { buttons: A, ..NOTHING });
}

#[test]
fn a_menu_at_the_wheel_reads_every_layout_as_a_menu_on_foot() {
    let layouts = [
        preset(Profile::Classic),
        preset(Profile::Modern),
        custom("move_up = I\nmove_down = K\ncancel = Shift\ncrouch = C\nhandbrake = Ctrl\nhorn = LCtrl\naim_key = Mouse5"),
    ];
    for cfg in layouts {
        for vk in 1..=0xFEu8 {
            let one = keys(&[vk]);
            assert_eq!(
                pressed(&cfg, &one, 0, Place::Menu, false, false, true),
                pressed(&cfg, &one, 0, Place::Foot, false, false, true),
                "{vk:#04x}"
            );
        }
        for mb in MOUSE_BITS {
            assert_eq!(
                pressed(&cfg, &[], mb, Place::Menu, false, false, true),
                pressed(&cfg, &[], mb, Place::Foot, false, false, true)
            );
        }
    }
}

#[test]
fn under_the_phone_the_vehicle_still_drives_and_ctrl_goes_back_at_once() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    k.at(Place::Wheel, &[], 0);
    k.at(Place::Phone, &[], 0);
    assert_eq!(k.at(Place::Phone, &[LCTRL], 0), Pressed { buttons: B, ..NOTHING });
    // With gas and steering held: they stay.
    assert_eq!(
        k.at(Place::Phone, &[W, D, LCTRL], 0),
        Pressed { buttons: B, right_trigger: 1.0, left_x: 1.0, ..NOTHING }
    );
    // Every other key and mouse button does what it does at the wheel.
    let cfg = &k.cfg;
    for vk in (1..=0xFEu8).filter(|&vk| !is_ctrl_vk(vk)) {
        let one = keys(&[vk]);
        for wheel_open in [false, true] {
            assert_eq!(
                pressed(cfg, &one, 0, Place::Phone, wheel_open, false, true),
                pressed(cfg, &one, 0, Place::Wheel, wheel_open, false, true),
                "{vk:#04x}"
            );
        }
    }
    for mb in MOUSE_BITS {
        assert_eq!(
            pressed(cfg, &[], mb, Place::Phone, false, false, true),
            pressed(cfg, &[], mb, Place::Wheel, false, false, true)
        );
    }
    // The tap has no Ctrl left to press B a second time.
    assert_eq!(ctrl_bound_bits_under_phone(cfg, &keys(&[LCTRL, W])), 0);
    // A Ctrl that only leans (Modern) still taps.
    let modern = preset(Profile::Modern);
    assert_eq!(ctrl_bound_bits_under_phone(&modern, &keys(&[LCTRL])), ctrl_bound_bits(&modern, &keys(&[LCTRL]), 0));
}

#[test]
fn under_the_phone_only_a_lean_key_bound_to_back_changes() {
    // Modern: Ctrl is L3, the horn at the wheel; it leans as before.
    let modern = preset(Profile::Modern);
    assert_eq!(
        pressed(&modern, &keys(&[LCTRL]), 0, Place::Phone, false, false, true),
        Pressed { left_y: -1.0, ..NOTHING }
    );
    // A custom Shift for back goes back, and Ctrl still leans.
    let shift = custom("cancel = Shift\nsprint = Space");
    assert_eq!(
        pressed(&shift, &keys(&[LSHIFT, LCTRL]), 0, Place::Phone, false, false, true),
        Pressed { buttons: B, left_y: -1.0, ..NOTHING }
    );
    // Ctrl as the handbrake stays the handbrake.
    let handbrake = custom("cancel = Ctrl\nhandbrake = Ctrl");
    assert_eq!(
        pressed(&handbrake, &keys(&[LCTRL]), 0, Place::Phone, false, false, true),
        pressed(&handbrake, &keys(&[LCTRL]), 0, Place::Wheel, false, false, true)
    );
}

#[test]
fn keys_down_when_the_menu_opens_wait_for_their_next_press() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    let held = [W, D, LCTRL, LSHIFT, b'Q'];
    let mouse = MB_LEFT | MB_RIGHT;
    let at_the_wheel = k.at(Place::Wheel, &held, mouse);
    assert_eq!((at_the_wheel.right_trigger, at_the_wheel.left_x), (1.0, 1.0));
    // Into the workshop with all of it held: nothing reaches the menu.
    for _ in 0..50 {
        assert_eq!(k.at(Place::Menu, &held, mouse), NOTHING);
    }
    // One let go and pressed again acts; the others still wait.
    k.at(Place::Menu, &[D, LCTRL], 0);
    assert_eq!(k.at(Place::Menu, &[W, D, LCTRL], 0), Pressed { left_y: 1.0, ..NOTHING });
    k.at(Place::Menu, &[], 0);
    assert_eq!(k.at(Place::Menu, &[LCTRL], 0).buttons, B);
}

#[test]
fn the_ctrl_that_closed_the_menu_neither_leans_nor_goes_back_again() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    k.at(Place::Wheel, &[], 0);
    k.at(Place::Menu, &[], 0);
    assert_eq!(k.at(Place::Menu, &[LCTRL], 0).buttons, B);
    for _ in 0..50 {
        assert_eq!(k.at(Place::Wheel, &[LCTRL], 0), NOTHING);
        // Nor does the tap see it.
        let ctrl = keys(&[LCTRL]);
        let (free, _) = k.carried.free(&ctrl, 0);
        assert_eq!(ctrl_bound_bits(&k.cfg, &free, 0), 0);
    }
    k.at(Place::Wheel, &[], 0);
    assert_eq!(k.at(Place::Wheel, &[LCTRL], 0).left_y, -1.0, "a new press leans");
}

#[test]
fn gas_brake_and_steering_held_when_the_menu_closes_drive_at_once() {
    for profile in [Profile::Classic, Profile::Modern] {
        for cinematic in [false, true] {
            let mut k = Keyboard::new(preset(profile));
            k.cinematic = cinematic;
            // Held since before the menu opened, and pressed inside it.
            k.at(Place::Wheel, &[W], 0);
            assert_eq!(k.at(Place::Menu, &[W], 0), NOTHING);
            k.at(Place::Menu, &[W, D], 0);
            let out = k.at(Place::Wheel, &[W, D], 0);
            assert_eq!((out.right_trigger, out.left_x), (1.0, 1.0));
            k.at(Place::Menu, &[S], 0);
            assert_eq!(k.at(Place::Wheel, &[S], 0).left_trigger, 1.0);
        }
    }
}

#[test]
fn a_handbrake_key_of_its_own_held_when_the_menu_closes_brakes_at_once() {
    // A key that presses A only at the wheel.
    let mut k = Keyboard::new(custom("handbrake = B"));
    let b = [b'B'];
    assert_eq!(k.at(Place::Wheel, &b, 0).buttons & A, A);
    assert_eq!(k.at(Place::Menu, &b, 0).buttons & A, 0);
    assert_eq!(k.at(Place::Wheel, &b, 0).buttons & A, A, "from the workshop's menu");
    // Paused with it held, and back.
    let paused = Place::Wheel.next(false, false, HudScreen::None, false);
    k.at(paused, &b, 0);
    assert_eq!(k.at(Place::Wheel, &b, 0).buttons & A, A, "from the pause menu");
    // Pressed in the menu and held as it closes.
    k.at(Place::Menu, &[], 0);
    k.at(Place::Menu, &b, 0);
    assert_eq!(k.at(Place::Wheel, &b, 0).buttons & A, A);
    // In the cinematic camera it is not the handbrake, and waits.
    k.cinematic = true;
    k.at(Place::Menu, &[], 0);
    k.at(Place::Menu, &b, 0);
    assert_eq!(k.at(Place::Wheel, &b, 0), NOTHING);
}

#[test]
fn the_phone_opening_or_closing_never_takes_the_pedals_the_steering_or_the_handbrake() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    let held = [W, S, D, SPACE];
    let want = k.at(Place::Wheel, &held, 0);
    assert_eq!((want.left_trigger, want.right_trigger, want.left_x, want.buttons), (1.0, 1.0, 1.0, A));
    for place in [Place::Phone, Place::Wheel, Place::Phone, Place::Phone, Place::Wheel] {
        assert_eq!(k.at(place, &held, 0), want, "{place:?}");
    }
    // The Ctrl that leaned as the phone opened does not close it.
    k.at(Place::Wheel, &[LCTRL], 0);
    assert_eq!(k.at(Place::Phone, &[LCTRL], 0), NOTHING);
}

#[test]
fn the_pause_menu_and_the_map_from_the_wheel_take_no_key_held_while_driving() {
    let mut k = Keyboard::new(preset(Profile::Classic));
    // Out of play the seat reads as none; the place remembers the wheel.
    let paused = Place::Wheel.next(false, false, HudScreen::None, false);
    assert_eq!(paused, Place::Menu);
    assert_eq!(paused.next(false, false, HudScreen::None, false), Place::Menu);
    k.at(Place::Wheel, &[W, LCTRL], 0);
    assert_eq!(k.at(paused, &[W, LCTRL], 0), NOTHING);
    // Back in play with W held: gas.
    assert_eq!(paused.next(true, false, HudScreen::None, true), Place::Wheel);
    assert_eq!(k.at(Place::Wheel, &[W], 0).right_trigger, 1.0);
}

#[test]
fn the_place_is_the_wheel_unless_a_screen_is_read_over_it() {
    use HudScreen as Hud;
    for was in [Place::Foot, Place::Flight, Place::Wheel, Place::Phone, Place::Menu] {
        // Driving, nothing read (another build, no HUD, the radio wheel): the wheel.
        assert_eq!(was.next(true, false, Hud::None, true), Place::Wheel);
        assert_eq!(was.next(true, false, Hud::Phone, true), Place::Phone);
        assert_eq!(was.next(true, false, Hud::Menu, true), Place::Menu);
        // Flying never asks.
        assert_eq!(was.next(false, true, Hud::None, true), Place::Flight);
        // Out of the vehicle.
        assert_eq!(was.next(false, false, Hud::None, true), Place::Foot);
    }
    // Paused on foot or in the air: as before.
    assert_eq!(Place::Foot.next(false, false, Hud::None, false), Place::Foot);
    assert_eq!(Place::Flight.next(false, false, Hud::None, false), Place::Foot);
}

#[test]
fn getting_in_or_out_and_flying_hold_no_key_back() {
    let cfg = preset(Profile::Classic);
    let mut k = Keyboard::new(cfg.clone());
    let held = [W, D, LCTRL, LSHIFT, SPACE];
    let places = [Place::Foot, Place::Wheel, Place::Foot, Place::Flight, Place::Foot, Place::Wheel, Place::Flight];
    for place in places {
        assert_eq!(
            k.at(place, &held, MB_LEFT),
            pressed(&cfg, &keys(&held), MB_LEFT, place, false, false, true),
            "{place:?}"
        );
    }
    // A key held back in the menu is free once out of the vehicle.
    k.at(Place::Wheel, &[W], 0);
    assert_eq!(k.at(Place::Menu, &[W], 0), NOTHING);
    assert_eq!(k.at(Place::Foot, &[W], 0).left_y, 1.0);
}

#[test]
fn flying_presses_what_the_flight_keys_say() {
    let cfg = preset(Profile::Classic);
    let up = pressed(&cfg, &keys(&[W]), 0, Place::Flight, false, false, true);
    assert_eq!((up.right_trigger, up.left_y), (1.0, 0.0));
    let yaw = pressed(&cfg, &keys(&[D]), 0, Place::Flight, false, false, true);
    assert_eq!((yaw.buttons, yaw.left_x), (B, 0.0));
}

#[test]
fn the_radio_wheel_keeps_its_own_rule_at_the_wheel() {
    let cfg = preset(Profile::Classic);
    let p = pressed(&cfg, &keys(&[W]), MB_RIGHT, Place::Wheel, true, false, true);
    assert_eq!((p.left_trigger, p.right_trigger), (1.0, 0.0), "RMB cycles, W is not gas there");
}

#[test]
fn the_switch_is_on_unless_told_off() {
    assert!(wanted(None) && wanted(Some("")) && wanted(Some("1")));
    assert!(!wanted(Some("0")) && !wanted(Some(" OFF ")) && !wanted(Some("false")));
}
