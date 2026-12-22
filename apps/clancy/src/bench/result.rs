//! The benchmark's result: a text of `key<TAB>value` lines in UTF-8, one key
//! a line, in a fixed order (`docs` of the launcher's spec), and its short
//! code to share.
//!
//! Nothing in either names the player or the machine: no user, no path, no
//! computer name. The card, the processor and their memory are products; the
//! place is a hash of the save the run started from, or the scene's SHA-256
//! (`scene_sha256`), the same for everyone.

/// The format's name and version, the first two lines.
pub(crate) const FORMAT: &str = "clancy-benchmark";
pub(crate) const VERSION: u32 = 1;

/// The share code's start: its format and version.
pub(crate) const CODE_PREFIX: &str = "CLB1-";

/// A result: its lines in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BenchResult {
    pub lines: Vec<(String, String)>,
}

/// A value as a line holds it: no tab, no line break.
fn clean(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ").trim().to_owned()
}

impl BenchResult {
    pub(crate) fn new() -> BenchResult {
        let mut r = BenchResult::default();
        r.set("format", FORMAT);
        r.set("version", VERSION);
        r
    }

    /// Sets `key` (its line stays where it was first set).
    pub(crate) fn set(&mut self, key: &str, value: impl std::fmt::Display) {
        let value = clean(&value.to_string());
        match self.lines.iter_mut().find(|(k, _)| k == key) {
            Some(line) => line.1 = value,
            None => self.lines.push((key.to_owned(), value)),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub(crate) fn number(&self, key: &str) -> Option<f64> {
        self.get(key)?.parse::<f64>().ok().filter(|n| n.is_finite())
    }

    /// The configuration's lines (`config.<key>`), key without the prefix.
    pub(crate) fn config(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|(k, v)| Some((k.strip_prefix("config.")?, v.as_str())))
    }

    pub(crate) fn text(&self) -> String {
        self.lines.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect()
    }

    /// A result's text read back: its format checked; a line without a tab
    /// or a key twice refuses it.
    pub(crate) fn parse(text: &str) -> Result<BenchResult, String> {
        let mut r = BenchResult::default();
        for (i, line) in text.trim_start_matches('\u{FEFF}').lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (key, value) = line.split_once('\t').ok_or_else(|| format!("line {}: no tab", i + 1))?;
            if r.get(key).is_some() {
                return Err(format!("line {}: {key} twice", i + 1));
            }
            r.lines.push((key.to_owned(), value.to_owned()));
        }
        if r.get("format") != Some(FORMAT) {
            return Err(format!("not a {FORMAT} result"));
        }
        match r.get("version").and_then(|v| v.parse::<u32>().ok()) {
            Some(v) if v <= VERSION => Ok(r),
            Some(v) => Err(format!("version {v} is newer than this build reads ({VERSION})")),
            None => Err("no version".to_owned()),
        }
    }

    /// The hash of the configuration's lines, 8 hex digits: two results of
    /// the same settings have the same.
    pub(crate) fn config_hash(&self) -> String {
        let mut h = blake3::Hasher::new();
        for (k, v) in self.config() {
            h.update(format!("{k}={v}\n").as_bytes());
        }
        h.finalize().to_hex()[..8].to_owned()
    }
}

/// The result's fields the share code carries, by its short name: enough to
/// compare two runs (the card, the processor, the picture asked for, the
/// figures and the scene's marks), never the whole configuration (its hash).
const CODE_FIELDS: &[(&str, &str)] = &[
    ("b", "clancy"),
    ("c", "card"),
    ("v", "vendor"),
    ("m", "card_vram_mb"),
    ("d", "driver"),
    ("p", "cpu"),
    ("t", "threads"),
    ("r", "ram_mb"),
    ("res", "resolution"),
    ("u", "config.upscaler"),
    ("um", "config.upscaler_mode"),
    ("fr", "config.frame_rate"),
    ("fg", "config.frame_generation"),
    ("fa", "fps_avg"),
    ("fl", "fps_p1_low"),
    ("f99", "frame_ms_p99"),
    ("cm", "card_ms_avg"),
    ("rt", "route"),
    ("s", "seconds"),
    ("dr", "draws_p50"),
    ("pl", "place"),
];

/// A value as the code holds it: no `;` or `=` (spaces for them).
fn code_value(value: &str) -> String {
    value.replace([';', '='], " ")
}

/// The result's share code: [`CODE_PREFIX`], then base64url (no padding) of
/// `name=value;...` with the configuration's hash (`cf`) and a check of the
/// rest (`x`, 4 hex digits) last.
pub(crate) fn share_code(r: &BenchResult) -> String {
    let mut parts: Vec<String> = CODE_FIELDS
        .iter()
        .filter_map(|(short, key)| Some(format!("{short}={}", code_value(r.get(key)?))))
        .collect();
    parts.push(format!("cf={}", r.config_hash()));
    let body = parts.join(";");
    let check = &blake3::hash(body.as_bytes()).to_hex()[..4];
    format!("{CODE_PREFIX}{}", base64url(format!("{body};x={check}").as_bytes()))
}

