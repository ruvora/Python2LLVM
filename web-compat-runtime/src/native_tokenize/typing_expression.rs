//! Syntax validation for the discarded compile in pinned `typing._make_forward_ref`.
//! This recognizes a bounded subset and produces no AST, code object, or value.
use super::lexer::{DEDENT, INDENT, Lexer, NAME, NEWLINE, NUMBER, STRING, Step};

const MAX_BYTES: usize = 16 * 1024;
const MAX_TOKENS: usize = 2048;
const MAX_NESTING: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypingExpressionError {
    Malformed,
    Unsupported,
    Limit,
}
use TypingExpressionError::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Name,
    Keyword,
    Number,
    Text,
    Bytes,
    Constant,
    Newline,
    Dot,
    Comma,
    Union,
    Plus,
    Minus,
    OpenParen,
    CloseParen,
    OpenList,
    CloseList,
}

pub(crate) fn validate_typing_expression(argument: &str) -> Result<(), TypingExpressionError> {
    if argument.len() > MAX_BYTES {
        return Err(Limit);
    }
    if crate::forward_refs::is_name(argument) {
        return Ok(());
    }
    let tokens = lex(argument)?;
    let mut parser = Parser {
        tokens: &tokens,
        position: 0,
    };
    if parser.peek() == Some(Token::Keyword)
        && tokens
            .iter()
            .filter(|token| **token != Token::Newline)
            .count()
            == 1
    {
        return Err(Malformed);
    }
    parser.sequence(None, false, MAX_NESTING)?;
    while parser.take(Token::Newline) {}
    if parser.peek().is_some() {
        return Err(Malformed);
    }
    Ok(())
}

fn lex(argument: &str) -> Result<Vec<Token>, TypingExpressionError> {
    let mut lexer = Lexer::new(false);
    let mut lines = argument.split_inclusive('\n');
    let mut result = Vec::new();
    loop {
        let token = match lexer.step() {
            Step::NeedInput => {
                if let Some(line) = lines.next() {
                    lexer.feed(line.into());
                } else {
                    lexer.finish_input();
                }
                continue;
            }
            Step::Token(token) if token.kind == super::ENDMARKER => break,
            Step::Token(token) => token,
            Step::End => break,
            Step::Unsupported(reason) => return Err(classify_lexer_error(reason)),
        };
        let kind = match token.kind {
            NAME if matches!(token.text.as_str(), "None" | "False" | "True") => Token::Constant,
            NAME if crate::forward_refs::is_name(&token.text) => Token::Name,
            NAME => Token::Keyword,
            NUMBER => Token::Number,
            STRING => string_token(&token.text)?,
            NEWLINE => Token::Newline,
            INDENT | DEDENT => return Err(Malformed),
            _ => match token.text.as_str() {
                "." => Token::Dot,
                "," => Token::Comma,
                "|" => Token::Union,
                "+" => Token::Plus,
                "-" => Token::Minus,
                "(" => Token::OpenParen,
                ")" => Token::CloseParen,
                "[" => Token::OpenList,
                "]" => Token::CloseList,
                "..." => Token::Constant,
                _ => return Err(Unsupported),
            },
        };
        if result.len() == MAX_TOKENS {
            return Err(Limit);
        }
        result.push(kind);
    }
    Ok(result)
}

fn classify_lexer_error(reason: &str) -> TypingExpressionError {
    // Only failures whose lexical meaning makes the source invalid in Python.
    if [
        "null-byte",
        "unmatched or mismatched bracket",
        "EOF inside brackets",
        "invalid line-continuation",
        "EOF after line continuation",
        "unterminated single-quoted string",
        "unterminated multiline string",
        "non-ASCII bytes literal",
        "malformed numeric literal",
        "invalid numeric underscore",
        "invalid numeric base suffix",
        "leading-zero decimal literal",
    ]
    .iter()
    .any(|label| {
        reason
            .strip_prefix("tokenizer ")
            .is_some_and(|reason| reason.starts_with(*label))
    }) {
        Malformed
    } else {
        Unsupported
    }
}

