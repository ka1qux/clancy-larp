//! A small crash dump (`crash.dmp`) beside the crash log, written when the
//! run ends: an exception nobody handles (the title's or ours), a panic
//! that cannot unwind, or a failure after which the process stops (the
//! host GPU's device removed or hung, an abort of the layer). A panic that
//! can be caught gets no dump and no pause: the run may go on.
//!
//! The dump holds the threads, their stacks and registers, the loaded and
//! unloaded modules and the exception, and none of the process's heap or
//! other memory. The stacks can hold pieces of text (a path, a name, a
//! variable's value).
//!
//! Another process writes it: `clancy-crash-dump.exe` beside `clancy.exe`
//! ([`helper`]), started at the crash. Writing a dump suspends every thread
//! of the process dumped; done from inside, a suspended thread that holds
//! the heap's or the loader's lock stops the writer for good, and the
//! thread that counts the time with it. From outside:
//!
//! * the helper counts the time ([`DEADLINE_MS`]) and at its end ends the
//!   crashed process with the exit code it was going to have;
//! * before it suspends anything it puts the crashed process in a job that
//!   Windows ends when the helper's handle to it goes: a helper that
//!   crashes or is killed half way leaves no frozen process. Without that
//!   job there is no dump;
//! * the helper is started by a thread made when the crash log is set, and
//!   the crashed thread waits for it [`WAIT_MS`] at most, with nothing
//!   suspended until the helper runs: a start that hangs (a heap broken
//!   by the crash) costs the dump, not the end of the run. A helper that
//!   has not finished by then is ended; it is also in a job of the crashed
//!   process's that ends it with that process: none is left behind, which
//!   the launcher would take for the game;
//! * the helper is a program of its own that imports only Windows' known
//!   DLLs (`KnownDLLs`, which are never taken from the program's folder)
//!   and API sets: a mod beside `clancy.exe` in `bin` (`dxgi.dll`,
//!   `version.dll`, `winmm.dll`...) is never loaded into it;
//! * it dumps only the process that started it: that process hands it a
//!   handle to itself, inherited and named on its command line, and is its
//!   parent; it is never opened by an id. It writes only a `crash.dmp`.
//!
//! One dump per run. The last run's dump is replaced only once the new one
//! is whole; one larger than [`MAX_BYTES`] is not kept.
//! `CLANCY_CRASH_MINIDUMP=0` turns it off.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows_sys::Win32::Foundation::{
    CloseHandle, DuplicateHandle, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, DeleteFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, GetFileSizeEx,
    MOVEFILE_REPLACE_EXISTING, MoveFileExW,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD, MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, MiniDumpNormal,
    MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, RtlCaptureContext, SEM_FAILCRITICALERRORS,
    SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, SetDefaultDllDirectories, SetDllDirectoryW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateEventW, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetExitCodeProcess, GetProcessId, HIGH_PRIORITY_CLASS,
    INFINITE, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_BASIC_INFORMATION,
    PROCESS_DUP_HANDLE, PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME,
    PROCESS_TERMINATE, PROCESS_VM_READ, ResumeThread, STARTUPINFOEXW, SetEvent, SetThreadPriority,
    THREAD_PRIORITY_TIME_CRITICAL, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

/// What goes in the dump: the threads with their stacks, their times and
/// states, and the modules unloaded before the crash. No heap, no other
/// memory.
const KIND: MINIDUMP_TYPE = MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules;

/// A dump larger than this is not kept (24 MiB): one that size has more in
/// it than a report needs.
pub(crate) const MAX_BYTES: u64 = 24 << 20;

/// How long the helper may take before it ends the crashed process.
const DEADLINE_MS: u32 = 10_000;
/// How long the crashed thread waits for the helper: more than
/// [`DEADLINE_MS`], and its start.
const WAIT_MS: u32 = 15_000;

