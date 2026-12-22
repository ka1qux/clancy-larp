//! The launcher's window not opened. OpenGL is tried first; where the driver gives none (an old
//! driver, Windows' basic display driver, a remote desktop, a virtual machine), Direct3D 12 is
//! tried next. Where neither opens, what was tried goes to `logs\launcher-crash.log` and Windows
//! says so in a message box, with the log's path: the launcher has no console, and before this
//! it closed with no word.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// A try at drawing the window: the frames it began (counted to 2: the first was drawn when the
/// second begins), whether it runs, its panic as the hook said it (where in the source too), and
/// where to say that it drew, after a try that failed.
struct Try {
    frames: AtomicU32,
    trying: AtomicBool,
    panic: Mutex<Option<String>>,
    opened: Mutex<Option<(PathBuf, eframe::Renderer)>>,
}

impl Try {
    const fn new() -> Self {
        Self { frames: AtomicU32::new(0), trying: AtomicBool::new(false), panic: Mutex::new(None), opened: Mutex::new(None) }
    }

    fn begin(&self, after: Option<(PathBuf, eframe::Renderer)>) {
        self.frames.store(0, Relaxed);
        *self.panic.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        *self.opened.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = after;
        self.trying.store(true, Relaxed);
    }

    fn end(&self) {
        self.trying.store(false, Relaxed);
    }

    fn frame(&self) {
        if self.frames.load(Relaxed) >= 2 {
            return;
        }
        if self.frames.fetch_add(1, Relaxed) + 1 == 2
            && let Some((logs, renderer)) = self.opened.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
        {
            note_line(&logs, &format!("the window opened with {} and drew", name(renderer)));
        }
    }

    fn drawn(&self) -> bool {
        self.frames.load(Relaxed) >= 2
    }

    fn opening(&self) -> bool {
        self.trying.load(Relaxed) && !self.drawn()
    }

    fn keep_panic(&self, said: &str) {
        let line = said.split_whitespace().collect::<Vec<_>>().join(" ");
        *self.panic.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(line);
    }

    fn take_panic(&self) -> Option<String> {
        self.panic.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }
}

/// The launcher's tries, one at a time.
static TRY: Try = Try::new();

/// A try begins: no frame yet, and `after` (the log's folder and this renderer) where one failed
/// before it.
pub fn begin(after: Option<(PathBuf, eframe::Renderer)>) {
    TRY.begin(after);
}

/// The try ended (`run_native` came back, or unwound).
pub fn end() {
    TRY.end();
}

/// A frame of the window begins (the start of `App::ui`); at the second, the first was drawn,
/// and a try after one that failed says so in `logs\launcher.log`.
pub fn frame() {
    TRY.frame();
}

/// Whether this try's window drew a frame: from then on it is not tried again.
pub fn drawn() -> bool {
    TRY.drawn()
}

/// Whether a try runs and has drawn nothing: a panic now is the renderer's, kept for its line.
pub fn opening() -> bool {
    TRY.opening()
}

/// The panic hook's words for this try's panic (one line).
pub fn keep_panic(said: &str) {
    TRY.keep_panic(said);
}

/// This try's panic as the hook said it, if it did.
pub fn take_panic() -> Option<String> {
    TRY.take_panic()
}

/// Direct3D 12's settings: its backend only, Windows' own shader compiler (FXC, `d3dcompiler_47`;
/// never `dxcompiler.dll`, which would be looked for beside the launcher and on the PATH), the
/// card that spends least (the launcher needs no more; a laptop's own graphics, not the other
/// card woken), and nothing taken from `WGPU_*` variables.
pub fn direct3d() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
    let mut setup = WgpuSetup::without_display_handle();
    if let WgpuSetup::CreateNew(new) = &mut setup {
        new.instance_descriptor.backends = wgpu::Backends::DX12;
        new.instance_descriptor.flags = wgpu::InstanceFlags::from_build_config();
        new.instance_descriptor.backend_options = wgpu::BackendOptions {
            dx12: wgpu::Dx12BackendOptions { shader_compiler: wgpu::Dx12Compiler::Fxc, ..Default::default() },
            ..Default::default()
        };
        new.power_preference = wgpu::PowerPreference::LowPower;
    }
    WgpuConfiguration { wgpu_setup: setup, ..Default::default() }
}

/// Direct3D's libraries loaded from Windows' own folder before Direct3D 12 is tried: asked for by
/// name later, the ones loaded are taken, and none of the same name beside the launcher is.
pub fn system_d3d() {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    for name in ["dxgi.dll", "d3d12.dll", "dcomp.dll", "d3dcompiler_47.dll"] {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a name ending in a NUL; the library stays loaded for the process.
        unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }
}

