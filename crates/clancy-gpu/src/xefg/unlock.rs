//! Lifts the limit Intel's `libxess_fg.dll` puts on the frames it generates off Intel's own cards (one, 2x) by
//! altering Intel's library in memory (`CLANCY_XESS_FG_UNLOCK`, on by default; `0` keeps Intel's limit). Intel's
//! licence for the XeSS SDK does not permit altering the library, in memory included; what is done here is said in
//! docs/environment-variables.md in those words.
//!
//! Only where it is needed: a card that is not Intel's and 3x or 4x asked for at the start. At 2x, on an Intel card,
//! or without XeSS frame generation nothing is read or written. The file on disk is never written: it stays Intel's
//! own, signed.
//!
//! What is known is one build of each library, the ones the launcher fetches: the files' SHA-256, the loaded module's
//! timestamp and size, and every byte at the places below are checked before anything is written. All places are
//! written or none (a failure puts the earlier ones back), each is read back, and the page's protection is returned.
//! Anything that differs leaves the library as it is, at 2x, with one line in the log. Where another tool has raised
//! the same limits already, its values stand and nothing is written.

use std::ffi::c_void;

/// The most generated frames the limit is lifted to (4x). It is also what the library's own default ceiling and its
/// latency library's check hold already ([`HELD`]), so those are left alone.
pub(super) const MOST: u32 = 3;

/// `CLANCY_XESS_FG_UNLOCK`: on unless turned off.
pub(super) fn enabled() -> bool {
    allowed(std::env::var("CLANCY_XESS_FG_UNLOCK").ok().as_deref())
}

/// `CLANCY_XESS_FG_RING2`: off unless turned on (`1`, `on`, `true`, `yes`).
pub(super) fn ring2() -> bool {
    asked_on(std::env::var("CLANCY_XESS_FG_RING2").ok().as_deref())
}