/// The helper's program, beside `clancy.exe`.
pub const HELPER_EXE: &str = "clancy-crash-dump.exe";
/// The helper's first argument ([`helper`]).
pub const HELPER: &str = "crash-dump";
/// The only file name the helper writes (with `.part` while it does).
const DUMP_NAME: &str = "crash.dmp";
/// What the helper may do to the crashed process: read it, suspend and
/// end it, and put it in a job.
const RIGHTS: u32 = PROCESS_QUERY_INFORMATION
    | PROCESS_VM_READ
    | PROCESS_DUP_HANDLE
    | PROCESS_SUSPEND_RESUME
    | PROCESS_TERMINATE
    | PROCESS_SET_QUOTA;

/// Another helper's program, for a test ([`use_helper`]).
static HELPER_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Starts `path` as the helper instead of [`HELPER_EXE`] beside this program
/// (a test, whose executable is its own helper). Call before the crash log
/// is set.
#[doc(hidden)]
pub fn use_helper(path: std::path::PathBuf) {
    let _ = HELPER_PATH.set(path);
}

/// The made-up exception codes a dump asked for without an exception
/// carries (customer bit set, facility 0x0c1): a panic of ours, and a
/// failure that ends the run (`log_fatal`).
pub const PANIC: u32 = 0xE0C1_0001;
pub const FAILURE: u32 = 0xE0C1_0002;

/// The events of the thread that starts the helper (`HANDLE`s as numbers),
/// 0 until it runs: asked (one crash takes it), and finished, which stays
/// set.
static ASK: AtomicUsize = AtomicUsize::new(0);
static FINISHED: AtomicUsize = AtomicUsize::new(0);
/// The crash to dump: its thread, its exception pointers, and the exit code
/// the process is about to end with.
static THREAD: AtomicU32 = AtomicU32::new(0);
static POINTERS: AtomicUsize = AtomicUsize::new(0);
static EXIT_CODE: AtomicU32 = AtomicU32::new(0);
/// Set by the first crash: later ones only wait for its dump.
static ASKED: AtomicBool = AtomicBool::new(false);
/// What came of the dump: an [`Outcome`] as a number.
static OUTCOME: AtomicU32 = AtomicU32::new(0);

/// What came of a dump; the helper's exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Written = 10,
    TooLarge = 11,
    NotOpened = 12,
    NotWritten = 13,
    /// The process to dump is not there, or cannot be guarded against the
    /// helper's own end.
    NotGuarded = 14,
    /// The time ran out: the crashed process was ended.
    TimedOut = 15,
    /// The helper could not be started (never an exit code).
    NotStarted = 16,
}

/// `CLANCY_CRASH_MINIDUMP` as read from `value`: on unless an off word.
pub(crate) fn wanted(value: Option<&OsStr>) -> bool {
    const WORDS: [&str; 8] = ["0", "off", "false", "no", "1", "on", "true", "yes"];
    !matches!(
        clancy_core::switch::word_in("CLANCY_CRASH_MINIDUMP", value, &WORDS),
        Some("0" | "off" | "false" | "no")
    )
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Makes the thread that starts the helper, for a dump at `path`, unless
/// `CLANCY_CRASH_MINIDUMP` turns it off. Call once, when the crash log is
/// set.
pub(crate) fn prepare(path: &Path) {
    if !wanted(std::env::var_os("CLANCY_CRASH_MINIDUMP").as_deref()) {
        return;
    }
    let helper = HELPER_PATH.get().cloned().or_else(|| Some(std::env::current_exe().ok()?.with_file_name(HELPER_EXE)));
    let Some(helper) = helper.filter(|h| h.is_file()) else {
        tracing::warn!(helper = HELPER_EXE, "crash dump: the helper program is not beside clancy.exe; a crash will have no crash.dmp");
        return;
    };
    let path = path.to_owned();
    // A job that ends the helper when this process ends, however it ends.
    let Some(job) = Job::new() else {
        tracing::warn!("crash dump: no job for the helper; a crash will have no crash.dmp");
        return;
    };
    // SAFETY: two unnamed events, not signalled: auto-reset, manual-reset.
    let (ask, finished) = unsafe {
        (
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize,
            CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) as usize,
        )
    };
    if ask == 0 || finished == 0 {
        return;
    }
    let made = std::thread::Builder::new().name("crash dump".into()).stack_size(256 << 10).spawn(move || {
        // It sleeps until a crash asks; then it must not wait its turn behind the title's busy
        // threads (150 of them allocating held the helper's start back for over 10 s).
        // SAFETY: this thread's own priority; our event.
        let asked = unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            WaitForSingleObject(ask as HANDLE, INFINITE)
        };
        if asked == WAIT_OBJECT_0 {
            OUTCOME.store(run_helper(&helper, &path, &job), Ordering::Release);
            // SAFETY: our event.
            unsafe { SetEvent(finished as HANDLE) };
        }
    });
    if made.is_ok() {
        FINISHED.store(finished, Ordering::Relaxed);
        ASK.store(ask, Ordering::Release);
    }
}

