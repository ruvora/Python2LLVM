//! Bound parser work independently of the recursive module loader's stack.
//!
//! RustPython's generated LALR reduction has a large debug stack frame, and an
//! f-string expression invokes that parser again. A fresh worker prevents an
//! ordinary f-string in a dependency from sharing the loader's Windows stack.
use ast::Ranged;
use rustpython_parser::{Mode, Parse, Tok, ast, lexer, text_size::TextSize};
use std::fmt;

const PARSER_STACK_BYTES: usize = 8 * 1024 * 1024;
const MAX_LEXICAL_NESTING: usize = 128;
const MAX_FSTRING_BRACE_NESTING: usize = 8;
const MAX_AST_DEPTH: usize = 64;

#[derive(Debug)]
pub struct ParseFailure {
    pub offset: TextSize,
    pub source_path: String,
    message: String,
}
impl fmt::Display for ParseFailure {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.message)
    }
}
impl std::error::Error for ParseFailure {}

fn failure(filename: &str, offset: TextSize, message: impl Into<String>) -> ParseFailure {
    ParseFailure {
        offset,
        source_path: filename.into(),
        message: message.into(),
    }
}

fn lexical_budget(source: &str, filename: &str, mode: Mode) -> Result<(), ParseFailure> {
    let mut delimiters = 0_usize;
    let mut indents = 0_usize;
    for token in lexer::lex(source, mode) {
        let Ok((token, range)) = token else {
            // Keep the parser's exact lexical error and source offset.
            break;
        };
        match token {
            Tok::Lpar | Tok::Lsqb | Tok::Lbrace => delimiters += 1,
            Tok::Rpar | Tok::Rsqb | Tok::Rbrace => delimiters = delimiters.saturating_sub(1),
            Tok::Indent => indents += 1,
            Tok::Dedent => indents = indents.saturating_sub(1),
            Tok::String { value, kind, .. } if kind.is_any_fstring() => {
                // Nested f-string expressions recursively invoke the generated
                // parser. Count brace nesting conservatively before any such
                // invocation; escaped doubled braces do not consume the budget.
                let bytes = value.as_bytes();
                let mut index = 0;
                let mut braces = 0_usize;
                while index < bytes.len() {
                    if braces == 0
                        && matches!(bytes[index], b'{' | b'}')
                        && bytes.get(index + 1) == Some(&bytes[index])
                    {
                        index += 2;
                        continue;
                    }
                    match bytes[index] {
                        b'{' => braces += 1,
                        b'}' => braces = braces.saturating_sub(1),
                        _ => {}
                    }
                    if braces > MAX_FSTRING_BRACE_NESTING {
                        return Err(failure(
                            filename,
                            range.start(),
                            format!(
                                "compiler f-string brace nesting limit ({MAX_FSTRING_BRACE_NESTING}) exceeded; deeper source syntax is not supported yet"
                            ),
                        ));
                    }
                    index += 1;
                }
            }
            _ => {}
        }
        if delimiters + indents > MAX_LEXICAL_NESTING {
            return Err(failure(
                filename,
                range.start(),
                format!(
                    "compiler lexical nesting limit ({MAX_LEXICAL_NESTING}) exceeded; deeper source syntax is not supported yet"
                ),
            ));
        }
    }
    Ok(())
}

/// Preserve parser filenames, byte offsets and syntax messages. Worker failures
/// are compilation errors; a failed parse never produces an empty success AST.
fn on_parser_stack<T: Send>(
    filename: &str,
    parse: impl FnOnce() -> Result<T, ParseFailure> + Send,
) -> Result<T, ParseFailure> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("pyrustc-parser".into())
            .stack_size(PARSER_STACK_BYTES)
            .spawn_scoped(scope, parse)
            .map_err(|error| {
                failure(
                    filename,
                    TextSize::from(0),
                    format!("cannot start compiler parser worker: {error}"),
                )
            })?;
        worker.join().unwrap_or_else(|panic| {
            let detail = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic payload");
            Err(failure(
                filename,
                TextSize::from(0),
                format!("compiler parser worker failed: {detail}"),
            ))
        })
    })
}

fn checked_ast(body: ast::Suite, filename: &str) -> Result<ast::Suite, ParseFailure> {
    if let Some(offset) = crate::parsing_depth::excessive_ast_depth(&body, MAX_AST_DEPTH) {
        // Even the rejected tree may be too deep for recursive destruction.
        // Dispose of it on the parser worker iteratively.
        crate::parsing_depth::drop_suite_iteratively(body);
        return Err(failure(
            filename,
            offset,
            format!(
                "compiler AST nesting limit ({MAX_AST_DEPTH}) exceeded; deeper source syntax is not supported yet"
            ),
        ));
    }
    Ok(body)
}

