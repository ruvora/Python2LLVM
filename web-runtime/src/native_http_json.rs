//! Recover the pinned CPython JSON error location for the bounded UTF-8 profile.
//! Value decoding and validation remain in the existing serde/native binders.
use serde_json::{Value, json};

enum ScanError {
    Invalid(usize, &'static str),
    Limit,
}

type ScanResult<T> = Result<T, ScanError>;

struct Scan<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Scan<'_> {
    fn byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn invalid<T>(&self, message: &'static str) -> ScanResult<T> {
        Err(ScanError::Invalid(self.pos, message))
    }

    fn whitespace(&mut self) {
        while matches!(self.byte(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn take(&mut self, token: u8) -> bool {
        if self.byte() == Some(token) {
            self.pos += 1;
            return true;
        }
        false
    }

    fn string(&mut self) -> ScanResult<()> {
        let quote = self.pos;
        self.pos += 1;
        while let Some(byte) = self.byte() {
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                0..=31 => return self.invalid("Invalid control character at"),
                b'\\' => match self.bytes.get(self.pos + 1) {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.pos += 2,
                    Some(b'u') => {
                        self.pos += 1;
                        if !self.bytes.get(self.pos + 1..self.pos + 5)
                            .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
                        {
                            return self.invalid("Invalid \\uXXXX escape");
                        }
                        self.pos += 5;
                    }
                    None => break,
                    _ => return self.invalid("Invalid \\escape"),
                },
                _ => self.pos += 1,
            }
        }
        Err(ScanError::Invalid(quote, "Unterminated string starting at"))
    }

    fn digits(&mut self) {
        while self.byte().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
    }

    fn number(&mut self) -> ScanResult<()> {
        let start = self.pos;
        self.take(b'-');
        if !self.byte().is_some_and(|b| b.is_ascii_digit()) {
            self.pos = start;
            return self.invalid("Expecting value");
        }
        if !self.take(b'0') {
            self.digits();
        }
        let whole = self.pos;
        if self.take(b'.') {
            let fraction = self.pos;
            self.digits();
            if fraction == self.pos {
                self.pos = whole;
            }
        }
        let mantissa = self.pos;
        if self.take(b'e') || self.take(b'E') {
            if !self.take(b'+') {
                self.take(b'-');
            }
            let exponent = self.pos;
            self.digits();
            if exponent == self.pos {
                self.pos = mantissa;
            }
        }
        Ok(())
    }

    fn container(&mut self, close: u8, depth: u32) -> ScanResult<()> {
        self.pos += 1;
        self.whitespace();
        if self.take(close) {
            return Ok(());
        }
        let object = close == b'}';
        loop {
            if object {
                if self.byte() != Some(b'"') {
                    return self.invalid("Expecting property name enclosed in double quotes");
                }
                self.string()?;
                self.whitespace();
                if !self.take(b':') {
                    return self.invalid("Expecting ':' delimiter");
                }
                self.whitespace();
            }
            self.value(depth)?;
            self.whitespace();
            if self.take(close) {
                return Ok(());
            }
            let comma = self.pos;
            if !self.take(b',') {
                return self.invalid("Expecting ',' delimiter");
            }
            self.whitespace();
            if self.byte() == Some(close) {
                return Err(ScanError::Invalid(comma, if object {
                    "Illegal trailing comma before end of object"
                } else {
                    "Illegal trailing comma before end of array"
                }));
            }
        }
    }

    fn value(&mut self, depth: u32) -> ScanResult<()> {
        if depth >= 128 {
            return Err(ScanError::Limit);
        }
        match self.byte() {
            Some(b'{') => self.container(b'}', depth + 1),
            Some(b'[') => self.container(b']', depth + 1),
            Some(b'"') => self.string(),
            Some(b'-' | b'0'..=b'9') if !self.bytes[self.pos..].starts_with(b"-Infinity") => self.number(),
            _ => match [b"true".as_slice(), b"false", b"null", b"NaN", b"Infinity", b"-Infinity"]
                .into_iter().find(|token| self.bytes[self.pos..].starts_with(token))
            {
                Some(token) => {
                    self.pos += token.len();
                    Ok(())
                }
                None => self.invalid("Expecting value"),
            },
        }
    }
}

pub(super) fn syntax_error(input: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(input).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut scan = Scan { bytes: text.as_bytes(), pos: 0 };
    scan.whitespace();
    let result = scan.value(0).and_then(|()| {
        scan.whitespace();
        if scan.pos == scan.bytes.len() { Ok(()) } else { scan.invalid("Extra data") }
    });
    let Err(ScanError::Invalid(position, detail)) = result else { return None };
    let offset = text.get(..position)?.chars().count();
    Some(json!({"detail": [{
        "type": "json_invalid", "loc": ["body", offset], "msg": "JSON decode error",
        "input": {}, "ctx": {"error": detail},
    }]}))
}

pub(super) fn missing_body() -> Value {
    json!({"detail": [{"type": "missing", "loc": ["body"], "msg": "Field required", "input": null}]})
}
