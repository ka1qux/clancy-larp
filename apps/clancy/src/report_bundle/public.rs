//! The text everybody will read (the issue's title and body, and the zip's
//! `summary.md`), made of known fields only: each is taken apart and
//! written again from its numbers, from words of a list here, or from a
//! pattern of a line whose words are the runtime's own. Free text (a
//! file's name, a system's message, a panic's own words) is never copied:
//! it is said to be in the zip. What is not known here is left out, not
//! cleaned.

use super::crashlog::{self, Entry, Place};
use super::session::Problem;

/// The most frames of a crash quoted.
const FRAMES: usize = 12;

/// The beginnings of the runtime's failures and log lines that may be
/// quoted: `{n}` is a number, `{x}` a hexadecimal one, `{t}` a symbol's
/// name. A line is quoted as far as its pattern goes, the longest first.
const BEGINNINGS: &[&str] = &[
    "host GPU failure",
    "host GPU device removed",
    "host GPU device removed after {n} submissions sent ahead of {n} lists",
    "host GPU device removed after a submission of {n} lists",
    "host GPU device removed while a host submission waited for the card",
    "host GPU device removed: the card stood still {n} ms",
    "a host command list did not reset",
    "a host command list did not close",
    "a placed buffer's creation on a removed device",
    "a placed texture's creation on a removed device",
    "a submission sent ahead could not be followed by a signal",
    "the sends to the graphics queue could not be followed by a signal",
    "no list for the copy queue; device removed",
    "no host list for the mip handles' copies; device removed",
    "pipelines: the driver's compiler crashed {n} times in this run",
    "the driver's compiler crashed making a pipeline",
    "out of memory: an allocation of {n} bytes was refused",
    "unimplemented import {t}!{t} called",
    "host abort (the process exits with code {n})",
    "copies back",
    "landing at the removal, submission {n} (graphics queue, fence {n}), list {n} ({n} of {n} as they run)",
    "landing at the removal, submission {n} (compute queue, fence {n}), list {n} ({n} of {n} as they run)",
    "landing at the removal: {n} flights",
    "in the line at the removal, submission {n} (graphics queue, fence {n}), list {n} ({n} of {n} as they run)",
    "in the line at the removal, submission {n} (compute queue, fence {n}), list {n} ({n} of {n} as they run)",
    "in the line at the removal: {n} flights",
    "device removal: the submitting thread was between submissions",
    "device removal: the submitting thread was preparing a submission",
    "device removal with a short GPU timeout (TdrDelay)",
    "host buffers: no buffer in the card's memory that the CPU maps",
    "host buffers: no shared buffer",
    "host buffers: no GPU-owned title buffer",
    "hitch: a frame of {n} ms where the {n} before ran at {n}.{n} ms (median); the card's memory {n} of {n} MB",
    "host ray tracing: no buffer",
    "host ray tracing: a dispatch over structures nothing has built is dropped",
    "host ray tracing: a structure's host size is larger than the range the title gave it",
    "title memory read inside a buffer the GPU owns",
    "memory the GPU owns: windows of title memory already over a buffer when it was taken",
    "indirect execution: dropped",
    "queues: a wait for a memory value was not met at a present",
    "queues: a queue still held a submission at a present",
    "stall: no frame begun for {n} s (frame {n})",
    "stall: no frame for a while",
    "card stall: the title's watchdog was fed while the card stood still",
    "card wait: not ended after {n} s",
    "card wait: ended after all",
    "swap chain: Present did not plainly succeed",
    "swap chain: SetColorSpace1(HDR10) failed; presenting SDR",
    "no host texture",
    "alias pool: a heap made past the card's budget",
    "objects let go wait for a list live long ago",
    "streamed memory: the title's budget of {n} MB was asked for at launch",
    "session watch: frames wait for the GPU {n}.{n} ms in the world this minute",
    "pipeline: not made, the driver's compiler crashed on it before",
    "XeSS frame generation",
    "physical pages: committing failed",
    "unimplemented import: called",
    "host DLL: outside the host policy, refused",
    "host pads: from XInput",
];

