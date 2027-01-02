//! A scene's `ride`: the player in a car of the title's that goes straight on, as fast as the scene says.
//!
//! What the title does for a player who is fast (which detail it reads, and how far ahead) goes by the speed of the vehicle the player sits in: on foot
//! it never does. So the ride is one in a car, and the car gets its speed by the title's own call, on every tick. It meets nothing and does not fall:
//! it goes through what is in its way, at the height it began at.
//!
//! Where it should be goes by the clock and not by ticks, so two builds cover the same road in the same time however many frames they have. The car is
//! not put there, as coordinates set on every tick hang the title: one that is behind gets a little more speed until it is back. The scene's own
//! camera, where there is one, is exactly where the clock says.
//!
//! (Origin: native/NOTICE.md.)

use super::camera::Pose;
use super::stamp;
use super::world::{Ped, World};

/// How far down the scene's camera looks on a ride, in degrees.
const LOOKS_DOWN: f32 = -4.0;
/// Of each metre the car is behind, so much speed more a second; and at most this share of its own.
const PULL: f32 = 0.5;
const PULL_MOST: f32 = 0.25;
/// The same for what it is off to the side or in height, and at most so many metres a second.
const ASIDE: f32 = 2.0;
const ASIDE_MOST: f32 = 5.0;
/// Further from its place than that, the car is not on this ride any more.
const LOST_M: f32 = 100.0;
/// The car is made, and the title sees the player in it, in this long, or there is no ride.
const MADE_MS: u128 = 30_000;
const SEEN_MS: u128 = 5_000;
/// What the title reads is looked at from here on: the car begins from a stand.
const LOOKED_MS: u128 = 1_000;
/// The player must be this near to where a ride begins.
pub(super) const BEGINS_M: f32 = 50.0;
/// The longest ride: what a measure knows of.
pub(super) const MOST_S: f32 = 60.0;

/// A ride as the scene's file has it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Course {
    pub(super) name: String,
    pub(super) from: [f32; 3],
    /// Degrees; 0 is north, 90 west.
    pub(super) heading: f32,
    /// Metres a second.
    pub(super) speed: f32,
    pub(super) ms: u128,
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

impl Course {
    fn way(&self) -> [f32; 2] {
        let (sin, cos) = self.heading.to_radians().sin_cos();
        [-sin, cos]
    }

    /// The place after so long.
    fn at(&self, ms: u128) -> [f32; 3] {
        let gone = (f64::from(self.speed) * ms.min(self.ms) as f64 / 1000.0) as f32;
        let ([x, y], [dx, dy]) = ([self.from[0], self.from[1]], self.way());
        [x + dx * gone, y + dy * gone, self.from[2]]
    }

    /// The scene's camera after so long, which stood at `from` for the beginning.
    fn camera(&self, from: &Pose, ms: u128) -> Pose {
        let now = self.at(ms);
        Pose { at: std::array::from_fn(|i| from.at[i] - self.from[i] + now[i]), pitch: LOOKS_DOWN, heading: self.heading, fov: from.fov }
    }

    /// How fast the car must go, which is at `car` and should be at `place`, to be at `speed` on its way.
    fn velocity(&self, car: [f32; 3], place: [f32; 3], speed: f32) -> [f32; 3] {
        let [dx, dy] = self.way();
        let off: [f32; 3] = std::array::from_fn(|i| place[i] - car[i]);
        let (behind, aside) = (off[0] * dx + off[1] * dy, off[1] * dx - off[0] * dy);
        let most = self.speed * PULL_MOST;
        let along = speed + (behind * PULL).clamp(-most, most);
        let [aside, up] = [aside, off[2]].map(|m| (m * ASIDE).clamp(-ASIDE_MOST, ASIDE_MOST));
        [dx * along - dy * aside, dy * along + dx * aside, up]
    }
}

/// What the title took the player's speed for.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Looks {
    n: u32,
    riding: u32,
    least: f32,
    most: f32,
    sum: f64,
}

impl Looks {
    fn look(&mut self, riding: bool, speed: f32) {
        self.least = if self.n == 0 { speed } else { self.least.min(speed) };
        self.most = self.most.max(speed);
        self.sum += f64::from(speed);
        self.n += 1;
        self.riding += u32::from(riding);
    }

    fn mean(&self) -> f32 {
        (self.sum / f64::from(self.n.max(1))) as f32
    }

