//! The launcher's window not opened. OpenGL is tried first; where the driver gives none (an old
//! driver, Windows' basic display driver, a remote desktop, a virtual machine), Direct3D 12 is
//! tried next. Where neither opens, what was tried goes to `logs\launcher-crash.log` and Windows
//! says so in a message box, with the log's path: the launcher has no console, and before this
//! it closed with no word.

use std::path::Path;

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
    use std::io::Write;
    let _ = std::fs::create_dir_all(logs);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(logs.join("launcher.log")) {
        let _ = write!(f, "{} the window could not open with {}: {error}\r\n", crate::paths::stamp_now(), name(renderer));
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
    fn a_failed_renderer_is_kept_in_the_log() {
        let dir = std::env::temp_dir().join(format!("clancy-startfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        note_tried(&dir, eframe::Renderer::Glow, "Glutin error: not found");
        let text = std::fs::read_to_string(dir.join("launcher.log")).unwrap();
        assert!(text.ends_with(" the window could not open with OpenGL: Glutin error: not found\r\n"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