/// Pieces quoted wherever they stand in a failure's line.
const PIECES: &[&str] = &[
    "page fault at {x}",
    "found by a placed buffer's creation",
    "found by a placed texture's creation",
    "found by a compute pipeline's creation",
    "found by a graphics pipeline's creation",
    "no breadcrumbs: device-removed data is off",
    "the PC's commit limit was reached",
    "commit in use {n} MB of a limit of {n} MB",
    "this process {n} MB",
];

/// The standard library's own panics, and ours to it.
const PANICS: &[&str] = &[
    "index out of bounds: the len is {n} but the index is {n}",
    "range end index {n} out of range for slice of length {n}",
    "range start index {n} out of range for slice of length {n}",
    "slice index starts at {n} but ends at {n}",
    "called `Option::unwrap()` on a `None` value",
    "called `Result::unwrap()` on an `Err` value",
    "attempt to add with overflow",
    "attempt to subtract with overflow",
    "attempt to multiply with overflow",
    "attempt to divide by zero",
    "internal error: entered unreachable code",
    "not implemented",
    "assertion failed",
    "assertion `left == right` failed",
    "capacity overflow",
    "panic in a function that cannot unwind",
    "panic in a destructor during cleanup",
    "RefCell already borrowed",
    "RefCell already mutably borrowed",
];

/// What an access violation found ([`clancy_loader`]'s words).
const FOUND_THERE: [&str; 11] = [
    "nothing mapped there", "outside the address space", "reserved, never committed", "a guard page", "no access", "read-only",
    "read-write", "copy-on-write", "execute-only", "read-execute", "read-write-execute",
];

/// Words of the names of cards and processors; a word with a digit in it
/// (`7600`, `i7-12700H`) is a model's number.
const HARDWARE_WORDS: [&str; 50] = [
    "AMD", "ATI", "Radeon", "RX", "XT", "XTX", "GRE", "Vega", "Pro", "Graphics", "Ryzen", "Threadripper", "EPYC", "Athlon", "FX",
    "NVIDIA", "GeForce", "RTX", "GTX", "Quadro", "TITAN", "Ti", "SUPER", "Laptop", "GPU", "Mobile", "Max-Q", "Intel", "Intel(R)",
    "Core", "Core(TM)", "Xeon", "Xeon(R)", "Pentium", "Celeron", "Arc", "Arc(TM)", "Iris", "UHD", "Xe", "Ultra", "CPU",
    "Processor", "with", "Radeon(TM)", "Six-Core", "Eight-Core", "PRO", "AI", "HX",
];

/// How far `pattern` matches the beginning of `text`, whole.
fn matched(pattern: &str, text: &str) -> Option<usize> {
    let mut at = 0;
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let kind = rest.as_bytes()[open + 1];
        at += text[at..].starts_with(&rest[..open]).then_some(open)?;
        let from = if kind == b'x' { at + text[at..].starts_with("0x").then_some(2)? } else { at };
        let takes = |b: &u8| match kind {
            b'n' => b.is_ascii_digit(),
            b'x' => b.is_ascii_hexdigit(),
            _ => b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'?' | b'@' | b'$' | b'-'),
        };
        let len = text.as_bytes()[from..].iter().take_while(|b| takes(b)).count();
        if len == 0 || len > 96 {
            return None;
        }
        at = from + len;
        rest = &rest[open + 3..];
    }
    text[at..].starts_with(rest).then_some(at + rest.len())
}

/// The longest of `patterns` that `text` starts with, as `text` has it.
fn known_beginning<'a>(patterns: &[&str], text: &'a str) -> Option<&'a str> {
    patterns.iter().filter_map(|p| matched(p, text)).max().map(|n| &text[..n])
}

/// A failure's or a log line's message as it may be quoted: its known
/// beginning and the known pieces after it.
fn message(text: &str) -> Option<String> {
    // (Said twice by a caller that names it again.)
    let mut text = text.trim_start();
    while let Some(rest) = text.strip_prefix("host GPU failure: ") {
        if known_beginning(BEGINNINGS, rest).is_none() {
            break;
        }
        text = rest;
    }
    let start = known_beginning(BEGINNINGS, text)?;
    let mut out = start.to_owned();
    let rest = &text[start.len()..];
    for piece in PIECES {
        let found = rest.char_indices().find_map(|(i, _)| matched(piece, &rest[i..]).map(|n| &rest[i..i + n]));
        if let Some(found) = found {
            out.push_str("; ");
            out.push_str(found);
        }
    }
    Some(out)
}