    /// In words, for a ride of `speed`.
    fn say(&self, speed: f32) -> String {
        if self.n == 0 {
            return "the title's speed was not looked at".into();
        }
        let as_asked = (self.mean() - speed).abs() <= speed * 0.05 && self.riding == self.n;
        format!(
            "the title read {:.1} m/s at least, {:.1} in the mean and {:.1} at most in {} looks, and saw the player ride in {:.0} % of them{}",
            self.least,
            self.mean(),
            self.most,
            self.n,
            100.0 * f64::from(self.riding) / f64::from(self.n),
            if as_asked { "" } else { ": NOT the speed asked for" }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// To be asked for, and then until it is there.
    Car { asked: bool },
    /// In the car, until the title sees it.
    Sits(Ped),
    Goes(Ped),
}

/// Why a ride is over.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Over {
    Ended,
    Off,
    /// Someone has the controls: the car is theirs.
    Taken,
    Lost(String),
}

pub(super) struct Ride {
    course: Course,
    phase: Phase,
    /// Since when it is in its phase, by the scene's clock; on the way: when it began.
    since: u128,
    /// Where the scene's camera stood for the beginning.
    camera: Option<Pose>,
    looks: Looks,
    /// The furthest the car was from its place.
    off: f32,
}

impl Ride {
    pub(super) fn new(course: Course, camera: Option<Pose>, now: u128) -> Ride {
        Ride { course, phase: Phase::Car { asked: false }, since: now, camera, looks: Looks::default(), off: 0.0 }
    }

    /// How long it has been on its way; `None` before.
    pub(super) fn age(&self, now: u128) -> Option<u128> {
        matches!(self.phase, Phase::Goes(_)).then(|| now.saturating_sub(self.since))
    }

    /// The scene's camera from now on, as from the beginning of the ride.
    pub(super) fn set_camera(&mut self, from: Option<Pose>) {
        self.camera = from;
    }

    pub(super) fn camera(&self, now: u128) -> Option<Pose> {
        self.camera.as_ref().map(|from| self.course.camera(from, self.age(now).unwrap_or(0)))
    }

    /// Asks for the car, and then for whether it is there.
    fn car(&mut self, world: &dyn World, now: u128) -> Result<(), String> {
        let Phase::Car { asked } = &mut self.phase else { return Ok(()) };
        if !*asked {
            world.ask_car(self.course.from, self.course.heading.to_radians())?;
            *asked = true;
        } else if let Some(car) = world.car_made() {
            let car = car?;
            let player = world.player();
            world.invincible(player, true);
            world.invincible(car, true);
            world.meets(car, false);
            if world.rides(player) == [0; 2] {
                world.seat(player, car);
            }
            self.phase = Phase::Sits(car);
            self.since = now;
            return Ok(());
        }
        if now.saturating_sub(self.since) < MADE_MS {
            return Ok(());
        }
        Err(format!("no car and no word of it in {} s: no script update of the title's took the ask up (`trainer:` in the log)", MADE_MS / 1000))
    }

    /// One tick. An end: it is over, and [`Ride::end`] comes next.
    pub(super) fn tick(&mut self, frame: u32, world: &dyn World, now: u128) -> Option<Over> {
        match self.phase {
            Phase::Car { .. } => self.car(world, now).err().map(Over::Lost),
            Phase::Sits(car) => {
                world.velocity(car, self.course.velocity(world.coords(car), self.course.from, 0.0));
                // (Named from here on as the title names it there: two of its natives need not give one car the same cells.)
                let sits = world.rides(world.player());
                if sits != [0; 2] && world.speed_read().is_none_or(|(riding, _)| riding) {
                    tracing::info!("scene: ride {}: begins at {:?}, {:.1} m/s for {:.1} s, {}", self.course.name, self.course.from, self.course.speed, self.course.ms as f32 / 1000.0, stamp(frame));
                    self.phase = Phase::Goes(sits);
                    self.since = now;
                    world.velocity(car, self.course.velocity(world.coords(car), self.course.from, self.course.speed));
                } else if now.saturating_sub(self.since) >= SEEN_MS {
                    return Some(Over::Lost(
                        if sits == [0; 2] { "GET_VEHICLE_PED_IS_USING has the player in no car, SET_PED_INTO_VEHICLE or not" } else { "the title's own reading of the speed does not have the player ride" }.into(),
                    ));
                }
                None
            }
            Phase::Goes(car) => {
                let gone = now.saturating_sub(self.since);
                if gone >= self.course.ms {
                    return Some(Over::Ended);
                }
                if world.rides(world.player()) != car {
                    return Some(Over::Lost("the player is not in the car any more".into()));
                }
                let (at, place) = (world.coords(car), self.course.at(gone));
                let off = apart(at, place);
                self.off = self.off.max(off);
                // (Not a number either.)
                if !(off <= LOST_M) {
                    return Some(Over::Lost(format!("the car is {off:.0} m from where it should be")));
                }
                world.velocity(car, self.course.velocity(at, place, self.course.speed));
                if let Some((riding, speed)) = world.speed_read().filter(|_| gone >= LOOKED_MS) {
                    self.looks.look(riding, speed);
                }
                None
            }
        }
    }

