//! A crash in the title's code checked for a memory fault: the code bytes around the faulting
//! instruction, as the process has them, against the same bytes of the image's file on disk.
//!
//! A RAM fault (often an overclock: XMP/EXPO) leaves one to three bits changed in one or two
//! bytes. A page of the image that nothing in the process wrote is the file's bytes (moved by
//! the loader where an address is): a difference there cannot be a patch of the runtime's or of
//! another module's. A page something wrote (the runtime's hooks and its changes to the title's
//! code, which are whole instructions or fields, sometimes only a few bits apart) is private to
//! the process, and a difference there is never taken for a memory fault ([`page_written`]).
//!
//! Only in the crash report of a fault that ends the run, inside the title's image, at most
//! [`CHECKS`] times a run: the file is read with buffers on the stack (two small reads), and
//! nothing else costs anything. `CLANCY_CODE_FLIP=0` turns it off.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use clancy_pe::{ImageInfo, SectionInfo};

/// Bytes compared on each side of the faulting address.
const SIDE: usize = 16;
/// An address word the loader moves (`IMAGE_REL_BASED_DIR64`).
const WORD: usize = 8;
/// The bytes read on each side: a moved word across the edge of those compared is read whole.
const REACH: usize = SIDE + WORD - 1;
/// The bytes read at most.
const SPAN: usize = 2 * REACH;
/// A memory fault: at most this many bits, in at most this many bytes.
const MOST_BITS: u32 = 3;
const MOST_BYTES: usize = 2;
/// Checks in a run.
const CHECKS: u32 = 4;
/// The page the memory manager keeps track of.
const PAGE: usize = 0x1000;

/// The title's image as mapped: where, and what the comparison needs of its file.
struct Image {
    base: usize,
    size: usize,
    /// Its preferred base: the loader moves address words by the difference.
    preferred: u64,
    path: PathBuf,
    /// The sections that hold code: where in the image, where in the file, and how many bytes
    /// the file has of each.
    code: Vec<Code>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Code {
    rva: usize,
    file: u64,
    len: usize,
}

static IMAGE: OnceLock<Image> = OnceLock::new();

/// `CLANCY_CODE_FLIP` as read from `value`: on unless an off word.
fn wanted(value: Option<&std::ffi::OsStr>) -> bool {
    const WORDS: [&str; 8] = ["0", "off", "false", "no", "1", "on", "true", "yes"];
    !matches!(
        clancy_core::switch::word_in("CLANCY_CODE_FLIP", value, &WORDS),
        Some("0" | "off" | "false" | "no")
    )
}

/// The code sections of `sections`, as [`Image`] keeps them.
fn code_of(sections: &[SectionInfo]) -> Vec<Code> {
    const CODE: u32 = 0x20; // IMAGE_SCN_CNT_CODE
    const EXECUTE: u32 = 0x2000_0000; // IMAGE_SCN_MEM_EXECUTE
    sections
        .iter()
        .filter(|s| s.characteristics & (CODE | EXECUTE) != 0 && s.file_offset != 0)
        .map(|s| Code { rva: s.rva as usize, file: u64::from(s.file_offset), len: s.virtual_size.min(s.file_size) as usize })
        .filter(|c| c.len > 0)
        .collect()
}

/// The title's image was mapped at `base` from the file at `path` (`crate::windows::load`).
pub(crate) fn image_mapped(base: usize, info: &ImageInfo, path: &Path) {
    if !wanted(std::env::var_os("CLANCY_CODE_FLIP").as_deref()) {
        return;
    }
    let _ = IMAGE.set(Image {
        base,
        size: info.size_of_image as usize,
        preferred: info.image_base,
        path: path.to_path_buf(),
        code: code_of(&info.sections),
    });
}

/// How the code in memory differs from the file's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Differs {
    /// The first byte that differs (its index in the bytes compared), in memory and as the file
    /// has it (moved, inside a moved word).
    first: usize,
    memory: u8,
    file: u8,
    /// The bytes that differ, the bits, and the last byte's index.
    bytes: usize,
    bits: u32,
    last: usize,
}

impl Differs {
    /// Few enough bits for a memory fault.
    fn few(&self) -> bool {
        self.bytes <= MOST_BYTES && self.bits <= MOST_BITS
    }
}

