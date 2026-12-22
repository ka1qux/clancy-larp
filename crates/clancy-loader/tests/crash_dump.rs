//! A crashed process and the helper that dumps it (`clancy_loader::crashdump`), both this
//! executable: it starts itself with `crash-dump` when it crashes, as the runtime starts
//! `clancy-crash-dump.exe`. The crash
//! happens with 150 threads that allocate without a pause, that allocate a little, that load
//! and unload a library, or that sleep; however the dump goes, the process must end, soon and
//! with its own exit code.
//!
//! `cargo test --test crash_dump -- 20` runs each load 20 times (5 by default).

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use clancy_loader::crashdump::{self, Outcome, Target};

    const THREADS: usize = 150;
    const LOADS: [&str; 4] = ["heavy", "light", "library", "asleep"];
    /// The exit code the crashed process ends with (the device's removal).
    const EXIT: u32 = 0x887A_0005;
    /// A run that takes longer is frozen.
    const FROZEN: Duration = Duration::from_secs(40);
    /// Asks the helper to misbehave: a test's word, not a switch of the runtime.
    const HELPER_WAY: &str = "CRASH_DUMP_TEST_HELPER";

    pub fn main() {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        match words.first().map(String::as_str) {
            Some(crashdump::HELPER) => std::process::exit(match std::env::var(HELPER_WAY).as_deref() {
                // Hangs with the crashed process suspended, as the writer inside it did.
                Ok("hangs") => crashdump::helper_with(&args, 1_000, |t| {
                    suspend(t);
                    std::thread::sleep(Duration::from_secs(3600));
                    true
                }),
                // Is ended half way, the crashed process suspended.
                Ok("dies") => crashdump::helper_with(&args, 10_000, |t| {
                    suspend(t);
                    std::process::abort()
                }),
                Ok("fails") => crashdump::helper_with(&args, 10_000, |_| false),
                _ => crashdump::helper(&args),
            }),
            Some("victim") => victim(&words[1], &words[2], Path::new(&words[3])),
            _ => trials(words.first().and_then(|n| n.parse().ok()).unwrap_or(5)),
        }
    }

    fn suspend(target: &Target) {
        #[link(name = "ntdll", kind = "raw-dylib")]
        unsafe extern "system" {
            fn NtSuspendProcess(process: *mut core::ffi::c_void) -> i32;
        }
        // SAFETY: the crashed process's handle.
        assert_eq!(unsafe { NtSuspendProcess(target.process) }, 0);
    }

    /// A process with [`THREADS`] threads under `load` that ends as `end` says.
    fn victim(load: &str, end: &str, dir: &Path) {
        #[link(name = "kernel32", kind = "raw-dylib")]
        unsafe extern "system" {
            fn LoadLibraryW(name: *const u16) -> *mut core::ffi::c_void;
            fn FreeLibrary(module: *mut core::ffi::c_void) -> i32;
        }
        crashdump::use_helper(std::env::current_exe().unwrap());
        clancy_loader::report_crashes();
        clancy_loader::log_crashes_to(dir.join("crashes.log"));
        for n in 0..THREADS {
            let load = load.to_owned();
            std::thread::spawn(move || {
                let mut kept: Vec<Vec<u8>> = Vec::new();
                for i in n.. {
                    match load.as_str() {
                        "asleep" => std::thread::sleep(Duration::from_secs(1)),
                        "library" => {
                            let name: Vec<u16> = "version.dll\0".encode_utf16().collect();
                            // SAFETY: a system library by name, let go again.
                            unsafe { FreeLibrary(LoadLibraryW(name.as_ptr())) };
                        }
                        _ => {
                            kept.push(vec![i as u8; 16 + (i * 97) % 4000]);
                            if kept.len() > 64 {
                                kept.clear();
                            }
                            if load == "light" && i % 20 == 0 {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        }
                    }
                }
            });
        }
        std::thread::sleep(Duration::from_millis(60));
        match end {
            "failure" => {
                let crashed = Instant::now();
                clancy_loader::log_crash("clancy: the time the log alone takes");
                let logged = crashed.elapsed();
                clancy_loader::log_fatal("clancy: host GPU failure: a test's", EXIT);
                println!("{} {}", logged.as_millis(), crashed.elapsed().saturating_sub(2 * logged).as_millis());
                std::process::exit(EXIT as i32);
            }
            "exception" => {
                // SAFETY: none: the crash.
                unsafe { std::ptr::without_provenance_mut::<u32>(16).write_volatile(1) };
            }
            "panic" => {
                extern "system" fn called_by_the_title() {
                    panic!("the real reason");
                }
                called_by_the_title();
            }
            "caught" => {
                let started = Instant::now();
                for _ in 0..3 {
                    assert!(std::panic::catch_unwind(|| panic!("caught")).is_err());
                }
                println!("{}", started.elapsed().as_micros());
                std::process::exit(7);
            }
            other => panic!("{other}"),
        }
    }

    struct Run {
        code: Option<u32>,
        took: Duration,
        dump: Option<Vec<u8>>,
        log: String,
        out: String,
        err: String,
        part_left: bool,
    }

    fn run(load: &str, end: &str, helper: &str, before: Option<&[u8]>) -> Run {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir: PathBuf = std::env::temp_dir().join(format!("clancy crash dump {}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dump = dir.join("crash.dmp");
        if let Some(before) = before {
            std::fs::write(&dump, before).unwrap();
        }
        let started = Instant::now();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["victim", load, end])
            .arg(&dir)
            .env(HELPER_WAY, helper)
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(dir.join("err.txt")).unwrap())
            .spawn()
            .unwrap();
        let mut code = None;
        while started.elapsed() < FROZEN {
            if let Some(status) = child.try_wait().unwrap() {
                code = status.code().map(|c| c as u32);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let took = started.elapsed();
        if code.is_none() {
            let _ = child.kill();
        }
        let mut out = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut out).unwrap();
        // (The helper of a process that was ended may still be going.)
        std::thread::sleep(Duration::from_millis(if helper.is_empty() { 0 } else { 100 }));
        let result = Run {
            code,
            took,
            dump: std::fs::read(&dump).ok(),
            log: std::fs::read_to_string(dir.join("crashes.log")).unwrap_or_default(),
            out,
            err: std::fs::read_to_string(dir.join("err.txt")).unwrap_or_default(),
            part_left: dir.join("crash.dmp.part").exists(),
        };
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// Whether `dump` is a minidump whose exception is `code`.
    fn is_dump_of(dump: Option<&[u8]>, code: u32) -> bool {
        dump.is_some_and(|d| d.starts_with(b"MDMP") && d.windows(4).any(|w| w == code.to_le_bytes()))
    }

    fn trials(times: usize) {
        for load in LOADS {
            // The time of the log's entry, and of the dump after it, in milliseconds.
            let (mut log, mut dump): (Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new());
            let mut dumps = 0;
            for n in 0..times {
                let r = run(load, "failure", "", None);
                assert_eq!(r.code, Some(EXIT), "{load} {n}: ended after {:?}", r.took);
                // (Under the heavy load the log's own line can take 10 s, and so can the helper's
                // start: the end is certain there, the dump is not.)
                let dumped = is_dump_of(r.dump.as_deref(), crashdump::FAILURE);
                assert!(dumped || load == "heavy", "{load} {n}: no dump after {:?}: {}", r.took, r.err);
                dumps += usize::from(dumped);
                assert!(!r.part_left && r.log.contains("host GPU failure: a test's"), "{load} {n}: {}", r.log);
                // (Nothing is said by a process the helper had to end.)
                let ms: Vec<u64> = r.out.split_whitespace().map(|n| n.parse().unwrap()).collect();
                if let [logged, dumped] = ms[..] {
                    log.push(logged);
                    dump.push(dumped);
                }
            }
            let of = |v: &mut Vec<u64>| {
                v.sort_unstable();
                if v.is_empty() {
                    return "not timed".to_owned();
                }
                format!("{} ms, {} ms at most", v[v.len() / 2], v[v.len() - 1])
            };
            println!("{THREADS} threads, {load}: {times} of {times} ended, {dumps} with a dump; the log {}; the dump {}", of(&mut log), of(&mut dump));
        }
        for load in ["heavy", "asleep"] {
            let r = run(load, "exception", "", Some(b"the last run's"));
            assert_eq!(r.code, Some(0xC000_0005), "{load}: {:?}", r.took);
            let dumped = is_dump_of(r.dump.as_deref(), 0xC000_0005);
            assert!(dumped || load == "heavy", "{load}: the dump of the exception, in the last one's place");

            // The panic that ends the run is dumped; the log has the one before it, with its stack.
            let r = run(load, "panic", "", None);
            assert_eq!(r.code, Some(clancy_loader::ABORT_EXIT_CODE), "{load}: {:?}", r.took);
            assert!(is_dump_of(r.dump.as_deref(), crashdump::PANIC) || load == "heavy", "{load}: no dump of the panic");
            let real = r.log.find("the real reason").expect("the real panic is in the log");
            assert!(real < r.log.find("cannot unwind").expect("and the one that ends the run"), "{}", r.log);
            assert!(r.log[real..].contains("  #0 "), "{}", r.log);

            // A caught one is only logged.
            let r = run(load, "caught", "", None);
            assert_eq!(r.code, Some(7), "{load}: {:?}", r.took);
            assert!(r.dump.is_none(), "{load}: no dump of a panic that is caught");
            assert_eq!(r.log.matches("panic on thread").count(), 3, "{}", r.log);
            println!("caught panics, {load}: three took {} us in all", r.out.trim());

            // The helper hangs, dies or fails with the process suspended: it ends all the same, and
            // the last run's dump stays.
            for (way, code) in [("hangs", Some(EXIT)), ("dies", None), ("fails", Some(EXIT))] {
                let r = run(load, "failure", way, Some(b"the last run's"));
                assert!(r.code.is_some() && (load == "heavy" || r.took < Duration::from_secs(8)), "{load}, the helper {way}: {:?} after {:?}", r.code, r.took);
                assert!(code.is_none() || r.code == code, "{load}, the helper {way}: {:?}", r.code);
                assert_eq!(r.dump.as_deref(), Some(&b"the last run's"[..]), "{load}, the helper {way}");
                println!("{load}, the helper {way}: ended after {:?} with {:#x}", r.took, r.code.unwrap());
            }
        }
        assert_eq!(Outcome::Written as i32, 10);
        println!("crash dump: all ok");
    }
}
