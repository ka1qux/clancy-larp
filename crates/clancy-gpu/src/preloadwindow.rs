//! A preload run's window, kept minimized (`CLANCY_PRELOAD_WINDOW=minimized`).
//!
//! The title makes and shows its window itself and its swap chain is made from
//! it, so it is never created hidden: it is minimized once the swap chain is
//! made and the title has created its first pipeline ([`minimize`]), from when
//! the workers make the whole list whatever the title does. That alone did not
//! hold: in the first run in the game the window was back in front 5 s later.
//! Neither the title (its one call of `ShowWindow` follows the window's
//! creation) nor the layer had opened it, so it was opened from outside the
//! process, by the player or by another program.
//!
//! So the window answers for itself while the run lasts ([`message`]). Before a
//! minimized window opens, Windows asks it (`WM_QUERYOPEN`), whoever asked for
//! it: the player is let, and from then on the window is theirs; anything else
//! is refused, and said with what is known of who asked. The player is told by
//! what a click on the taskbar or an Alt+Tab leaves: input a moment ago, and the
//! shell or this window in front ([`Facts::player`]). A way of opening it that
//! asks nothing (`SetWindowPlacement`) is undone after it, a few times at most.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The two moments the window may be minimized at ([`minimize`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The swap chain is made on the title's window.
    SwapChain,
    /// The title created its first pipeline: the workers have the whole list.
    HoldBegan,
}

/// Posted to the window to be minimized again on its own thread, outside the
/// message that opened or activated it.
const WM_APP_MINIMIZE: u32 = 0x8000 + 0x4E;
/// How long ago the player's input is at most for what follows to be their doing.
const PLAYER_MS: u32 = 2000;
/// How often the window is minimized again at most: a program that insists is
/// let have it, rather than both going on for the whole run.
const AGAIN_MOST: u32 = 20;
/// The refusals said.
const SAID_MOST: u32 = 8;

/// Not minimized by this run, or no longer kept so.
const FREE: u8 = 0;
/// Asked to be minimized, not so yet.
const ASKED: u8 = 1;
/// Minimized, and kept so.
const KEPT: u8 = 2;

/// The window a run keeps minimized.
struct Window {
    hwnd: AtomicUsize,
    state: AtomicU8,
    again: AtomicU32,
    said: AtomicU32,
}

impl Window {
    const fn new() -> Self {
        Self { hwnd: AtomicUsize::new(0), state: AtomicU8::new(FREE), again: AtomicU32::new(0), said: AtomicU32::new(0) }
    }
}

static WINDOW: Window = Window::new();

/// Minimizes the title's window once its swap chain is made and the title has
/// created its first pipeline, whichever comes last. `SW_MINIMIZE` activates
/// the next window: the title's loses the focus, so the mouse's capture and clip
/// are let go as at an Alt+Tab, and the keyboard goes elsewhere. Nothing but in
/// a preload run that asks for it ([`wanted`]).
pub(crate) fn minimize(step: Step) {
    static SWAP_CHAIN: AtomicBool = AtomicBool::new(false);
    static HOLD: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);
    if !wanted() {
        return;
    }
    match step {
        Step::SwapChain => SWAP_CHAIN.store(true, Ordering::SeqCst),
        Step::HoldBegan => HOLD.store(true, Ordering::SeqCst),
    }
    let hwnd = crate::host::presentation_hwnd() as usize;
    if !SWAP_CHAIN.load(Ordering::SeqCst) || !HOLD.load(Ordering::SeqCst) || hwnd == 0 || DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    WINDOW.hwnd.store(hwnd, Ordering::SeqCst);
    WINDOW.state.store(ASKED, Ordering::SeqCst);
    // SAFETY: posted to the window's own thread; a window gone since makes it fail, harmlessly.
    let posted = unsafe { ShowWindowAsync(HWND(hwnd as *mut _), SW_MINIMIZE) };
    tracing::info!(
        posted = posted.as_bool(),
        "preload: the title's window minimized, and kept so unless the player opens it (CLANCY_PRELOAD_WINDOW=minimized)"
    );
}

/// Whether this is a preload run whose window is kept minimized, read once.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::pipeline::preload_run() && asks_minimized(std::env::var("CLANCY_PRELOAD_WINDOW").ok().as_deref())
    })
}

/// `CLANCY_PRELOAD_WINDOW`'s value: `minimized` (any case, spaces around
/// ignored) minimizes; anything else leaves the window as it is.
fn asks_minimized(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("minimized"))
}

