//! Compiles our own HLSL (`shaders/replace` of Clancy) for the programs we wrote ourselves, so that a player's PC needs no compiler.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[path = "../../build_support/dxc_path.rs"]
#[allow(dead_code, reason = "Clancy's own build uses all of it")]
mod dxc_path;

fn dxc() -> PathBuf {
    let named = std::env::var_os("DXC").filter(|d| !d.is_empty());
    if let Some(named) = named.as_ref().filter(|n| !dxc_path::is_bare(n)) {
        return named.into();
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let newest = std::fs::read_dir(kits).into_iter().flatten().flatten().map(|v| v.path().join(r"x64\dxc.exe")).filter(|p| p.is_file()).max();
    if let (None, Some(kit)) = (&named, newest) {
        return kit;
    }
    let name = named.unwrap_or_else(|| "dxc".into());
    let (path, ext) = (std::env::var_os("PATH").unwrap_or_default(), std::env::var("PATHEXT").unwrap_or_default());
    dxc_path::on_path(&name, &path, Some(ext.as_str()), Path::is_file).unwrap_or_else(|| name.into())
}

/// The programs whose raw form is the usual one but for one place, and that.
/// * The one that says which pixels get a ray of the reflections: how likely one is stands against a pattern that moves with the frames, and in the raw
///   form only what is certain gets one.
/// * The two blurs of the lamps' shadows: in the raw form each lane stores its own pixel at once, as the program itself does where there is nothing to blur.
const RAW: [(&str, &str, &str); 3] = [
    ("f0c91b4d2578f5bf.compute", "return max(t2, t1) > ign;", "return max(t2, t1) >= 1.0f;"),
    ("b1eb5db361c10621.compute", "bool _925 = 0u == _913;", "bool _925 = true;"),
    ("c07823591d4c66c0.compute", "bool _926 = 0u == _914;", "bool _926 = true;"),
];

/// Those of them that write the lamps' shadow atlas: what the lighting reads there is the visibility itself (`shadow_atlas_byte.hlsli`).
const PLAIN_LAMPS: [&str; 2] = ["b1eb5db361c10621.compute", "c07823591d4c66c0.compute"];

/// What a raw form is made of: the usual source with its one place changed, or one of its own (`shaders/replace/raw`).
#[derive(Clone, Copy, PartialEq)]
enum Raw {
    No,
    Changed,
    Own,
}

/// Put in front of one that traces, for a card that refuses such a program.
const NO_RAYS: &str = "no_rays.hlsli";

/// The forms a source of ours is compiled in.
struct Job<'a> {
    name: String,
    from: &'a Path,
    /// Its views at registers.
    tabled: bool,
    raw: Raw,
    /// The header in front of it, if any: `no_rays.hlsli`, whose rays all miss, for a card that refuses a program that traces, and
    /// `sound_rays.hlsli`, which keeps a ray without a place or a way from the card, for a Radeon.
    front: &'static str,
    /// With its counts in the title's buffers of a format through typed views (`TYPED_COUNTS`, `heap_atomics.hlsli`), for an Intel card.
    typed: bool,
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let dxc = dxc();
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-env-changed=DXC");
    // (`<hash>.<stage>.hlsl` alone: `.rooted.hlsl` is for lists behind root views, which this port has not.)
    let mut sources: Vec<(String, PathBuf)> = std::fs::read_dir(&root)
        .expect("shaders/replace")
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".hlsl")?.to_owned(), e.path())))
        .filter(|(name, _)| name.split('.').count() == 2)
        .collect();
    sources.sort();
    // The raw forms written apart. They are the program in the heap alone.
    let mut own_raw: Vec<(String, PathBuf)> = std::fs::read_dir(root.join("raw"))
        .expect("shaders/replace/raw")
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".hlsl")?.to_owned(), e.path())))
        .collect();
    own_raw.sort();
    // One whose `.tabled` file says `alone` is there with its views at registers alone: every form of it is that one.
    let alone = |name: &str| std::fs::read_to_string(root.join(format!("{name}.tabled"))).is_ok_and(|text| text.lines().any(|line| line.trim() == "alone"));
    // Each as it is, and those with a `.tabled` file with their views at registers too.
    let mut jobs: Vec<Job> = sources.iter().map(|(name, from)| Job { name: name.clone(), from, tabled: alone(name), raw: Raw::No, front: "", typed: false }).collect();
    jobs.extend(sources.iter().filter(|(name, _)| root.join(format!("{name}.tabled")).is_file()).map(|(name, from)| Job { name: format!("{name}.tabled"), from, tabled: true, raw: Raw::No, front: "", typed: false }));
    // And those that trace once more without, and with sound rays alone.
    let traces = |name: &str| root.join(format!("{name}.views")).is_file();
    for (form, front) in [("no-rays", NO_RAYS), ("sound", "sound_rays.hlsli")] {
        jobs.extend(sources.iter().filter(|(name, _)| traces(name)).map(|(name, from)| Job { name: format!("{name}.{form}"), from, tabled: false, raw: Raw::No, front, typed: false }));
    }
    // And those that count in the title's buffers of a format, for an Intel card: as they are, and without rays.
    let counts = |from: &Path| std::fs::read_to_string(from).expect("a source").contains("#include \"heap_atomics.hlsli\"");
    for (name, from) in sources.iter().filter(|(_, from)| counts(from)) {
        assert!(!root.join(format!("{name}.tabled")).is_file(), "{name}: one that counts and has its views at registers wants a form of its own");
        jobs.push(Job { name: format!("{name}.typed"), from, tabled: false, raw: Raw::No, front: "", typed: true });
        if traces(name) {
            jobs.push(Job { name: format!("{name}.no-rays.typed"), from, tabled: false, raw: Raw::No, front: NO_RAYS, typed: true });
        }
    }
    for (of, ..) in RAW {
        let raw: Vec<Job> = jobs.iter().filter(|j| j.name.starts_with(of)).map(|j| Job { name: format!("{}.raw", j.name), raw: Raw::Changed, ..*j }).collect();
        assert!(!raw.is_empty(), "{of} is not there for its raw form");
        jobs.extend(raw);
    }
    jobs.extend(own_raw.iter().map(|(name, from)| Job { name: format!("{name}.raw"), from, tabled: false, raw: Raw::Own, front: "", typed: false }));
    let (next, failed) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(Job { name, from, tabled, raw, front, typed }) = jobs.get(next.fetch_add(1, Relaxed)) {
                    let profile = match name.split('.').nth(1).expect("two parts") {
                        "compute" => "cs_6_6",
                        "pixel" => "ps_6_6",
                        "vertex" => "vs_6_6",
                        "mesh" => "ms_6_6",
                        other => panic!("{name}: stage {other}"),
                    };
                    let to = out.join(format!("{name}.dxil"));
                    // (What Clancy's ray programs count for its log: nobody binds a place for that here.)
                    let text = std::fs::read_to_string(from).expect("a source");
                    let kept: String = text.lines().filter(|l| !l.trim_start().starts_with("rt_counts.") && !l.contains("rt_counts : register(u252")).map(|l| l.to_owned() + "\n").collect();
                    let kept = if *raw == Raw::Changed {
                        let (_, usual, raw) = RAW.into_iter().find(|r| name.starts_with(r.0)).expect("one of them");
                        assert_eq!(kept.matches(usual).count(), 1, "{name}: the place of its raw form");
                        kept.replace(usual, raw)
                    } else {
                        kept
                    };
                    let plain_lamps = *raw == Raw::Changed && PLAIN_LAMPS.iter().any(|of| name.starts_with(of));
                    let kept = if front.is_empty() { kept } else { format!("#include \"{front}\"\n{kept}") };
                    let source = out.join(format!("{name}.hlsl"));
                    std::fs::write(&source, kept).expect("a source without its counts");
                    let run = Command::new(&dxc)
                        .args(["-nologo", "-T", profile, "-E", "main", "-HV", "2021", "-O3", "-Qstrip_reflect", "-Qstrip_debug", "-DCLANCY_VIEW_HEAP_SIZE=1000000u"])
                        .args(tabled.then_some("-DCLANCY_PACK_TABLES"))
                        .args(typed.then_some("-DTYPED_COUNTS"))
                        .args(plain_lamps.then_some("-DCLANCY_NATIVE_PLAIN_LAMPS"))
                        .arg("-I")
                        .arg(&root)
                        .args((*raw == Raw::Own).then(|| [PathBuf::from("-I"), root.join("raw")]).into_iter().flatten())
                        .arg(&source)
                        .arg("-Fo")
                        .arg(&to)
                        .output();
                    match run {
                        Ok(run) if run.status.success() => {}
                        Ok(run) => failed.lock().unwrap().push(format!("{name}: {}", String::from_utf8_lossy(&run.stderr))),
                        Err(e) => failed.lock().unwrap().push(format!("{}: {e}; name the compiler in DXC", dxc.display())),
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "our programs:\n{}", failed.join("\n"));
    // All their code as one deflated file, and where each has its own in it. Forms of one program lie side by side.
    let mut all: Vec<u8> = Vec::new();
    // (The same code once: a program of one form names it twice.)
    let mut there: std::collections::HashMap<Vec<u8>, String> = std::collections::HashMap::new();
    let mut put = |name: String| {
        let code = std::fs::read(out.join(format!("{name}.dxil"))).expect("a compiled program");
        let place = there.entry(code).or_insert_with_key(|code| {
            all.extend(code);
            format!("&all[{}..{}]", all.len() - code.len(), all.len())
        });
        place.clone()
    };
    let mut list = String::from("fn ours(all: &'static [u8]) -> Vec<Ours> {\n    vec![\n");
    for (name, _) in &sources {
        let (hash, stage) = name.split_once('.').expect("two parts");
        // (The form with its views at registers, where the program has one.)
        let tabled = match root.join(format!("{name}.tabled")).is_file() {
            true => format!("Some({})", put(format!("{name}.tabled"))),
            false => "None".to_owned(),
        };
        let text = |kind: &str| {
            let at = root.join(format!("{name}.{kind}"));
            if at.is_file() { format!("Some(include_str!({at:?}))") } else { "None".to_owned() }
        };
        let mut raw = |form: &str| match jobs.iter().any(|j| j.name == format!("{name}{form}")) {
            true => format!("Some({})", put(format!("{name}{form}"))),
            false => "None".to_owned(),
        };
        let raw = format!("[{}, {}]", raw(".raw"), raw(".tabled.raw"));
        let mut traced = |form: &str| match traces(name) {
            true => format!("Some({})", put(format!("{name}.{form}"))),
            false => "None".to_owned(),
        };
        let (no_rays, sound) = (traced("no-rays"), traced("sound"));
        let mut typed = |form: &str| match jobs.iter().any(|j| j.name == format!("{name}{form}")) {
            true => format!("Some({})", put(format!("{name}{form}"))),
            false => "None".to_owned(),
        };
        let typed = format!("[{}, {}]", typed(".typed"), typed(".no-rays.typed"));
        let code = put(name.clone());
        list += &format!("        Ours {{ hash: 0x{hash}, stage: {stage:?}, code: {code}, views: {}, interface: {}, tabled: {tabled}, raw: {raw}, no_rays: {no_rays}, sound: {sound}, typed: {typed}, registers: {}, raw_alone: false }},\n", text("views"), text("interface"), text("tabled"));
    }
    // (Programs of which the raw form alone is ours: the usual one is the translation.)
    for (name, _) in own_raw.iter().filter(|(name, _)| !sources.iter().any(|s| s.0 == *name)) {
        let (hash, stage) = name.split_once('.').expect("two parts");
        let code = put(format!("{name}.raw"));
        list += &format!("        Ours {{ hash: 0x{hash}, stage: {stage:?}, code: {code}, views: None, interface: None, tabled: None, raw: [Some({code}), None], no_rays: None, sound: None, typed: [None, None], registers: None, raw_alone: true }},\n");
    }
    list += "    ]\n}\n";
    let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    deflated.write_all(&all).expect("deflating to memory");
    std::fs::write(out.join("ours.z"), deflated.finish().expect("deflating to memory")).expect("our programs");
    list += &format!("/// All of their code, inflated: `ours.z`.\nconst SIZE: usize = {};\n", all.len());
    std::fs::write(out.join("ours.rs"), list).expect("the list of our programs");
}