/// `memory` against `file`, the same bytes of the image, over `compared` (indices into both).
/// A word of the file that the loader moved by `moved` is compared moved: one whose moved value
/// is fewer bits from memory than its value in the file, and few enough for a fault in it.
/// `None` when they are the same.
fn compare(memory: &[u8], file: &[u8], moved: u64, compared: std::ops::Range<usize>) -> Option<Differs> {
    let n = memory.len();
    if n != file.len() || n > SPAN || compared.is_empty() || compared.end > n {
        return None;
    }
    let mut expected = [0u8; SPAN];
    expected[..n].copy_from_slice(file);
    if moved != 0 {
        let word = |bytes: &[u8], i: usize| {
            let mut w = [0u8; WORD];
            w.copy_from_slice(&bytes[i..i + WORD]);
            u64::from_le_bytes(w)
        };
        let mut i = 0;
        while i + WORD <= n {
            let (in_memory, in_file) = (word(memory, i), word(file, i));
            let as_moved = in_file.wrapping_add(moved);
            let off = (in_memory ^ as_moved).count_ones();
            if in_memory != in_file && off < (in_memory ^ in_file).count_ones() && off <= MOST_BITS {
                expected[i..i + WORD].copy_from_slice(&as_moved.to_le_bytes());
                i += WORD;
            } else {
                i += 1;
            }
        }
    }
    let mut found: Option<Differs> = None;
    for i in compared {
        let bits = (memory[i] ^ expected[i]).count_ones();
        if bits == 0 {
            continue;
        }
        let d = found.get_or_insert(Differs { first: i, memory: memory[i], file: expected[i], bytes: 0, bits: 0, last: i });
        d.bytes += 1;
        d.bits += bits;
        d.last = i;
    }
    found
}

/// What the check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The same as the file, over `compared` bytes.
    Same { compared: usize },
    /// Different, at `rva` (the first byte that differs), of `compared` bytes; `written`: in a
    /// page something in the process wrote.
    Differs { rva: usize, differs: Differs, written: bool, compared: usize },
}

/// The bytes around `at` (an offset in the image `image` describes, mapped at `image.base`):
/// those in memory (`read(rva, buffer)`, false where they cannot be read) against `file`'s;
/// `written(rva)` says whether something in the process wrote the page of that offset. `None`
/// outside the code or where anything cannot be read.
fn check(
    image: &Image,
    at: usize,
    read: impl FnOnce(usize, &mut [u8]) -> bool,
    written: impl Fn(usize) -> Option<bool>,
    file: &mut (impl Read + Seek),
) -> Option<Found> {
    let code = image.code.iter().find(|c| at >= c.rva && at - c.rva < c.len)?;
    let low = at.saturating_sub(REACH).max(code.rva);
    let high = at.saturating_add(REACH).min(code.rva + code.len);
    let n = high.checked_sub(low).filter(|&n| n > 0 && n <= SPAN)?;
    let (mut in_memory, mut in_file) = ([0u8; SPAN], [0u8; SPAN]);
    if !read(low, &mut in_memory[..n]) {
        return None;
    }
    file.seek(SeekFrom::Start(code.file + (low - code.rva) as u64)).ok()?;
    file.read_exact(&mut in_file[..n]).ok()?;
    let compared = at.saturating_sub(SIDE).max(low) - low..at.saturating_add(SIDE).min(high) - low;
    let moved = (image.base as u64).wrapping_sub(image.preferred);
    let count = compared.len();
    let Some(differs) = compare(&in_memory[..n], &in_file[..n], moved, compared) else {
        return Some(Found::Same { compared: count });
    };
    let (first, last) = (low + differs.first, low + differs.last);
    // Where the memory manager cannot say, as written: never taken for a fault.
    let written = (first / PAGE..=last / PAGE).any(|page| written(page * PAGE).unwrap_or(true));
    Some(Found::Differs { rva: first, differs, written, compared: count })
}

/// Whether the page at `address` is the process's own copy: written since it was mapped. An
/// image's page that nothing wrote is shared with the file's mapping; the first write makes a
/// copy of it for the process alone. `None` where the memory manager does not say (the page
/// is not in the working set).
fn page_written(address: usize) -> Option<bool> {
    use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    /// `PSAPI_WORKING_SET_EX_INFORMATION`: the address, and its attributes' bits.
    #[repr(C)]
    struct Info {
        address: usize,
        attributes: usize,
    }
    const VALID: usize = 1;
    const SHARED: usize = 1 << 15;
    let mut info = Info { address: address & !(PAGE - 1), attributes: 0 };
    // SAFETY: one entry of the size passed; the process's own handle.
    let asked = unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), (&raw mut info).cast(), size_of::<Info>() as u32) };
    (asked != 0 && info.attributes & VALID != 0).then_some(info.attributes & SHARED == 0)
}

