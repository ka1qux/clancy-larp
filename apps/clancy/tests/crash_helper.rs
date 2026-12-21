//! The crash dump's helper as it is shipped (`clancy-crash-dump.exe`): it imports only Windows'
//! known DLLs, so a mod beside it never runs in it; and one that does not end in time is ended.
//!
//! A DLL whose start never returns stands for a mod (the OptiScaler is `bin\dxgi.dll`). This
//! executable is the crashed process: it starts the helper given on its command line.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// The exit code the crashed process ends with (the device's removal).
    const EXIT: u32 = 0x887A_0005;
    /// The names of the DLLs a mod takes in a game's folder.
    /// `ucrtbase.dll` too: the C runtime's API sets lead to it, and it is no known DLL.
    const MOD_NAMES: [&str; 9] = [
        "dxgi.dll", "version.dll", "winmm.dll", "dinput8.dll", "winhttp.dll", "vcruntime140.dll", "bcryptprimitives.dll",
        "dbghelp.dll", "ucrtbase.dll",
    ];

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("victim") {
            victim(Path::new(&args[1]), Path::new(&args[2]));
        }
        imports_are_known_dlls_only();
        a_mod_beside_the_helper_is_not_loaded();
        a_helper_stuck_in_a_dll_is_ended();
        println!("crash helper: all ok");
    }

    /// A process that crashes with `helper` as its crash dump's helper, its logs in `dir`.
    fn victim(helper: &Path, dir: &Path) -> ! {
        clancy_loader::crashdump::use_helper(helper.to_owned());
        clancy_loader::report_crashes();
        clancy_loader::log_crashes_to(dir.join("crashes.log"));
        clancy_loader::log_fatal("clancy: host GPU failure: a test's", EXIT);
        std::process::exit(EXIT as i32);
    }

    /// A folder of its own for one case.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clancy crash helper {} {name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs the crashed process with `helper`; its exit code and how long it took.
    fn crash(helper: &Path, dir: &Path) -> (Option<u32>, Duration) {
        let started = Instant::now();
        let mut child = Command::new(std::env::current_exe().unwrap()).arg("victim").arg(helper).arg(dir).spawn().unwrap();
        while started.elapsed() < Duration::from_secs(40) {
            if let Some(status) = child.try_wait().unwrap() {
                return (status.code().map(|c| c as u32), started.elapsed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        (None, started.elapsed())
    }

    /// Whether a file can be deleted: no process runs from it.
    fn gone(file: &Path) -> bool {
        // (A process that has just ended may keep it a moment.)
        (0..100).any(|_| {
            let deleted = std::fs::remove_file(file).is_ok() || !file.exists();
            if !deleted {
                std::thread::sleep(Duration::from_millis(50));
            }
            deleted
        })
    }

    /// The names of the DLLs `exe` imports, and of each the functions taken by name.
    fn imports(exe: &[u8]) -> Vec<(String, Vec<String>)> {
        let u16_at = |at: usize| u16::from_le_bytes([exe[at], exe[at + 1]]) as usize;
        let u32_at = |at: usize| u32::from_le_bytes(exe[at..at + 4].try_into().unwrap()) as usize;
        let pe = u32_at(0x3c);
        let (sections, optional) = (u16_at(pe + 6), u16_at(pe + 20));
        let table = pe + 24 + optional;
        let file_at = |rva: usize| {
            (0..sections).map(|i| table + 40 * i).find_map(|s| {
                let (size, va, raw) = (u32_at(s + 8).max(u32_at(s + 16)), u32_at(s + 12), u32_at(s + 20));
                (va..va + size).contains(&rva).then(|| rva - va + raw)
            })
        };
        let text = |at: usize| String::from_utf8_lossy(&exe[at..at + exe[at..].iter().position(|&b| b == 0).unwrap()]).into_owned();
        let mut found = Vec::new();
        let mut at = file_at(u32_at(pe + 24 + 112 + 8)).unwrap();
        while u32_at(at + 12) != 0 {
            let names = file_at(u32_at(at)).unwrap();
            let functions = (0..)
                .map(|i| u64::from_le_bytes(exe[names + 8 * i..names + 8 * i + 8].try_into().unwrap()))
                .take_while(|&e| e != 0)
                .filter(|e| e >> 63 == 0)
                .map(|e| text(file_at(e as usize).unwrap() + 2))
                .collect();
            found.push((text(file_at(u32_at(at + 12)).unwrap()), functions));
            at += 20;
        }
        found
    }

    /// Windows' known DLLs, which are loaded from its own folder whatever lies beside a program.
    fn known_dlls() -> Vec<String> {
        let out = Command::new("reg")
            .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\KnownDLLs"])
            .output()
            .unwrap();
        let mut known: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_whitespace().nth(2))
            .map(str::to_ascii_lowercase)
            .collect();
        known.push("ntdll.dll".into());
        assert!(known.contains(&"kernel32.dll".to_owned()), "{known:?}");
        known
    }

    fn imports_are_known_dlls_only() {
        let known = known_dlls();
        let helper = std::fs::read(env!("CARGO_BIN_EXE_clancy-crash-dump")).unwrap();
        for (dll, _) in imports(&helper) {
            let dll = dll.to_ascii_lowercase();
            let api_set = dll.starts_with("api-ms-") || dll.starts_with("ext-ms-");
            assert!(api_set || known.contains(&dll), "the helper imports {dll}, which a DLL beside it can stand for");
        }
        // clancy.exe itself does take DLLs beside it: what the helper must not.
        let clancy = std::fs::read(env!("CARGO_BIN_EXE_clancy")).unwrap();
        assert!(imports(&clancy).iter().any(|(dll, _)| dll.eq_ignore_ascii_case("dxgi.dll")));
        println!("crash helper: imports only known DLLs and API sets");
    }

    /// A DLL that exports `names`, whose start never returns (`jmp $` at its entry).
    fn stuck_dll(file_name: &str, names: &[String]) -> Vec<u8> {
        let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
        names.sort_unstable();
        // The section: the entry's code, then the export directory, its tables and names.
        const BASE: u32 = 0x1000;
        let mut code = vec![0xEB, 0xFE];
        code.resize(0x10, 0xCC);
        let n = names.len() as u32;
        let directory = BASE + 0x10;
        let functions = directory + 40;
        let name_rvas = functions + 4 * n;
        let ordinals = name_rvas + 4 * n;
        let mut strings = Vec::new();
        let dll_name = ordinals + 2 * n;
        strings.extend(file_name.as_bytes());
        strings.push(0);
        let mut name_at = Vec::new();
        for name in &names {
            name_at.push(dll_name + strings.len() as u32);
            strings.extend(name.as_bytes());
            strings.push(0);
        }
        let mut section = code;
        for v in [0, 0, 0, dll_name, 1, n, n, functions, name_rvas, ordinals] {
            section.extend(v.to_le_bytes());
        }
        for _ in 0..n {
            section.extend(BASE.to_le_bytes());
        }
        for at in &name_at {
            section.extend(at.to_le_bytes());
        }
        for i in 0..n as u16 {
            section.extend(i.to_le_bytes());
        }
        section.extend(&strings);
        let export_size = section.len() as u32 - 0x10;
        let raw = section.len().div_ceil(0x200) * 0x200;
        section.resize(raw, 0);
        let image = BASE + (raw as u32).div_ceil(0x1000) * 0x1000;

        let mut pe = vec![0u8; 0x200];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        let mut h = Vec::new();
        h.extend(b"PE\0\0");
        h.extend(0x8664u16.to_le_bytes()); // x64
        h.extend(1u16.to_le_bytes()); // a section
        h.extend([0u8; 12]);
        h.extend(0xF0u16.to_le_bytes()); // the optional header's size
        h.extend(0x2022u16.to_le_bytes()); // an executable image, a DLL, large addresses
        h.extend(0x20Bu16.to_le_bytes()); // PE32+
        h.extend([14u8, 0]);
        h.extend((raw as u32).to_le_bytes());
        h.extend([0u8; 8]);
        h.extend(BASE.to_le_bytes()); // the entry
        h.extend(BASE.to_le_bytes());
        h.extend(0x1_8000_0000u64.to_le_bytes()); // its own base
        h.extend(0x1000u32.to_le_bytes());
        h.extend(0x200u32.to_le_bytes());
        h.extend([6u8, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0]); // the versions
        h.extend(0u32.to_le_bytes());
        h.extend(image.to_le_bytes());
        h.extend(0x200u32.to_le_bytes()); // the headers
        h.extend(0u32.to_le_bytes());
        h.extend(2u16.to_le_bytes()); // Windows GUI
        h.extend(0x100u16.to_le_bytes()); // NX
        for v in [0x10_0000u64, 0x1000, 0x10_0000, 0x1000] {
            h.extend(v.to_le_bytes());
        }
        h.extend(0u32.to_le_bytes());
        h.extend(16u32.to_le_bytes());
        h.extend(directory.to_le_bytes()); // the exports
        h.extend(export_size.to_le_bytes());
        h.extend([0u8; 15 * 8]);
        h.extend(b".text\0\0\0");
        h.extend(image.saturating_sub(BASE).to_le_bytes());
        h.extend(BASE.to_le_bytes());
        h.extend((raw as u32).to_le_bytes());
        h.extend(0x200u32.to_le_bytes());
        h.extend([0u8; 12]);
        h.extend(0x6000_0020u32.to_le_bytes()); // code, run, read
        pe[0x40..0x40 + h.len()].copy_from_slice(&h);
        pe.extend(section);
        pe
    }

    fn a_mod_beside_the_helper_is_not_loaded() {
        let dir = folder("mods");
        let helper = dir.join("clancy-crash-dump.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_clancy-crash-dump"), &helper).unwrap();
        for name in MOD_NAMES {
            std::fs::write(dir.join(name), stuck_dll(name, &[])).unwrap();
        }
        let (code, took) = crash(&helper, &dir);
        let dump = std::fs::read(dir.join("crash.dmp")).unwrap_or_default();
        assert_eq!(code, Some(EXIT), "after {took:?}");
        assert!(dump.starts_with(b"MDMP"), "no dump after {took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
        assert!(gone(&helper), "the helper is still running");
        let _ = std::fs::remove_dir_all(&dir);
        println!("crash helper: beside {} DLLs that never start, dumped in {took:?}", MOD_NAMES.len());
    }

    /// clancy.exe beside a `dxgi.dll` that never starts hangs before its `main`: as a helper, it
    /// is ended when the crashed process stops waiting, and none is left.
    fn a_helper_stuck_in_a_dll_is_ended() {
        let dir = folder("stuck");
        let helper = dir.join("clancy.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_clancy"), &helper).unwrap();
        let clancy = std::fs::read(&helper).unwrap();
        let (_, dxgi) = imports(&clancy).into_iter().find(|(dll, _)| dll.eq_ignore_ascii_case("dxgi.dll")).unwrap();
        std::fs::write(dir.join("dxgi.dll"), stuck_dll("dxgi.dll", &dxgi)).unwrap();
        let (code, took) = crash(&helper, &dir);
        assert_eq!(code, Some(EXIT), "after {took:?}");
        assert!(took >= Duration::from_secs(14) && took < Duration::from_secs(20), "it waited for the helper: {took:?}");
        assert!(!dir.join("crash.dmp").exists());
        assert!(gone(&helper), "the stuck helper was left running");
        let _ = std::fs::remove_dir_all(&dir);
        println!("crash helper: a helper stuck in a DLL's start was ended; the crash ended after {took:?}");
    }
}
