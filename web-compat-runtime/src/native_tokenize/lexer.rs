//! Incremental data lexer for the native `_tokenize` iterator.
//!
//! Input is supplied one physical readline chunk at a time. This module never
//! invokes a Python callback and never treats temporary input exhaustion as
//! actual EOF. Unsupported syntax remains an explicit lexical boundary.
use std::collections::VecDeque;

pub(super) const NAME: i64 = 1;
pub(super) const NUMBER: i64 = 2;
pub(super) const STRING: i64 = 3;
pub(super) const NEWLINE: i64 = 4;
pub(super) const INDENT: i64 = 5;
pub(super) const DEDENT: i64 = 6;
const OP: i64 = 55;
const COMMENT: i64 = 65;
const NL: i64 = 66;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub(super) kind: i64,
    pub(super) text: String,
    pub(super) start: (i64, i64),
    pub(super) end: (i64, i64),
    pub(super) line: String,
}
#[derive(Debug)]
pub(super) enum Step {
    NeedInput,
    Token(Token),
    End,
    Unsupported(&'static str),
}

#[derive(Debug)]
struct Chunk {
    raw: String,
    chars: Vec<char>,
    row: i64,
    position: usize,
    implicit_newline: bool,
    indentation_done: bool,
}
impl Chunk {
    fn column(&self) -> i64 { self.position as i64 }
    fn at(&self, offset: usize) -> Option<char> { self.chars.get(self.position + offset).copied() }
    fn text(&self, start: usize, end: usize) -> String { self.chars[start..end].iter().collect() }
    fn line_ending(&self) -> Option<usize> {
        match (self.at(0), self.at(1)) {
            (Some('\r'), Some('\n')) => Some(2),
            (Some('\n'), _) => Some(1),
            _ => None,
        }
    }
    fn token(&self, kind: i64, start: usize, end: usize) -> Token {
        Token {kind, text: self.text(start, end), start: (self.row, start as i64),
            end: (self.row, end as i64), line: self.raw.clone()}
    }
    fn complete_lexical_line(&self) -> String { self.chars.iter().collect() }
}

#[derive(Debug)]
struct StringState {
    start: (i64, i64),
    quote: char,
    triple: bool,
    bytes: bool,
    escaped: bool,
    text: String,
    preceding_lines: String,
}

#[derive(Debug)]
pub(super) struct Lexer {
    extra_tokens: bool,
    current: Option<Chunk>,
    row: i64,
    cached_line: String,
    cached_row: Option<i64>,
    indents: Vec<(usize, usize)>,
    brackets: Vec<char>,
    pending: VecDeque<Token>,
    string: Option<StringState>,
    logical_has_code: bool,
    continued_line: bool,
    input_finished: bool,
    emitted_endmarker: bool,
    fault: Option<&'static str>,
}

impl Lexer {
    pub(super) fn new(extra_tokens: bool) -> Self {
        Self {extra_tokens, current: None, row: 0, cached_line: String::new(), cached_row: None, indents: vec![(0, 0)],
            brackets: Vec::new(), pending: VecDeque::new(), string: None,
            logical_has_code: false, continued_line: false, input_finished: false,
            emitted_endmarker: false, fault: None}
    }

    pub(super) fn feed(&mut self, raw: String) {
        if raw.is_empty() { self.finish_input(); return; }
        if self.input_finished || self.current.is_some() {
            self.fault = Some("tokenizer input was supplied outside a NeedInput boundary"); return;
        }
        // readline's ordinary physical-line contract is the supported input
        // scope. Arbitrary blocks need an independent CP line-buffer oracle.
        if raw.strip_suffix('\n').unwrap_or(&raw).contains('\n') {
            self.fault = Some("tokenizer readline chunks containing multiple physical lines are not implemented"); return;
        }
        if raw.contains('\0') {
            self.fault = Some("tokenizer null-byte SyntaxError metadata is not implemented"); return;
        }
        let implicit_newline = !raw.ends_with('\n');
        let mut chars: Vec<char> = raw.chars().collect();
        if chars.iter().enumerate().any(|(i, c)| *c == '\r' && chars.get(i + 1) != Some(&'\n')) {
            self.fault = Some("tokenizer bare carriage-return input is not implemented"); return;
        }
        if implicit_newline { chars.push('\n'); }
        self.row += 1;
        self.current = Some(Chunk {raw, chars, row: self.row, position: 0, implicit_newline,
            indentation_done: self.string.is_some() || !self.brackets.is_empty() || self.continued_line});
        self.continued_line = false;
    }