/// The crash report's lines for a fault at `at`, which ends the run (`crate::crash`): what the
/// code around it is against the file. Nothing outside the title's image, where the bytes
/// cannot be read, after [`CHECKS`] or with `CLANCY_CODE_FLIP=0`.
pub(crate) fn report_lines(at: usize) -> Vec<String> {
    static DONE: AtomicU32 = AtomicU32::new(0);
    let Some(image) = IMAGE.get() else {
        return Vec::new();
    };
    if at < image.base || at - image.base >= image.size || DONE.fetch_add(1, Ordering::Relaxed) >= CHECKS {
        return Vec::new();
    }
    let Ok(mut file) = std::fs::File::open(&image.path) else {
        return Vec::new();
    };
    let base = image.base;
    let read = |rva: usize, buffer: &mut [u8]| {
        let Some(from) = base.checked_add(rva) else { return false };
        if !crate::crash::readable(from, buffer.len()) {
            return false;
        }
        // SAFETY: committed readable memory, checked above.
        unsafe { std::ptr::copy_nonoverlapping(from as *const u8, buffer.as_mut_ptr(), buffer.len()) };
        true
    };
    let written = |rva: usize| page_written(base + rva);
    match check(image, at - base, read, written, &mut file) {
        Some(found) => lines(found),
        None => Vec::new(),
    }
}

/// The report's words for what was found.
fn lines(found: Found) -> Vec<String> {
    match found {
        Found::Same { compared } => vec![format!("  the code around the fault: as in the file ({compared} bytes compared)")],
        Found::Differs { rva, differs: d, written, compared } => {
            let what = format!(
                "+{rva:#x} {:02x} in memory, {:02x} in the file; {} bit(s) in {} byte(s) of {} compared",
                d.memory,
                d.file,
                d.bits,
                d.bytes,
                compared
            );
            if !written && d.few() {
                vec![
                    format!("  {MEMORY_FAULT}"),
                    format!("  the code around the fault differs from the file, in a page nothing in the process wrote: {what}"),
                ]
            } else if written {
                vec![format!(
                    "  the code around the fault differs from the file, in a page written in this process (a change of the \
                     runtime's or of another module's; not taken for a memory fault): {what}"
                )]
            } else {
                vec![format!(
                    "  the code around the fault differs from the file in more bits than a memory fault leaves, in a page \
                     nothing in the process wrote: {what}"
                )]
            }
        }
    }
}

/// The line that names a memory fault (the report bundle's `public` knows it by its start).
pub const MEMORY_FAULT: &str = "possible memory fault: the title's code in memory is not what its file holds, a few bits \
     apart; test the memory (RAM) and turn XMP/EXPO off";

#[cfg(test)]
mod tests {
    use super::*;

    const PREFERRED: u64 = 0x1_4000_0000;
    const BASE: usize = 0x7ff6_1230_0000;
    /// The code: 0x800 bytes at RVA 0x1000, from 0x400 in the file.
    const CODE: Code = Code { rva: 0x1000, file: 0x400, len: 0x800 };

    fn image(base: usize) -> Image {
        Image { base, size: 0x3000, preferred: PREFERRED, path: PathBuf::new(), code: vec![CODE] }
    }