/// A share code read back: its fields by the result's key names (`config_hash`
/// for `cf`), in the code's order; refused when it is not one or was changed.
pub(crate) fn decode(code: &str) -> Result<Vec<(String, String)>, String> {
    let data = code.trim().strip_prefix(CODE_PREFIX).ok_or("not a benchmark code")?;
    let bytes = unbase64url(data).ok_or("not a benchmark code (base64)")?;
    let text = String::from_utf8(bytes).map_err(|_| "not a benchmark code (text)")?;
    let (body, check) = text.rsplit_once(";x=").ok_or("not a benchmark code (no check)")?;
    if blake3::hash(body.as_bytes()).to_hex()[..4] != *check {
        return Err("the code was changed or cut (its check does not match)".to_owned());
    }
    let mut out = Vec::new();
    for part in body.split(';') {
        let (short, value) = part.split_once('=').ok_or("not a benchmark code (a field)")?;
        let key = match short {
            "cf" => "config_hash",
            _ => CODE_FIELDS.iter().find(|(s, _)| *s == short).map_or(short, |(_, k)| k),
        };
        out.push((key.to_owned(), value.to_owned()));
    }
    Ok(out)
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn unbase64url(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = text
        .trim_end_matches('=')
        .bytes()
        .map(|c| ALPHABET.iter().position(|&a| a == c).map(|p| p as u32))
        .collect::<Option<_>>()?;
    if digits.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &d)| n | d << (18 - 6 * i));
        for i in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BenchResult {
        let mut r = BenchResult::new();
        r.set("clancy", "v2.0.0");
        r.set("status", "ok");
        r.set("card", "AMD Radeon RX 7800 XT");
        r.set("vendor", "0x1002");
        r.set("card_vram_mb", 16368);
        r.set("cpu", "AMD Ryzen 7 7800X3D 8-Core Processor");
        r.set("resolution", "2560x1440");
        r.set("config.upscaler", "fsr");
        r.set("config.upscaler_mode", "native");
        r.set("config.frame_rate", "60");
        r.set("fps_avg", "48.3");
        r.set("place", "a1b2c3d4");
        r
    }

    #[test]
    fn a_result_reads_back_as_written() {
        let mut r = sample();
        r.set("card", "Tab\there\nand there");
        r.set("status", "no_world");
        let text = r.text();
        assert!(text.starts_with("format\tclancy-benchmark\nversion\t1\nclancy\tv2.0.0\nstatus\tno_world\n"), "{text}");
        let back = BenchResult::parse(&text).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.get("card"), Some("Tab here and there"));
        assert_eq!(back.number("fps_avg"), Some(48.3));
        assert_eq!(back.config().collect::<Vec<_>>(), [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60")]);
    }

    #[test]
    fn a_text_that_is_no_result_is_refused() {
        assert!(BenchResult::parse("format\tsomething\nversion\t1\n").is_err());
        assert!(BenchResult::parse("format\tclancy-benchmark\n").is_err());
        assert!(BenchResult::parse("format\tclancy-benchmark\nversion\t9\n").unwrap_err().contains("newer"));
        assert!(BenchResult::parse("format\tclancy-benchmark\nversion\t1\nfps 3\n").unwrap_err().contains("no tab"));
        assert!(BenchResult::parse("format\tclancy-benchmark\nversion\t1\na\t1\na\t2\n").unwrap_err().contains("twice"));
        // A byte order mark and blank lines are passed over.
        assert!(BenchResult::parse("\u{FEFF}format\tclancy-benchmark\n\nversion\t1\n").is_ok());
    }

    #[test]
    fn the_code_carries_the_figures_and_no_path_and_reads_back() {
        let r = sample();
        let code = share_code(&r);
        assert!(code.starts_with(CODE_PREFIX));
        assert!(code[CODE_PREFIX.len()..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{code}");
        let fields = decode(&code).unwrap();
        let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.as_str());
        assert_eq!(get("card"), Some("AMD Radeon RX 7800 XT"));
        assert_eq!(get("fps_avg"), Some("48.3"));
        assert_eq!(get("config.upscaler_mode"), Some("native"));
        assert_eq!(get("config_hash"), Some(r.config_hash().as_str()));
        // A field the result does not have is not in the code.
        assert_eq!(get("driver"), None);
        // A changed letter is caught.
        let mut bad = code.into_bytes();
        let at = bad.len() - 8;
        bad[at] = if bad[at] == b'A' { b'B' } else { b'A' };
        assert!(decode(std::str::from_utf8(&bad).unwrap()).is_err());
        assert!(decode("CLB1-").is_err());
        assert!(decode("hello").is_err());
    }

    #[test]
    fn the_configuration_hash_follows_the_settings_only() {
        let (a, mut b) = (sample(), sample());
        b.set("fps_avg", "99");
        assert_eq!(a.config_hash(), b.config_hash());
        b.set("config.upscaler_mode", "quality");
        assert_ne!(a.config_hash(), b.config_hash());
    }

    #[test]
    fn base64url_round_trips_every_length() {
        for len in 0..10 {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 200) as u8).collect();
            let text = base64url(&bytes);
            assert_eq!(unbase64url(&text), Some(bytes), "{text}");
        }
        assert_eq!(base64url(b"Man"), "TWFu");
        assert_eq!(base64url(b"Ma"), "TWE");
        assert_eq!(unbase64url("T"), None);
        assert_eq!(unbase64url("TW+u"), None);
    }
}
