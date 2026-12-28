use rustpython_ast::Visitor;
use rustpython_parser::{Mode, Tok, ast};

/// RustPython replaces lone surrogate escapes with U+FFFD. Reject that input
/// before it can silently change the program's string value.
pub fn validate(body: &[ast::Stmt], source: &str) -> Result<(), (u32, String)> {
    struct Check<'a> {
        source: &'a str,
        error: Option<(u32, String)>,
    }
    impl Visitor for Check<'_> {
        fn visit_match_case(&mut self, node: ast::MatchCase) {
            self.visit_pattern(node.pattern);
            if let Some(guard) = node.guard {
                self.visit_expr(*guard);
            }
            for statement in node.body {
                self.visit_stmt(statement);
            }
        }
        fn visit_expr_constant(&mut self, node: ast::ExprConstant) {
            let ast::Constant::Str(value) = node.value else {
                return;
            };
            if !value.contains('\u{fffd}') || self.error.is_some() {
                return;
            }
            let start = u32::from(node.range.start()) as usize;
            let end = u32::from(node.range.end()) as usize;
            let Some(literal) = self.source.get(start..end) else {
                return;
            };
            for token in
                rustpython_parser::lexer::lex(literal, Mode::Expression).filter_map(Result::ok)
            {
                let (Tok::String { kind, .. }, range) = token else {
                    continue;
                };
                if kind.is_raw() {
                    continue;
                }
                let token_start = u32::from(range.start()) as usize;
                let text = &literal.as_bytes()[token_start..u32::from(range.end()) as usize];
                let mut index = 0;
                while index + 1 < text.len() {
                    if text[index] != b'\\' {
                        index += 1;
                        continue;
                    }
                    let width = match text[index + 1] {
                        b'u' => 4,
                        b'U' => 8,
                        _ => {
                            index += 2;
                            continue;
                        }
                    };
                    if let Some(digits) = text.get(index + 2..index + 2 + width) {
                        if let Ok(digits) = std::str::from_utf8(digits) {
                            if let Ok(codepoint) = u32::from_str_radix(digits, 16) {
                                if (0xd800..=0xdfff).contains(&codepoint) {
                                    self.error = Some(((start + token_start + index) as u32, "str stores Unicode scalar values; an isolated surrogate escape cannot be represented (use a raw string for literal backslash-u text)".into()));
                                    return;
                                }
                            }
                        }
                    }
                    index += 2 + width;
                }
            }
        }
    }
    let mut check = Check {
        source,
        error: None,
    };
    for statement in body {
        check.visit_stmt(statement.clone());
    }
    check.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    #[test]
    fn lone_surrogates_are_diagnosed_and_raw_escape_text_is_preserved() {
        for source in [
            r#"value: str = "\ud800""#,
            r#"value: str = "\U0000DFFF""#,
            r#"value: str = f"\ud800""#,
        ] {
            let errors = crate::frontend::analyze(source, "unicode.py").unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|error| error.line == 1 && error.message.contains("isolated surrogate")),
                "{errors:?}"
            );
        }
        for source in [
            r#"value: str = r"\ud800""#,
            r#"value: str = "\\ud800""#,
            "value: str = \"😀�\"",
        ] {
            crate::frontend::analyze(source, "unicode.py").unwrap();
        }
    }
}