    pub(super) fn finish_input(&mut self) { self.input_finished = true; }

    fn fail(&mut self, reason: &'static str) -> Step {
        self.fault = Some(reason); Step::Unsupported(reason)
    }

    pub(super) fn step(&mut self) -> Step {
        let result = self.next_step();
        if let Step::Token(token) = &result {
            self.cached_row = Some(token.start.0);
            self.cached_line.clone_from(&token.line);
        }
        result
    }

    fn next_step(&mut self) -> Step {
        loop {
            if let Some(reason) = self.fault { return Step::Unsupported(reason); }
            if let Some(token) = self.pending.pop_front() { return Step::Token(token); }
            if self.string.is_some() {
                return self.string_step();
            }
            let Some(mut chunk) = self.current.take() else {
                return if self.input_finished { self.eof_step() } else { Step::NeedInput };
            };
            if chunk.position == chunk.chars.len() { continue; }
            if !chunk.indentation_done {
                chunk.indentation_done = true;
                if let Err(reason) = self.indentation(&mut chunk) { return self.fail(reason); }
                self.current = Some(chunk);
                if let Some(token) = self.pending.pop_front() { return Step::Token(token); }
                continue;
            }
            let start = chunk.position;
            let character = chunk.at(0).expect("current lexical character");
            if matches!(character, ' ' | '\t' | '\x0c') {
                chunk.position += 1; self.current = Some(chunk); continue;
            }
            if let Some(width) = chunk.line_ending() {
                let kind = if !self.brackets.is_empty() || !self.logical_has_code { NL } else { NEWLINE };
                let mut token = chunk.token(kind, start, start + width);
                if chunk.implicit_newline { token.text.clear(); }
                if !self.extra_tokens {
                    token.text.clear(); token.end = token.start;
                }
                chunk.position += width;
                if kind == NEWLINE { self.logical_has_code = false; }
                self.current = Some(chunk);
                if kind == NL && !self.extra_tokens { continue; }
                return Step::Token(token);
            }
            if character == '#' {
                while chunk.at(0).is_some() && chunk.line_ending().is_none() { chunk.position += 1; }
                let token = chunk.token(COMMENT, start, chunk.position);
                self.current = Some(chunk);
                if !self.extra_tokens { continue; }
                return Step::Token(token);
            }
            if character == '\\' {
                chunk.position += 1;
                let Some(width) = chunk.line_ending() else {
                    return self.fail("tokenizer invalid line-continuation SyntaxError metadata is not implemented");
                };
                chunk.position += width;
                self.continued_line = true;
                self.current = Some(chunk);
                continue;
            }
            if character == '\'' || character == '"' {
                self.begin_string(chunk, start, start, false);
                continue;
            }
            if identifier_start(character) {
                chunk.position += 1;
                while chunk.at(0).is_some_and(identifier_continue) { chunk.position += 1; }
                let spelling = chunk.text(start, chunk.position);
                if matches!(chunk.at(0), Some('\'' | '"')) {
                    let prefix = spelling.to_ascii_lowercase();
                    if matches!(prefix.as_str(), "f" | "fr" | "rf" | "t" | "tr" | "rt") {
                        return self.fail("incremental f-string and t-string tokenization is not implemented");
                    }
                    if matches!(prefix.as_str(), "r" | "u" | "b" | "br" | "rb") {
                        let quote_position = chunk.position;
                        self.begin_string(chunk, start, quote_position, prefix.contains('b'));
                        continue;
                    }
                }
                let token = chunk.token(NAME, start, chunk.position);
                self.logical_has_code = true; self.current = Some(chunk);
                return Step::Token(token);
            }
            if character.is_ascii_digit() || (character == '.' && chunk.at(1).is_some_and(|c| c.is_ascii_digit())) {
                match number_end(&chunk.chars, start) {
                    Ok(end) => {
                        chunk.position = end;
                        let token = chunk.token(NUMBER, start, end);
                        self.logical_has_code = true; self.current = Some(chunk);
                        return Step::Token(token);
                    }
                    Err(reason) => return self.fail(reason),
                }
            }
            let Some((width, exact)) = operator(&chunk.chars[start..], self.extra_tokens) else {
                return self.fail("tokenizer unsupported character or malformed token requires SyntaxError metadata");
            };
            match character {
                '(' | '[' | '{' => self.brackets.push(character),
                ')' | ']' | '}' => {
                    let expected = match character { ')' => '(', ']' => '[', _ => '{' };
                    if self.brackets.pop() != Some(expected) {
                        return self.fail("tokenizer unmatched or mismatched bracket SyntaxError metadata is not implemented");
                    }
                }
                _ => {}
            }
            chunk.position += width;
            let token = chunk.token(if self.extra_tokens { OP } else { exact }, start, chunk.position);
            self.logical_has_code = true; self.current = Some(chunk);
            return Step::Token(token);
        }
    }