fn asked_on(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

fn allowed(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether the limit has to be lifted for a run that asks for `asked` times the frames (2 to 4).
pub(super) fn needed(asked: u32, intel_card: bool, enabled: bool) -> bool {
    enabled && !intel_card && asked > 2
}

/// A library's one known build.
struct Build {
    name: &'static str,
    /// Of the file on disk.
    sha256: &'static str,
    /// Of the loaded module's header.
    timestamp: u32,
    size_of_image: u32,
}

/// 1.3.1.78, of the XeSS SDK 3.0.2.
const FG: Build = Build {
    name: "libxess_fg.dll",
    sha256: "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27",
    timestamp: 0x69cb_0f4d,
    size_of_image: 0x015e_d000,
};
/// 1.3.2.10, of the same SDK. Read only: its check of the generated frames' number lets [`MOST`] through.
const XELL: Build = Build {
    name: "libxell.dll",
    sha256: "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7",
    timestamp: 0x6a56_1284,
    size_of_image: 0x0006_a000,
};

/// A place in `libxess_fg.dll`: its bytes as Intel ships them and as they are written.
struct Site {
    name: &'static str,
    rva: usize,
    before: &'static [u8],
    after: &'static [u8],
    /// The place of the frames' number in the bytes, where the site is a limit (else a branch).
    count: Option<usize>,
}

/// What is written.
const SITES: [Site; 3] = [
    // mov dword ptr [rdi+16Ch], 1: the number asked for, cut to one.
    Site {
        name: "the number asked for",
        rva: 0x1a_45c2,
        before: &[0xc7, 0x87, 0x6c, 0x01, 0, 0, 1, 0, 0, 0],
        after: &[0xc7, 0x87, 0x6c, 0x01, 0, 0, MOST as u8, 0, 0, 0],
        count: Some(6),
    },
    // mov eax, 1: the most it says it supports.
    Site {
        name: "the most supported",
        rva: 0x20_973b,
        before: &[0xb8, 1, 0, 0, 0],
        after: &[0xb8, MOST as u8, 0, 0, 0],
        count: Some(1),
    },
    // je +9 -> jmp +6: above one generated frame it would take a model this build has for Intel's cards only; the
    // model of 2x is kept.
    Site { name: "the model of 2x kept", rva: 0x1a_5de4, before: &[0x74, 0x09], after: &[0xeb, 0x06], count: None },
];

/// With `CLANCY_XESS_FG_RING2`: the entries of the ring of generated pictures, one to two. With one, the generation of
/// a title's frame (and the title's work the card has after it) waits until the frame before has been shown, its
/// last picture included; with the pictures paced, that is later than the card could. With two it fills the other
/// entry meanwhile; each entry still waits until its own pictures were shown. lea rbx, [r15+108h] / mov qword ptr
/// [rbx+8], 1: the count the ring is made with, which every use of it reads (the per-frame `div qword ptr
/// [r13+110h]`, the only one in the code, was checked against the file).
const RING: Site = Site {
    name: "the ring of generated pictures",
    rva: 0x20_7928,
    before: &[0x49, 0x8d, 0x9f, 0x08, 0x01, 0, 0, 0x48, 0xc7, 0x43, 0x08, 1, 0, 0, 0],
    after: &[0x49, 0x8d, 0x9f, 0x08, 0x01, 0, 0, 0x48, 0xc7, 0x43, 0x08, 2, 0, 0, 0],
    count: None,
};

/// What has to be as known and is not written: limits that hold [`MOST`] or more already. (In the frame generation
/// library: mov ebx, 3. In the latency library: cmp ebx, 3 / jbe.)
const HELD_FG: Site = Site { name: "the default ceiling", rva: 0x1a_517d, before: &[0xbb, 3, 0, 0, 0], after: &[], count: Some(1) };
const HELD_XELL: Site = Site { name: "XeLL's check", rva: 0xd1c9, before: &[0x83, 0xfb, 3, 0x76, 0x07], after: &[], count: Some(2) };

/// The most any tool raises the limits to (6x).
const OTHERS_MOST: u8 = 5;

/// How the limit stands after [`raise`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Raised {
    /// Written here, with the ring of two entries or not.
    Ours(bool),
    /// Another tool had raised it to this many generated frames, and whether it kept the model of 2x: nothing was
    /// written.
    Others(u32, bool),
}

/// A loaded library's bytes ([`Module`]; the tests' is a map).
trait Image {
    fn read(&self, rva: usize, len: usize) -> Result<Vec<u8>, String>;
    fn write(&mut self, rva: usize, bytes: &[u8]) -> Result<(), String>;
}

/// The frames' number at `site`, where its bytes are as known but for a number from [`MOST`] to [`OTHERS_MOST`].
fn raised_to(site: &Site, bytes: &[u8]) -> Option<u8> {
    let at = site.count?;
    let same = bytes.len() == site.before.len() && bytes.iter().zip(site.before).enumerate().all(|(i, (a, b))| i == at || a == b);
    (same && (2..=OTHERS_MOST).contains(&bytes[at])).then(|| bytes[at])
}

/// The limit lifted in `fg`, with the ring of two entries if `ring`: all places or none.
fn raise(fg: &mut dyn Image, xell: &dyn Image, ring: bool) -> Result<Raised, String> {
    let unknown = |site: &Site, bytes: &[u8]| format!("{} at {:#x} is not as known: {bytes:02x?}", site.name, site.rva);
    // The limits that stay: Intel's own, or what another tool made of them.
    let mut changed = None;
    for (image, site) in [(&*fg, &HELD_FG), (xell, &HELD_XELL)] {
        let now = image.read(site.rva, site.before.len())?;
        if now != site.before {
            let why = unknown(site, &now);
            if raised_to(site, &now).is_none() {
                return Err(why);
            }
            changed = Some(why);
        }
    }
    let now = SITES.iter().map(|s| fg.read(s.rva, s.before.len())).collect::<Result<Vec<_>, _>>()?;
    // Raised by another tool: the two limits both, whatever it did of the model.
    let others: Vec<u8> = SITES.iter().zip(&now).filter_map(|(s, b)| raised_to(s, b)).collect();
    if others.len() == SITES.iter().filter(|s| s.count.is_some()).count() {
        let kept = now[2].as_slice() == SITES[2].after;
        return Ok(Raised::Others(u32::from(*others.iter().min().expect("two limits")), kept));
    }
    if let Some(why) = changed {
        return Err(why);
    }
    if let Some((site, bytes)) = SITES.iter().zip(&now).find(|(s, b)| b.as_slice() != s.before) {
        return Err(unknown(site, bytes));
    }
    let sites: Vec<&Site> = SITES.iter().chain(ring.then_some(&RING)).collect();
    if ring {
        let bytes = fg.read(RING.rva, RING.before.len())?;
        if bytes != RING.before {
            return Err(unknown(&RING, &bytes));
        }
    }
    for (i, site) in sites.iter().enumerate() {
        let wrote = fg.write(site.rva, site.after).and_then(|()| {
            let back = fg.read(site.rva, site.after.len())?;
            if back == site.after { Ok(()) } else { Err(format!("read back as {back:02x?}")) }
        });
        if let Err(why) = wrote {
            // This one too: it may have been written before what failed (the protection, the reading back).
            let mut left = Vec::new();
            for done in sites[..=i].iter().rev() {
                let intact = |fg: &dyn Image| fg.read(done.rva, done.before.len()).is_ok_and(|b| b == done.before);
                if !intact(fg) {
                    let _ = fg.write(done.rva, done.before);
                    if !intact(fg) {
                        left.push(done.name);
                    }
                }
            }
            let undone = if left.is_empty() { "everything put back".to_owned() } else { format!("NOT put back: {}", left.join(", ")) };
            return Err(format!("{} could not be written ({why}); {undone}", site.name));
        }
    }
    Ok(Raised::Ours(ring))
}

/// A module loaded in the process.
struct Module(*mut u8);

impl Module {
    fn at(&self, rva: usize) -> *mut u8 {
        self.0.wrapping_add(rva)
    }

    /// The page state of the `len` bytes at `rva`: this module's own committed image pages, in one region that code
    /// runs from; its protection.
    fn protection(&self, rva: usize, len: usize) -> Result<u32, String> {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
            PAGE_EXECUTE_WRITECOPY, VirtualQuery,
        };
        // SAFETY: plain data, filled by the call.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let size = size_of::<MEMORY_BASIC_INFORMATION>();
        // SAFETY: a query of an address; the structure and its size.
        let got = unsafe { VirtualQuery(self.at(rva).cast(), &mut info, size) };
        let end = info.BaseAddress as usize + info.RegionSize;
        let runs = [PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY].contains(&info.Protect);
        let owned = got == size && info.AllocationBase == self.0.cast() && info.State == MEM_COMMIT && info.Type == MEM_IMAGE;
        if owned && runs && self.at(rva) as usize + len <= end {
            Ok(info.Protect)
        } else {
            Err(format!("the page at {rva:#x} is not the library's own code (protection {:#x})", info.Protect))
        }
    }

    /// The module's timestamp and size, from its header in memory.
    fn header(&self) -> Result<(u32, u32), String> {
        // SAFETY: a loaded module's first page is its headers, mapped and readable.
        let read = |at: usize| unsafe { self.at(at).cast::<u32>().read_unaligned() };
        let nt = read(0x3c) as usize;
        if read(0) & 0xffff != 0x5a4d || !(0x40..0xf00).contains(&nt) || read(nt) != 0x4550 {
            return Err("no PE header".to_owned());
        }
        Ok((read(nt + 8), read(nt + 24 + 56)))
    }

    /// The file it was loaded from.
    fn path(&self) -> Result<std::path::PathBuf, String> {
        use std::os::windows::ffi::OsStringExt;
        let mut name = vec![0u16; 32_768];
        // SAFETY: our buffer and its length.
        let n = unsafe {
            windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(self.0.cast(), name.as_mut_ptr(), name.len() as u32)
        } as usize;
        if n == 0 || n >= name.len() {
            return Err("its file is not known".to_owned());
        }
        Ok(std::ffi::OsString::from_wide(&name[..n]).into())
    }

    /// The module is `build`, on disk and in memory.
    fn check(&self, build: &Build) -> Result<(), String> {
        let (timestamp, size) = self.header().map_err(|why| format!("{}: {why}", build.name))?;
        if (timestamp, size) != (build.timestamp, build.size_of_image) {
            return Err(format!("{} is of another version (timestamp {timestamp:#x}, size {size:#x})", build.name));
        }
        let path = self.path().map_err(|why| format!("{}: {why}", build.name))?;
        let sha256 = crate::dlssint8::sha256_file(&path).ok_or_else(|| format!("{} could not be read", path.display()))?;
        if sha256 != build.sha256 {
            return Err(format!("{} is not the known file (SHA-256 {sha256})", path.display()));
        }
        Ok(())
    }
}