/// Whose window is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Front {
    /// The title's.
    Ours,
    /// The shell's: the taskbar, Alt+Tab's list, the desktop.
    Shell,
    Other,
}

/// What tells the player's doing from a program's, when the window is asked.
#[derive(Clone, Copy, Debug)]
struct Facts {
    /// How long ago the last key or mouse input of the session was.
    input_ms: u32,
    front: Front,
}

impl Facts {
    fn now(hwnd: usize) -> Facts {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: plain queries into our own values.
        unsafe {
            let input_ms = if GetLastInputInfo(&mut last).as_bool() {
                windows_sys::Win32::System::SystemInformation::GetTickCount().wrapping_sub(last.dwTime)
            } else {
                u32::MAX
            };
            let process = |window: HWND| {
                let mut id = 0;
                GetWindowThreadProcessId(window, Some(&mut id));
                id
            };
            let front = GetForegroundWindow();
            let front = if front.0 as usize == hwnd {
                Front::Ours
            } else if !front.is_invalid() && process(front) == process(GetShellWindow()) {
                Front::Shell
            } else {
                Front::Other
            };
            Facts { input_ms, front }
        }
    }

    /// The player did something a moment ago.
    fn recent(self) -> bool {
        self.input_ms <= PLAYER_MS
    }

    /// The player chose this window: not one who types in another program meanwhile.
    fn player(self) -> bool {
        self.recent() && self.front != Front::Other
    }
}

/// What a message of the window comes to ([`act`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Nothing of ours.
    Leave,
    /// It is minimized as asked: kept so from here.
    Kept,
    /// The player opens it: theirs from here.
    Player,
    /// The player chose it, still minimized: opened for them, theirs from here.
    OpenForPlayer,
    /// Not to be opened: the message goes no further.
    Refuse,
    /// Opened or activated without being asked: minimized again.
    Minimize,
}

/// What `message` comes to for a window in `state`.
fn act(state: u8, message: u32, wparam: usize, facts: impl FnOnce() -> Facts) -> Act {
    let by_player = |yes: bool, otherwise: Act| if yes { Act::Player } else { otherwise };
    match message {
        WM_SIZE if wparam == SIZE_MINIMIZED as usize && state == ASKED => Act::Kept,
        _ if state != KEPT => Act::Leave,
        // The window's own command: the taskbar's and Alt+Tab's way, and its menu's.
        WM_SYSCOMMAND if matches!((wparam & 0xFFF0) as u32, SC_RESTORE | SC_MAXIMIZE) => {
            by_player(facts().recent(), Act::Refuse)
        }
        WM_QUERYOPEN => by_player(facts().player(), Act::Refuse),
        WM_SIZE if matches!(wparam as u32, SIZE_RESTORED | SIZE_MAXIMIZED) => by_player(facts().player(), Act::Minimize),
        // Activated while minimized (the high word): the keyboard would go to a window not seen.
        WM_ACTIVATE if wparam & 0xFFFF != 0 && wparam >> 16 & 0xFFFF != 0 => {
            if facts().recent() { Act::OpenForPlayer } else { Act::Minimize }
        }
        _ => Act::Leave,
    }
}

/// A message of a title window, on its own thread, before the title sees it:
/// whether it goes no further (its answer is then 0). Nothing but for the
/// window of a run that keeps it minimized.
pub fn message(hwnd: *mut std::ffi::c_void, message: u32, wparam: usize) -> bool {
    WINDOW.state.load(Ordering::Relaxed) != FREE
        && WINDOW.hwnd.load(Ordering::Relaxed) == hwnd as usize
        && take(&WINDOW, hwnd as usize, message, wparam, || Facts::now(hwnd as usize))
}