    fn indentation(&mut self, chunk: &mut Chunk) -> Result<(), &'static str> {
        let (mut column, mut alternate) = (0usize, 0usize);
        while let Some(character) = chunk.at(0) {
            match character {
                ' ' => { column += 1; alternate += 1; }
                '\t' => { column = (column / 8 + 1) * 8; alternate += 1; }
                '\x0c' => { column = 0; alternate = 0; }
                _ => break,
            }
            chunk.position += 1;
        }
        if chunk.at(0) == Some('#') || chunk.line_ending().is_some() { return Ok(()); }
        let top = *self.indents.last().expect("root indentation");
        if column == top.0 {
            if alternate != top.1 { return Err("tokenizer inconsistent tabs/spaces requires TabError metadata"); }
        } else if column > top.0 {
            if alternate <= top.1 { return Err("tokenizer inconsistent tabs/spaces requires TabError metadata"); }
            if self.indents.len() >= 100 { return Err("tokenizer indentation-depth error metadata is not implemented"); }
            self.indents.push((column, alternate));
            let mut token = chunk.token(INDENT, 0, chunk.position);
            if !self.extra_tokens { token.text.clear(); token.start.1 = -1; token.end.1 = -1; }
            self.pending.push_back(token);
        } else {
            let Some(index) = self.indents.iter().rposition(|indent| indent.0 == column) else {
                return Err("tokenizer inconsistent dedent requires IndentationError metadata");
            };
            if self.indents[index].1 != alternate { return Err("tokenizer inconsistent tabs/spaces requires TabError metadata"); }
            while self.indents.len() > index + 1 {
                self.indents.pop();
                let col = if self.extra_tokens { chunk.column() } else { -1 };
                self.pending.push_back(Token {kind: DEDENT, text: String::new(), start: (chunk.row, col), end: (chunk.row, col), line: chunk.raw.clone()});
            }
        }
        Ok(())
    }

    fn begin_string(&mut self, mut chunk: Chunk, start: usize, quote_position: usize, bytes: bool) {
        let quote = chunk.chars[quote_position];
        let triple = chunk.chars.get(quote_position + 1) == Some(&quote) && chunk.chars.get(quote_position + 2) == Some(&quote);
        chunk.position = quote_position + if triple { 3 } else { 1 };
        self.string = Some(StringState {start: (chunk.row, start as i64), quote, triple, bytes,
            escaped: false, text: chunk.text(start, chunk.position), preceding_lines: String::new()});
        self.current = Some(chunk);
    }

