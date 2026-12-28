//! Python 3.14 native build-time parsing. Existing accepted source retains its
//! legacy parser behavior; new syntax uses the pinned Rust parser and a checked
//! AST adapter. Neither path executes Python source or bytecode.
pub mod adapter;
pub use adapter::{NativeInterpolationPlan, NativeTemplatePlan};
use rustpython_ast::{self as p, Ranged};
use std::{collections::BTreeMap, fmt, sync::Arc};

pub type TemplatePlans = BTreeMap<(u32, u32), NativeTemplatePlan>;
#[derive(Debug)]
pub struct ParsedSuite {
    pub body: p::Suite,
    pub templates: Arc<TemplatePlans>,
}
#[derive(Debug)]
pub struct ParseError {
    pub offset: p::text_size::TextSize,
    pub message: String,
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ParseError {}
fn error(offset: u32, message: impl Into<String>) -> ParseError {
    ParseError {
        offset: offset.into(),
        message: message.into(),
    }
}
fn budgets(source: &str) -> Result<(), ParseError> {
    use ruff_python_ast::token::TokenKind as T;
    if source.len() > 8 * 1024 * 1024 {
        return Err(error(
            0,
            "compiler Python 3.14 fallback source-size limit (8 MiB) exceeded",
        ));
    }
    let mut lexer = ruff_python_parser::lexer::lex(source, ruff_python_parser::Mode::Module);
    let (mut tokens, mut delimiters, mut indentation) = (0usize, 0usize, 0usize);
    loop {
        let token = lexer.next_token();
        if token == T::EndOfFile {
            break;
        }
        tokens += 1;
        if tokens > 262144 {
            return Err(error(
                lexer.current_range().start().to_u32(),
                "compiler Python 3.14 fallback token limit (262144) exceeded",
            ));
        }
        match token {
            T::Lpar | T::Lsqb | T::Lbrace => delimiters += 1,
            T::Rpar | T::Rsqb | T::Rbrace => delimiters = delimiters.saturating_sub(1),
            T::Indent => indentation += 1,
            T::Dedent => indentation = indentation.saturating_sub(1),
            _ => {}
        }
        if delimiters + indentation > 128 {
            return Err(error(
                lexer.current_range().start().to_u32(),
                "compiler Python 3.14 fallback lexical nesting limit (128) exceeded",
            ));
        }
    }
    Ok(())
}
fn depth(module: &ruff_python_ast::Mod) -> Result<(), ParseError> {
    use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
    use ruff_text_size::Ranged as _;
    struct Budget {
        depth: usize,
        exceeded: Option<u32>,
    }
    impl<'a> SourceOrderVisitor<'a> for Budget {
        fn enter_node(&mut self, node: ruff_python_ast::AnyNodeRef<'a>) -> TraversalSignal {
            self.depth += 1;
            if self.depth > 64 {
                self.exceeded.get_or_insert(node.range().start().to_u32());
            }
            if self.exceeded.is_some() {
                TraversalSignal::Skip
            } else {
                TraversalSignal::Traverse
            }
        }
        fn leave_node(&mut self, _: ruff_python_ast::AnyNodeRef<'a>) {
            self.depth -= 1;
        }
    }
    let mut budget = Budget {
        depth: 0,
        exceeded: None,
    };
    budget.visit_mod(module);
    budget.exceeded.map_or(Ok(()), |offset| {
        Err(error(
            offset,
            "compiler Python 3.14 AST nesting limit (64) exceeded",
        ))
    })
}

pub fn parse_suite(source: &str, filename: &str) -> Result<ParsedSuite, ParseError> {
    let previous = match crate::parsing::parse_suite(source, filename) {
        Ok(body) => {
            return Ok(ParsedSuite {
                body,
                templates: Arc::new(BTreeMap::new()),
            });
        }
        Err(previous) if previous.to_string().starts_with("compiler ") => {
            return Err(error(previous.offset.into(), previous.to_string()));
        }
        Err(previous) => previous,
    };
    // Parsing itself may grow its stack. Rejected Ruff trees still have native
    // recursive drop glue; reserve a bounded worker stack independently of the
    // caller, and bound tokens before creating a tree. Ordinary source commits
    // only the pages it uses. AST conversion is rejected above depth 64.
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("pyrustc-python314-parser".into())
            .stack_size(256 * 1024 * 1024)
            .spawn_scoped(scope, || {
                budgets(source)?;
                let options =
                    ruff_python_parser::ParseOptions::from(ruff_python_parser::Mode::Module)
                        .with_target_version(ruff_python_ast::PythonVersion::PY314);
                let parsed = ruff_python_parser::parse_unchecked(source, options);
                if !parsed.errors().is_empty() {
                    return Err(error(previous.offset.into(), previous.to_string()));
                }
                depth(parsed.syntax())?;
                let converted = adapter::from_parsed_extended(&parsed, source, false)
                    .map_err(|failure| error(failure.range.start().to_u32(), failure.message))?;
                let p::Mod::Module(module) = converted.body else {
                    return Err(error(
                        0,
                        "native module parser returned a different syntax mode",
                    ));
                };
                if let Some(offset) = crate::parsing_depth::excessive_ast_depth(&module.body, 64) {
                    crate::parsing_depth::drop_suite_iteratively(module.body);
                    return Err(error(
                        offset.into(),
                        "compiler native AST nesting limit (64) exceeded",
                    ));
                }
                Ok(ParsedSuite {
                    body: module.body,
                    templates: Arc::new(converted.templates),
                })
            })
            .map_err(|failure| {
                error(
                    0,
                    format!("cannot start Python 3.14 parser worker: {failure}"),
                )
            })?;
        worker
            .join()
            .unwrap_or_else(|_| Err(error(0, "Python 3.14 parser worker panicked")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_templates_keep_sidecars_and_real_expression_children() {
        let parsed = parse_suite("result = t'hello {value!r:{width}}'\n", "templates.py").unwrap();
        let plan = parsed.templates.values().next().unwrap();
        assert_eq!(plan.strings, ["hello ", ""]);
        assert_eq!(plan.interpolations[0].expression, "value");
        assert_eq!(plan.interpolations[0].conversion, Some('r'));
        assert!(plan.interpolations[0].format_spec.is_some());
        assert!(
            matches!(&parsed.body[0], p::Stmt::Assign(node) if matches!(&*node.value,p::Expr::JoinedStr(_)))
        );
    }
    #[test]
    fn legacy_success_errors_and_raw_surrogate_boundaries_remain_explicit() {
        let ordinary = "value = [1, 2]\n";
        assert!(
            parse_suite(ordinary, "legacy.py")
                .unwrap()
                .templates
                .is_empty()
        );
        let source = "value = (\n";
        assert_eq!(
            parse_suite(source, "bad.py").unwrap_err().to_string(),
            crate::parsing::parse_suite(source, "bad.py")
                .unwrap_err()
                .to_string()
        );
        assert!(
            parse_suite(r#"value = t'\ud800'"#, "surrogate.py")
                .unwrap_err()
                .to_string()
                .contains("surrogate")
        );
        assert!(parse_suite(r#"value = tr'\ud800'"#, "raw.py").is_ok());
        assert!(!template_prefix_at("value = f'{value:t\"}'", 17));
    }
    #[test]
    fn new_syntax_deep_tree_rejection_and_drop_do_not_use_the_callers_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let source = format!(
                    "value = f'{{mapping['key']}}'{}\n",
                    " + value".repeat(12000)
                );
                assert!(
                    parse_suite(&source, "deep.py")
                        .unwrap_err()
                        .to_string()
                        .contains("AST nesting limit")
                );
                let source = format!(
                    "value = f'{{mapping['key']}}'{}\n",
                    " + value".repeat(140000)
                );
                assert!(
                    parse_suite(&source, "tokens.py")
                        .unwrap_err()
                        .to_string()
                        .contains("token limit")
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }
    #[test]
    fn losing_template_metadata_is_a_compile_error() {
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-template-metadata-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let entry = directory.join("main.py");
        fs::write(&entry, "value = t'{1}'\n").unwrap();
        let mut graph = crate::compat_imports::load_project(&entry, None).unwrap();
        assert!(!graph.modules[graph.entry].templates.is_empty());
        graph.modules[graph.entry].templates = Default::default();
        let error = crate::compat_codegen::parse_graph(graph).unwrap_err();
        assert!(
            error.contains("Template expression metadata is absent"),
            "{error}"
        );
        fs::remove_file(entry).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

pub fn template_key(expression: &p::Expr) -> (u32, u32) {
    (expression.start().into(), expression.end().into())
}
pub fn template_prefix_at(source: &str, offset: u32) -> bool {
    let Some(tail) = source.get(offset as usize..) else {
        return false;
    };
    let prefix = tail
        .chars()
        .take_while(|character| character.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase();
    if !matches!(prefix.as_str(), "t" | "rt" | "tr")
        || !tail
            .as_bytes()
            .get(prefix.len())
            .is_some_and(|byte| matches!(byte, b'\'' | b'"'))
    {
        return false;
    }
    // A nested format-spec's literal text can itself begin with `t"`. Only a
    // real TStringStart token is a native-template skeleton, never that text.
    let mut lexer = ruff_python_parser::lexer::lex(source, ruff_python_parser::Mode::Module);
    loop {
        let token = lexer.next_token();
        let start = lexer.current_range().start().to_u32();
        if start == offset {
            return token == ruff_python_ast::token::TokenKind::TStringStart;
        }
        if start > offset || token == ruff_python_ast::token::TokenKind::EndOfFile {
            return false;
        }
    }
}
