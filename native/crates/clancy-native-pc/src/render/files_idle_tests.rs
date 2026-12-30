use super::*;

fn sample(pct: u64) -> Sample {
    Sample {
        used: pct * 140 * MIB,
        room: 14000 * MIB,
        moved: 0,
    }
}

#[test]
fn only_automatic_16_gib_and_known_budget() {
    assert!(enabled(true, 16176 * MIB, 13844 * MIB));
    assert!(enabled(true, 15 << 30, 13844 * MIB));
    assert!(!enabled(true, 17 << 30, 13844 * MIB));
    assert!(enabled(true, 16176 * MIB, 10500 * MIB));
    assert!(!enabled(true, 16176 * MIB, 0));
    assert!(!enabled(true, 8192 * MIB, 7400 * MIB));
    assert!(!enabled(true, 24576 * MIB, 15600 * MIB));
    assert!(!enabled(false, 16176 * MIB, 13844 * MIB));
    assert!(!enabled(true, 0, 1000 * MIB));
}

#[test]
fn ages_are_conservative_even_after_the_queue_turns_over() {
    let mut p = Policy::default();
    let t = Instant::now();
    p.mark(5, t);
    p.mark(9, t + STEP);
    p.mark(9, t + 2 * STEP);
    assert_eq!(p.age(5, t + 2 * STEP), 2 * STEP);
    assert_eq!(p.age(6, t + 2 * STEP), STEP);
    assert_eq!(p.age(10, t + 2 * STEP), Duration::ZERO);
    for i in 3..=1000 {
        p.mark(10 + u64::from(i), t + i * STEP);
    }
    assert_eq!(p.marks.len(), 241);
    assert_eq!(p.age(1, t + 1000 * STEP), 60 * SECOND);
    assert_eq!(p.age(1010, t + 1000 * STEP), Duration::ZERO);
}

#[test]
fn tiers_and_adaptive_cap() {
    let t = Instant::now();
    for (pct, tier, target) in [
        (0, 0, 1024),
        (69, 0, 1024),
        (70, 1, 768),
        (79, 1, 768),
        (80, 2, 512),
        (87, 2, 512),
        (88, 3, 512),
        (99, 3, 512),
        (100, 4, 256),
        (110, 4, 256),
    ] {
        let mut p = Policy::default();
        p.update(sample(pct), 0, t);
        assert_eq!(p.tier, tier);
        assert_eq!(Plan::new(sample(pct).room, tier, false).cap, target * MIB);
    }
    assert_eq!(Plan::new(10800 * MIB, 2, false).cap, 450 * MIB);
    assert_eq!(Plan::new(2000 * MIB, 2, false).cap, 128 * MIB);
}

#[test]
fn pressure_rises_immediately_and_eases_one_step_at_a_time() {
    let t = Instant::now();
    let mut p = Policy::default();
    for (sec, pct, tier) in [
        (0, 70, 1),
        (1, 89, 3),
        (2, 84, 3),
        (6, 84, 3),
        (7, 85, 3),
        (12, 84, 3),
        (17, 70, 2),
        (18, 66, 2),
        (23, 66, 1),
        (24, 65, 1),
        (29, 65, 0),
        (30, 102, 4),
    ] {
        p.update(sample(pct), 0, t + sec * SECOND);
        assert_eq!(p.tier, tier, "second {sec}");
    }
}

#[test]
fn idle_age_and_grace_are_independent() {
    for (tier, age) in [(1, 60), (2, 20), (3, 5), (4, 2)] {
        let plan = Plan::new(sample(80).room, tier, false);
        assert!(!plan.eligible(plan.cap, (age - 1) * SECOND));
        assert!(plan.eligible(plan.cap, age * SECOND));
        assert!(!plan.eligible(plan.floor, 500 * SECOND));
        assert!(plan.eligible(plan.cap + 1, plan.grace));
        if tier < 4 {
            assert!(!plan.eligible(plan.cap + 1, Duration::ZERO));
        }
    }
    assert!(!Plan::new(sample(60).room, 0, false).eligible(800 * MIB, 1000 * SECOND));
}

#[test]
fn fast_returns_pause_extra_age_trimming_but_not_emergency() {
    let mut p = Policy::default();
    let t = Instant::now();
    p.returned(t, t + 6 * SECOND);
    assert_eq!(p.quick, 0);
    let t = t + 6 * SECOND;
    for _ in 0..7 {
        p.returned(t, t + SECOND);
    }
    assert_eq!(p.quick, 7);
    assert!(!p.ease(t + SECOND));
    p.returned(t, t + 2 * SECOND);
    assert!(p.ease(t + 11 * SECOND));
    assert!(!p.ease(t + 12 * SECOND));
    let plan = Plan::new(sample(80).room, 2, true);
    assert!(!plan.eligible(512 * MIB, 300 * SECOND));
    assert!(!plan.eligible(513 * MIB, SECOND));
    assert!(plan.eligible(513 * MIB, 2 * SECOND));
    assert!(Plan::new(sample(80).room, 4, true).eligible(513 * MIB, Duration::ZERO));
}

#[test]
fn credit_free_heap_space_unless_windows_moved_resources() {
    let s = Sample {
        room: 13844 * MIB,
        used: 13002 * MIB,
        moved: 0,
    };
    let mut p = Policy::default();
    let t = Instant::now();
    p.update(s, 245 * MIB, t);
    assert_eq!(p.tier, 3);
    let plan = Plan::new(s.room, p.tier, false);
    assert!(plan.eligible(3510 * MIB, SECOND));
    assert_eq!(plan.cap, 512 * MIB);
    let mut p = Policy::default();
    p.update(s, 3000 * MIB, t);
    assert_eq!(p.tier, 1);
    p.update(
        Sample {
            moved: 127 * MIB,
            ..s
        },
        3000 * MIB,
        t,
    );
    assert_eq!(p.tier, 1);
    p.update(
        Sample {
            moved: 128 * MIB,
            ..s
        },
        3000 * MIB,
        t,
    );
    assert_eq!(p.tier, 4);
    assert_eq!(Plan::new(s.room, p.tier, false).cap, 256 * MIB);
}

#[test]
fn only_the_same_name_and_layout_count_as_a_quick_return() {
    let name = Name {
        path: 12,
        index: 4,
        first: 1,
    };
    let key = [0; 14];
    let mut p = Policy::default();
    p.recent.insert(name, (key, Instant::now()));
    p.missed(Name { first: 2, ..name }, &key);
    assert_eq!(p.quick, 0);
    p.missed(name, &[1; 14]);
    assert_eq!(p.quick, 0);
    p.recent.insert(name, (key, Instant::now()));
    p.missed(name, &key);
    p.missed(name, &key);
    assert_eq!(p.quick, 1);
}