/// The number written right before `after` in `text`.
fn number_before(text: &str, after: &str) -> Option<u64> {
    let end = text.find(after)?;
    let digits = text[..end].bytes().rev().take_while(u8::is_ascii_digit).count();
    text[end - digits..end].parse().ok()
}

/// The version (digits and dots) written right after `before` in `text`.
fn version_after<'a>(text: &'a str, before: &str) -> Option<&'a str> {
    let from = text.find(before)? + before.len();
    let len = text.as_bytes()[from..].iter().take_while(|b| b.is_ascii_digit() || **b == b'.').count();
    let version = text[from..from + len].trim_end_matches('.');
    (!version.is_empty() && version.len() <= 24).then_some(version)
}

/// A build's name (`v1.9.7-amd`): `v`, numbers, and a word of a few letters.
pub(crate) fn build(name: &str) -> Option<String> {
    let name = name.trim();
    let rest = name.strip_prefix('v')?;
    let (number, flavor) = rest.split_once('-').map_or((rest, None), |(n, f)| (n, Some(f)));
    let numbered = !number.is_empty() && number.len() <= 16 && number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let flavored = flavor.is_none_or(|f| matches!(f, "amd" | "nvidia" | "intel" | "diag" | "test" | "dev" | "native") || is_rc(f));
    (numbered && flavored).then(|| name.to_owned())
}

fn is_rc(f: &str) -> bool {
    f.strip_prefix("rc").or_else(|| f.strip_prefix("beta")).is_some_and(|n| n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

/// `build v1.9.1 (Clancy), commit 0d66ded8f507` as the build and commit.
pub(crate) fn clancy(line: &str) -> Option<String> {
    let name = build(line.strip_prefix("build ").unwrap_or(line).split([' ', ',']).next()?)?;
    let commit = line.split_once("commit ").map(|(_, c)| c.trim()).filter(|c| (7..=40).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit()));
    Some(commit.map_or(name.clone(), |c| format!("{name}, commit {c}")))
}

/// The game's build (its hash's first digits) and the console it runs as.
pub(crate) fn game(build: Option<&str>, console: Option<&str>) -> Option<String> {
    let hash = build.and_then(|b| {
        let from = b.find('(')? + 1;
        let hash = b.get(from..from + 16)?;
        hash.bytes().all(|c| c.is_ascii_hexdigit()).then(|| if hash == "b99f876b74d4a77f" { "1.0.2.1".to_owned() } else { format!("build {hash}") })
    });
    let console = console.and_then(|c| ["Xbox Series X", "Xbox Series S", "Xbox One X", "Xbox One S", "Xbox One"].into_iter().find(|k| c.trim() == *k));
    match (hash, console) {
        (Some(h), Some(c)) => Some(format!("{h}, as {c}")),
        (Some(h), None) => Some(h),
        (None, c) => c.map(str::to_owned),
    }
}

/// The words of a card's or a processor's name that are known.
fn hardware(name: &str) -> Option<String> {
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| {
            let plain = w.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'(' | b')'));
            HARDWARE_WORDS.contains(w) || (plain && w.len() <= 12 && w.bytes().any(|b| b.is_ascii_digit()))
        })
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The card's line: its name, its driver and its memory.
pub(crate) fn gpu(line: &str) -> Option<String> {
    let mut out = hardware(line.split(" (vendor ").next()?)?;
    if let Some(driver) = version_after(line, "driver ") {
        out.push_str(&format!(", driver {driver}"));
    }
    if let Some(mb) = number_before(line, " MB of its own memory") {
        out.push_str(&format!(", {mb} MB"));
    }
    Some(out)
}

pub(crate) fn cpu(line: &str) -> Option<String> {
    let name = hardware(line.split(',').next()?)?;
    Some(number_before(line, " logical processors").map_or(name.clone(), |n| format!("{name}, {n} threads")))
}

pub(crate) fn memory(line: &str) -> Option<String> {
    let ram = number_before(line, " MB of RAM")?;
    let limit = version_after(line, "commit limit ").and_then(|n| n.parse::<u64>().ok());
    Some(limit.map_or(format!("{ram} MB"), |l| format!("{ram} MB; with the page file {l} MB")))
}