/// Starts the helper for the crash noted, waits for it ([`WAIT_MS`] at
/// most, then ends it) and returns its exit code (an [`Outcome`]).
fn run_helper(exe: &Path, path: &Path, job: &Job) -> u32 {
    // The key to this process: a handle to it that only the helper inherits.
    let mut own: HANDLE = std::ptr::null_mut();
    // SAFETY: this process's pseudo handle, made into a real inheritable one.
    let duplicated = unsafe { DuplicateHandle(GetCurrentProcess(), GetCurrentProcess(), GetCurrentProcess(), &mut own, RIGHTS, 1, 0) };
    if duplicated == 0 {
        return Outcome::NotStarted as u32;
    }
    let mut line = OsString::from("\"");
    line.push(exe);
    line.push(format!(
        "\" {HELPER} {} {} {} {} \"",
        own as usize,
        THREAD.load(Ordering::Acquire),
        POINTERS.load(Ordering::Acquire),
        EXIT_CODE.load(Ordering::Acquire),
    ));
    line.push(path);
    line.push("\"");
    let (exe, mut line) = (wide(exe.as_os_str()), wide(&line));
    // Room for one attribute: the handles inherited, ours alone.
    let mut size = 0usize;
    // SAFETY: asks the size of a list of one attribute.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
    let mut list = vec![0u64; size.div_ceil(8)];
    // SAFETY: plain data.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = list.as_mut_ptr().cast();
    // SAFETY: plain data the call fills.
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the list in a buffer of the size asked, our handle (alive until
    // the helper is made), nul-ended texts (the command line writable, as the
    // call asks); the handles made are closed below.
    unsafe {
        let listed = InitializeProcThreadAttributeList(startup.lpAttributeList, 1, 0, &mut size) != 0
            && UpdateProcThreadAttribute(
                startup.lpAttributeList,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                (&raw const own).cast(),
                size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0;
        let started = listed
            && CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                std::ptr::null(),
                &startup.StartupInfo,
                &mut process,
            ) != 0;
        CloseHandle(own);
        if !started {
            return Outcome::NotStarted as u32;
        }
        // In the job before it runs a line of its own, or not at all.
        if !job.take(process.hProcess) {
            TerminateProcess(process.hProcess, Outcome::NotStarted as u32);
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
            return Outcome::NotStarted as u32;
        }
        ResumeThread(process.hThread);
        let mut code = Outcome::NotStarted as u32;
        if WaitForSingleObject(process.hProcess, WAIT_MS) == WAIT_OBJECT_0 {
            GetExitCodeProcess(process.hProcess, &mut code);
        } else {
            // Stuck before its own time counts (in a DLL's start) or past it.
            TerminateProcess(process.hProcess, Outcome::TimedOut as u32);
            code = Outcome::TimedOut as u32;
        }
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        code
    }
}

/// A job of this process's that ends what is in it when this process ends.
struct Job(usize);

impl Job {
    fn new() -> Option<Self> {
        // SAFETY: an unnamed job, not inherited; plain data of the size said.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0;
            if !set {
                CloseHandle(job);
                return None;
            }
            Some(Self(job as usize))
        }
    }

    /// Puts `process` in the job.
    ///
    /// # Safety
    /// `process` is a process handle that allows it.
    unsafe fn take(&self, process: HANDLE) -> bool {
        // SAFETY: as the caller says; our job, kept open for the run.
        unsafe { AssignProcessToJobObject(self.0 as HANDLE, process) != 0 }
    }
}