    /// A made-up file: code from 0x400, with `mov rcx, [rsi]` at RVA 0x1020 and an address the
    /// loader moves at RVA 0x1040.
    fn file() -> Vec<u8> {
        let mut f = vec![0u8; 0xc00];
        for (i, b) in f[0x400..].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(53).wrapping_add(7);
        }
        f[0x420..0x423].copy_from_slice(&[0x48, 0x8b, 0x0e]);
        f[0x440..0x448].copy_from_slice(&(PREFERRED + 0x5678).to_le_bytes());
        f
    }

    /// The image's code as the loader leaves it at `base`.
    fn mapped(file: &[u8], base: usize) -> Vec<u8> {
        let mut m = vec![0u8; 0x3000];
        m[0x1000..0x1800].copy_from_slice(&file[0x400..0xc00]);
        let moved = (PREFERRED + 0x5678).wrapping_add((base as u64).wrapping_sub(PREFERRED));
        m[0x1040..0x1048].copy_from_slice(&moved.to_le_bytes());
        m
    }

    fn run_with(memory: &[u8], base: usize, at: usize, written: &[usize]) -> Option<Found> {
        let file = file();
        let read = |rva: usize, buffer: &mut [u8]| match memory.get(rva..rva + buffer.len()) {
            Some(bytes) => {
                buffer.copy_from_slice(bytes);
                true
            }
            None => false,
        };
        let pages = |rva: usize| Some(written.contains(&(rva / PAGE)));
        check(&image(base), at, read, pages, &mut std::io::Cursor::new(file))
    }

    fn run(memory: &[u8], at: usize) -> Option<Found> {
        run_with(memory, BASE, at, &[])
    }

    #[test]
    fn the_code_as_the_loader_moved_it_is_the_same() {
        let memory = mapped(&file(), BASE);
        // At the section's edges fewer bytes are compared: those of the code only.
        for (at, compared) in [(0x1000, 16), (0x1020, 32), (0x103c, 32), (0x1044, 32), (0x1050, 32), (0x17ff, 17)] {
            assert_eq!(run(&memory, at), Some(Found::Same { compared }), "{at:#x}");
        }
        // At its preferred base nothing is moved.
        let memory = mapped(&file(), PREFERRED as usize);
        assert_eq!(run_with(&memory, PREFERRED as usize, 0x1040, &[]), Some(Found::Same { compared: 32 }));
    }

    #[test]
    fn one_bit_in_a_page_nothing_wrote_is_a_memory_fault() {
        let mut memory = mapped(&file(), BASE);
        // `48 8b 0e` read as `48 8f 0e`.
        memory[0x1021] = 0x8f;
        let Some(found @ Found::Differs { rva: 0x1021, differs, written: false, .. }) = run(&memory, 0x1020) else {
            panic!("{:?}", run(&memory, 0x1020));
        };
        assert_eq!((differs.memory, differs.file, differs.bits, differs.bytes), (0x8f, 0x8b, 1, 1));
        let said = lines(found);
        assert_eq!(said[0], format!("  {MEMORY_FAULT}"));
        assert!(said[1].ends_with("+0x1021 8f in memory, 8b in the file; 1 bit(s) in 1 byte(s) of 32 compared"), "{}", said[1]);
        // A few bytes from the fault, and beside the moved word.
        assert!(matches!(run(&memory, 0x1030), Some(Found::Differs { rva: 0x1021, written: false, .. })));
        // Too far from the fault to be compared.
        assert_eq!(run(&memory, 0x1060), Some(Found::Same { compared: 32 }));
    }

    #[test]
    fn a_bit_inside_a_moved_word_is_still_seen() {
        let mut memory = mapped(&file(), BASE);
        memory[0x1045] ^= 0x10;
        assert!(matches!(
            run(&memory, 0x1040),
            Some(Found::Differs { rva: 0x1045, differs: Differs { bits: 1, bytes: 1, .. }, written: false, .. })
        ));
    }

    #[test]
    fn a_page_the_process_wrote_is_never_a_memory_fault() {
        let mut memory = mapped(&file(), BASE);
        memory[0x1021] = 0x8f;
        // The same bit, in a page something wrote (a field the runtime aimed elsewhere).
        let found = run_with(&memory, BASE, 0x1020, &[1]);
        assert!(matches!(found, Some(Found::Differs { written: true, .. })));
        let said = lines(found.unwrap());
        assert_eq!(said.len(), 1);
        assert!(!said[0].contains("possible memory fault"), "{}", said[0]);
        // A page the memory manager says nothing of counts as written.
        let read = |rva: usize, buffer: &mut [u8]| {
            buffer.copy_from_slice(&memory[rva..rva + buffer.len()]);
            true
        };
        let unknown = check(&image(BASE), 0x1020, read, |_| None, &mut std::io::Cursor::new(file()));
        assert!(matches!(unknown, Some(Found::Differs { written: true, .. })));
    }

    #[test]
    fn a_whole_instruction_written_is_no_memory_fault() {
        // A jump over the first five bytes, in a page nothing wrote (as could be read only if
        // the memory manager were wrong): too many bits.
        let mut memory = mapped(&file(), BASE);
        memory[0x1020..0x1025].copy_from_slice(&[0xe9, 0x10, 0x32, 0x54, 0x76]);
        let found = run(&memory, 0x1020).expect("compared");
        let Found::Differs { differs, written: false, .. } = found else { panic!("{found:?}") };
        assert!(!differs.few());
        let said = lines(found);
        assert!(!said[0].contains("possible memory fault") && said[0].contains("more bits"), "{}", said[0]);
        // One bit in each of three bytes: more bytes than a fault.
        let mut memory = mapped(&file(), BASE);
        for at in [0x1012, 0x101a, 0x1028] {
            memory[at] ^= 2;
        }
        let Some(Found::Differs { differs, .. }) = run(&memory, 0x1020) else { panic!() };
        assert!(!differs.few());
        // Four bits in one byte: more bits than a fault.
        let mut memory = mapped(&file(), BASE);
        memory[0x1022] ^= 0xf0;
        let Some(Found::Differs { differs, .. }) = run(&memory, 0x1020) else { panic!() };
        assert!(!differs.few());
    }

    #[test]
    fn what_cannot_be_read_says_nothing() {
        let memory = mapped(&file(), BASE);
        // Outside the code.
        assert_eq!(run(&memory, 0x800), None);
        assert_eq!(run(&memory, 0x1800), None);
        // Memory that cannot be read.
        assert_eq!(run(&memory[..0x1010], 0x1020), None);
        // A file cut short.
        let read = |rva: usize, buffer: &mut [u8]| {
            buffer.copy_from_slice(&memory[rva..rva + buffer.len()]);
            true
        };
        let short = file()[..0x410].to_vec();
        assert_eq!(check(&image(BASE), 0x1020, read, |_| Some(false), &mut std::io::Cursor::new(short)), None);
    }

    #[test]
    fn at_the_edges_of_the_code_only_its_bytes_are_compared() {
        let mut memory = mapped(&file(), BASE);
        // The byte before the code section: not compared even when it differs.
        memory[0xfff] ^= 1;
        assert_eq!(run(&memory, 0x1000), Some(Found::Same { compared: 16 }));
        assert_eq!(lines(Found::Same { compared: 16 }), ["  the code around the fault: as in the file (16 bytes compared)"]);
        memory[0x1000] ^= 1;
        assert!(matches!(run(&memory, 0x1000), Some(Found::Differs { rva: 0x1000, .. })));
        memory[0x17ff] ^= 4;
        assert!(matches!(run(&memory, 0x17ff), Some(Found::Differs { rva: 0x17ff, .. })));
    }

    #[test]
    fn compare_moves_a_word_only_by_the_loaders_move() {
        let file = [9u8, 1, 2, 3, 4, 5, 6, 7, 8, 10];
        let mut memory = file;
        let word = u64::from_le_bytes(file[1..9].try_into().unwrap()).wrapping_add(0x40000);
        memory[1..9].copy_from_slice(&word.to_le_bytes());
        assert_eq!(compare(&memory, &file, 0x40000, 0..10), None);
        // Not moved: one bit.
        assert!(compare(&memory, &file, 0, 0..10).is_some_and(|d| d.bits == 1 && d.bytes == 1));
        assert_eq!(compare(&file, &file, 0, 0..10), None);
        // Lengths that do not agree, or nothing compared.
        assert_eq!(compare(&file, &file[..9], 0, 0..9), None);
        assert_eq!(compare(&memory, &file, 0, 3..3), None);
    }

    #[test]
    fn the_code_sections_are_those_that_run() {
        let section = |rva, virtual_size, file_offset, file_size, characteristics| clancy_pe::SectionInfo {
            name: String::new(),
            rva,
            virtual_size,
            file_offset,
            file_size,
            characteristics,
        };
        let sections = [
            section(0x1000, 0x900, 0x400, 0x800, 0x6000_0020),
            section(0x2000, 0x100, 0xc00, 0x200, 0xc000_0040),
            // Code with no bytes in the file.
            section(0x3000, 0x100, 0, 0, 0x6000_0020),
        ];
        assert_eq!(code_of(&sections), vec![Code { rva: 0x1000, file: 0x400, len: 0x800 }]);
    }

    #[test]
    fn it_is_on_unless_turned_off() {
        use std::ffi::OsStr;
        assert!(wanted(None));
        for on in ["1", "on", " yes "] {
            assert!(wanted(Some(OsStr::new(on))), "{on}");
        }
        for off in ["0", "off", "FALSE", "no"] {
            assert!(!wanted(Some(OsStr::new(off))), "{off}");
        }
    }

    #[test]
    fn a_page_of_this_process_is_known_written_once_written() {
        // A fresh page of our own is private from its first write: the memory manager's word.
        let mut page = vec![0u8; 2 * PAGE];
        let at = (page.as_mut_ptr() as usize + PAGE - 1) & !(PAGE - 1);
        // SAFETY: inside the vector.
        unsafe { (at as *mut u8).write_volatile(1) };
        assert_eq!(page_written(at), Some(true));
        // The code of this test binary, which nothing wrote, is shared with its file.
        let code = a_page_of_this_process_is_known_written_once_written as fn() as usize;
        // SAFETY: our own code, readable.
        let _ = unsafe { (code as *const u8).read_volatile() };
        assert_eq!(page_written(code), Some(false));
    }
}