pub(crate) fn windows(line: &str) -> Option<String> {
    let windows = version_after(line, "Windows ").map(|v| {
        version_after(line, " build ").map_or(format!("Windows {v}"), |b| format!("Windows {v} build {b}"))
    });
    match (version_after(line, "Wine "), windows) {
        (Some(wine), Some(w)) => Some(format!("Wine {wine}, shown as {w}")),
        (Some(wine), None) => Some(format!("Wine {wine}")),
        (None, w) => w,
    }
}

/// The first `<width>x<height>` of a line.
pub(crate) fn resolution(line: &str) -> Option<String> {
    line.split(|c: char| !(c.is_ascii_digit() || c == 'x')).find_map(|w| {
        let (a, b) = w.split_once('x')?;
        let side = |s: &str| s.parse::<u32>().ok().filter(|n| (200..=16_384).contains(n));
        Some(format!("{}x{}", side(a)?, side(b)?))
    })
}

/// Modules the public text may name: the game's own and the libraries it
/// ships, Clancy's, Windows', the graphics drivers' and the upscalers' and
/// frame generators', and a few mods seen in many reports. Any other name
/// may be the player's (`MariaJoseMod.asi`): it is written `<module>`.
const KNOWN_MODULES: &[&str] = &[
    "clancy.exe", "clancy-crash-dump.exe", "ntdll.dll", "kernel32.dll", "kernelbase.dll", "user32.dll", "win32u.dll",
    "gdi32.dll", "gdi32full.dll", "combase.dll", "ole32.dll", "rpcrt4.dll", "sechost.dll", "advapi32.dll", "ucrtbase.dll",
    "msvcrt.dll", "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "dbghelp.dll", "winmm.dll", "dxgi.dll",
    "d3d11.dll", "d3d12.dll", "d3d12core.dll", "d3d12sdklayers.dll", "d3dcompiler_47.dll", "dxcompiler.dll", "dxil.dll",
    "dwmapi.dll", "xinput1_4.dll", "hid.dll", "setupapi.dll", "winhttp.dll", "bcrypt.dll", "bcryptprimitives.dll",
    "amdxc64.dll", "amdxx64.dll", "amdenc64.dll", "atidxx64.dll", "nvwgf2umx.dll", "nvgpucomp64.dll", "nvldumdx.dll",
    "nvpresent64.dll", "nvngx.dll", "nvngx_dlss.dll", "nvngx_dlssg.dll", "sl.interposer.dll", "sl.common.dll",
    "sl.dlss.dll", "sl.dlss_g.dll", "sl.reflex.dll", "sl.pcl.dll", "libxess.dll", "libxess_fg.dll", "libxell.dll",
    "amd_fidelityfx_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_loader_xbox.dll", "xboxbvhbuilder.dll", "bink2scarlett.dll",
    "libhttpclient.gdk.dll", "rtsshooks64.dll", "gameoverlayrenderer64.dll", "vise-menu.asi", "xefgunlock.asi",
    "mfgunlocker.asi", "mfgunlocker.dll", "optiscaler.asi", "nvapi64.dll", "igxelpicd64.dll", "igd12umd64.dll",
];

/// A place in code as the public text has it: a module's name only when it
/// is a known one ([`KNOWN_MODULES`], the game's copy), else `<module>`.
pub(crate) fn place(place: &Place) -> String {
    let known = place.module.as_deref().is_none_or(|m| {
        let m = m.to_ascii_lowercase();
        KNOWN_MODULES.contains(&m.as_str()) || place.game_build().is_some_and(|b| b.len() == 16 && b.bytes().all(|c| c.is_ascii_hexdigit()))
    });
    if known { place.short() } else { format!("<module>+{:#x}", place.offset) }
}

