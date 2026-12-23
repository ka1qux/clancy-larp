//! Where every thread is: `CLANCY_STACKS=<seconds>[,<seconds>...]` prints
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.

use std::ffi::c_void;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread,
    ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    THREAD_SUSPEND_RESUME,
};

use crate::crash::{MAX_FRAMES, locate, unwind_copy};

/// The most of a stack copied for a walk ([`frames_of`]), and the zeros after.
const COPY_BYTES: usize = 512 << 10;
const COPY_SLACK: usize = 64 << 10;

thread_local! {
    /// A walking thread's copy of the stack it walks, made before any suspend.
    static COPY: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; COPY_BYTES + COPY_SLACK]);
}

/// Reads `CLANCY_STACKS` and, if set, starts a thread that prints every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("CLANCY_STACKS") else {
        return;
    };
    let mut times: Vec<f64> = list
        .split(',')
        .filter_map(|t| t.trim().parse().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for t in times {
            let at = std::time::Duration::from_secs_f64(t.max(0.0));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// A thread's stack as [`walk`] found it.
struct Stack {
    id: u32,
    name: String,
    start: usize,
    /// Current and base.
    priority: (i32, i32),
    frames: Vec<u64>,
}

/// Prints every other thread's stack to stderr, each as soon as it is taken:
/// the process may end before the last.
pub fn dump_stacks() {
    walk(|threads| eprintln!("clancy: stacks of {threads} threads"), |s| print(&s));
}

/// With a line that says when: takes every other thread's stack and keeps it.
/// With `None`: prints what was kept, each under its line, a thread that
/// stands where the sample before had it by its number alone. Naming the
/// places takes longer than the stop being looked at, so that part waits for
/// its end.
pub fn sample_stacks(when: Option<String>) {
    static KEPT: std::sync::Mutex<Vec<(String, Vec<Stack>)>> = std::sync::Mutex::new(Vec::new());
    if let Some(when) = when {
        let mut stacks = Vec::new();
        walk(|_| (), |s| stacks.push(s));
        KEPT.lock().unwrap_or_else(|e| e.into_inner()).push((when, stacks));
        return;
    }
    let kept = std::mem::take(&mut *KEPT.lock().unwrap_or_else(|e| e.into_inner()));
    for (i, (when, stacks)) in kept.iter().enumerate() {
        eprintln!("clancy: {when}: stacks of {} threads", stacks.len());
        let before = i.checked_sub(1).map(|b| &kept[b].1[..]).unwrap_or_default();
        let (same, moved): (Vec<_>, Vec<_>) = stacks.iter().partition(|s| stands(s, before));
        moved.into_iter().for_each(print);
        if !same.is_empty() {
            let ids: Vec<String> = same.iter().map(|s| s.id.to_string()).collect();
            eprintln!("  as before: {}", ids.join(" "));
        }
    }
}

/// Whether thread `now` has the very stack it had in the sample `before`.
fn stands(now: &Stack, before: &[Stack]) -> bool {
    before.iter().any(|b| b.id == now.id && b.frames == now.frames)
}

fn print(s: &Stack) {
    eprintln!(
        "  thread {} \"{}\" start {} priority {} (base {})",
        s.id,
        s.name,
        locate(s.start),
        s.priority.0,
        s.priority.1
    );
    for (i, &pc) in s.frames.iter().enumerate() {
        eprintln!("    #{i:<2} {}", locate(pc as usize));
    }
}

/// Says how many other threads there are, then gives `each` the stack of
/// every one that still is, as it is taken. Each thread is suspended only
/// while its context is read and its stack copied into a buffer allocated
/// beforehand (it may hold the heap lock). One at a time: two at once could
/// suspend each other. After two seconds it goes on all the same (the one
/// before may have ended with its thread).
fn walk(begin: impl FnOnce(usize), mut each: impl FnMut(Stack)) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = (0..200).find_map(|_| {
        match ONE.try_lock() {
            Ok(one) => Some(one),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
                None
            }
        }
    });
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }
    let mut ids = Vec::new();
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    begin(ids.len());
    for id in ids {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        let (frames, priority) = frames_of(thread);
        each(Stack { id, name: name_of(thread), start: start_of(thread), priority, frames });
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
}

/// Reads `(StackBase, StackLimit)` from a thread's `NT_TIB` (`teb + 8`,
/// `teb + 0x10`) through `ReadProcessMemory`, so an unmapped TEB of an
/// exiting thread fails cleanly instead of faulting inside the stack dumper.
fn read_stack_bounds(teb: *const usize) -> Option<(usize, usize)> {
    if teb.is_null() {
        return None;
    }
    let base_ptr = (teb as usize).checked_add(size_of::<usize>())?;
    let mut bounds = [0usize; 2];
    let mut read = 0usize;
    // SAFETY: reads our own process through the kernel into a stack buffer;
    // fails cleanly with 0 if `teb` was unmapped as the thread exited.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            base_ptr as *const c_void,
            bounds.as_mut_ptr().cast(),
            size_of::<[usize; 2]>(),
            &mut read,
        )
    } != 0;
    (ok && read == size_of::<[usize; 2]>()).then_some((bounds[0], bounds[1]))
}

