//! A small crash dump (`crash.dmp`) beside the crash log, written when the
//! run ends badly: an exception nobody handles (the title's or ours), a
//! panic of ours, or a failure the crash log is told of that ends the run
//! (the host GPU's device removed or hung, an abort of the layer).
//!
//! The dump holds the threads, their stacks and registers, the loaded and
//! unloaded modules and the exception, and none of the process's heap or
//! other memory: the title's data stays out of it. A thread's stack can
//! still hold a few words of text (a path being opened, a file name). It is
//! written by a thread of its own, made when the crash log is set, so a
//! fault on a thread with no stack left, or one inside the loader, still
//! gets one: a thread made at the moment of the crash would need the
//! loader's lock. DbgHelp is loaded from the system folder then too, never
//! at the crash.
//!
//! Only the newest dump is kept: each one replaces the last. An unhandled
//! exception is dumped once per run, and always, even after a panic's or a
//! failure's dump (those may have been survived: a panic can be caught).
//! Panics and failures are dumped [`SOFT_DUMPS`] times each per run at most,
//! never after an exception's dump. A panic's or a failure's dump carries a
//! made-up exception ([`PANIC`], [`FAILURE`]) at the place it was asked
//! from. A dump larger than [`MAX_BYTES`] is deleted.
//! `CLANCY_CRASH_MINIDUMP=0` turns it off.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, DeleteFileW, FILE_ATTRIBUTE_NORMAL, GetFileSizeEx,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD, MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, MiniDumpNormal,
    MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, RtlCaptureContext,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, INFINITE, SetEvent, Sleep,
    WaitForSingleObject,
};

/// What goes in the dump: the threads with their stacks, their times and
/// states, and the modules unloaded before the crash. No heap, no other
/// memory.
const KIND: MINIDUMP_TYPE = MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules;

/// A dump larger than this is deleted (24 MiB): one that size has more in
/// it than a report needs, and players attach the zip of the logs.
pub(crate) const MAX_BYTES: u64 = 24 << 20;

/// How long the crashing thread waits for the dump.
const WAIT_MS: u32 = 30_000;
/// How long a panic or a failure waits for its dump: a panic may be caught
/// and the game go on, and the game's own watchdog ends a run that stands
/// still for 30 s.
const SOFT_WAIT_MS: u32 = 10_000;

/// `MiniDumpWriteDump`, as DbgHelp exports it.
type WriteDump = unsafe extern "system" fn(
    HANDLE,
    u32,
    HANDLE,
    MINIDUMP_TYPE,
    *const MINIDUMP_EXCEPTION_INFORMATION,
    *const core::ffi::c_void,
    *const core::ffi::c_void,
) -> i32;

/// The events of the dump's thread (`HANDLE`s as numbers), 0 until it runs.
static ASK: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
/// The crash to dump: its thread and exception pointers.
static THREAD: AtomicU32 = AtomicU32::new(0);
static POINTERS: AtomicUsize = AtomicUsize::new(0);
/// Set by the first unhandled exception: later ones are not dumped, nor
/// panics or failures after it.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Held while a dump is asked for and written: two crashes at once take
/// turns, and the second one's pointers never replace the first's while
/// the dump's thread reads them.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The dumps of panics and of failures still allowed this run.
static PANICS_LEFT: AtomicU8 = AtomicU8::new(SOFT_DUMPS);
static FAILURES_LEFT: AtomicU8 = AtomicU8::new(SOFT_DUMPS);

/// The dumps a run's panics may make, and its failures as many apart: a
/// panic can be caught and the run go on, so the first ones do not take
/// the place of a later end.
pub(crate) const SOFT_DUMPS: u8 = 2;

/// The made-up exception codes a dump asked for without an exception
/// carries (customer bit set, facility 0x0c1): a panic of ours, and a
/// failure the crash log was told of that ends the run (`log_crash`).
pub const PANIC: u32 = 0xE0C1_0001;
pub const FAILURE: u32 = 0xE0C1_0002;

