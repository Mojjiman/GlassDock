//! JSON that keeps everything it reads, in order: a settings file may hold values of a newer dock, and those must
//! survive being saved by this one. Reads comments and trailing commas, as the C# dock did.

use std::fmt::Write;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Value>),
    Object(Vec<(String, Value)>),
}

static NULL: Value = Value::Null;
/// Deeper nesting than any real file; keeps a broken one from overflowing the stack.
const MAX_DEPTH: usize = 128;

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Number(v.into())
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
impl From<Option<String>> for Value {
    fn from(v: Option<String>) -> Self {
        v.map_or(Self::Null, Self::Text)
    }
}

impl Value {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim_start_matches('\u{feff}');
        let mut reader = Reader { text, at: 0 };
        let value = reader.value(0)?;
        reader.space();
        if reader.at < text.len() {
            return Err(reader.wrong("unexpected text after the end"));
        }
        Ok(value)
    }

    /// The value below a dotted path; null when anything on the way is missing.
    pub fn get(&self, path: &str) -> &Value {
        path.split('.').fold(self, |at, name| match at {
            Value::Object(entries) => entries
                .iter()
                .find(|(key, _)| key == name)
                .map_or(&NULL, |(_, value)| value),
            _ => &NULL,
        })
    }

    /// The place of a dotted path, made if it is missing.
    pub fn entry(&mut self, path: &str) -> &mut Value {
        path.split('.').fold(self, |at, name| {
            if !matches!(at, Value::Object(_)) {
                *at = Value::Object(Vec::new());
            }
            let Value::Object(entries) = at else {
                unreachable!()
            };
            let index = entries
                .iter()
                .position(|(key, _)| key == name)
                .unwrap_or_else(|| {
                    entries.push((name.into(), Value::Null));
                    entries.len() - 1
                });
            &mut entries[index].1
        })
    }

    pub fn set(&mut self, path: &str, value: impl Into<Value>) {
        *self.entry(path) = value.into();
    }

    pub fn bool(&self) -> Option<bool> {
        match self {
            Value::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(v) => Some(*v),
            _ => None,
        }
    }

    /// An empty text counts as missing.
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(v) if !v.is_empty() => Some(v),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(v) => v,
            _ => &[],
        }
    }

    /// The list at this place, made if there is none.
    pub fn list_mut(&mut self) -> &mut Vec<Value> {
        if !matches!(self, Value::List(_)) {
            *self = Value::List(Vec::new());
        }
        let Value::List(list) = self else {
            unreachable!()
        };
        list
    }

    /// Indented by two spaces.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        let line = |out: &mut String, depth: usize| {
            out.push_str("\r\n");
            out.extend(std::iter::repeat_n("  ", depth));
        };
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Value::Number(v) if v.is_finite() => {
                let _ = write!(out, "{v}");
            }
            Value::Number(_) => out.push_str("null"),
            Value::Text(v) => write_text(out, v),
            Value::List(list) if list.is_empty() => out.push_str("[]"),
            Value::List(list) => {
                out.push('[');
                for (i, value) in list.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    value.write(out, depth + 1);
                }
                line(out, depth);
                out.push(']');
            }
            Value::Object(entries) if entries.is_empty() => out.push_str("{}"),
            Value::Object(entries) => {
                out.push('{');
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    write_text(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                }
                line(out, depth);
                out.push('}');
            }
        }
    }
}