pub fn parse_suite(source: &str, filename: &str) -> Result<ast::Suite, ParseFailure> {
    on_parser_stack(filename, || {
        lexical_budget(source, filename, Mode::Module)?;
        let body = ast::Suite::parse(source, filename)
            .map_err(|error| failure(filename, error.offset, error.to_string()))?;
        checked_ast(body, filename)
    })
}

/// Forward annotations use this expression entry point rather than invoking
/// the generated parser on the recursive frontend/renamer's current stack.
pub fn parse_expression(source: &str, filename: &str) -> Result<ast::Expr, ParseFailure> {
    on_parser_stack(filename, || {
        lexical_budget(source, filename, Mode::Expression)?;
        let expression = ast::Expr::parse(source, filename)
            .map_err(|error| failure(filename, error.offset, error.to_string()))?;
        let range = expression.range();
        let mut body = checked_ast(
            vec![ast::Stmt::Expr(ast::StmtExpr {
                range,
                value: Box::new(expression),
            })],
            filename,
        )?;
        let ast::Stmt::Expr(expression) = body.pop().expect("one checked expression") else {
            unreachable!("expression wrapper keeps its statement kind")
        };
        Ok(*expression.value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fstring_parse_is_independent_of_small_callers_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let body = parse_suite(
                    "# source location\nvalue = f'answer {1 + 2}'\n",
                    "fstrings.py",
                )
                .unwrap();
                assert_eq!(body.len(), 1);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn syntax_errors_preserve_exact_original_parser_location_and_message() {
        let source = "# source location\nvalue = (\n";
        let original = ast::Suite::parse(source, "broken.py").unwrap_err();
        let bounded = parse_suite(source, "broken.py").unwrap_err();
        assert_eq!(bounded.offset, original.offset);
        assert_eq!(bounded.source_path, original.source_path);
        assert_eq!(bounded.to_string(), original.to_string());
    }

    #[test]
    fn extreme_delimiters_and_recursive_fstrings_report_budget_errors() {
        let source = format!("value = {}1{}\n", "[".repeat(400), "]".repeat(400));
        assert!(
            parse_suite(&source, "nested.py")
                .unwrap_err()
                .to_string()
                .contains("lexical nesting limit")
        );
        let source = format!("value = f'{}1{}'\n", "{x:".repeat(12), "}".repeat(12));
        let error = lexical_budget(&source, "nested.py", Mode::Module).unwrap_err();
        assert!(error.to_string().contains("f-string brace nesting limit"));
    }

    #[test]
    fn deeply_associated_ast_is_rejected_and_destroyed_without_recursion() {
        // This has shallow lexical nesting but a deep left-associated AST.
        let source = format!("value = {}1\n", "1 + ".repeat(4096));
        let error = parse_suite(&source, "operators.py").unwrap_err();
        assert_eq!(error.source_path, "operators.py");
        assert!(error.to_string().contains("AST nesting limit"));
    }

    #[test]
    fn escaped_braces_and_flat_fstrings_do_not_consume_recursive_budget() {
        let source = format!(
            "value = f'{} {{1}} {}'\n",
            "{{".repeat(200),
            "}}".repeat(200)
        );
        assert!(parse_suite(&source, "flat.py").is_ok());
        let source = format!("value = f'{}'\n", "{x:{width}} ".repeat(20));
        assert!(parse_suite(&source, "flat.py").is_ok());
    }

    #[test]
    fn expression_parser_preserves_original_errors_and_small_stack_safety() {
        let source = "tuple[int, ] unexpected";
        let original = ast::Expr::parse(source, "annotation.py").unwrap_err();
        let bounded = parse_expression(source, "annotation.py").unwrap_err();
        assert_eq!(bounded.offset, original.offset);
        assert_eq!(bounded.source_path, original.source_path);
        assert_eq!(bounded.to_string(), original.to_string());
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let expression = parse_expression("f'answer {1 + 2}'", "annotation.py").unwrap();
                assert!(matches!(expression, ast::Expr::JoinedStr(_)));
                let source = format!("{}1", "1 + ".repeat(4096));
                assert!(
                    parse_expression(&source, "annotation.py")
                        .unwrap_err()
                        .to_string()
                        .contains("AST nesting limit")
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