/// The thread's frames and its current and base scheduling priority (0-31).
fn frames_of(thread: HANDLE) -> (Vec<u64>, (i32, i32)) {
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    // The copy's buffer is made now, before the suspend below (a suspended
    // thread may hold the heap's lock).
    COPY.with(|_| ());
    let mut info: BasicInfo = BasicInfo {
        exit_status: 0,
        teb: std::ptr::null(),
        client_id: [0; 2],
        affinity: 0,
        priority: 0,
        base_priority: 0,
    };
    // SAFETY: writes `info`, whose layout and size are the system's.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadBasicInformation,
            (&raw mut info).cast(),
            size_of::<BasicInfo>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || info.teb.is_null() {
        return (frames, (0, 0));
    }
    // SAFETY: zeroed is a valid CONTEXT.
    let mut context = Aligned(unsafe { std::mem::zeroed() });
    context.0.ContextFlags = CONTEXT_FULL_AMD64;
    // The stack is copied while the thread is suspended and unwound after
    // the resume, in the copy (`unwind_copy`): unwinding the live stack can
    // read pages the thread never committed and fault. The read goes through
    // the kernel, which fails where memory is missing instead of faulting;
    // the buffer was made before the suspend.
    COPY.with(|copy| {
        let mut copy = copy.borrow_mut();
        let mut got = None;
        // SAFETY: suspends, reads and resumes a thread that is not this one;
        // nothing between suspend and resume allocates or takes a lock the
        // thread could hold.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return;
            }
            if GetThreadContext(thread, &mut context.0) != 0
                && let Some((high, low)) = read_stack_bounds(info.teb)
            {
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(COPY_BYTES);
                let mut read = 0usize;
                let ok = rsp >= low
                    && want > 0
                    && ReadProcessMemory(
                        GetCurrentProcess(),
                        rsp as *const c_void,
                        copy.as_mut_ptr().cast(),
                        want,
                        &mut read,
                    ) != 0;
                got = Some(if ok { want } else { read });
            }
            ResumeThread(thread);
        }
        if let Some(len) = got {
            copy[len..].fill(0);
            unwind_copy(context.0, &copy, len, &mut frames);
        }
    });
    (frames, (info.priority, info.base_priority))
}

fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CloseHandle, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
        THREAD_SUSPEND_RESUME, frames_of, read_stack_bounds,
    };
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;



    #[test]
    fn a_thread_that_stands_where_it_was_is_told_apart() {
        let at = |id, frames: &[u64]| super::Stack { id, name: String::new(), start: 0, priority: (0, 0), frames: frames.to_vec() };
        let before = [at(1, &[10, 20]), at(2, &[30])];
        assert!(super::stands(&at(1, &[10, 20]), &before));
        assert!(!super::stands(&at(1, &[11, 20]), &before), "it moved");
        assert!(!super::stands(&at(3, &[30]), &before), "another thread");
        assert!(!super::stands(&at(1, &[10, 20]), &[]), "the first sample");
    }

    #[test]
    fn read_stack_bounds_reads_valid_tib_and_rejects_null() {
        assert_eq!(read_stack_bounds(std::ptr::null()), None);
        assert_eq!(read_stack_bounds(usize::MAX as *const usize), None);

        let tib: [usize; 3] = [0x1111, 0x7fff_0000, 0x7ffe_0000];
        assert_eq!(
            read_stack_bounds(tib.as_ptr()),
            Some((0x7fff_0000, 0x7ffe_0000))
        );
    }

    #[test]
    fn read_stack_bounds_returns_none_for_unmapped_teb() {
        // SAFETY: reserves and commits one inaccessible page for this test,
        // then frees it before returning.
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_NOACCESS,
            )
        };
        assert!(!page.is_null());
        assert_eq!(read_stack_bounds(page.cast()), None);
        // SAFETY: `page` was returned by `VirtualAlloc` above.
        assert_ne!(unsafe { VirtualFree(page, 0, MEM_RELEASE) }, 0);
    }

    #[inline(never)]
    fn grow_stack_and_wait(
        depth: usize,
        tid_tx: &mpsc::Sender<u32>,
        gate: &(Mutex<bool>, Condvar),
    ) {
        let mut buf = [0u8; 4096];
        std::hint::black_box(&mut buf);
        if depth > 0 {
            grow_stack_and_wait(depth - 1, tid_tx, gate);
            return;
        }
        // SAFETY: plain query of the calling thread's id.
        let tid = unsafe { GetCurrentThreadId() };
        tid_tx.send(tid).unwrap();
        let (lock, cv) = gate;
        let mut ready = lock.lock().unwrap();
        while !*ready {
            ready = cv.wait(ready).unwrap();
        }
    }

    #[test]
    fn frames_of_unwinds_live_worker_after_stack_growth_and_survives_exited_thread() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (tid_tx, tid_rx) = mpsc::channel();
        let worker_gate = Arc::clone(&gate);
        let worker = std::thread::spawn(move || {
            grow_stack_and_wait(6, &tid_tx, &worker_gate);
        });

        let tid = tid_rx.recv().unwrap();
        // SAFETY: opens a live worker thread owned by this test.
        let handle = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                tid,
            )
        };
        assert!(!handle.is_null());

        let (frames, _) = frames_of(handle);
        assert!(
            frames.len() >= 2,
            "expected multi-frame unwind after stack growth, got {}",
            frames.len()
        );

        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        worker.join().unwrap();

        let (after_exit, _) = frames_of(handle);
        assert!(after_exit.is_empty());
        // SAFETY: `handle` was opened above.
        unsafe { CloseHandle(handle) };
    }
}