    fn string_step(&mut self) -> Step {
        let Some(mut chunk) = self.current.take() else {
            return if self.input_finished { self.fail("tokenizer unterminated multiline string requires SyntaxError metadata") } else { Step::NeedInput };
        };
        let mut string = self.string.take().expect("active native string");
        while let Some(character) = chunk.at(0) {
            if string.bytes && !character.is_ascii() {
                return self.fail("non-ASCII bytes literal tokenization requires SyntaxError metadata");
            }
            if string.escaped {
                string.text.push(character); chunk.position += 1; string.escaped = false;
                if character == '\r' && chunk.at(0) == Some('\n') { string.text.push('\n'); chunk.position += 1; }
                continue;
            }
            if character == '\\' {
                string.text.push(character); chunk.position += 1; string.escaped = true; continue;
            }
            if character == string.quote {
                let width = if string.triple { 3 } else { 1 };
                if !string.triple || (chunk.at(1) == Some(string.quote) && chunk.at(2) == Some(string.quote)) {
                    for _ in 0..width { string.text.push(string.quote); }
                    chunk.position += width;
                    let mut line = string.preceding_lines; line.push_str(&chunk.raw);
                    let token = Token {kind: STRING, text: string.text, start: string.start,
                        end: (chunk.row, chunk.column()), line};
                    self.logical_has_code = true; self.current = Some(chunk);
                    return Step::Token(token);
                }
            }
            if !string.triple && chunk.line_ending().is_some() {
                return self.fail("tokenizer unterminated single-quoted string requires SyntaxError metadata");
            }
            string.text.push(character); chunk.position += 1;
        }
        string.preceding_lines.push_str(&chunk.complete_lexical_line());
        self.string = Some(string);
        // A complete physical chunk is consumed, but the token is incomplete.
        // The caller may perform exactly its next demanded read, then feed it.
        if self.input_finished { self.fail("tokenizer unterminated multiline string requires SyntaxError metadata") } else { Step::NeedInput }
    }

    fn eof_step(&mut self) -> Step {
        if self.emitted_endmarker { return Step::End; }
        if !self.brackets.is_empty() {
            return self.fail("tokenizer EOF inside brackets requires SyntaxError metadata");
        }
        if self.continued_line { return self.fail("tokenizer EOF after line continuation requires SyntaxError metadata"); }
        let (row, col, line) = if self.extra_tokens { (self.row + 1, 0, String::new()) }
            else { (self.row, -1, if self.cached_row == Some(self.row) { self.cached_line.clone() } else { String::new() }) };
        if self.indents.len() > 1 {
            self.indents.pop();
            return Step::Token(Token {kind: DEDENT, text: String::new(), start: (row, col), end: (row, col), line});
        }
        self.emitted_endmarker = true;
        if self.row == 0 && !self.extra_tokens { return Step::End; }
        Step::Token(Token {kind: 0, text: String::new(), start: (row, col), end: (row, col), line})
    }
}

fn identifier_start(character: char) -> bool {
    if character.is_ascii() { return character.is_ascii_alphabetic() || character == '_'; }
    crate::slots::valid_identifier(&character.to_string())
}
fn identifier_continue(character: char) -> bool {
    if character.is_ascii() { return character.is_ascii_alphanumeric() || character == '_'; }
    let mut text = String::from("a"); text.push(character);
    crate::slots::valid_identifier(&text)
}

fn digits(chars: &[char], mut position: usize, radix: u32, prefix_underscore: bool) -> Result<usize, &'static str> {
    if prefix_underscore && chars.get(position) == Some(&'_') { position += 1; }
    if !chars.get(position).is_some_and(|c| c.is_ascii() && c.is_digit(radix)) {
        return Err("tokenizer malformed numeric literal requires SyntaxError metadata");
    }
    position += 1;
    loop {
        if chars.get(position).is_some_and(|c| c.is_ascii() && c.is_digit(radix)) { position += 1; }
        else if chars.get(position) == Some(&'_') {
            if !chars.get(position + 1).is_some_and(|c| c.is_ascii() && c.is_digit(radix)) {
                return Err("tokenizer malformed numeric underscore requires SyntaxError metadata");
            }
            position += 2;
        } else { break; }
    }
    Ok(position)
}
fn number_end(chars: &[char], start: usize) -> Result<usize, &'static str> {
    let mut position = start;
    if chars[start] == '0' {
        if let Some(radix) = chars.get(start + 1).and_then(|c| match c { 'x' | 'X' => Some(16), 'o' | 'O' => Some(8), 'b' | 'B' => Some(2), _ => None }) {
            position = digits(chars, start + 2, radix, true)?;
            if chars.get(position).is_some_and(|c| identifier_continue(*c)) {
                return Err("tokenizer invalid base-numeric suffix requires SyntaxError metadata");
            }
            return Ok(position);
        }
    }
    let mut floating = chars[start] == '.';
    if !floating { position = digits(chars, position, 10, false)?; }
    if chars.get(position) == Some(&'.') {
        floating = true; position += 1;
        if chars.get(position).is_some_and(|c| c.is_ascii_digit()) { position = digits(chars, position, 10, false)?; }
    }
    if matches!(chars.get(position), Some('e' | 'E')) {
        floating = true; position += 1;
        if matches!(chars.get(position), Some('+' | '-')) { position += 1; }
        position = digits(chars, position, 10, false)?;
    }
    let imaginary = matches!(chars.get(position), Some('j' | 'J'));
    if imaginary { position += 1; }
    if chars.get(position).is_some_and(|c| identifier_continue(*c)) {
        return Err("tokenizer invalid numeric suffix requires SyntaxError metadata");
    }
    if !floating && !imaginary && chars[start] == '0' && chars[start..position].iter().any(|c| matches!(c, '1'..='9')) {
        return Err("tokenizer leading-zero decimal literal requires SyntaxError metadata");
    }
    Ok(position)
}

