use super::camera::{Lens, cap};
use super::found::{Program, program};
use super::record::{Lane, WORDS, Work};
use super::*;

const CAMERA: Camera =
    Camera { matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [5.0, 6.0, 7.0, 1.0]], near: 0.1, far: 1000.0, fov: 90.0, aspect: 2.0 };

/// The distance a depth stands for, as the programs count it.
fn far(l: &Lens, depth: f32) -> f32 {
    l.depth[0] / (l.depth[1] * depth + l.depth[2])
}

#[test]
fn rays_go_where_the_camera_looks() {
    let l = CAMERA.lens([200, 100], [0.25, -0.5]).unwrap();
    for (ray, want) in l.rays.iter().zip([[2.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]) {
        ray.iter().zip(want).for_each(|(a, b)| assert!((a - b).abs() < 1e-5, "{l:?}"));
    }
    assert!((far(&l, 1.0) - 0.1).abs() < 1e-5 && (far(&l, 0.0) - 1000.0).abs() < 0.5);
    let endless = Camera { far: f32::INFINITY, ..CAMERA }.lens([200, 100], [0.0; 2]).unwrap();
    assert!((far(&endless, 0.05) - 2.0).abs() < 1e-5);
    // No camera's: a matrix that turns nothing, one that stretches, and planes the wrong way round.
    for wrong in [Camera { matrix: [[0.0; 4]; 4], ..CAMERA }, Camera { near: 2000.0, ..CAMERA }, Camera { fov: f32::NAN, ..CAMERA }, Camera { aspect: 0.0, ..CAMERA }] {
        assert_eq!(wrong.lens([200, 100], [0.0; 2]), None);
    }
    let mut stretched = CAMERA;
    stretched.matrix[0][0] = 1.2;
    assert_eq!(stretched.lens([200, 100], [0.0; 2]), None);
}

#[test]
fn the_words_lie_where_the_programs_read_them() {
    let key = KeyLight { direction: [0.0, 0.6, 0.8], radiance: [1.0; 3], is_sun: true };
    let lens = CAMERA.lens([200, 100], [0.25, -0.5]).unwrap();
    let work = Work { lane: Lane::Sun, lens, size: [200, 100], index: 9, key: Some(key), hits: None, exposure: None, found: Default::default() };
    let words = work.words(15.0);
    // By the names of the programs' own file: four bytes each, in the order they stand there.
    let text = include_str!("../../../shaders/pt/pt_common.hlsli");
    let body = text.split_once("cbuffer PtFrame").unwrap().1.split_once('{').unwrap().1.split_once("};").unwrap().0;
    let mut at = std::collections::HashMap::new();
    let mut next = 0;
    for field in body.split(';').filter(|f| !f.trim().is_empty()) {
        let (kind, name) = field.trim().split_once(char::is_whitespace).unwrap();
        let size = kind.trim_start_matches(char::is_alphabetic).parse().unwrap_or(1);
        // (None goes over the edge of a row of four.)
        assert!(next % 4 + size <= 4, "{name}");
        at.insert(name.trim(), next);
        next += size;
    }
    assert_eq!(next, WORDS);
    let float = |name: &str, n: usize| f32::from_bits(words[at[name] + n]);
    assert_eq!((words[at["size"]], words[at["size"] + 1], words[at["frame_index"]], words[at["spp"]]), (200, 100, 9, 2));
    assert_eq!(words[at["flags"]], 1 | 2);
    assert_eq!((float("jitter", 0), float("jitter", 1), float("inv_size", 1)), (0.25, -0.5, 0.01));
    assert_eq!((float("to_sun", 2), float("cone_height", 0)), (0.8, cap(0.27)));
    assert_eq!((float("depth_num", 0), float("depth_mul", 0), float("depth_add", 0)), (lens.depth[0], 1.0, lens.depth[2]));
    assert_eq!(["gi_radius", "gi_strength", "bounce_strength", "glossy_roughness", "bounce_albedo", "gi_bounce_radius"].map(|n| float(n, 0)), [1.75, 0.42, 0.75, 0.25, 0.3, 8.0]);
    assert!((float("live_fade_begin", 0) - 13.0).abs() < 1e-4 && float("live_fade_end", 0) == 15.0);
    let known = [("exposure_shift", 31), ("ic_consts_shift", 32), ("ic_sh_shift", 33), ("sun_hit_record_count", 36), ("sun_slot_count", 37), ("sun_bias_bound", 38)];
    let more = [("sun_surface_depth_slot", 39), ("sun_height_slot", 40), ("sun_flags_slot", 41), ("sun_instance_bytes", 42), ("sun_projection_bytes", 43), ("sun_cloud_tex_slot", 44)];
    known.iter().chain(&more).for_each(|(name, word)| assert_eq!(at[name], *word, "{name}"));
}

#[test]
fn the_titles_programs_are_known_by_their_numbers() {
    assert_eq!(program(0xb957ea3d24638c72), Some(Program::Cache));
    // (The first and last of each row: they are looked up by halves, so a row out of order would lose some.)
    for (hash, want) in [
        (0x191ecaed66eea3b1, Program::Tiled),
        (0xbe6ce5d849d51127, Program::Tiled),
        (0x43ce3255529b200a, Program::Sun { clouds: Some(13) }),
        (0xf656e96a62bb116b, Program::Sun { clouds: Some(13) }),
        (0x1250dc0656b3c091, Program::Sun { clouds: Some(15) }),
        (0xffd9788ba9fec033, Program::Sun { clouds: Some(15) }),
        (0x17829ac71aab4e8d, Program::Sun { clouds: None }),
        (0xff6a098566877642, Program::Sun { clouds: None }),
    ] {
        assert_eq!(program(hash), Some(want));
    }
    assert_eq!(program(1), None);
    assert!(found::rows_are_in_order());
}

#[test]
fn off_is_one_word_and_nothing_else() {
    // Nobody asked: nothing of the title is touched (there is none at this address), no frame is traced, and nothing waits for the card.
    let Some(gpu) = crate::render::testgpu::Gpu::get() else { return };
    // SAFETY: it must not come to the title.
    unsafe { install(0, &gpu.device, true) }.unwrap();
    assert!(!is_there() && !is_on() && begins().is_none() && !is_on());
}

#[test]
fn the_menu_says_why_there_is_none() {
    use rr::State;
    assert_eq!(said(false, true, false, None, &State::Off), "Path tracing is off");
    assert!(said(true, false, false, Some("it needs a card"), &State::Off).ends_with("it needs a card"));
    assert!(said(true, false, false, None, &State::Off).contains("next start"));
    assert!(said(true, true, false, None, &State::Off).contains("turn on Ray Reconstruction"));
    assert!(said(true, true, false, None, &State::Not("no driver".into())).ends_with("no driver"));
    assert_eq!(said(true, true, true, None, &State::Off), "Path tracing: on");
}