    /// Puts everything back. `invincible`: the player was so before.
    pub(super) fn end(&self, frame: u32, world: &dyn World, now: u128, invincible: bool, over: &Over) {
        let why = match over {
            Over::Ended => "over".into(),
            Over::Off => "ended by the scene".into(),
            Over::Taken => "left to the player, who has the controls".into(),
            Over::Lost(why) => format!("lost: {why}"),
        };
        let (Phase::Sits(car) | Phase::Goes(car)) = self.phase else {
            world.no_car();
            tracing::info!("scene: ride {}: {why}, before it began, {}", self.course.name, stamp(frame));
            return;
        };
        let player = world.player();
        if *over != Over::Taken {
            world.velocity(car, [0.0; 3]);
        }
        world.meets(car, true);
        world.invincible(car, false);
        if *over != Over::Taken && world.rides(player) == car {
            world.get_out(player);
        }
        world.release(car);
        if !invincible {
            world.invincible(player, false);
        }
        let gone = self.age(now).unwrap_or(0).min(self.course.ms);
        tracing::info!(
            "scene: ride {}: {why} after {:.1} s and {:.0} m; {}; the car was {:.1} m from its place at most, {}",
            self.course.name,
            gone as f32 / 1000.0,
            apart(self.course.at(gone), self.course.from),
            self.looks.say(self.course.speed),
            self.off,
            stamp(frame)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::world::Fake;

    fn course(heading: f32, speed: f32, ms: u128) -> Course {
        Course { name: "r".into(), from: [100.0, 200.0, 5.0], heading, speed, ms }
    }

    fn near(a: [f32; 3], b: [f32; 3]) {
        assert!(apart(a, b) < 0.01, "{a:?} is not {b:?}");
    }

    #[test]
    fn a_ride_goes_straight_by_the_clock() {
        near(course(0.0, 40.0, 30_000).at(10_000), [100.0, 600.0, 5.0]);
        near(course(90.0, 40.0, 30_000).at(10_000), [-300.0, 200.0, 5.0]);
        near(course(180.0, 40.0, 30_000).at(250), [100.0, 190.0, 5.0]);
        near(course(0.0, 40.0, 30_000).at(90_000), [100.0, 1400.0, 5.0]);
    }

    #[test]
    fn the_camera_keeps_its_offset_and_looks_ahead() {
        let from = Pose { at: [101.0, 198.0, 8.5], pitch: 30.0, heading: 12.0, fov: 60.0 };
        let pose = course(90.0, 40.0, 30_000).camera(&from, 1_000);
        near(pose.at, [61.0, 198.0, 8.5]);
        assert_eq!((pose.pitch, pose.heading, pose.fov), (LOOKS_DOWN, 90.0, 60.0));
    }

    #[test]
    fn a_car_at_its_place_has_the_speed_asked_for_and_one_behind_a_little_more() {
        let c = course(90.0, 40.0, 30_000);
        near(c.velocity([0.0; 3], [0.0; 3], 40.0), [-40.0, 0.0, 0.0]);
        near(c.velocity([2.0, 0.0, 0.0], [0.0; 3], 40.0), [-41.0, 0.0, 0.0]);
        near(c.velocity([90.0, 0.0, 0.0], [0.0; 3], 40.0), [-50.0, 0.0, 0.0]);
        // Off to the north, and fallen.
        near(c.velocity([0.0, 1.0, -0.5], [0.0; 3], 40.0), [-40.0, -2.0, 1.0]);
    }

    /// Rides with a tick every `ms`, and one of `stall` in the middle; where the player was at each whole second, and how it ended.
    fn rides(ms: u128, stall: u128) -> (Vec<[f32; 3]>, Ride, Over) {
        let world = Fake::default();
        world.at.set([100.0, 200.0, 5.0]);
        let (mut ride, mut now, mut seconds) = (Ride::new(course(0.0, 40.0, 20_000), None, 0), 0, Vec::new());
        loop {
            let step = if (10_000..10_000 + ms).contains(&ride.age(now).unwrap_or(0)) { ms + stall } else { ms };
            now += step;
            // (The title's world goes no further than a tenth of a second in one frame.)
            world.passes(step.min(100) as f32 / 1000.0);
            if let Some(over) = ride.tick(1, &world, now) {
                return (seconds, ride, over);
            }
            if ride.age(now).is_some_and(|age| age / 1000 > seconds.len() as u128) {
                seconds.push(world.at.get());
            }
        }
    }

    #[test]
    fn two_frame_rates_cover_the_same_road() {
        let ((slow, a, over), (fast, b, _)) = (rides(33, 0), rides(7, 0));
        assert_eq!((over, slow.len(), fast.len()), (Over::Ended, 19, 19));
        for (a, b) in slow.iter().zip(&fast) {
            assert!(apart(*a, *b) < 3.0, "{a:?} {b:?}");
        }
        for ride in [a, b] {
            assert!((ride.looks.mean() - 40.0).abs() < 0.5 && ride.looks.riding == ride.looks.n, "{:?}", ride.looks);
            assert!(ride.off < 3.0 && !ride.looks.say(40.0).contains("NOT"), "{}", ride.off);
        }
    }

    #[test]
    fn a_car_that_fell_behind_in_a_long_frame_comes_back() {
        let (seconds, ride, over) = rides(16, 600);
        assert_eq!(over, Over::Ended);
        assert!((15.0..30.0).contains(&ride.off), "{}", ride.off);
        assert!((40.1..=50.1).contains(&ride.looks.most), "{:?}", ride.looks);
        assert!((seconds[18][1] - (200.0 + 19.0 * 40.0)).abs() < 3.0, "{seconds:?}");
    }

    #[test]
    fn a_ride_without_a_car_or_out_of_it_is_lost() {
        let world = Fake::default();
        world.car.set(None);
        let mut ride = Ride::new(course(0.0, 40.0, 20_000), None, 0);
        assert_eq!(ride.tick(1, &world, MADE_MS - 1), None);
        assert!(matches!(ride.tick(1, &world, MADE_MS), Some(Over::Lost(why)) if why.contains("no script update")));
        ride.end(1, &world, MADE_MS, false, &Over::Off);
        assert_eq!(world.did.take(), ["car at 100 200", "no car"]);
        world.car.set(Some(Err("the title has 3 places left")));
        let mut ride = Ride::new(course(0.0, 40.0, 20_000), None, 0);
        assert_eq!(ride.tick(1, &world, 1), None);
        assert_eq!(ride.tick(1, &world, 2), Some(Over::Lost("the title has 3 places left".into())));
        world.car.set(Some(Ok(())));
        world.at.set([100.0, 200.0, 5.0]);
        let mut ride = Ride::new(course(0.0, 40.0, 20_000), None, 0);
        for now in 1..5 {
            assert_eq!(ride.tick(1, &world, now), None);
        }
        assert!(ride.age(5).is_some());
        world.rides.set([0, 0]);
        assert!(matches!(ride.tick(1, &world, 6), Some(Over::Lost(why)) if why.contains("not in the car")));
    }

    #[test]
    fn what_the_title_read_is_said_and_another_speed_is_called_so() {
        let mut looks = Looks::default();
        [39.0, 41.0, 40.0].into_iter().for_each(|v| looks.look(true, v));
        assert!(looks.say(40.0).starts_with("the title read 39.0 m/s at least, 40.0 in the mean and 41.0 at most in 3 looks"), "{}", looks.say(40.0));
        assert!(!looks.say(40.0).contains("NOT") && looks.say(60.0).contains("NOT"));
        looks.look(false, 40.0);
        assert!(looks.say(40.0).contains("75 %") && looks.say(40.0).contains("NOT"));
    }
}