/// What asks for a dump.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// An exception nobody handles: once per run, always.
    Unhandled,
    /// A panic of ours ([`PANIC`]).
    Panic,
    /// A failure that ends the run ([`FAILURE`]).
    Failure,
}

impl Cause {
    /// The counter of the dumps of this cause still allowed, if they are
    /// counted.
    fn left(self) -> Option<&'static AtomicU8> {
        match self {
            Cause::Unhandled => None,
            Cause::Panic => Some(&PANICS_LEFT),
            Cause::Failure => Some(&FAILURES_LEFT),
        }
    }
}

/// Whether a dump of `cause` may be written now ([`allowed`] with the run's
/// counts).
fn may_dump(cause: Cause) -> bool {
    allowed(cause, &ASKED, cause.left())
}

/// Whether a dump of `cause` may be written, taking it from the counts:
/// never after an unhandled exception's (`asked`); an unhandled
/// exception's once; a panic's or a failure's while its count (`left`)
/// lasts.
fn allowed(cause: Cause, asked: &AtomicBool, left: Option<&AtomicU8>) -> bool {
    if cause == Cause::Unhandled {
        return !asked.swap(true, Ordering::AcqRel);
    }
    if asked.load(Ordering::Acquire) {
        return false;
    }
    left.is_some_and(|left| left.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)).is_ok())
}

/// What came of a dump: [`Outcome`] as a number, and the dump's size in
/// bytes.
static OUTCOME: AtomicU32 = AtomicU32::new(0);
static SIZE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Written = 1,
    TooLarge = 2,
    NotOpened = 3,
    NotWritten = 4,
}

/// `CLANCY_CRASH_MINIDUMP` as read from `value`: on unless an off word.
pub(crate) fn wanted(value: Option<&OsStr>) -> bool {
    const WORDS: [&str; 8] = ["0", "off", "false", "no", "1", "on", "true", "yes"];
    !matches!(
        clancy_core::switch::word_in("CLANCY_CRASH_MINIDUMP", value, &WORDS),
        Some("0" | "off" | "false" | "no")
    )
}