/// Dumps the crash `info` describes, an unhandled exception, and waits for
/// it ([`WAIT_MS`] at most); says what came of it.
///
/// # Safety
/// `info` is the system's, for the exception being dispatched on this
/// thread.
pub(crate) unsafe fn dump(info: *const EXCEPTION_POINTERS, path: &Path) {
    // SAFETY: the caller's pointers, checked where they are null.
    let code = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) }.map_or(FAILURE, |r| r.ExceptionCode as u32);
    // SAFETY: forwarded from the caller.
    unsafe { dump_for(code, code, Some(info), path) };
}

/// Dumps this thread where it is now, for a panic or a failure that ends
/// the run with `exit_code`, with a made-up exception `code` ([`PANIC`],
/// [`FAILURE`]) at this call; as [`dump`] otherwise.
pub(crate) fn dump_here(code: u32, exit_code: u32, path: &Path) {
    // SAFETY: no exception: the record and context are made in the call.
    unsafe { dump_for(code, exit_code, None, path) };
}

/// The exception a dump asked for without one ([`dump_here`]) carries, in
/// static memory: it stays valid if the asking thread gives up waiting.
/// Written once, by the thread that set [`ASKED`]. Aligned to 16 bytes, the
/// context first in it: `RtlCaptureContext` stores the vector registers
/// with instructions that fault on less, and the bindings' `CONTEXT` does
/// not ask for it.
#[repr(C, align(16))]
struct Made {
    context: CONTEXT,
    record: EXCEPTION_RECORD,
    pointers: EXCEPTION_POINTERS,
}
struct MadeCell(std::cell::UnsafeCell<std::mem::MaybeUninit<Made>>);
// SAFETY: written only by the one thread that set `ASKED`.
unsafe impl Sync for MadeCell {}
static MADE: MadeCell = MadeCell(std::cell::UnsafeCell::new(std::mem::MaybeUninit::uninit()));

/// # Safety
/// `info`, if given, points to an exception record and context of this
/// thread, live for the call; `None`: a made-up exception at this call
/// (in [`MADE`]).
unsafe fn dump_for(code: u32, exit_code: u32, info: Option<*const EXCEPTION_POINTERS>, path: &Path) {
    let ask = ASK.load(Ordering::Acquire);
    if ask == 0 {
        return;
    }
    let finished = FINISHED.load(Ordering::Relaxed) as HANDLE;
    if ASKED.swap(true, Ordering::AcqRel) {
        // Another thread's crash is being dumped: this one ending the
        // process now would cut it short.
        // SAFETY: our event.
        unsafe { WaitForSingleObject(finished, WAIT_MS) };
        return;
    }
    let info = match info {
        Some(info) => info,
        // The context is taken here, in this function's own frame, which
        // stays as it is while the dump is written (a called function's
        // would be written over by the calls below, and the dump's walk of
        // the stack would start in garbage).
        // SAFETY: only the thread that set ASKED comes here, once; every
        // field is plain data, zeroed before use.
        None => unsafe {
            let made = (*MADE.0.get()).as_mut_ptr();
            std::ptr::write_bytes(made, 0, 1);
            RtlCaptureContext(&raw mut (*made).context);
            (*made).record.ExceptionCode = code as i32;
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
        EXIT_CODE.store(exit_code, Ordering::Release);
        SetEvent(ask as HANDLE);
        WaitForSingleObject(finished, WAIT_MS)
    };
    if waited != WAIT_OBJECT_0 {
        eprintln!("clancy: the crash dump was not written in {} s", WAIT_MS / 1000);
        return;
    }
    match OUTCOME.load(Ordering::Acquire) {
        o if o == Outcome::Written as u32 => eprintln!("clancy: crash dump written to {}", path.display()),
        o if o == Outcome::TooLarge as u32 => {
            eprintln!("clancy: the crash dump was over {} MB and was not kept", MAX_BYTES >> 20);
        }
        o if o == Outcome::NotOpened as u32 => eprintln!("clancy: the crash dump could not be made at {}", path.display()),
        o => eprintln!("clancy: the crash dump could not be written ({o})"),
    }
}

/// The crash the helper was asked to dump, from its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    /// The handle to the crashed process it inherited, as a number.
    process: usize,
    thread: u32,
    pointers: usize,
    exit_code: u32,
    path: std::path::PathBuf,
}