/// An exception's line: its code, its place, and what an access violation
/// touched.
fn exception(line: &str) -> Option<String> {
    let line = line.trim().trim_start_matches("clancy:").trim_start();
    let kind = ["unhandled exception", "first-chance exception"].into_iter().find(|k| line.starts_with(k))?;
    let one = Entry { when: 0, pid: None, build: None, lines: vec![format!("clancy: {line}")] };
    let code = crashlog::exception_code(&one)?;
    let mut out = format!("{kind} {code:#010x}");
    if let Some(name) = crashlog::code_name(code) {
        out.push_str(&format!(" ({name})"));
    }
    if let Some(at) = crashlog::place(&one) {
        out.push_str(&format!(" at {}", place(&at)));
    }
    for access in ["read", "write", "execute"] {
        let Some((_, detail)) = line.split_once(&format!("({access} ")) else { continue };
        let Some(address) = matched("{x}", detail).map(|n| &detail[..n]) else { continue };
        out.push_str(&format!(": {access} {address}"));
        if let Some(what) = FOUND_THERE.iter().find(|w| detail[address.len()..].strip_prefix(": ").is_some_and(|d| d.starts_with(*w))) {
            out.push_str(&format!(", {what}"));
        }
        break;
    }
    Some(out)
}

/// A panic: where in our source (or the standard library's) it was, and
/// its words when they are the library's own.
fn panic(entry: &Entry) -> String {
    let what = entry.what().replace('\\', "/");
    let source = what.split_once("panicked at ").and_then(|(_, at)| {
        let token = at.split_whitespace().next()?.trim_end_matches(':');
        let from = ["crates/", "apps/", "library/"].iter().filter_map(|p| token.find(p)).min()?;
        let source = &token[from..];
        let plain = source.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.' | b':'));
        (plain && source.contains(".rs:") && source.len() <= 120).then(|| source.to_owned())
    });
    let words = entry.lines.iter().skip(1).map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("");
    let words = known_beginning(PANICS, words).unwrap_or("(its words are in the zip)");
    match source {
        Some(source) => format!("panic at {source}: {words}"),
        None => format!("panic: {words}"),
    }
}

/// The crash's line.
pub(crate) fn head(entry: &Entry) -> String {
    if entry.is_panic() {
        return panic(entry);
    }
    let what = entry.what();
    exception(what).or_else(|| message(what)).unwrap_or_else(|| "a failure this build does not know (its words are in the zip)".to_owned())
}

/// A crash's entry: its line, the fault before it, the code's bytes and its
/// first frames; and how many lines only the zip has.
pub(crate) fn entry(entry: &Entry) -> Vec<String> {
    let mut out = vec![head(entry)];
    let (mut frames, mut left) = (0, 0);
    for line in entry.lines.iter().skip(1) {
        let line = line.trim();
        if let Some(fault) = line.strip_prefix("the fault before it:").and_then(exception) {
            out.push(format!("  the fault before it: {fault}"));
        } else if line == clancy_loader::MEMORY_FAULT {
            out.push(format!("  {line}"));
        } else if let Some(code) = line.strip_prefix("code ").filter(|c| c.split(' ').all(|b| b.len() == 2 && b.bytes().all(|h| h.is_ascii_hexdigit()))) {
            out.push(format!("  code {code}"));
        } else if let Some(at) = line.strip_prefix('#').and_then(|f| crashlog::place_in(f.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start())) {
            frames += 1;
            if frames <= FRAMES {
                out.push(format!("  #{:<2} {}", frames - 1, place(&at)));
            } else {
                left += 1;
            }
        } else if !line.is_empty() {
            left += 1;
        }
    }
    if entry.what().starts_with("host abort") && frames == 0 {
        let places = entry.what().rsplit(": ").next().unwrap_or("").split(" < ").filter_map(crashlog::place_in);
        out.extend(places.take(FRAMES).enumerate().map(|(i, at)| format!("  #{i:<2} {}", place(&at))));
    }
    if left > 0 {
        out.push(format!("  ({left} more lines in the zip's crash-entry.txt)"));
    }
    out
}

/// Whether the crash report found the title's code a few bits off its file,
/// in a page nothing in the process wrote (`clancy_loader::MEMORY_FAULT`).
pub(crate) fn memory_fault(entry: &Entry) -> bool {
    entry.lines.iter().any(|l| l.trim() == clancy_loader::MEMORY_FAULT)
}

/// What the report says of a crash [`memory_fault`] names.
pub(crate) const MEMORY_FAULT_NOTE: &str = "Possibly a memory (RAM) fault: near the crash the game's code in memory was a few \
     bits off its file, in a page nothing had written. Test the memory and turn XMP/EXPO off, then try again.";