/// [`message`] for `window`, with `facts` looked up only where they decide.
fn take(window: &Window, hwnd: usize, message: u32, wparam: usize, facts: impl FnOnce() -> Facts) -> bool {
    let state = window.state.load(Ordering::Relaxed);
    let handle = HWND(hwnd as *mut _);
    if message == WM_APP_MINIMIZE {
        if state == KEPT {
            // SAFETY: the window's own thread.
            let _ = unsafe { ShowWindow(handle, SW_MINIMIZE) };
        }
        return true;
    }
    let mut seen = None;
    let act = act(state, message, wparam, || *seen.insert(facts()));
    match act {
        Act::Leave => false,
        Act::Kept => {
            window.state.store(KEPT, Ordering::Relaxed);
            false
        }
        Act::Player | Act::OpenForPlayer => {
            window.state.store(FREE, Ordering::Relaxed);
            tracing::info!(facts = ?seen, message = name(message), "preload: the player opened the window, it is left to them");
            if act == Act::OpenForPlayer {
                // After this message: Windows is in the middle of activating it.
                // SAFETY: a plain post to the window.
                let _ = unsafe { PostMessageW(Some(handle), WM_SYSCOMMAND, WPARAM(SC_RESTORE as usize), LPARAM(0)) };
            }
            false
        }
        Act::Refuse => {
            say(window, message, seen, "refused");
            true
        }
        Act::Minimize => {
            if window.again.fetch_add(1, Ordering::Relaxed) >= AGAIN_MOST {
                window.state.store(FREE, Ordering::Relaxed);
                tracing::warn!(times = AGAIN_MOST, "preload: the window keeps being opened from outside, it is left open");
                return false;
            }
            say(window, message, seen, "minimized again");
            // SAFETY: a plain post to the window.
            let _ = unsafe { PostMessageW(Some(handle), WM_APP_MINIMIZE, WPARAM(0), LPARAM(0)) };
            false
        }
    }
}

fn name(message: u32) -> &'static str {
    match message {
        WM_SYSCOMMAND => "WM_SYSCOMMAND (restore)",
        WM_QUERYOPEN => "WM_QUERYOPEN",
        WM_SIZE => "WM_SIZE (opened unasked)",
        WM_ACTIVATE => "WM_ACTIVATE (minimized)",
        _ => "?",
    }
}

/// Says that something other than the player opens the window, and what is known
/// of it: the program in front, and whether the call came from this process (its
/// modules on the stack) or from outside it (none but the system's).
fn say(window: &Window, message: u32, facts: Option<Facts>, done: &'static str) {
    if window.said.fetch_add(1, Ordering::Relaxed) >= SAID_MOST {
        return;
    }
    tracing::info!(
        message = name(message),
        ?facts,
        front = front_program(),
        callers = callers(),
        "preload: something other than the player opens the window: {done} (first {SAID_MOST} said)"
    );
}

/// The program whose window is in front.
fn front_program() -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let mut path = [0u16; 260];
    let mut len = path.len() as u32;
    // SAFETY: queries into our own values; the handle opened is closed.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut id));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return "?".to_owned();
        }
        let known = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if known == 0 {
            return "?".to_owned();
        }
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit('\\').next().unwrap_or(&path).to_owned()
}