/// Makes the dump's thread, for a dump at `path`, unless
/// `CLANCY_CRASH_MINIDUMP` turns it off. Call once, when the crash log is
/// set.
pub(crate) fn prepare(path: &Path) {
    if !wanted(std::env::var_os("CLANCY_CRASH_MINIDUMP").as_deref()) {
        return;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a system DLL by name, from the system folder only.
    let dbghelp = unsafe { LoadLibraryExW(windows_sys::w!("dbghelp.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if dbghelp.is_null() {
        tracing::warn!("crash dump: DbgHelp could not be loaded; a crash will have no crash.dmp");
        return;
    }
    // SAFETY: an export of the DLL just loaded, kept loaded for the run.
    let Some(found) = (unsafe { GetProcAddress(dbghelp, c"MiniDumpWriteDump".as_ptr().cast()) }) else {
        tracing::warn!("crash dump: DbgHelp has no MiniDumpWriteDump; a crash will have no crash.dmp");
        return;
    };
    // SAFETY: the export's documented signature.
    let write: WriteDump = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, WriteDump>(found) };
    // SAFETY: two unnamed auto-reset events, not signalled.
    let (ask, done) = unsafe {
        (
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
        )
    };
    if ask.is_null() || done.is_null() {
        return;
    }
    let (ask, done) = (ask as usize, done as usize);
    let made = std::thread::Builder::new()
        .name("crash dump".into())
        .stack_size(256 << 10)
        .spawn(move || {
            // SAFETY: our event, waited on until a crash asks; once per dump.
            while unsafe { WaitForSingleObject(ask as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                let (outcome, size) = write_dump(write, &wide);
                SIZE.store(size, Ordering::Relaxed);
                OUTCOME.store(outcome as u32, Ordering::Release);
                // SAFETY: our event.
                unsafe { SetEvent(done as HANDLE) };
            }
        });
    if made.is_ok() {
        DONE.store(done, Ordering::Relaxed);
        ASK.store(ask, Ordering::Release);
    }
}

/// Writes the dump of the crash [`THREAD`] and [`POINTERS`] name to
/// `path` (a wide, nul-ended path), deleting what it cannot keep. Allocates
/// nothing: the crashed thread may hold the heap's lock.
fn write_dump(write: WriteDump, path: &[u16]) -> (Outcome, u64) {
    // SAFETY: a nul-ended path; a new file replaces the last dump.
    let file = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if file == INVALID_HANDLE_VALUE {
        return (Outcome::NotOpened, 0);
    }
    let exception = MINIDUMP_EXCEPTION_INFORMATION {
        ThreadId: THREAD.load(Ordering::Acquire),
        ExceptionPointers: POINTERS.load(Ordering::Acquire) as *mut EXCEPTION_POINTERS,
        ClientPointers: 0,
    };
    let mut size = 0i64;
    // SAFETY: our process and file; the exception pointers are the crashed
    // thread's, which waits for us while they are read.
    let (written, sized) = unsafe {
        let written = write(GetCurrentProcess(), GetCurrentProcessId(), file, KIND, &exception, std::ptr::null(), std::ptr::null()) != 0;
        let sized = GetFileSizeEx(file, &mut size) != 0;
        CloseHandle(file);
        (written, sized)
    };
    let size = size.max(0) as u64;
    let outcome = if !written || !sized {
        Outcome::NotWritten
    } else if size > MAX_BYTES {
        Outcome::TooLarge
    } else {
        return (Outcome::Written, size);
    };
    // SAFETY: as above.
    unsafe { DeleteFileW(path.as_ptr()) };
    (outcome, size)
}

/// Dumps the crash `info` describes, an unhandled exception, on the dump's
/// thread, and waits for it (at most [`WAIT_MS`]); says what came of it.
/// Only the run's first call dumps.
///
/// # Safety
/// `info` is the system's, for the exception being dispatched on this
/// thread.
pub(crate) unsafe fn dump(info: *const EXCEPTION_POINTERS, path: &Path) {
    // SAFETY: forwarded from the caller.
    unsafe { dump_for(Cause::Unhandled, Some(info), path) };
}

/// Dumps this thread where it is now, for a panic or a failure that ends
/// the run (`cause`), with a made-up exception of [`PANIC`] or [`FAILURE`]
/// at this call; as [`dump`] otherwise, within the counts of
/// [`SOFT_DUMPS`], waiting [`SOFT_WAIT_MS`] at most.
pub(crate) fn dump_here(cause: Cause, path: &Path) {
    // SAFETY: no exception: the record and context are made in the turn.
    unsafe { dump_for(cause, None, path) };
}

/// The exception a dump asked for without one ([`dump_here`]) carries: in
/// static memory, which stays valid if the asking thread gives up waiting
/// and goes on while the dump's thread still reads it. Only the holder of
/// [`BUSY`] writes it. Aligned to 16 bytes, the context first in it:
/// `RtlCaptureContext` stores the vector registers with instructions that
/// fault on less, and the bindings' `CONTEXT` does not ask for it.
#[repr(C, align(16))]
struct Made {
    context: CONTEXT,
    record: EXCEPTION_RECORD,
    pointers: EXCEPTION_POINTERS,
}
struct MadeCell(std::cell::UnsafeCell<std::mem::MaybeUninit<Made>>);
// SAFETY: written only by the holder of `BUSY`, read by the dump's thread
// while that holder waits for it.
unsafe impl Sync for MadeCell {}
static MADE: MadeCell = MadeCell(std::cell::UnsafeCell::new(std::mem::MaybeUninit::uninit()));

/// # Safety
/// `info`, if given, points to an exception record and context of this
/// thread, live for the call; `None`: a made-up exception at this call
/// (in [`MADE`]).
unsafe fn dump_for(cause: Cause, info: Option<*const EXCEPTION_POINTERS>, path: &Path) {
    let ask = ASK.load(Ordering::Acquire);
    if ask == 0 || !may_dump(cause) {
        return;
    }
    let wait_ms = if cause == Cause::Unhandled { WAIT_MS } else { SOFT_WAIT_MS };
    // One at a time; a turn not had in `wait_ms` is given up.
    let mut waited_ms = 0;
    while BUSY.swap(true, Ordering::AcqRel) {
        if waited_ms >= wait_ms {
            eprintln!("clancy: the crash dump was not written: another one took longer than {} s", wait_ms / 1000);
            return;
        }
        // SAFETY: a plain sleep.
        unsafe { Sleep(10) };
        waited_ms += 10;
    }
    let info = match info {
        Some(info) => info,
        // The context is taken here, in this function's own frame, which
        // stays as it is while the dump is written (a helper's would be
        // written over by the calls below, and the dump's walk of the stack
        // would start in garbage).
        // SAFETY: BUSY is held, so nobody else touches MADE; every field is
        // plain data, zeroed before use.
        None => unsafe {
            let made = (*MADE.0.get()).as_mut_ptr();
            std::ptr::write_bytes(made, 0, 1);
            RtlCaptureContext(&raw mut (*made).context);
            (*made).record.ExceptionCode = (if cause == Cause::Panic { PANIC } else { FAILURE }) as i32;
            (*made).record.ExceptionAddress = (*made).context.Rip as *mut core::ffi::c_void;
            (*made).pointers =
                EXCEPTION_POINTERS { ExceptionRecord: &raw mut (*made).record, ContextRecord: &raw mut (*made).context };
            &raw const (*made).pointers
        },
    };
    // SAFETY: plain queries and our events.
    let waited = unsafe {
        THREAD.store(GetCurrentThreadId(), Ordering::Release);
        POINTERS.store(info as usize, Ordering::Release);
        SetEvent(ask as HANDLE);
        WaitForSingleObject(DONE.load(Ordering::Relaxed) as HANDLE, wait_ms)
    };
    if waited != WAIT_OBJECT_0 {
        // The dump's thread may still read the pointers: the turn is kept,
        // and no other dump is asked for.
        eprintln!("clancy: the crash dump was not written in {} s", wait_ms / 1000);
        return;
    }
    let size = SIZE.load(Ordering::Relaxed);
    let outcome = OUTCOME.load(Ordering::Acquire);
    BUSY.store(false, Ordering::Release);
    let of = match cause {
        Cause::Unhandled => "",
        Cause::Panic => " (of the panic)",
        Cause::Failure => " (of the failure)",
    };
    match outcome {
        o if o == Outcome::Written as u32 => {
            eprintln!("clancy: crash dump{of} written to {} ({} KB)", path.display(), size.div_ceil(1024));
        }
        o if o == Outcome::TooLarge as u32 => {
            eprintln!("clancy: the crash dump{of} was {} MB, over {} MB, and was deleted", size >> 20, MAX_BYTES >> 20);
        }
        o if o == Outcome::NotOpened as u32 => eprintln!("clancy: the crash dump{of} could not be made at {}", path.display()),
        _ => eprintln!("clancy: the crash dump{of} could not be written"),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    #[test]
    fn the_crash_dump_is_on_unless_an_off_word() {
        assert!(super::wanted(None));
        assert!(super::wanted(Some(OsStr::new(""))));
        assert!(super::wanted(Some(OsStr::new("1"))));
        assert!(super::wanted(Some(OsStr::new(" on "))));
        assert!(super::wanted(Some(OsStr::new("maybe"))));
        assert!(!super::wanted(Some(OsStr::new("0"))));
        assert!(!super::wanted(Some(OsStr::new("OFF"))));
        assert!(!super::wanted(Some(OsStr::new("false "))));
        assert!(!super::wanted(Some(OsStr::new("no"))));
    }

    /// The whole path, as a crash takes it: the thread made; a panic's dump
    /// written by it, then an unhandled exception's in its place, and after
    /// that no failure's; each a small file.
    #[test]
    fn a_dump_is_written_by_its_own_thread() {
        use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD, RtlCaptureContext};
        let dir = std::env::temp_dir().join(format!("clancy-crashdump-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("crash.dmp");
        super::prepare(&path);
        let size = |path: &std::path::Path| std::fs::metadata(path).map(|m| m.len()).ok();
        // A panic's dump, by the dump's thread.
        super::dump_here(super::Cause::Panic, &path);
        let panic = size(&path);
        let bytes = std::fs::read(&path).unwrap_or_default();
        let code = super::PANIC.to_le_bytes();
        assert!(bytes.windows(4).any(|w| w == code), "the dump carries the panic's code");
        let _ = std::fs::remove_file(&path);
        // An unhandled exception's.
        #[repr(C, align(16))]
        struct Aligned(CONTEXT);
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        // SAFETY: fills a context of this thread, aligned as the call needs.
        unsafe { RtlCaptureContext(&mut context.0) };
        let mut record: EXCEPTION_RECORD = unsafe { std::mem::zeroed() };
        record.ExceptionCode = 0xe000_0001_u32 as i32;
        let pointers = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context.0 };
        // SAFETY: an exception record and context of this thread, live for the call.
        unsafe { super::dump(&pointers, &path) };
        let unhandled = size(&path);
        let _ = std::fs::remove_file(&path);
        // A failure after it: none.
        super::dump_here(super::Cause::Failure, &path);
        let after = size(&path);
        let _ = std::fs::remove_dir_all(&dir);
        for (what, size) in [("panic", panic), ("unhandled", unhandled)] {
            let size = size.unwrap_or_else(|| panic!("the {what} dump was written"));
            assert!(size > 0 && size <= super::MAX_BYTES, "{what}: {size} bytes");
        }
        assert_eq!(after, None, "no dump after an unhandled exception's");
    }

    /// An unhandled exception is dumped once and stops the others; panics
    /// and failures, each within their own count, until then.
    #[test]
    fn which_dumps_are_allowed() {
        use super::{Cause, allowed};
        use std::sync::atomic::{AtomicBool, AtomicU8};
        let asked = AtomicBool::new(false);
        let (panics, failures) = (AtomicU8::new(2), AtomicU8::new(2));
        assert!(allowed(Cause::Panic, &asked, Some(&panics)));
        assert!(allowed(Cause::Panic, &asked, Some(&panics)));
        assert!(!allowed(Cause::Panic, &asked, Some(&panics)), "two panics at most");
        assert!(allowed(Cause::Failure, &asked, Some(&failures)), "failures count apart");
        assert!(allowed(Cause::Unhandled, &asked, None), "after panics, an exception still is");
        assert!(!allowed(Cause::Unhandled, &asked, None), "once");
        assert!(!allowed(Cause::Failure, &asked, Some(&failures)), "nothing after it");
        assert_eq!(failures.load(std::sync::atomic::Ordering::Relaxed), 1, "a refusal takes no count");
        assert_eq!(super::SOFT_DUMPS, 2);
        assert_eq!(std::mem::align_of::<super::Made>(), 16, "RtlCaptureContext faults on less");
        assert_eq!(std::mem::offset_of!(super::Made, context), 0);
        assert_eq!(super::PANIC >> 28, 0xE, "a customer code, as the system's never are");
    }

    #[test]
    fn the_dump_holds_no_memory_of_the_process() {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            MiniDumpWithFullMemory, MiniDumpWithIndirectlyReferencedMemory, MiniDumpWithPrivateReadWriteMemory,
        };
        for memory in [MiniDumpWithFullMemory, MiniDumpWithPrivateReadWriteMemory, MiniDumpWithIndirectlyReferencedMemory] {
            assert_eq!(super::KIND & memory, 0);
        }
        assert_eq!(super::MAX_BYTES, 24 * 1024 * 1024);
    }
}
