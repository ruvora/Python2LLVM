//! Read a supported JSON body into ordered input values. String and number
//! decoding use serde_json; the cursor retains source positions for diagnostics.

use super::{Issue, LocationItem, Rejection, name};
use serde_json::{Map, Number, Value, json};

pub(super) fn parse(text: &str) -> Result<Value, Rejection> {
    let mut parser = Parser {
        text,
        cursor: 0,
        unsupported: None,
    };
    let value = parser.value(0)?;
    parser.skip_space();
    if parser.cursor != text.len() {
        return Err(parser.syntax("Extra data"));
    }
    if let Some(reason) = parser.unsupported {
        Err(Rejection::unsupported(reason))
    } else {
        Ok(value)
    }
}

struct Parser<'a> {
    text: &'a str,
    cursor: usize,
    unsupported: Option<&'static str>,
}

impl Parser<'_> {
    fn head(&self) -> Option<u8> {
        self.text.as_bytes().get(self.cursor).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.head(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.cursor += 1;
        }
    }

    fn consume(&mut self, expected: u8) -> bool {
        if self.head() != Some(expected) {
            return false;
        }
        self.cursor += 1;
        true
    }

    fn syntax(&self, reason: &'static str) -> Rejection {
        self.syntax_at(reason, self.cursor)
    }

    fn syntax_at(&self, reason: &'static str, at: usize) -> Rejection {
        let mut boundary = at.min(self.text.len());
        while !self.text.is_char_boundary(boundary) {
            boundary -= 1;
        }
        Rejection::invalid(vec![Issue {
            loc: vec![
                name("body"),
                LocationItem::Index(self.text[..boundary].chars().count()),
            ],
            code: "json_invalid",
            input: json!({}),
            ctx: Some(json!({"error": reason})),
        }])
    }

    fn value(&mut self, depth: usize) -> Result<Value, Rejection> {
        self.skip_space();
        let tail = &self.text.as_bytes()[self.cursor..];
        if let Some(token) = [b"NaN".as_slice(), b"Infinity", b"-Infinity"]
            .iter()
            .find(|token| tail.starts_with(token))
        {
            self.cursor += token.len();
            self.unsupported = Some("nonfinite JSON number");
            return Ok(Value::Null);
        }
        match self.head() {
            Some(b'{' | b'[') if depth >= 64 => Err(Rejection::unsupported(
                "JSON nesting exceeds the V175 depth limit",
            )),
            Some(b'{') => self.object(depth).map(Value::Object),
            Some(b'[') => self.array(depth).map(Value::Array),
            Some(b'"') => self.string().map(Value::String),
            Some(b't') if tail.starts_with(b"true") => {
                self.cursor += 4;
                Ok(Value::Bool(true))
            }
            Some(b'f') if tail.starts_with(b"false") => {
                self.cursor += 5;
                Ok(Value::Bool(false))
            }
            Some(b'n') if tail.starts_with(b"null") => {
                self.cursor += 4;
                Ok(Value::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.syntax("Expecting value")),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Vec<Value>, Rejection> {
        self.cursor += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.consume(b']') {
            return Ok(items);
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_space();
            if self.consume(b']') {
                return Ok(items);
            }
            let comma = self.cursor;
            if !self.consume(b',') {
                return Err(self.syntax("Expecting ',' delimiter"));
            }
            self.skip_space();
            if self.head() == Some(b']') {
                return Err(self.syntax_at("Illegal trailing comma before end of array", comma));
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Map<String, Value>, Rejection> {
        self.cursor += 1;
        let mut fields = Map::new();
        self.skip_space();
        if self.consume(b'}') {
            return Ok(fields);
        }
        loop {
            self.skip_space();
            if self.head() != Some(b'"') {
                return Err(self.syntax("Expecting property name enclosed in double quotes"));
            }
            let key = self.string()?;
            self.skip_space();
            if !self.consume(b':') {
                return Err(self.syntax("Expecting ':' delimiter"));
            }
            let value = self.value(depth + 1)?;
            // Preserve the first key position and the last value.
            fields.insert(key, value);
            self.skip_space();
            if self.consume(b'}') {
                return Ok(fields);
            }
            let comma = self.cursor;
            if !self.consume(b',') {
                return Err(self.syntax("Expecting ',' delimiter"));
            }
            self.skip_space();
            if self.head() == Some(b'}') {
                return Err(self.syntax_at("Illegal trailing comma before end of object", comma));
            }
        }
    }

    fn digits(&mut self) {
        while matches!(self.head(), Some(b'0'..=b'9')) {
            self.cursor += 1;
        }
    }

    fn number(&mut self) -> Result<Value, Rejection> {
        let start = self.cursor;
        self.consume(b'-');
        match self.head() {
            Some(b'0') => self.cursor += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(self.syntax_at("Expecting value", start)),
        }
        if self.head() == Some(b'.')
            && self
                .text
                .as_bytes()
                .get(self.cursor + 1)
                .is_some_and(u8::is_ascii_digit)
        {
            self.cursor += 1;
            self.digits();
        }
        let before_exponent = self.cursor;
        if matches!(self.head(), Some(b'e' | b'E')) {
            self.cursor += 1;
            if matches!(self.head(), Some(b'+' | b'-')) {
                self.cursor += 1;
            }
            let digits = self.cursor;
            self.digits();
            if self.cursor == digits {
                self.cursor = before_exponent;
            }
        }
        let token = &self.text[start..self.cursor];
        if token.len() > 256 {
            self.unsupported = Some("JSON numeric token exceeds the V175 number limit");
            return Ok(Value::Null);
        }
        let fractional = token.contains(['.', 'e', 'E']);
        if !fractional && let Ok(number) = token.parse::<i64>() {
            return Ok(Value::Number(Number::from(number)));
        }
        let number = token
            .parse::<Number>()
            .map_err(|_| self.syntax_at("Expecting value", start))?;
        if fractional && number.as_f64().is_none() {
            self.unsupported = Some("nonfinite JSON number");
            return Ok(Value::Null);
        }
        Ok(Value::Number(number))
    }

    fn string(&mut self) -> Result<String, Rejection> {
        let start = self.cursor;
        let mut escaped = false;
        self.cursor += 1;
        loop {
            match self.head() {
                Some(b'"') => {
                    self.cursor += 1;
                    break;
                }
                Some(b'\\') => {
                    escaped = true;
                    let slash = self.cursor;
                    self.cursor += 1;
                    match self.head() {
                        Some(b'u') => {
                            let hex = self.text.as_bytes().get(self.cursor + 1..self.cursor + 5);
                            if hex.is_none_or(|value| !value.iter().all(u8::is_ascii_hexdigit)) {
                                return Err(self.syntax("Invalid \\uXXXX escape"));
                            }
                            self.cursor += 5;
                        }
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.cursor += 1
                        }
                        Some(_) => return Err(self.syntax_at("Invalid \\escape", slash)),
                        None => {
                            return Err(self.syntax_at("Unterminated string starting at", start));
                        }
                    }
                }
                Some(0..=31) => return Err(self.syntax("Invalid control character at")),
                Some(_) => self.cursor += 1,
                None => return Err(self.syntax_at("Unterminated string starting at", start)),
            }
        }
        let decoded = if escaped {
            match serde_json::from_str::<String>(&self.text[start..self.cursor]) {
                Ok(decoded) => std::borrow::Cow::Owned(decoded),
                Err(_) => {
                    self.unsupported = Some("unpaired Unicode surrogate");
                    return Ok(String::new());
                }
            }
        } else {
            std::borrow::Cow::Borrowed(&self.text[start + 1..self.cursor - 1])
        };
        if decoded.len() > 16 * 1024 * 1024 {
            self.unsupported = Some("JSON string exceeds the V175 UTF-8 size limit");
            return Ok(String::new());
        }
        Ok(decoded.into_owned())
    }
}