impl Asked {
    /// `crash-dump <process handle> <thread> <exception pointers> <exit code> <path>`:
    /// the path a whole one, of a file named [`DUMP_NAME`].
    fn from(args: &[OsString]) -> Option<Self> {
        let [word, process, thread, pointers, exit_code, path] = args else { return None };
        let path = std::path::PathBuf::from(path);
        let named = path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(DUMP_NAME));
        if word != HELPER || !named || !path.is_absolute() {
            return None;
        }
        Some(Self {
            process: process.to_str()?.parse().ok().filter(|&h| h != 0)?,
            thread: thread.to_str()?.parse().ok()?,
            pointers: pointers.to_str()?.parse().ok()?,
            exit_code: exit_code.to_str()?.parse().ok()?,
            path,
        })
    }
}

/// The id of the process that started this one.
fn parent_id() -> Option<u32> {
    // SAFETY: plain data, filled by the call for this process.
    unsafe {
        let mut info: PROCESS_BASIC_INFORMATION = std::mem::zeroed();
        let mut len = 0u32;
        let status = NtQueryInformationProcess(
            GetCurrentProcess(),
            ProcessBasicInformation,
            (&raw mut info).cast(),
            size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            &mut len,
        );
        (status >= 0).then(|| u32::try_from(info.InheritedFromUniqueProcessId).ok()).flatten()
    }
}

/// The crashed process, if `handle` is one this process holds and its
/// process is the one that started this one.
fn crashed_process(handle: usize) -> Option<(HANDLE, u32)> {
    let process = handle as HANDLE;
    // SAFETY: a query of a handle, which fails for one that is no process's.
    let pid = unsafe { GetProcessId(process) };
    (pid != 0 && pid != unsafe { GetCurrentProcessId() } && Some(pid) == parent_id()).then_some((process, pid))
}

/// The crashed process as the helper's writer is given it.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub process: HANDLE,
    pub pid: u32,
    pub thread: u32,
    /// The exception pointers, in the crashed process.
    pub pointers: usize,
    /// The file to write to.
    pub file: HANDLE,
}

/// The helper: `clancy.exe crash-dump <args>`. Dumps the process that asked
/// and returns the exit code ([`Outcome`]).
pub fn helper(args: &[OsString]) -> i32 {
    helper_with(args, DEADLINE_MS, write_dump)
}