/// The modules on this thread's stack, innermost first, each once.
fn callers() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 62];
    // SAFETY: as many frames as the buffer has.
    let n = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    let mut modules: Vec<String> = Vec::new();
    for frame in &frames[..usize::from(n)] {
        let at = crate::pipeline::module_offset(*frame as usize);
        let module = at.split('+').next().unwrap_or(&at).to_owned();
        if !modules.contains(&module) {
            modules.push(module);
        }
    }
    modules.join(" < ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAY: Facts = Facts { input_ms: 60_000, front: Front::Other };
    /// The player types in another program.
    const ELSEWHERE: Facts = Facts { input_ms: 10, front: Front::Other };
    const TASKBAR: Facts = Facts { input_ms: 10, front: Front::Shell };
    const CHOSEN: Facts = Facts { input_ms: 10, front: Front::Ours };

    fn kept(message: u32, wparam: u32, facts: Facts) -> Act {
        act(KEPT, message, wparam as usize, || facts)
    }

    #[test]
    fn only_minimized_minimizes_the_preload_window() {
        for v in ["minimized", " Minimized ", "MINIMIZED"] {
            assert!(asks_minimized(Some(v)), "{v:?}");
        }
        for v in [None, Some(""), Some("hidden"), Some("1"), Some("shown")] {
            assert!(!asks_minimized(v), "{v:?}");
        }
    }

    #[test]
    fn only_the_player_opens_it() {
        for facts in [AWAY, ELSEWHERE] {
            assert_eq!(kept(WM_QUERYOPEN, 0, facts), Act::Refuse, "{facts:?}");
            assert_eq!(kept(WM_SIZE, SIZE_RESTORED, facts), Act::Minimize, "{facts:?}");
            assert_eq!(kept(WM_SIZE, SIZE_MAXIMIZED, facts), Act::Minimize, "{facts:?}");
        }
        for facts in [TASKBAR, CHOSEN] {
            assert_eq!(kept(WM_QUERYOPEN, 0, facts), Act::Player, "{facts:?}");
            assert_eq!(kept(WM_SIZE, SIZE_RESTORED, facts), Act::Player, "{facts:?}");
        }
        // Its own command (the low four bits are the system's).
        for command in [SC_RESTORE, SC_RESTORE | 2, SC_MAXIMIZE] {
            assert_eq!(kept(WM_SYSCOMMAND, command, AWAY), Act::Refuse);
            assert_eq!(kept(WM_SYSCOMMAND, command, TASKBAR), Act::Player);
        }
        // Activated while minimized: by nobody, the focus is given back; by the player, opened.
        let minimized_active = 1 << 16 | WA_ACTIVE;
        assert_eq!(kept(WM_ACTIVATE, minimized_active, AWAY), Act::Minimize);
        assert_eq!(kept(WM_ACTIVATE, minimized_active, CHOSEN), Act::OpenForPlayer);
    }

    #[test]
    fn nothing_else_is_touched() {
        let never = || -> Facts { panic!("looked up for nothing") };
        for (message, wparam) in [
            (WM_SYSCOMMAND, SC_CLOSE),
            (WM_SYSCOMMAND, SC_MINIMIZE),
            (WM_SIZE, SIZE_MINIMIZED),
            (WM_ACTIVATE, WA_ACTIVE),
            (WM_ACTIVATE, 1 << 16),
            (WM_PAINT, 0),
        ] {
            assert_eq!(act(KEPT, message, wparam as usize, never), Act::Leave, "{message:#x} {wparam:#x}");
        }
        // Before it is minimized, and once it is the player's.
        for state in [FREE, ASKED] {
            for message in [WM_QUERYOPEN, WM_ACTIVATE, WM_SYSCOMMAND] {
                assert_eq!(act(state, message, SC_RESTORE as usize, never), Act::Leave);
            }
            assert_eq!(act(state, WM_SIZE, SIZE_RESTORED as usize, never), Act::Leave);
        }
        assert_eq!(act(ASKED, WM_SIZE, SIZE_MINIMIZED as usize, never), Act::Kept);
        assert_eq!(act(FREE, WM_SIZE, SIZE_MINIMIZED as usize, never), Act::Leave);
    }

    /// Windows' own part, on a real window that is never activated: it asks before `ShowWindow`
    /// opens a minimized window, and takes no for an answer; `SetWindowPlacement`'s way is undone.
    #[test]
    fn a_real_window_stays_minimized_until_the_player_opens_it() {
        use std::sync::Mutex;
        static TEST: Window = Window::new();
        static FACTS: Mutex<Facts> = Mutex::new(AWAY);
        unsafe extern "system" fn proc(
            hwnd: HWND,
            message: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            let facts = *FACTS.lock().unwrap_or_else(|e| e.into_inner());
            if take(&TEST, hwnd.0 as usize, message, wparam.0, || facts) {
                return windows::Win32::Foundation::LRESULT(0);
            }
            // SAFETY: the system's default for the test's own window.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // SAFETY: a class and a window of this test's thread, destroyed at its end.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                lpszClassName: windows::core::w!("clancy-test-preload-window"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.lpszClassName,
                windows::core::w!("clancy test"),
                WS_OVERLAPPEDWINDOW,
                -4000,
                -4000,
                120,
                90,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let pump = || {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            };
            let iconic = || IsIconic(hwnd).as_bool();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            TEST.state.store(ASKED, Ordering::Relaxed);
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            assert!(iconic());
            assert_eq!(TEST.state.load(Ordering::Relaxed), KEPT);
            // A program opens it.
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            assert!(iconic(), "ShowWindow opened it");
            SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_RESTORE as usize)), Some(LPARAM(0)));
            assert!(iconic(), "SC_RESTORE opened it");
            let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            GetWindowPlacement(hwnd, &mut placement).unwrap();
            placement.showCmd = SW_SHOWNOACTIVATE.0 as u32;
            let _ = SetWindowPlacement(hwnd, &placement);
            pump();
            assert!(iconic(), "SetWindowPlacement opened it for good");
            // The player does, and it stays theirs.
            *FACTS.lock().unwrap() = TASKBAR;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            assert!(!iconic());
            *FACTS.lock().unwrap() = AWAY;
            pump();
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            pump();
            assert!(!iconic());
            let _ = DestroyWindow(hwnd);
        }
    }
}