fn write_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn wrong(&self, what: &str) -> String {
        let line = self.text[..self.at].matches('\n').count() + 1;
        format!("{what} (line {line})")
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    /// Skips white space and comments.
    fn space(&mut self) {
        loop {
            let rest = self.rest();
            let blank = rest.len() - rest.trim_start().len();
            let comment = if rest[blank..].starts_with("//") {
                rest[blank..].find('\n').unwrap_or(rest.len() - blank)
            } else if rest[blank..].starts_with("/*") {
                rest[blank..]
                    .find("*/")
                    .map_or(rest.len() - blank, |end| end + 2)
            } else {
                0
            };
            self.at += blank + comment;
            if comment == 0 {
                return;
            }
        }
    }

    fn take(&mut self, c: u8) -> bool {
        let there = self.peek() == Some(c);
        self.at += there as usize;
        there
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.wrong("nested too deeply"));
        }
        self.space();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Value::Text(self.string()?)),
            Some(b'-' | b'0'..=b'9') => {
                let end = self
                    .rest()
                    .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
                    .unwrap_or(self.rest().len());
                let number = self.rest()[..end].parse();
                let number = number.map_err(|_| self.wrong("not a number"))?;
                self.at += end;
                Ok(Value::Number(number))
            }
            _ => {
                let words = [
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                    ("null", Value::Null),
                ];
                for (word, value) in words {
                    if self.rest().starts_with(word) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                Err(self.wrong("expected a value"))
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, String> {
        self.at += 1;
        let mut entries = Vec::new();
        loop {
            self.space();
            if self.take(b'}') {
                return Ok(Value::Object(entries));
            }
            if self.peek() != Some(b'"') {
                return Err(self.wrong("expected a name"));
            }
            let key = self.string()?;
            self.space();
            if !self.take(b':') {
                return Err(self.wrong("expected ':'"));
            }
            entries.push((key, self.value(depth + 1)?));
            self.space();
            if !self.take(b',') && self.peek() != Some(b'}') {
                return Err(self.wrong("expected ',' or '}'"));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, String> {
        self.at += 1;
        let mut list = Vec::new();
        loop {
            self.space();
            if self.take(b']') {
                return Ok(Value::List(list));
            }
            list.push(self.value(depth + 1)?);
            self.space();
            if !self.take(b',') && self.peek() != Some(b']') {
                return Err(self.wrong("expected ',' or ']'"));
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = self.rest();
            let Some(plain) = rest.find(['"', '\\']) else {
                return Err(self.wrong("a text has no end"));
            };
            out.push_str(&rest[..plain]);
            let quote = rest.as_bytes()[plain] == b'"';
            self.at += plain + 1;
            if quote {
                return Ok(out);
            }
            let escape = self.peek();
            self.at += 1;
            out.push(match escape {
                Some(b'n') => '\n',
                Some(b'r') => '\r',
                Some(b't') => '\t',
                Some(b'b') => '\u{8}',
                Some(b'f') => '\u{c}',
                Some(c @ (b'"' | b'\\' | b'/')) => c as char,
                Some(b'u') => self.unicode()?,
                _ => return Err("an unknown escape in a text".into()),
            });
        }
    }

    /// The digits of `\uXXXX`, and of the second half when it is a pair.
    fn unicode(&mut self) -> Result<char, String> {
        let first = self.hex()?;
        let pair = (0xD800..0xDC00).contains(&first) && self.rest().starts_with("\\u");
        if !pair {
            return Ok(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        self.at += 2;
        let second = self.hex()?;
        let code = 0x10000 + ((first - 0xD800) << 10) + second.wrapping_sub(0xDC00) % 0x400;
        Ok(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn hex(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.at..self.at + 4);
        let code = digits.and_then(|d| u32::from_str_radix(d, 16).ok());
        let code = code.ok_or_else(|| self.wrong("a broken \\u escape"))?;
        self.at += 4;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_read_is_written_back() {
        let text = "{\r\n  \"b\": [\r\n    1,\r\n    -2.5,\r\n    \"\\\"새\\\\\\n\\u0001\"\r\n  ],\r\n  \"a\": {\r\n    \"new\": null,\r\n    \"on\": true\r\n  },\r\n  \"e\": [],\r\n  \"f\": {}\r\n}";
        assert_eq!(Value::parse(text).unwrap().pretty(), text);
    }

    #[test]
    fn comments_trailing_commas_and_pairs() {
        let v =
            Value::parse("// x\n{ \"a\": /* y */ [1, 2,], \"s\": \"\\uD83D\\uDE00\", }").unwrap();
        assert_eq!(v.get("a").list().len(), 2);
        assert_eq!(v.get("s").text(), Some("😀"));
    }

    #[test]
    fn broken_files_are_refused() {
        for text in [
            "",
            "{",
            "[1 2]",
            "{\"a\" 1}",
            "{} x",
            "\"a",
            "\"\\u12",
            "nul",
            "\"\\",
        ] {
            assert!(Value::parse(text).is_err(), "{text}");
        }
        assert!(Value::parse(&"[".repeat(10_000)).is_err());
    }

    #[test]
    fn paths_are_made_on_the_way() {
        let mut v = Value::default();
        v.set("dock.edge", "top");
        v.set("dock.locked", true);
        assert_eq!(v.get("dock.edge").text(), Some("top"));
        assert_eq!(v.get("dock.locked").bool(), Some(true));
        assert_eq!(v.get("dock.missing.deeper"), &Value::Null);
    }
}