/// [`helper`] with a deadline and a writer of the caller's (the test's,
/// which hang and die half way).
#[doc(hidden)]
pub fn helper_with(args: &[OsString], deadline_ms: u32, write: impl FnOnce(&Target) -> bool) -> i32 {
    // A fault of the helper ends it at once, with no dialog and no error
    // report: the crashed process is waiting.
    // Every DLL loaded later (DbgHelp's own, as it writes) only from
    // Windows' folder: never one beside this program.
    // SAFETY: plain settings of this process.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        SetDllDirectoryW(windows_sys::w!(""));
    }
    let Some(asked) = Asked::from(args) else { return Outcome::NotGuarded as i32 };
    let Some((process, pid)) = crashed_process(asked.process) else { return Outcome::NotGuarded as i32 };
    let Some(guard) = Guard::over(process) else { return Outcome::NotGuarded as i32 };

    // Written beside the last dump, which it replaces once it is whole.
    let whole = wide(asked.path.as_os_str());
    let mut part = asked.path.clone().into_os_string();
    part.push(".part");
    let part = wide(&part);

    // The time, counted here, where nothing is suspended. Whichever of the
    // two comes first takes `STATE`.
    const RUNNING: u32 = 0;
    const DONE: u32 = 1;
    const EXPIRED: u32 = 2;
    static STATE: AtomicU32 = AtomicU32::new(RUNNING);
    let (target, exit_code, late) = (process as usize, asked.exit_code, part.clone());
    let watch = std::thread::Builder::new().spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(u64::from(deadline_ms)));
        if STATE.compare_exchange(RUNNING, EXPIRED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            // SAFETY: the crashed process's handle, a nul-ended path (a file
            // that may be deleted while open), and this process's own end.
            // (The part first: the crashed process's end ends this one too.)
            unsafe {
                DeleteFileW(late.as_ptr());
                TerminateProcess(target as HANDLE, exit_code);
                TerminateProcess(GetCurrentProcess(), Outcome::TimedOut as u32);
            }
        }
    });
    if watch.is_err() {
        guard.release();
        return Outcome::NotGuarded as i32;
    }

    // SAFETY: a nul-ended path; a part left by an earlier helper is ours.
    let file = unsafe {
        CreateFileW(
            part.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_DELETE,
            std::ptr::null(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if file == INVALID_HANDLE_VALUE {
        guard.release();
        return Outcome::NotOpened as i32;
    }
    let written = write(&Target { process, pid, thread: asked.thread, pointers: asked.pointers, file });
    if STATE.compare_exchange(RUNNING, DONE, Ordering::AcqRel, Ordering::Acquire).is_err() {
        // The watch is ending both processes.
        loop {
            std::thread::park();
        }
    }
    // The crashed process runs again and ends by itself.
    guard.release();
    let mut size = 0i64;
    // SAFETY: our file and nul-ended paths.
    unsafe {
        let sized = GetFileSizeEx(file, &mut size) != 0;
        CloseHandle(file);
        let outcome = if !written || !sized {
            Outcome::NotWritten
        } else if size as u64 > MAX_BYTES {
            Outcome::TooLarge
        } else if MoveFileExW(part.as_ptr(), whole.as_ptr(), MOVEFILE_REPLACE_EXISTING) == 0 {
            Outcome::NotOpened
        } else {
            return Outcome::Written as i32;
        };
        DeleteFileW(part.as_ptr());
        outcome as i32
    }
}

/// A job around the crashed process that Windows ends with it when its last
/// handle, the helper's, closes, however the helper goes.
struct Guard(HANDLE);

impl Guard {
    fn over(process: HANDLE) -> Option<Self> {
        // SAFETY: an unnamed job, and the crashed process's handle.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            // (The limit is set before the process is in, and lifted before
            // the handle is closed on every way out but the helper's death.)
            let guard = Self(job);
            if guard.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) && AssignProcessToJobObject(job, process) != 0 {
                return Some(guard);
            }
            CloseHandle(job);
            None
        }
    }

    fn limit(&self, flags: u32) -> bool {
        // SAFETY: plain data; a job of ours and a structure of the size said.
        unsafe {
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = flags;
            SetInformationJobObject(
                self.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }

    /// Lets the process go on without the helper.
    fn release(self) {
        self.limit(0);
        // SAFETY: our handle, not used after.
        unsafe { CloseHandle(self.0) };
    }
}

/// `NtSuspendProcess` or `NtResumeProcess` (`name`) of `process`.
///
/// # Safety
/// `process` is a handle to another process, with every right.
unsafe fn whole_process(name: &core::ffi::CStr, process: HANDLE) {
    type Call = unsafe extern "system" fn(HANDLE) -> i32;
    // SAFETY: a module every process has; its export by its signature.
    unsafe {
        let ntdll = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
        if let Some(found) = GetProcAddress(ntdll, name.as_ptr().cast()) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Call>(found)(process);
        }
    }
}

/// Writes the dump of `target` with the system's DbgHelp.
#[doc(hidden)]
pub fn write_dump(target: &Target) -> bool {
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
    // SAFETY: a system DLL by name, from the system folder only; its export
    // by its documented signature; the target's handles, and the exception
    // pointers read in the target's memory (`ClientPointers`).
    unsafe {
        let dbghelp = LoadLibraryExW(windows_sys::w!("dbghelp.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if dbghelp.is_null() {
            return false;
        }
        let Some(found) = GetProcAddress(dbghelp, c"MiniDumpWriteDump".as_ptr().cast()) else { return false };
        let write = std::mem::transmute::<unsafe extern "system" fn() -> isize, WriteDump>(found);
        let exception = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: target.thread,
            ExceptionPointers: target.pointers as *mut EXCEPTION_POINTERS,
            ClientPointers: 1,
        };
        // All its threads at once: DbgHelp suspends them one by one, which took seconds against
        // 150 busy ones.
        whole_process(c"NtSuspendProcess", target.process);
        let written = write(target.process, target.pid, target.file, KIND, &exception, std::ptr::null(), std::ptr::null()) != 0;
        whole_process(c"NtResumeProcess", target.process);
        written
    }
}

// The whole path, a crashed process and its helper, is tested by
// `tests/crash_dump.rs`, whose executable is both.
#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};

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

    #[test]
    fn the_helper_takes_the_crash_whole_or_not_at_all() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let asked = super::Asked::from(&args(&["crash-dump", "44", "9", "4096", "2289696773", r"C:\a b\crash.dmp"])).unwrap();
        assert_eq!((asked.process, asked.thread, asked.pointers), (44, 9, 4096));
        assert_eq!(asked.exit_code, 2_289_696_773);
        assert_eq!(asked.path, std::path::Path::new(r"C:\a b\crash.dmp"));
        for bad in [
            &["crash-dump", "44", "9", "4096", "3"][..],
            &["crash-dump", "x", "9", "4096", "3", r"C:\crash.dmp"],
            &["crash-dump", "0", "9", "4096", "3", r"C:\crash.dmp"],
            &["other", "44", "9", "4096", "3", r"C:\crash.dmp"],
            // Only a crash dump is written: never another file of the player's.
            &["crash-dump", "44", "9", "4096", "3", r"C:\notes.txt"],
            &["crash-dump", "44", "9", "4096", "3", r"C:\crash.dmp.txt"],
            &["crash-dump", "44", "9", "4096", "3", "crash.dmp"],
        ] {
            assert_eq!(super::Asked::from(&args(bad)), None, "{bad:?}");
        }
        // A handle to a process that did not start this one is refused: this
        // one's own, and one that is no process's.
        use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut own = std::ptr::null_mut();
        // SAFETY: this process's pseudo handle made into a real one, closed below.
        unsafe { DuplicateHandle(GetCurrentProcess(), GetCurrentProcess(), GetCurrentProcess(), &mut own, 0, 0, DUPLICATE_SAME_ACCESS) };
        assert_eq!(super::crashed_process(own as usize), None);
        assert_eq!(super::crashed_process(0x7ffc), None);
        let own_text = (own as usize).to_string();
        let path = std::env::temp_dir().join("clancy-helper-refused").join("crash.dmp");
        let path = path.to_string_lossy().into_owned();
        assert_eq!(super::helper(&args(&["crash-dump", &own_text, "1", "0", "3", &path])), super::Outcome::NotGuarded as i32);
        // SAFETY: the handle made above.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(own) };
        assert_ne!(super::parent_id(), None);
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
        const { assert!(super::WAIT_MS > super::DEADLINE_MS) };
        assert_eq!(std::mem::align_of::<super::Made>(), 16, "RtlCaptureContext faults on less");
        assert_eq!(std::mem::offset_of!(super::Made, context), 0);
        assert_eq!(super::PANIC >> 28, 0xE, "a customer code, as the system's never are");
    }
}