/// The ways the window can be drawn, in the order they are tried: `--renderer opengl` or
/// `--renderer d3d12` tries only that one (to see one work, or the message when it fails).
pub fn renderers(args: &[String]) -> Vec<eframe::Renderer> {
    let asked = args.iter().position(|a| a == "--renderer").and_then(|i| args.get(i + 1));
    match asked.map(String::as_str) {
        Some("opengl") => vec![eframe::Renderer::Glow],
        Some("d3d12") => vec![eframe::Renderer::Wgpu],
        _ => vec![eframe::Renderer::Glow, eframe::Renderer::Wgpu],
    }
}

/// How a renderer is named in the log and the message.
pub fn name(renderer: eframe::Renderer) -> &'static str {
    match renderer {
        eframe::Renderer::Glow => "OpenGL",
        eframe::Renderer::Wgpu => "Direct3D 12",
    }
}

/// The renderer that failed, kept in `logs\launcher.log` before the next is tried (it is the
/// next one that may open, and then nothing else would tell why the first did not).
pub fn note_tried(logs: &Path, renderer: eframe::Renderer, error: &str) {
    note_line(logs, &format!("the window could not open with {}: {error}", name(renderer)));
}

/// A line of `logs\launcher.log`, with its time.
fn note_line(logs: &Path, what: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(logs);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(logs.join("launcher.log")) {
        let _ = write!(f, "{} {what}\r\n", crate::paths::stamp_now());
    }
}

/// What a panic said, for the log.
pub fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    let said = panic.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| panic.downcast_ref::<String>().cloned());
    format!("panicked: {}", said.unwrap_or_else(|| "no message".to_owned()))
}

/// The log of a launcher whose window opened with none: the version, when, the graphics cards
/// Windows lists and each renderer's error.
pub fn report(version: &str, when: &str, cards: &[String], failed: &[(eframe::Renderer, String)]) -> String {
    let mut text = format!("Clancy launcher {version} could not open its window at {when}\r\n");
    let cards = if cards.is_empty() { "none listed".to_owned() } else { cards.join(", ") };
    text.push_str(&format!("Graphics: {cards}\r\n"));
    for (renderer, error) in failed {
        text.push_str(&format!("{}: {error}\r\n", name(*renderer)));
    }
    text
}

/// The message box's text in the launcher's language: what to do, the log's path and each
/// renderer's error in brief.
pub fn message(lang: crate::texts::Lang, log: &Path, failed: &[(eframe::Renderer, String)]) -> String {
    let mut text = crate::texts::fmt(crate::texts::text(lang, "start_failed"), &[&log.display().to_string()]);
    for (renderer, error) in failed {
        text.push_str(&format!("\n\n{}: {}", name(*renderer), brief(error)));
    }
    text
}

/// An error without the values between braces (a driver's whole configuration, in OpenGL's) and
/// cut at 200 characters: the log keeps it whole.
fn brief(error: &str) -> String {
    let mut out = String::with_capacity(error.len());
    let mut depth = 0_usize;
    for c in error.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out.replace(" .", ".").replace("  ", " ");
    match out.char_indices().nth(200) {
        Some((at, _)) => format!("{}...", &out[..at]),
        None => out,
    }
}

/// The log written and the message shown; where the log cannot be written, the message says
/// so by its path all the same (the folder read-only is one cause the player can see).
pub fn tell(logs: &Path, lang: crate::texts::Lang, failed: &[(eframe::Renderer, String)]) {
    let log = logs.join("launcher-crash.log");
    let text = report(env!("CARGO_PKG_VERSION"), &crate::paths::stamp_now(), &crate::system::card_names(), failed);
    let _ = std::fs::create_dir_all(logs);
    let _ = std::fs::write(&log, text);
    show(&message(lang, &log, failed));
}