fn string_token(text: &str) -> Result<Token, TypingExpressionError> {
    let offset = text.find(['\'', '"']).ok_or(Malformed)?;
    let prefix = text[..offset].to_ascii_lowercase();
    let bytes = prefix.contains('b');
    if !prefix.contains('r') {
        let mut chars = text[offset..].chars();
        while let Some(character) = chars.next() {
            if character != '\\' {
                continue;
            }
            let count = match chars.next() {
                Some('x') => 2,
                Some('u') if !bytes => 4,
                Some('U') if !bytes => 8,
                Some(
                    'n'
                    | 'r'
                    | 't'
                    | 'a'
                    | 'b'
                    | 'f'
                    | 'v'
                    | '\n'
                    | '\r'
                    | '\\'
                    | '\''
                    | '"'
                    | '0'..='7',
                ) => continue,
                // Named Unicode escapes and warnings for unknown escapes are
                // handled outside this recognizer.
                _ => return Err(Unsupported),
            };
            let mut value = 0;
            for _ in 0..count {
                value = value * 16
                    + chars
                        .next()
                        .and_then(|character| character.to_digit(16))
                        .ok_or(Malformed)?;
            }
            if value > 0x10ffff && count == 8 {
                return Err(Malformed);
            }
        }
    }
    Ok(if bytes { Token::Bytes } else { Token::Text })
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.position).copied()
    }

    fn take(&mut self, token: Token) -> bool {
        if self.peek() != Some(token) {
            return false;
        }
        self.position += 1;
        true
    }

    fn sequence(
        &mut self,
        close: Option<Token>,
        allow_empty: bool,
        depth: usize,
    ) -> Result<(), TypingExpressionError> {
        let is_end = |token| token == close || close.is_none() && token == Some(Token::Newline);
        if is_end(self.peek()) {
            return if allow_empty { Ok(()) } else { Err(Malformed) };
        }
        loop {
            self.union(depth)?;
            if !self.take(Token::Comma) || is_end(self.peek()) {
                return Ok(());
            }
        }
    }

    fn union(&mut self, depth: usize) -> Result<(), TypingExpressionError> {
        loop {
            self.primary(depth)?;
            if !self.take(Token::Union) {
                return Ok(());
            }
        }
    }

    fn primary(&mut self, depth: usize) -> Result<(), TypingExpressionError> {
        let depth = depth.checked_sub(1).ok_or(Limit)?;
        match self.peek() {
            Some(Token::Name | Token::Number | Token::Constant) => self.position += 1,
            Some(token @ (Token::Text | Token::Bytes)) => while self.take(token) {},
            Some(Token::Plus | Token::Minus) => {
                self.position += 1;
                if !self.take(Token::Number) {
                    return Err(Unsupported);
                }
            }
            Some(Token::OpenParen) => {
                self.delimited(Token::OpenParen, Token::CloseParen, true, depth)?
            }
            Some(Token::OpenList) => {
                self.delimited(Token::OpenList, Token::CloseList, true, depth)?
            }
            Some(Token::Keyword) => return Err(Unsupported),
            _ => return Err(Malformed),
        }
        loop {
            match self.peek() {
                Some(Token::OpenList) => {
                    self.delimited(Token::OpenList, Token::CloseList, false, depth)?
                }
                Some(Token::Dot) => {
                    self.position += 1;
                    if !self.take(Token::Name) {
                        return Err(Malformed);
                    }
                }
                Some(Token::Plus | Token::Minus) => {
                    return Err(
                        if matches!(
                            self.tokens.get(self.position + 1),
                            None | Some(
                                Token::Newline
                                    | Token::CloseList
                                    | Token::CloseParen
                                    | Token::Comma
                            )
                        ) {
                            Malformed
                        } else {
                            Unsupported
                        },
                    );
                }
                Some(Token::OpenParen | Token::Keyword) => return Err(Unsupported),
                _ => return Ok(()),
            }
        }
    }

    fn delimited(
        &mut self,
        open: Token,
        close: Token,
        allow_empty: bool,
        depth: usize,
    ) -> Result<(), TypingExpressionError> {
        if !self.take(open) {
            return Err(Malformed);
        }
        self.sequence(Some(close), allow_empty, depth)?;
        if !self.take(close) {
            return Err(Malformed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_type_expression_syntax_without_resolving_names_or_quoted_payloads() {
        for source in [
            "str",
            "变量",
            "None",
            "pkg.Alias",
            "str # comment\n",
            "A[B,]",
            "A[()]",
            "Literal['x + (', 'a b', '']",
            "'Unknown' | None",
            "Callable[[dict[str, 'A']], 'B']",
            "Required[Literal['format']]",
            "tuple[Unresolved, ...]",
            "Literal[1, -2, +3]",
            "(A | B)[C]",
        ] {
            assert_eq!(validate_typing_expression(source), Ok(()), "{source:?}");
        }
    }

    #[test]
    fn distinguishes_malformed_syntax_from_unsupported_grammar_and_limits() {
        for source in [
            "",
            "class",
            " list",
            "list[",
            "a b",
            "A[,,]",
            "list[str]]",
            "x +",
            "str\0",
            "'\\xZZ'",
        ] {
            assert_eq!(
                validate_typing_expression(source),
                Err(Malformed),
                "{source:?}"
            );
        }
        for source in [
            "lambda: 1",
            "[x for x in xs]",
            "Factory(A)",
            "A[1:2]",
            "x - y",
            "tuple[*Ts]",
        ] {
            assert_eq!(
                validate_typing_expression(source),
                Err(Unsupported),
                "{source:?}"
            );
        }
        let nested = format!(
            "{}A{}",
            "[".repeat(MAX_NESTING + 1),
            "]".repeat(MAX_NESTING + 1)
        );
        assert_eq!(validate_typing_expression(&nested), Err(Limit));
        assert_eq!(
            validate_typing_expression(&"A".repeat(MAX_BYTES + 1)),
            Err(Limit)
        );
    }
}