/// The last `most` of a log's problems, oldest first: the time, the level,
/// the part of the runtime and the known part of the message; one said
/// again and again is given once, with how many times.
pub(crate) fn log(problems: &[Problem], most: usize) -> Vec<String> {
    let mut picked: Vec<(&str, String, usize)> = Vec::new();
    let hitch = |said: &str| said.contains(": hitch: ");
    for p in problems {
        let said = if p.level.is_empty() {
            exception(&p.text).or_else(|| message(p.text.trim_start_matches("clancy:"))).map(|t| format!("clancy: {t}"))
        } else {
            let (target, text) = p.text.split_once(": ").unwrap_or((&p.text, ""));
            let ours = target.starts_with("clancy") && target.len() <= 64 && target.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':'));
            ours.then(|| format!("{} {target}: {}", p.level, message(text).unwrap_or_else(|| "(in the zip)".into())))
        };
        let Some(said) = said else { continue };
        // The long frames are one line, the last of them, with their count: a
        // game that stutters has one a second, no two alike, and the errors
        // before them would be left out.
        if hitch(&said) {
            let before = picked.iter().position(|(_, s, _)| hitch(s)).map_or(0, |at| picked.remove(at).2);
            picked.push((&p.clock, said, before + 1));
            continue;
        }
        // Beside the last that is no long frame: those come between any two.
        let times = match picked.iter().rposition(|(_, s, _)| !hitch(s)) {
            Some(at) if picked[at].1 == said => picked.remove(at).2 + 1,
            _ => 1,
        };
        picked.push((&p.clock, said, times));
    }
    let skip = picked.len().saturating_sub(most);
    let line = |(clock, said, n): (&str, String, usize)| {
        let times = if n > 1 { format!(" (x{n})") } else { String::new() };
        format!("{clock} {said}{times}").trim_start().to_owned()
    };
    picked.into_iter().skip(skip).map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Entry {
        crashlog::entries(&format!("unix time 1, process 2, build v1.9.9\n{text}\n")).remove(0)
    }

    #[test]
    fn the_facts_are_made_again_from_what_is_known() {
        assert_eq!(clancy("build v1.9.1-amd (Clancy), commit 0d66ded8f507").as_deref(), Some("v1.9.1-amd, commit 0d66ded8f507"));
        assert_eq!(clancy("build v1.9.1-maria (x), commit D:\\Ana").as_deref(), None);
        assert_eq!(build("v2.0.0-rc2").as_deref(), Some("v2.0.0-rc2"));
        assert_eq!(
            gpu("AMD Radeon RX 7600 (vendor 0x1002, device 0x7480), driver 32.0.32029.2010, 8133 MB of its own memory, the rest").as_deref(),
            Some("AMD Radeon RX 7600, driver 32.0.32029.2010, 8133 MB")
        );
        assert_eq!(gpu("Placa da Maria GeForce RTX 4060 Ti (vendor 0x10de)").as_deref(), Some("GeForce RTX 4060 Ti"));
        assert_eq!(cpu("13th Gen Intel(R) Core(TM) i7-13700K, 24 logical processors").as_deref(), Some("13th Intel(R) Core(TM) i7-13700K, 24 threads"));
        assert_eq!(cpu("AMD Ryzen 5 5500, 12 logical processors").as_deref(), Some("AMD Ryzen 5 5500, 12 threads"));
        assert_eq!(memory("16277 MB of RAM; commit limit 36757 MB (RAM and page file)").as_deref(), Some("16277 MB; with the page file 36757 MB"));
        assert_eq!(windows("Windows 10.0 build 26200").as_deref(), Some("Windows 10.0 build 26200"));
        assert_eq!(windows("Wine 9.0 (proton-ana) on Linux 6.1; shown to the program as Windows 10.0 build 19045").as_deref(), Some("Wine 9.0, shown as Windows 10.0 build 19045"));
        assert_eq!(resolution(r"the title's output size this run: 1920x1080 from C:\Users\Ana\s.ini").as_deref(), Some("1920x1080"));
        assert_eq!(game(Some("Xbox Series master (b99f876b74d4a77f03af)"), Some("Xbox Series S")).as_deref(), Some("1.0.2.1, as Xbox Series S"));
        assert_eq!(game(None, Some("Ana's box")), None);
    }

    #[test]
    fn the_native_build_is_a_known_one_and_other_flavors_are_not() {
        assert_eq!(build("v3.1.6-native").as_deref(), Some("v3.1.6-native"));
        assert_eq!(
            clancy("build v3.1.6-native (Clancy), commit 1de46de96969").as_deref(),
            Some("v3.1.6-native, commit 1de46de96969")
        );
        assert_eq!(build("v3.1.6-maria"), None);
    }

    #[test]
    fn an_exception_is_its_code_place_and_access() {
        let e = one("clancy: unhandled exception 0xc0000005 at clancy-image-b99f876b74d4a77f.dll+0x4f3fc13 (write 0x10: nothing mapped there)\n  rax 0x0 rbx 0x1\n  code c4 c1 7a 11\n  #0  clancy-image-b99f876b74d4a77f.dll+0x4f3fc13\n  #1  Mod da Ana.asi+0x12\n  #2  hook.asi+0x34\n  title said: loading D:\\Ana\\x");
        assert_eq!(
            entry(&e),
            [
                "unhandled exception 0xc0000005 (access violation) at +0x4f3fc13: write 0x10, nothing mapped there",
                "  code c4 c1 7a 11",
                "  #0  +0x4f3fc13",
                "  #1  <module>+0x34",
                "  (3 more lines in the zip's crash-entry.txt)",
            ]
        );
        let e = one("clancy: unhandled exception 0x80000003 at x.dll+0x1\n  the fault before it: clancy: first-chance exception 0xc0000005 at clancy.exe+0x2d (read 0xffffffffffffffff: Ana)");
        assert_eq!(entry(&e)[1], "  the fault before it: first-chance exception 0xc0000005 (access violation) at clancy.exe+0x2d: read 0xffffffffffffffff");
    }

    #[test]
    fn a_memory_fault_is_said_in_our_words() {
        let e = one(&format!(
            "clancy: unhandled exception 0xc000001d at clancy-image-b99f876b74d4a77f.dll+0x1021 (code 48 8f 0e)\n  {}\n  the code around the fault differs from the file, in a page nothing in the process wrote: +0x1021 8f in memory, 8b in the file; 1 bit(s) in 1 byte(s) of 32 compared",
            clancy_loader::MEMORY_FAULT
        ));
        assert!(memory_fault(&e));
        let said = entry(&e);
        assert_eq!(said[1], format!("  {}", clancy_loader::MEMORY_FAULT));
        assert_eq!(said[2], "  (1 more lines in the zip's crash-entry.txt)");
        // Another line that begins the same way is not ours.
        let e = one("clancy: unhandled exception 0xc0000005 at x.dll+0x1\n  possible memory fault: Ana");
        assert!(!memory_fault(&e));
        assert_eq!(entry(&e)[1], "  (1 more lines in the zip's crash-entry.txt)");
    }

    #[test]
    fn only_known_modules_are_named() {
        let at = |m: &str| place(&Place { module: Some(m.into()), offset: 0x1234 });
        assert_eq!(at("MariaJoseMod.asi"), "<module>+0x1234");
        assert_eq!(at("MariaPhotos.exe"), "<module>+0x1234");
        assert_eq!(at("clancy-image-notahash.dll"), "<module>+0x1234");
        assert_eq!(at("clancy-image-b99f876b74d4a77f.dll"), "+0x1234");
        assert_eq!(at("D3D12Core.dll"), "D3D12Core.dll+0x1234");
        assert_eq!(at("clancy.exe"), "clancy.exe+0x1234");
        assert_eq!(place(&Place { module: None, offset: 0x10 }), "0x10");
        // In the title too, by the crash's place.
        let e = one("clancy: unhandled exception 0xc0000005 at MariaJoseMod.asi+0x1234 (read 0x0: nothing mapped there)");
        assert_eq!(head(&e), "unhandled exception 0xc0000005 (access violation) at <module>+0x1234: read 0x0, nothing mapped there");
    }

    #[test]
    fn a_failure_is_quoted_as_far_as_it_is_known() {
        for (line, want) in [
            (
                "host GPU failure: host GPU device removed after 6 submissions sent ahead of 163 lists; page fault at 0x9617ba000; inside freed [\"Ana\"]",
                "host GPU device removed after 6 submissions sent ahead of 163 lists; page fault at 0x9617ba000",
            ),
            ("host GPU failure: host GPU failure: a placed buffer's creation on a removed device: A instância da Ana", "a placed buffer's creation on a removed device"),
            ("host GPU failure: Ana wrote this", "host GPU failure"),
            ("host GPU device removed after Ana", "host GPU device removed"),
            (
                "out of memory: an allocation of 116736 bytes was refused; the PC's commit limit was reached (commit in use 23900 MB of a limit of 23960 MB, RAM and page file together; this process 9693 MB)",
                "out of memory: an allocation of 116736 bytes was refused; the PC's commit limit was reached; commit in use 23900 MB of a limit of 23960 MB; this process 9693 MB",
            ),
            ("levels.rpf of Ana is damaged", "a failure this build does not know (its words are in the zip)"),
        ] {
            assert_eq!(head(&one(&format!("clancy: {line}"))), want, "{line}");
        }
    }

    #[test]
    fn a_panic_is_its_source_and_the_librarys_words() {
        let at = "clancy: panic on thread \"Ana\": panicked at";
        assert_eq!(
            head(&one(&format!("{at} C:\\dev\\Ana\\crates\\clancy-gpu\\src\\host.rs:12:5:\nindex out of bounds: the len is 3 but the index is 7"))),
            "panic at crates/clancy-gpu/src/host.rs:12:5: index out of bounds: the len is 3 but the index is 7"
        );
        assert_eq!(
            head(&one(&format!("{at} crates/x/src/a.rs:1:2:\nno file D:\\Ana\\x"))),
            "panic at crates/x/src/a.rs:1:2: (its words are in the zip)"
        );
        assert_eq!(
            head(&one(&format!("{at} C:\\Ana\\y.rs:1:2:\ncalled `Result::unwrap()` on an `Err` value: \"Ana\""))),
            "panic: called `Result::unwrap()` on an `Err` value"
        );
    }

    #[test]
    fn the_logs_lines_are_known_ones_or_only_named() {
        let p = |clock: &str, level: &str, text: &str| Problem { clock: clock.into(), level: level.into(), text: text.into() };
        let lines = log(
            &[
                p("23:10:20", "WARN", "clancy_gpu::host: host buffers: no shared buffer error=Ana"),
                p("23:10:21", "WARN", "clancy_gpu::host: host buffers: no shared buffer error=Bob"),
                p("23:10:22", "WARN", "clancy_hle::settings: settings: D:\\Ana\\settings.ini line 3: unknown key"),
                p("23:10:23", "WARN", "streamline: Ana"),
                p("", "", "clancy: host GPU failure: host GPU device removed after 1 submissions sent ahead of 2 lists; Ana"),
            ],
            10,
        );
        assert_eq!(
            lines,
            [
                "23:10:21 WARN clancy_gpu::host: host buffers: no shared buffer (x2)",
                "23:10:22 WARN clancy_hle::settings: (in the zip)",
                "clancy: host GPU device removed after 1 submissions sent ahead of 2 lists",
            ]
        );
    }

    #[test]
    fn many_long_frames_leave_the_errors_in() {
        let p = |clock: String, text: String| Problem { clock, level: "WARN".into(), text };
        let mut all = vec![p("23:10:00".into(), "clancy_gpu::host: host buffers: no shared buffer".into())];
        all.extend((10..40).map(|n| {
            let text = format!("clancy_gpu::hitch: hitch: a frame of 1{n} ms where the 30 before ran at 36.4 ms (median); the card's memory 88{n} of 10524 MB; Ana");
            p(format!("23:11:{n}"), text)
        }));
        assert_eq!(
            log(&all, 24),
            [
                "23:10:00 WARN clancy_gpu::host: host buffers: no shared buffer",
                "23:11:39 WARN clancy_gpu::hitch: hitch: a frame of 139 ms where the 30 before ran at 36.4 ms (median); the card's memory 8839 of 10524 MB (x30)",
            ]
        );
        // An error that comes back between them is still one line.
        let error = all.remove(0);
        let mixed: Vec<Problem> = all.into_iter().flat_map(|h| [p(error.clock.clone(), error.text.clone()), h]).collect();
        let lines = log(&mixed, 24);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("no shared buffer (x30)"), "{lines:?}");
    }
}