/// A Windows message box with an error's icon, over no window.
fn show(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (body, title) = (wide(text), wide("Clancy"));
    // SAFETY: two strings ending in a NUL, alive for the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn opengl_is_tried_first_then_direct3d() {
        assert_eq!(renderers(&args(&[])), [eframe::Renderer::Glow, eframe::Renderer::Wgpu]);
        assert_eq!(renderers(&args(&["--page", "1"])), [eframe::Renderer::Glow, eframe::Renderer::Wgpu]);
        assert_eq!(renderers(&args(&["--renderer", "opengl"])), [eframe::Renderer::Glow]);
        assert_eq!(renderers(&args(&["--renderer", "d3d12"])), [eframe::Renderer::Wgpu]);
        assert_eq!(renderers(&args(&["--renderer", "other"])), [eframe::Renderer::Glow, eframe::Renderer::Wgpu]);
    }

    #[test]
    fn the_report_and_the_message_carry_every_error() {
        let failed = vec![
            (eframe::Renderer::Glow, "Glutin error: not found".to_owned()),
            (eframe::Renderer::Wgpu, "no suitable adapter".to_owned()),
        ];
        let text = report("2.0.0", "2026-12-21 10:00:00", &["Microsoft Basic Display Adapter".to_owned()], &failed);
        assert_eq!(
            text,
            "Clancy launcher 2.0.0 could not open its window at 2026-12-21 10:00:00\r\nGraphics: Microsoft Basic Display Adapter\r\nOpenGL: Glutin error: not found\r\nDirect3D 12: no suitable adapter\r\n"
        );
        assert!(report("2.0.0", "now", &[], &failed).contains("Graphics: none listed\r\n"));
        let log = Path::new(r"C:\Clancy\logs\launcher-crash.log");
        for lang in crate::texts::Lang::ALL {
            let shown = message(lang, log, &failed);
            assert!(shown.contains(r"C:\Clancy\logs\launcher-crash.log"), "{lang:?}: {shown}");
            assert!(shown.ends_with("\n\nOpenGL: Glutin error: not found\n\nDirect3D 12: no suitable adapter"), "{lang:?}");
        }
    }

    #[test]
    fn an_error_is_told_in_brief() {
        let glutin = "Found no glutin configs matching the template: ConfigTemplate { color_buffer_type: Rgb { r_size: 8, g_size: 8 }, alpha_size: 8 }. Error: not found";
        assert_eq!(brief(glutin), "Found no glutin configs matching the template: ConfigTemplate. Error: not found");
        assert_eq!(brief("no suitable adapter"), "no suitable adapter");
        let long = "x".repeat(300);
        assert_eq!(brief(&long), format!("{}...", "x".repeat(200)));
        assert_eq!(brief(&"é".repeat(250)).chars().count(), 203);
    }

    #[test]
    fn a_panic_reads_as_its_message() {
        assert_eq!(panic_text(&"no context"), "panicked: no context");
        assert_eq!(panic_text(&String::from("shader")), "panicked: shader");
        assert_eq!(panic_text(&5_u8), "panicked: no message");
    }

    #[test]
    fn a_try_counts_as_drawn_from_its_second_frame_and_says_so_after_a_failed_one() {
        let dir = std::env::temp_dir().join(format!("clancy-startfail-frames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = Try::new();
        t.begin(None);
        assert!(t.opening() && !t.drawn());
        t.frame();
        assert!(t.opening() && !t.drawn(), "the first frame is not drawn until the second begins");
        t.frame();
        assert!(t.drawn() && !t.opening());
        t.end();
        assert!(!t.opening());
        // A new try counts again; after a failed one its drawing is in the log, once.
        t.begin(Some((dir.clone(), eframe::Renderer::Wgpu)));
        assert!(!t.drawn());
        t.keep_panic("panicked at src/x.rs:1:2:\nno context");
        for _ in 0..5 {
            t.frame();
        }
        t.end();
        assert_eq!(t.take_panic().as_deref(), Some("panicked at src/x.rs:1:2: no context"));
        assert_eq!(t.take_panic(), None);
        let text = std::fs::read_to_string(dir.join("launcher.log")).unwrap();
        assert_eq!(text.matches("the window opened with Direct3D 12 and drew").count(), 1, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn direct3d_takes_windows_compiler_and_the_card_that_spends_least() {
        let config = direct3d();
        let eframe::egui_wgpu::WgpuSetup::CreateNew(new) = &config.wgpu_setup else { panic!("not a new setup") };
        assert_eq!(new.instance_descriptor.backends, wgpu::Backends::DX12);
        assert!(matches!(new.instance_descriptor.backend_options.dx12.shader_compiler, wgpu::Dx12Compiler::Fxc));
        assert_eq!(new.power_preference, wgpu::PowerPreference::LowPower);
    }

    #[test]
    fn a_failed_renderer_is_kept_in_the_log() {
        let dir = std::env::temp_dir().join(format!("clancy-startfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        note_tried(&dir, eframe::Renderer::Glow, "Glutin error: not found");
        let text = std::fs::read_to_string(dir.join("launcher.log")).unwrap();
        assert!(text.ends_with(" the window could not open with OpenGL: Glutin error: not found\r\n"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