impl Image for Module {
    fn read(&self, rva: usize, len: usize) -> Result<Vec<u8>, String> {
        self.protection(rva, len)?;
        // SAFETY: committed, readable pages of a module that stays loaded.
        Ok(unsafe { std::slice::from_raw_parts(self.at(rva), len) }.to_vec())
    }

    fn write(&mut self, rva: usize, bytes: &[u8]) -> Result<(), String> {
        use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, PAGE_TARGETS_NO_UPDATE, VirtualProtect};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let was = self.protection(rva, bytes.len())?;
        let at = self.at(rva);
        let mut old = 0;
        // Control flow guard's valid targets stay as they are: the bytes become none.
        let writable = PAGE_EXECUTE_READWRITE | PAGE_TARGETS_NO_UPDATE;
        // SAFETY: the module's own pages, checked above.
        if unsafe { VirtualProtect(at.cast::<c_void>(), bytes.len(), writable, &mut old) } == 0 {
            return Err(format!("the page could not be made writable: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: writable now. No context of the library exists yet, so no thread of its is in this code.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            FlushInstructionCache(GetCurrentProcess(), at.cast(), bytes.len());
        }
        let mut last = 0;
        // SAFETY: as above, back to what it was.
        if unsafe { VirtualProtect(at.cast::<c_void>(), bytes.len(), old | PAGE_TARGETS_NO_UPDATE, &mut last) } == 0 {
            return Err(format!("the page's protection could not be given back: {}", std::io::Error::last_os_error()));
        }
        match self.protection(rva, bytes.len())? {
            now if now == was => Ok(()),
            now => Err(format!("the page's protection is {now:#x}, not {was:#x} as before")),
        }
    }
}

/// Lifts the limit in the loaded `libxess_fg.dll` (`fg`), its latency library `xell` beside it. Before either has a
/// context.
pub(super) fn apply(fg: *mut c_void, xell: *mut c_void, ring: bool) -> Result<Raised, String> {
    let (mut fg, xell) = (Module(fg.cast()), Module(xell.cast()));
    fg.check(&FG)?;
    xell.check(&XELL)?;
    raise(&mut fg, &xell, ring)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Bytes by their place; the write that fails, and whether it wrote before it failed.
    #[derive(Clone, Default, PartialEq, Debug)]
    struct Fake {
        bytes: BTreeMap<usize, u8>,
        writes: usize,
        fails: Option<(usize, bool)>,
    }

    impl Fake {
        fn of(sites: &[&Site]) -> Fake {
            let mut f = Fake::default();
            for s in sites {
                f.put(s.rva, s.before);
            }
            f
        }
        fn put(&mut self, rva: usize, bytes: &[u8]) {
            self.bytes.extend(bytes.iter().enumerate().map(|(i, b)| (rva + i, *b)));
        }
    }

    impl Image for Fake {
        fn read(&self, rva: usize, len: usize) -> Result<Vec<u8>, String> {
            (rva..rva + len).map(|a| self.bytes.get(&a).copied().ok_or_else(|| "outside".to_owned())).collect()
        }
        fn write(&mut self, rva: usize, bytes: &[u8]) -> Result<(), String> {
            self.writes += 1;
            if let Some((n, wrote)) = self.fails
                && n == self.writes
            {
                if wrote {
                    self.put(rva, bytes);
                }
                return Err("refused".to_owned());
            }
            self.put(rva, bytes);
            Ok(())
        }
    }

    fn intel() -> (Fake, Fake) {
        (Fake::of(&[&SITES[0], &SITES[1], &SITES[2], &HELD_FG, &RING]), Fake::of(&[&HELD_XELL]))
    }

    #[test]
    fn only_3x_and_4x_off_intel_cards_need_it() {
        for asked in [0, 2] {
            assert!(!needed(asked, false, true), "{asked}");
        }
        for asked in [3, 4] {
            assert!(needed(asked, false, true), "{asked}");
            assert!(!needed(asked, true, true), "{asked} on an Intel card");
            assert!(!needed(asked, false, false), "{asked} turned off");
        }
        assert!(allowed(None) && allowed(Some("1")) && allowed(Some("")));
        assert!(!allowed(Some("0")) && !allowed(Some(" OFF ")) && !allowed(Some("no")) && !allowed(Some("false")));
        assert!(!asked_on(None) && !asked_on(Some("")) && !asked_on(Some("0")) && !asked_on(Some("off")));
        assert!(asked_on(Some("1")) && asked_on(Some(" On ")) && asked_on(Some("yes")));
    }

    #[test]
    fn the_known_library_is_raised_at_each_place_and_nowhere_else() {
        let (mut fg, xell) = intel();
        let was = fg.clone();
        assert_eq!(raise(&mut fg, &xell, false), Ok(Raised::Ours(false)));
        assert_eq!(fg.writes, SITES.len());
        assert_eq!(fg.read(RING.rva, RING.before.len()).unwrap(), RING.before, "the ring is left alone unless asked");
        for s in &SITES {
            assert_eq!(fg.read(s.rva, s.after.len()).unwrap(), s.after, "{}", s.name);
            assert_eq!(s.before.len(), s.after.len());
        }
        let changed = fg.bytes.iter().filter(|(a, b)| was.bytes[a] != **b).count();
        // One byte of each limit, two of the branch.
        assert_eq!(changed, 4);
    }

    #[test]
    fn a_byte_that_is_not_as_known_leaves_all_as_it_was() {
        for (rva, len) in SITES.iter().chain([&HELD_FG]).map(|s| (s.rva, s.before.len())) {
            let (mut fg, xell) = intel();
            fg.put(rva + len - 1, &[0x99]);
            let was = fg.clone();
            assert!(raise(&mut fg, &xell, true).is_err(), "{rva:#x}");
            assert_eq!(fg, was, "{rva:#x}");
        }
        let (mut fg, mut xell) = intel();
        xell.put(HELD_XELL.rva + 2, &[1]);
        let was = fg.clone();
        assert!(raise(&mut fg, &xell, true).is_err());
        assert_eq!(fg, was);
    }

    #[test]
    fn the_ring_of_two_is_one_byte_more_written_with_the_rest_or_not_at_all() {
        let (mut fg, xell) = intel();
        let was = fg.clone();
        assert_eq!(raise(&mut fg, &xell, true), Ok(Raised::Ours(true)));
        assert_eq!(fg.writes, SITES.len() + 1);
        assert_eq!(fg.read(RING.rva, RING.after.len()).unwrap(), RING.after);
        let changed = fg.bytes.iter().filter(|(a, b)| was.bytes[a] != **b).count();
        assert_eq!(changed, 5);
        assert_eq!(RING.before.iter().zip(RING.after).filter(|(a, b)| a != b).count(), 1);
        // Not as known: nothing at all is written, the limit neither.
        let (mut fg, xell) = intel();
        fg.put(RING.rva + 11, &[3]);
        let was = fg.clone();
        assert!(raise(&mut fg, &xell, true).is_err());
        assert_eq!(fg, was);
        // Its write fails: everything is put back.
        for wrote in [false, true] {
            let (mut fg, xell) = intel();
            let was = fg.bytes.clone();
            fg.fails = Some((SITES.len() + 1, wrote));
            assert!(raise(&mut fg, &xell, true).unwrap_err().contains("everything put back"));
            assert_eq!(fg.bytes, was);
        }
    }

    #[test]
    fn a_failed_write_puts_every_place_back() {
        for n in 1..=SITES.len() + 1 {
            for wrote in [false, true] {
                let (mut fg, xell) = intel();
                let was = fg.bytes.clone();
                fg.fails = Some((n, wrote));
                let why = raise(&mut fg, &xell, true).unwrap_err();
                assert!(why.contains("everything put back"), "{why}");
                assert_eq!(fg.bytes, was, "write {n}, written before failing: {wrote}");
            }
        }
    }

    #[test]
    fn what_another_tool_raised_stands() {
        for (theirs, model_kept) in [(5, true), (3, false), (2, true)] {
            let (mut fg, mut xell) = intel();
            for s in [&SITES[0], &SITES[1], &HELD_FG] {
                fg.put(s.rva + s.count.unwrap(), &[theirs]);
            }
            if model_kept {
                fg.put(SITES[2].rva, SITES[2].after);
            }
            xell.put(HELD_XELL.rva + 2, &[theirs]);
            assert_eq!(raise(&mut fg, &xell, true), Ok(Raised::Others(u32::from(theirs), model_kept)));
            assert_eq!(fg.writes, 0);
        }
        // One of the two limits only: not a state to build on.
        let (mut fg, xell) = intel();
        fg.put(SITES[0].rva + 6, &[5]);
        assert!(raise(&mut fg, &xell, true).is_err());
        assert_eq!(fg.writes, 0);
        // Nor is a ceiling of another's with Intel's own two limits.
        let (mut fg, xell) = intel();
        fg.put(HELD_FG.rva + 1, &[2]);
        assert!(raise(&mut fg, &xell, true).is_err());
        assert_eq!(fg.writes, 0);
    }

    /// The writing itself, on a system library nothing here calls: the bytes change and come back, the page's
    /// protection is what it was, and what is not the library's code is refused.
    #[test]
    fn a_loaded_librarys_code_is_written_and_put_back() {
        use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        let name: Vec<u16> = "msimg32.dll\0".encode_utf16().collect();
        // SAFETY: a terminated name; the module stays loaded.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        assert!(!module.is_null());
        let mut m = Module(module.cast());
        let (_, size) = m.header().unwrap();
        assert!(size >= 0x2000);
        assert!(m.path().unwrap().is_file());
        // Its first code page.
        let was = m.read(0x1000, 4).unwrap();
        let protection = m.protection(0x1000, 4).unwrap();
        let other: Vec<u8> = was.iter().map(|b| !b).collect();
        m.write(0x1000, &other).unwrap();
        assert_eq!(m.read(0x1000, 4).unwrap(), other);
        assert_eq!(m.protection(0x1000, 4), Ok(protection));
        m.write(0x1000, &was).unwrap();
        assert_eq!(m.read(0x1000, 4).unwrap(), was);
        assert!(m.read(0, 4).is_err(), "the header is not code");
        assert!(m.write(0, &[0]).is_err());
        // Nor is it the known library.
        assert!(m.check(&FG).is_err());
        assert!(apply(module, module, true).is_err());
    }

    /// The places against the files themselves, read and never loaded: `CLANCY_TEST_XESS_DIR` names a folder with the
    /// SDK's two libraries.
    #[test]
    #[ignore = "needs Intel's libraries on disk"]
    fn the_places_are_in_intels_files() {
        let dir = std::path::PathBuf::from(std::env::var_os("CLANCY_TEST_XESS_DIR").expect("CLANCY_TEST_XESS_DIR"));
        let u32_at = |d: &[u8], at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
        for (build, sites) in [(&FG, vec![&SITES[0], &SITES[1], &SITES[2], &HELD_FG, &RING]), (&XELL, vec![&HELD_XELL])] {
            let path = dir.join(build.name);
            assert_eq!(crate::dlssint8::sha256_file(&path).as_deref(), Some(build.sha256));
            let d = std::fs::read(&path).unwrap();
            let nt = u32_at(&d, 0x3c) as usize;
            assert_eq!((u32_at(&d, nt + 8), u32_at(&d, nt + 80)), (build.timestamp, build.size_of_image));
            // `.text`, the first section: from its place in memory to its place in the file.
            let first = nt + 24 + usize::from(u16::from_le_bytes([d[nt + 20], d[nt + 21]]));
            let (rva, raw) = (u32_at(&d, first + 12) as usize, u32_at(&d, first + 20) as usize);
            for s in sites {
                let at = s.rva - rva + raw;
                assert_eq!(&d[at..at + s.before.len()], s.before, "{}: {}", build.name, s.name);
            }
            if build.name != FG.name {
                continue;
            }
            // The ring: its bytes are there once, its count is the one the per-frame index reads (once), and no base
            // relocation falls in the byte written.
            let text = &d[raw..raw + u32_at(&d, first + 8) as usize];
            let count = |needle: &[u8]| text.windows(needle.len()).filter(|w| *w == needle).count();
            assert_eq!(count(&RING.before[..15]), 1);
            assert_eq!(count(&[0x49, 0xf7, 0xb5, 0x10, 0x01, 0, 0]), 1);
            let sections = usize::from(u16::from_le_bytes([d[nt + 6], d[nt + 7]]));
            let file_of = |at: usize| {
                (0..sections).map(|i| first + 40 * i).find_map(|h| {
                    let (va, size, raw) = (u32_at(&d, h + 12) as usize, u32_at(&d, h + 8) as usize, u32_at(&d, h + 20) as usize);
                    (va..va + size).contains(&at).then(|| at - va + raw)
                })
            };
            let (relocs, size) = (u32_at(&d, nt + 24 + 112 + 5 * 8) as usize, u32_at(&d, nt + 24 + 112 + 5 * 8 + 4) as usize);
            let (mut at, written) = (file_of(relocs).unwrap(), RING.rva + 11);
            let end = at + size;
            while at + 8 <= end {
                let (page, block) = (u32_at(&d, at) as usize, u32_at(&d, at + 4) as usize);
                assert!(block >= 8);
                for e in (at + 8..at + block).step_by(2) {
                    let entry = usize::from(u16::from_le_bytes([d[e], d[e + 1]]));
                    if entry >> 12 != 0 {
                        let place = page + (entry & 0xfff);
                        assert!(place + 8 <= written || place > written, "a relocation at {place:#x}");
                    }
                }
                at += block;
            }
        }
    }
}