fn operator(chars: &[char], extra: bool) -> Option<(usize, i64)> {
    const OPERATORS: &[(&str, i64)] = &[
        ("**=", 46), ("//=", 48), ("<<=", 44), (">>=", 45), ("...", 52),
        ("==", 27), ("!=", 28), ("<=", 29), (">=", 30), ("<<", 33), (">>", 34),
        ("**", 35), ("+=", 36), ("-=", 37), ("*=", 38), ("/=", 39), ("%=", 40),
        ("&=", 41), ("|=", 42), ("^=", 43), ("//", 47), ("@=", 50), ("->", 51), (":=", 53),
        ("(", 7), (")", 8), ("[", 9), ("]", 10), (":", 11), (",", 12), (";", 13),
        ("+", 14), ("-", 15), ("*", 16), ("/", 17), ("|", 18), ("&", 19),
        ("<", 20), (">", 21), ("=", 22), (".", 23), ("%", 24), ("{", 25), ("}", 26),
        ("~", 31), ("^", 32), ("@", 49), ("!", 54),
    ];
    for &(text, kind) in OPERATORS {
        if text.chars().zip(chars.iter().copied()).all(|(a, b)| a == b) && chars.len() >= text.len() {
            return Some((text.len(), kind));
        }
    }
    if extra && chars.first() == Some(&'$') { return Some((1, OP)); }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn token(lexer: &mut Lexer) -> Token {
        match lexer.step() { Step::Token(token) => token, other => panic!("expected token, got {other:?}") }
    }
    fn drain(extra: bool, chunks: &[&str]) -> (Vec<Token>, usize) {
        let mut lexer = Lexer::new(extra);
        let mut chunks = chunks.iter();
        let mut calls = 0;
        let mut tokens = Vec::new();
        loop {
            match lexer.step() {
                Step::NeedInput => {
                    calls += 1;
                    match chunks.next() { Some(chunk) => lexer.feed((*chunk).into()), None => lexer.finish_input() }
                }
                Step::Token(token) => tokens.push(token),
                Step::End => return (tokens, calls),
                other => panic!("unexpected common-token boundary {other:?}"),
            }
        }
    }
    #[test]
    fn pending_line_tokens_never_demand_a_later_callback_and_implicit_newline_is_distinct() {
        let mut lexer = Lexer::new(true);
        assert!(matches!(lexer.step(), Step::NeedInput));
        lexer.feed("x=1".into());
        assert_eq!(token(&mut lexer), Token {kind: NAME, text: "x".into(), start:(1,0), end:(1,1), line:"x=1".into()});
        assert_eq!(token(&mut lexer).text, "=");
        assert_eq!(token(&mut lexer).text, "1");
        assert_eq!(token(&mut lexer), Token {kind: NEWLINE, text: "".into(), start:(1,3), end:(1,4), line:"x=1".into()});
        assert!(matches!(lexer.step(), Step::NeedInput));
        lexer.finish_input();
        assert_eq!(token(&mut lexer), Token {kind:0, text:"".into(), start:(2,0), end:(2,0), line:"".into()});
        assert!(matches!(lexer.step(), Step::End));
        assert!(matches!(lexer.step(), Step::End));
    }
    #[test]
    fn multiline_strings_wait_only_for_the_chunks_needed_to_complete_the_actual_token() {
        let mut lexer = Lexer::new(true);
        lexer.feed("text = \"\"\"first\n".into());
        assert_eq!(token(&mut lexer).text, "text");
        assert_eq!(token(&mut lexer).text, "=");
        assert!(matches!(lexer.step(), Step::NeedInput));
        lexer.feed("second🙂\n".into());
        assert!(matches!(lexer.step(), Step::NeedInput));
        lexer.feed("last\"\"\"\n".into());
        assert_eq!(token(&mut lexer), Token {kind:STRING, text:"\"\"\"first\nsecond🙂\nlast\"\"\"".into(),
            start:(1,7), end:(3,7), line:"text = \"\"\"first\nsecond🙂\nlast\"\"\"\n".into()});
        assert_eq!(token(&mut lexer), Token {kind:NEWLINE, text:"\n".into(), start:(3,7), end:(3,8), line:"last\"\"\"\n".into()});
    }
    #[test]
    fn exact_generic_crlf_unicode_and_indentation_fields_follow_cpython() {
        let (tokens, calls) = drain(true, &["if True:\r\n", "\t名 = (1 +\r\n", "\t     2)\r\n", "last = 0"]);
        assert_eq!(calls, 5);
        assert_eq!(tokens[3], Token {kind:NEWLINE, text:"\r\n".into(), start:(1,8), end:(1,10), line:"if True:\r\n".into()});
        assert_eq!(tokens[4], Token {kind:INDENT, text:"\t".into(), start:(2,0), end:(2,1), line:"\t名 = (1 +\r\n".into()});
        assert_eq!(tokens[5].start, (2,1)); assert_eq!(tokens[5].end, (2,2));
        assert_eq!(tokens.iter().find(|t|t.kind==DEDENT).unwrap().start, (4,0));
        let (tokens, _) = drain(false, &["if x:\n", "    y\n"]);
        assert_eq!(tokens[2].kind, 11);
        assert_eq!(tokens[4], Token {kind:INDENT, text:"".into(), start:(2,-1), end:(2,-1), line:"    y\n".into()});
        assert_eq!(tokens.last().unwrap(), &Token {kind:0, text:"".into(), start:(2,-1), end:(2,-1), line:"    y\n".into()});
        let (tokens, calls) = drain(false, &["# comment\n"]);
        assert_eq!(calls, 2);
        assert_eq!(tokens, vec![Token {kind:0, text:"".into(), start:(1,-1), end:(1,-1), line:"".into()}]);
    }
    #[test]
    fn valid_numbers_prefixes_and_native_boundaries_are_not_fake_token_substitutions() {
        let numbers = ["0", "00", "1_000", "0x_ab", "0b10_01", "0o7_1", "1.", ".5", "1e-2", "1_2.3_4e+5_6", "4j"];
        let source = format!("{}\n", numbers.join(" "));
        let (tokens, _) = drain(true, &[&source]);
        assert_eq!(tokens.iter().filter(|t|t.kind==NUMBER).map(|t|t.text.as_str()).collect::<Vec<_>>(), numbers);
        let (tokens, _) = drain(true, &["'a' r'x' b'hi' u'' rb'\\x00'\n"]);
        assert_eq!(tokens.iter().filter(|t|t.kind==STRING).map(|t|t.text.as_str()).collect::<Vec<_>>(), vec!["'a'", "r'x'", "b'hi'", "u''", "rb'\\x00'"]);
        let mut lexer = Lexer::new(true); lexer.feed("x = f'{value}'\n".into());
        assert_eq!(token(&mut lexer).kind, NAME); assert_eq!(token(&mut lexer).kind, OP);
        assert!(matches!(lexer.step(), Step::Unsupported(_)));
        assert!(matches!(lexer.step(), Step::Unsupported(_)));
        let mut lexer = Lexer::new(true); lexer.feed("if x:\n".into());
        for _ in 0..4 { token(&mut lexer); }
        assert!(matches!(lexer.step(), Step::NeedInput)); lexer.feed("\tpass\n".into());
        for _ in 0..3 { token(&mut lexer); }
        assert!(matches!(lexer.step(), Step::NeedInput)); lexer.feed("    pass\n".into());
        assert!(matches!(lexer.step(), Step::Unsupported(_)));
    }
}
