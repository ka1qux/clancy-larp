//! A small JSON reader for what the launcher reads from the network (the mods' catalogue, a GitHub
//! release): a value tree, with a limit to its size and its depth, so that an answer made to hurt
//! cannot make the launcher run out of memory or of stack.

use std::collections::BTreeMap;

/// The most nesting read (objects and lists inside each other).
const DEPTH: usize = 64;
/// The most bytes read: past it, nothing is.
pub const MOST: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

impl Value {
    /// The member `key` of an object; `Null` for another value or a member missing.
    pub fn get(&self, key: &str) -> &Value {
        match self {
            Value::Object(m) => m.get(key).unwrap_or(&Value::Null),
            _ => &Value::Null,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// Whether the value is a true bool, or a text that is not empty (`"hidden": "gone"`).
    pub fn truthy(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Text(s) => !s.is_empty(),
            Value::Number(n) => *n != 0.0,
            Value::List(l) => !l.is_empty(),
            Value::Object(_) => true,
            Value::Null => false,
        }
    }

    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
}

/// `text` read as one JSON value (whitespace around it allowed); `None` where it is not, or is too
/// large or too deep.
pub fn parse(text: &str) -> Option<Value> {
    if text.len() > MOST {
        return None;
    }
    let mut p = Parser { s: text.as_bytes(), at: 0 };
    let v = p.value(0)?;
    p.space();
    (p.at == p.s.len()).then_some(v)
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.at < self.s.len() && matches!(self.s[self.at], b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        self.space();
        if self.s.get(self.at) == Some(&b) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn word(&mut self, w: &[u8]) -> bool {
        if self.s[self.at..].starts_with(w) {
            self.at += w.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > DEPTH {
            return None;
        }
        self.space();
        match *self.s.get(self.at)? {
            b'{' => {
                self.at += 1;
                let mut m = BTreeMap::new();
                if self.eat(b'}') {
                    return Some(Value::Object(m));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    if !self.eat(b':') {
                        return None;
                    }
                    let v = self.value(depth + 1)?;
                    m.insert(key, v);
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b'}').then_some(Value::Object(m));
                }
            }
            b'[' => {
                self.at += 1;
                let mut l = Vec::new();
                if self.eat(b']') {
                    return Some(Value::List(l));
                }
                loop {
                    l.push(self.value(depth + 1)?);
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b']').then_some(Value::List(l));
                }
            }
            b'"' => self.string().map(Value::Text),
            b't' => self.word(b"true").then_some(Value::Bool(true)),
            b'f' => self.word(b"false").then_some(Value::Bool(false)),
            b'n' => self.word(b"null").then_some(Value::Null),
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.at;
        while self.at < self.s.len() && matches!(self.s[self.at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
            self.at += 1;
        }
        std::str::from_utf8(&self.s[start..self.at]).ok()?.parse().ok().map(Value::Number)
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.s.get(self.at..self.at + 4)?).ok()?;
        self.at += 4;
        u32::from_str_radix(h, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        if self.s.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = *self.s.get(self.at)?;
            self.at += 1;
            match b {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.s.get(self.at)?;
                    self.at += 1;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) && self.s[self.at..].starts_with(b"\\u") {
                                self.at += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xD800) << 10) + (lo.checked_sub(0xDC00)? & 0x3FF)
                            } else {
                                hi
                            };
                            char::from_u32(code).unwrap_or('\u{FFFD}')
                        }
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
                b if b < 0x20 => return None,
                b => out.push(b),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_with_their_nesting_and_escapes() {
        let v = parse(r#" {"a": [1, -2.5e1, true, false, null], "b": {"c": "x\"y\\z\u00e9\ud83d\ude00\n"}, "d": ""} "#).unwrap();
        assert_eq!(v.get("a").list().len(), 5);
        assert_eq!(v.get("a").list()[1].number(), Some(-25.0));
        assert_eq!(v.get("b").get("c").text(), Some("x\"y\\zé😀\n"));
        assert!(!v.get("d").truthy() && !v.get("missing").truthy());
        assert!(parse(r#"{"hidden": "gone"}"#).unwrap().get("hidden").truthy());
    }

    #[test]
    fn what_is_not_json_or_too_deep_is_not_read() {
        for bad in ["", "{", "[1,]", r#"{"a" 1}"#, "tru", r#""a"#, "\"\u{1}\"", "{} x", r#"{"a":1,}"#] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        let deep = "[".repeat(DEPTH + 2) + &"]".repeat(DEPTH + 2);
        assert_eq!(parse(&deep), None);
        let fine = "[".repeat(DEPTH) + &"]".repeat(DEPTH);
        assert!(parse(&fine).is_some());
    }
}
