//! Ruff 0.0.24 to rustpython-ast 0.4 statement adapter.
//!
//! This file never edits or reparses a rewritten Python source string. Async
//! variants, annotations, original byte ranges, relative levels, PEP 695 bounds,
//! defaults and source-order arguments are carried into the old AST schema.
//! PEP 696 defaults and lazy imports have no corresponding old field and fail
//! explicitly. PEP 750 expressions are handled by the parent's explicit error,
//! never lowered into f-strings. Like CPython ast.parse's default, this adapter
//! has type_comments=False. A future type_comments=True mode requires token
//! extraction; Ruff's syntax nodes alone do not preserve those optional fields.
use super::{Error, Result, expr_in, pattern_in, range};
use ruff_python_ast as r;
use ruff_text_size::{Ranged, TextRange};
use rustpython_ast as p;

pub fn module_in<const EXTENDED: bool>(node: &r::Mod) -> Result<p::Mod> {
    match node {
        r::Mod::Module(node) => Ok(p::ModModule {
            range: range(node.range).into(),
            body: suite_in::<EXTENDED>(&node.body)?,
            type_ignores: vec![],
        }
        .into()),
        r::Mod::Expression(node) => Ok(p::ModExpression {
            range: range(node.range).into(),
            body: Box::new(expr_in::<EXTENDED>(&node.body)?),
        }
        .into()),
    }
}

pub fn suite_in<const EXTENDED: bool>(nodes: &[r::Stmt]) -> Result<p::Suite> {
    nodes.iter().map(stmt_in::<EXTENDED>).collect()
}
fn expressions_in<const EXTENDED: bool>(nodes: &[r::Expr]) -> Result<Vec<p::Expr>> {
    nodes.iter().map(expr_in::<EXTENDED>).collect()
}
fn optional_in<const EXTENDED: bool>(node: Option<&r::Expr>) -> Result<Option<Box<p::Expr>>> {
    node.map(expr_in::<EXTENDED>)
        .transpose()
        .map(|value| value.map(Box::new))
}
fn decorators_in<const EXTENDED: bool>(nodes: &[r::Decorator]) -> Result<Vec<p::Expr>> {
    nodes
        .iter()
        .map(|node| expr_in::<EXTENDED>(&node.expression))
        .collect()
}

pub(super) fn stmt_in<const EXTENDED: bool>(node: &r::Stmt) -> Result<p::Stmt> {
    let original = node.range();
    let span = range(original);
    Ok(match node {
        r::Stmt::FunctionDef(node) => {
            let args = parameters_in::<EXTENDED>(&node.parameters)?;
            let body = suite_in::<EXTENDED>(&node.body)?;
            let decorator_list = decorators_in::<EXTENDED>(&node.decorator_list)?;
            let returns = optional_in::<EXTENDED>(node.returns.as_deref())?;
            let type_params = type_parameters_in::<EXTENDED>(node.type_params.as_deref())?;
            if node.is_async {
                p::StmtAsyncFunctionDef {
                    range: span,
                    name: node.name.as_str().into(),
                    args,
                    body,
                    decorator_list,
                    returns,
                    type_comment: None,
                    type_params,
                }
                .into()
            } else {
                p::StmtFunctionDef {
                    range: span,
                    name: node.name.as_str().into(),
                    args,
                    body,
                    decorator_list,
                    returns,
                    type_comment: None,
                    type_params,
                }
                .into()
            }
        }
        r::Stmt::ClassDef(node) => {
            let (bases, keywords) = match &node.arguments {
                Some(arguments) => (
                    expressions_in::<EXTENDED>(&arguments.args)?,
                    arguments
                        .keywords
                        .iter()
                        .map(keyword_in::<EXTENDED>)
                        .collect::<Result<_>>()?,
                ),
                None => (vec![], vec![]),
            };
            p::StmtClassDef {
                range: span,
                name: node.name.as_str().into(),
                bases,
                keywords,
                body: suite_in::<EXTENDED>(&node.body)?,
                decorator_list: decorators_in::<EXTENDED>(&node.decorator_list)?,
                type_params: type_parameters_in::<EXTENDED>(node.type_params.as_deref())?,
            }
            .into()
        }
        r::Stmt::Return(node) => p::StmtReturn {
            range: span,
            value: optional_in::<EXTENDED>(node.value.as_deref())?,
        }
        .into(),
        r::Stmt::Delete(node) => p::StmtDelete {
            range: span,
            targets: expressions_in::<EXTENDED>(&node.targets)?,
        }
        .into(),
        r::Stmt::TypeAlias(node) => p::StmtTypeAlias {
            range: span,
            name: Box::new(expr_in::<EXTENDED>(&node.name)?),
            type_params: type_parameters_in::<EXTENDED>(node.type_params.as_deref())?,
            value: Box::new(expr_in::<EXTENDED>(&node.value)?),
        }
        .into(),
        r::Stmt::Assign(node) => p::StmtAssign {
            range: span,
            targets: expressions_in::<EXTENDED>(&node.targets)?,
            value: Box::new(expr_in::<EXTENDED>(&node.value)?),
            type_comment: None,
        }
        .into(),
        r::Stmt::AugAssign(node) => p::StmtAugAssign {
            range: span,
            target: Box::new(expr_in::<EXTENDED>(&node.target)?),
            op: operator(node.op),
            value: Box::new(expr_in::<EXTENDED>(&node.value)?),
        }
        .into(),
        r::Stmt::AnnAssign(node) => p::StmtAnnAssign {
            range: span,
            target: Box::new(expr_in::<EXTENDED>(&node.target)?),
            annotation: Box::new(expr_in::<EXTENDED>(&node.annotation)?),
            value: optional_in::<EXTENDED>(node.value.as_deref())?,
            simple: node.simple,
        }
        .into(),
        r::Stmt::For(node) => {
            let target = Box::new(expr_in::<EXTENDED>(&node.target)?);
            let iter = Box::new(expr_in::<EXTENDED>(&node.iter)?);
            let body = suite_in::<EXTENDED>(&node.body)?;
            let orelse = suite_in::<EXTENDED>(&node.orelse)?;
            if node.is_async {
                p::StmtAsyncFor {
                    range: span,
                    target,
                    iter,
                    body,
                    orelse,
                    type_comment: None,
                }
                .into()
            } else {
                p::StmtFor {
                    range: span,
                    target,
                    iter,
                    body,
                    orelse,
                    type_comment: None,
                }
                .into()
            }
        }
        r::Stmt::While(node) => p::StmtWhile {
            range: span,
            test: Box::new(expr_in::<EXTENDED>(&node.test)?),
            body: suite_in::<EXTENDED>(&node.body)?,
            orelse: suite_in::<EXTENDED>(&node.orelse)?,
        }
        .into(),
        r::Stmt::If(node) => {
            // Ruff flattens elif clauses. Python's AST nests If nodes, whose
            // ranges include the remaining elif/else chain through its end.
            let mut orelse = vec![];
            for clause in node.elif_else_clauses.iter().rev() {
                let body = suite_in::<EXTENDED>(&clause.body)?;
                match &clause.test {
                    Some(test) => {
                        orelse = vec![
                            p::StmtIf {
                                range: range(TextRange::new(clause.range.start(), original.end())),
                                test: Box::new(expr_in::<EXTENDED>(test)?),
                                body,
                                orelse,
                            }
                            .into(),
                        ]
                    }
                    None => {
                        if !orelse.is_empty() {
                            return Err(Error::new(
                                clause.range,
                                "else clause precedes another clause",
                            ));
                        }
                        orelse = body;
                    }
                }
            }
            p::StmtIf {
                range: span,
                test: Box::new(expr_in::<EXTENDED>(&node.test)?),
                body: suite_in::<EXTENDED>(&node.body)?,
                orelse,
            }
            .into()
        }
        r::Stmt::With(node) => {
            let items = node
                .items
                .iter()
                .map(with_item_in::<EXTENDED>)
                .collect::<Result<_>>()?;
            let body = suite_in::<EXTENDED>(&node.body)?;
            if node.is_async {
                p::StmtAsyncWith {
                    range: span,
                    items,
                    body,
                    type_comment: None,
                }
                .into()
            } else {
                p::StmtWith {
                    range: span,
                    items,
                    body,
                    type_comment: None,
                }
                .into()
            }
        }
        r::Stmt::Match(node) => p::StmtMatch {
            range: span,
            subject: Box::new(expr_in::<EXTENDED>(&node.subject)?),
            cases: node
                .cases
                .iter()
                .map(match_case_in::<EXTENDED>)
                .collect::<Result<_>>()?,
        }
        .into(),
        r::Stmt::Raise(node) => p::StmtRaise {
            range: span,
            exc: optional_in::<EXTENDED>(node.exc.as_deref())?,
            cause: optional_in::<EXTENDED>(node.cause.as_deref())?,
        }
        .into(),
        r::Stmt::Try(node) => {
            let body = suite_in::<EXTENDED>(&node.body)?;
            let handlers = node
                .handlers
                .iter()
                .map(handler_in::<EXTENDED>)
                .collect::<Result<_>>()?;
            let orelse = suite_in::<EXTENDED>(&node.orelse)?;
            let finalbody = suite_in::<EXTENDED>(&node.finalbody)?;
            if node.is_star {
                p::StmtTryStar {
                    range: span,
                    body,
                    handlers,
                    orelse,
                    finalbody,
                }
                .into()
            } else {
                p::StmtTry {
                    range: span,
                    body,
                    handlers,
                    orelse,
                    finalbody,
                }
                .into()
            }
        }
        r::Stmt::Assert(node) => p::StmtAssert {
            range: span,
            test: Box::new(expr_in::<EXTENDED>(&node.test)?),
            msg: optional_in::<EXTENDED>(node.msg.as_deref())?,
        }
        .into(),
        r::Stmt::Import(node) => {
            if node.is_lazy {
                return Err(Error::new(
                    original,
                    "lazy imports require an AST/runtime representation; not lowered to eager imports",
                ));
            }
            p::StmtImport {
                range: span,
                names: node.names.iter().map(alias).collect(),
            }
            .into()
        }
        r::Stmt::ImportFrom(node) => {
            if node.is_lazy {
                return Err(Error::new(
                    original,
                    "lazy from-imports require an AST/runtime representation; not lowered to eager imports",
                ));
            }
            p::StmtImportFrom {
                range: span,
                module: node.module.as_ref().map(|name| name.as_str().into()),
                names: node.names.iter().map(alias).collect(),
                level: Some(p::Int::new(node.level)),
            }
            .into()
        }
        r::Stmt::Global(node) => p::StmtGlobal {
            range: span,
            names: node.names.iter().map(|name| name.as_str().into()).collect(),
        }
        .into(),
        r::Stmt::Nonlocal(node) => p::StmtNonlocal {
            range: span,
            names: node.names.iter().map(|name| name.as_str().into()).collect(),
        }
        .into(),
        r::Stmt::Expr(node) => p::StmtExpr {
            range: span,
            value: Box::new(expr_in::<EXTENDED>(&node.value)?),
        }
        .into(),
        r::Stmt::Pass(_) => p::StmtPass { range: span }.into(),
        r::Stmt::Break(_) => p::StmtBreak { range: span }.into(),
        r::Stmt::Continue(_) => p::StmtContinue { range: span }.into(),
        r::Stmt::IpyEscapeCommand(_) => {
            return Err(Error::new(
                original,
                "IPython escape commands are not Python source statements",
            ));
        }
    })
}

fn alias(node: &r::Alias) -> p::Alias {
    p::Alias {
        range: range(node.range),
        name: node.name.as_str().into(),
        asname: node.asname.as_ref().map(|name| name.as_str().into()),
    }
}
fn keyword_in<const EXTENDED: bool>(node: &r::Keyword) -> Result<p::Keyword> {
    Ok(p::Keyword {
        range: range(node.range),
        arg: node.arg.as_ref().map(|name| name.as_str().into()),
        value: expr_in::<EXTENDED>(&node.value)?,
    })
}
fn with_item_in<const EXTENDED: bool>(node: &r::WithItem) -> Result<p::WithItem> {
    Ok(p::WithItem {
        range: range(node.range).into(),
        context_expr: expr_in::<EXTENDED>(&node.context_expr)?,
        optional_vars: optional_in::<EXTENDED>(node.optional_vars.as_deref())?,
    })
}
fn match_case_in<const EXTENDED: bool>(node: &r::MatchCase) -> Result<p::MatchCase> {
    Ok(p::MatchCase {
        range: range(node.range).into(),
        pattern: pattern_in::<EXTENDED>(&node.pattern)?,
        guard: optional_in::<EXTENDED>(node.guard.as_deref())?,
        body: suite_in::<EXTENDED>(&node.body)?,
    })
}
fn handler_in<const EXTENDED: bool>(node: &r::ExceptHandler) -> Result<p::ExceptHandler> {
    match node {
        r::ExceptHandler::ExceptHandler(node) => Ok(p::ExceptHandlerExceptHandler {
            range: range(node.range),
            type_: optional_in::<EXTENDED>(node.type_.as_deref())?,
            name: node.name.as_ref().map(|name| name.as_str().into()),
            body: suite_in::<EXTENDED>(&node.body)?,
        }
        .into()),
    }
}

pub(super) fn parameters_in<const EXTENDED: bool>(
    node: &r::Parameters,
) -> Result<Box<p::Arguments>> {
    Ok(Box::new(p::Arguments {
        range: range(node.range).into(),
        posonlyargs: node
            .posonlyargs
            .iter()
            .map(parameter_default_in::<EXTENDED>)
            .collect::<Result<_>>()?,
        args: node
            .args
            .iter()
            .map(parameter_default_in::<EXTENDED>)
            .collect::<Result<_>>()?,
        vararg: node
            .vararg
            .as_deref()
            .map(parameter_in::<EXTENDED>)
            .transpose()?
            .map(Box::new),
        kwonlyargs: node
            .kwonlyargs
            .iter()
            .map(parameter_default_in::<EXTENDED>)
            .collect::<Result<_>>()?,
        kwarg: node
            .kwarg
            .as_deref()
            .map(parameter_in::<EXTENDED>)
            .transpose()?
            .map(Box::new),
    }))
}
fn parameter_in<const EXTENDED: bool>(node: &r::Parameter) -> Result<p::Arg> {
    Ok(p::Arg {
        range: range(node.range),
        arg: node.name.as_str().into(),
        annotation: optional_in::<EXTENDED>(node.annotation.as_deref())?,
        type_comment: None,
    })
}
fn parameter_default_in<const EXTENDED: bool>(
    node: &r::ParameterWithDefault,
) -> Result<p::ArgWithDefault> {
    Ok(p::ArgWithDefault {
        range: range(node.range).into(),
        def: parameter_in::<EXTENDED>(&node.parameter)?,
        default: optional_in::<EXTENDED>(node.default.as_deref())?,
    })
}

pub(super) fn type_parameters_in<const EXTENDED: bool>(
    nodes: Option<&r::TypeParams>,
) -> Result<Vec<p::TypeParam>> {
    nodes
        .map(|nodes| nodes.iter().map(type_parameter_in::<EXTENDED>).collect())
        .unwrap_or_else(|| Ok(vec![]))
}
fn type_parameter_in<const EXTENDED: bool>(node: &r::TypeParam) -> Result<p::TypeParam> {
    let original = node.range();
    let default = match node {
        r::TypeParam::TypeVar(node) => &node.default,
        r::TypeParam::TypeVarTuple(node) => &node.default,
        r::TypeParam::ParamSpec(node) => &node.default,
    };
    if default.is_some() {
        return Err(Error::new(
            original,
            "PEP 696 type-parameter defaults have no rustpython-ast 0.4 field; preserving them requires an extended AST",
        ));
    }
    Ok(match node {
        r::TypeParam::TypeVar(node) => p::TypeParamTypeVar {
            range: range(original),
            name: node.name.as_str().into(),
            bound: optional_in::<EXTENDED>(node.bound.as_deref())?,
        }
        .into(),
        r::TypeParam::TypeVarTuple(node) => p::TypeParamTypeVarTuple {
            range: range(original),
            name: node.name.as_str().into(),
        }
        .into(),
        r::TypeParam::ParamSpec(node) => p::TypeParamParamSpec {
            range: range(original),
            name: node.name.as_str().into(),
        }
        .into(),
    })
}
fn operator(op: r::Operator) -> p::Operator {
    match op {
        r::Operator::Add => p::Operator::Add,
        r::Operator::Sub => p::Operator::Sub,
        r::Operator::Mult => p::Operator::Mult,
        r::Operator::MatMult => p::Operator::MatMult,
        r::Operator::Div => p::Operator::Div,
        r::Operator::Mod => p::Operator::Mod,
        r::Operator::Pow => p::Operator::Pow,
        r::Operator::LShift => p::Operator::LShift,
        r::Operator::RShift => p::Operator::RShift,
        r::Operator::BitOr => p::Operator::BitOr,
        r::Operator::BitXor => p::Operator::BitXor,
        r::Operator::BitAnd => p::Operator::BitAnd,
        r::Operator::FloorDiv => p::Operator::FloorDiv,
    }
}

/// Ruff includes decorators in definition ranges; CPython's AST starts at the
/// actual def/async/class keyword. Tokens retain exact offsets across comments,
/// unusual whitespace and explicit line continuation, without source rewriting.
/// Call this once after module_in::<EXTENDED>(), using the same Parsed object's tokens.
pub fn normalize_definition_ranges(module: &mut p::Mod, tokens: &r::token::Tokens) -> Result<()> {
    use r::token::TokenKind;
    fn header(
        tokens: &r::token::Tokens,
        decorators: &[p::Expr],
        old: p::text_size::TextRange,
        keyword: TokenKind,
        asynchronous: bool,
    ) -> Result<p::text_size::TextRange> {
        use rustpython_ast::Ranged as _;
        let Some(last) = decorators.last() else {
            return Ok(old);
        };
        let after = u32::from(last.range().end());
        let limit = u32::from(old.end());
        let selected = tokens
            .iter()
            .find(|token| {
                token.kind() == keyword
                    && token.start().to_u32() >= after
                    && token.start().to_u32() < limit
            })
            .ok_or_else(|| {
                Error::new(
                    TextRange::new(u32::from(old.start()).into(), limit.into()),
                    "definition keyword is absent from its original token stream",
                )
            })?;
        let start = if asynchronous {
            tokens
                .iter()
                .rev()
                .find(|token| {
                    token.kind() == TokenKind::Async
                        && token.start().to_u32() >= after
                        && token.end() <= selected.start()
                })
                .ok_or_else(|| {
                    Error::new(
                        selected.range(),
                        "async definition keyword is absent from its original token stream",
                    )
                })?
                .start()
        } else {
            selected.start()
        };
        Ok(p::text_size::TextRange::new(
            start.to_u32().into(),
            old.end(),
        ))
    }
    let body = match module {
        p::Mod::Module(node) => &mut node.body,
        p::Mod::Interactive(node) => &mut node.body,
        p::Mod::Expression(_) | p::Mod::FunctionType(_) => return Ok(()),
    };
    let mut pending = body.iter_mut().collect::<Vec<_>>();
    while let Some(stmt) = pending.pop() {
        match stmt {
            p::Stmt::FunctionDef(node) => {
                node.range = header(
                    tokens,
                    &node.decorator_list,
                    node.range,
                    TokenKind::Def,
                    false,
                )?;
                pending.extend(node.body.iter_mut());
            }
            p::Stmt::AsyncFunctionDef(node) => {
                node.range = header(
                    tokens,
                    &node.decorator_list,
                    node.range,
                    TokenKind::Def,
                    true,
                )?;
                pending.extend(node.body.iter_mut());
            }
            p::Stmt::ClassDef(node) => {
                node.range = header(
                    tokens,
                    &node.decorator_list,
                    node.range,
                    TokenKind::Class,
                    false,
                )?;
                pending.extend(node.body.iter_mut());
            }
            p::Stmt::For(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
            }
            p::Stmt::AsyncFor(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
            }
            p::Stmt::While(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
            }
            p::Stmt::If(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
            }
            p::Stmt::With(node) => pending.extend(node.body.iter_mut()),
            p::Stmt::AsyncWith(node) => pending.extend(node.body.iter_mut()),
            p::Stmt::Match(node) => {
                for case in &mut node.cases {
                    pending.extend(case.body.iter_mut());
                }
            }
            p::Stmt::Try(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
                pending.extend(node.finalbody.iter_mut());
                for handler in &mut node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler) = handler;
                    pending.extend(handler.body.iter_mut());
                }
            }
            p::Stmt::TryStar(node) => {
                pending.extend(node.body.iter_mut());
                pending.extend(node.orelse.iter_mut());
                pending.extend(node.finalbody.iter_mut());
                for handler in &mut node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler) = handler;
                    pending.extend(handler.body.iter_mut());
                }
            }
            p::Stmt::Return(_)
            | p::Stmt::Delete(_)
            | p::Stmt::Assign(_)
            | p::Stmt::TypeAlias(_)
            | p::Stmt::AugAssign(_)
            | p::Stmt::AnnAssign(_)
            | p::Stmt::Raise(_)
            | p::Stmt::Assert(_)
            | p::Stmt::Import(_)
            | p::Stmt::ImportFrom(_)
            | p::Stmt::Global(_)
            | p::Stmt::Nonlocal(_)
            | p::Stmt::Expr(_)
            | p::Stmt::Pass(_)
            | p::Stmt::Break(_)
            | p::Stmt::Continue(_) => {}
        }
    }
    Ok(())
}

pub fn module(node: &r::Mod) -> Result<p::Mod> {
    module_in::<false>(node)
}
pub fn suite(nodes: &[r::Stmt]) -> Result<p::Suite> {
    suite_in::<false>(nodes)
}
#[cfg(test)]
fn stmt(node: &r::Stmt) -> Result<p::Stmt> {
    stmt_in::<false>(node)
}
#[cfg(test)]
mod tests {
    use super::*;
    use ruff_python_parser::{Mode, ParseOptions};
    fn parsed(source: &str) -> r::Mod {
        let parsed = ruff_python_parser::parse_unchecked(
            source,
            ParseOptions::from(Mode::Module).with_target_version(r::PythonVersion::PY314),
        );
        assert!(parsed.has_no_syntax_errors(), "{:?}", parsed.errors());
        parsed.syntax().clone()
    }
    fn converted(source: &str) -> p::Suite {
        let r::Mod::Module(node) = parsed(source) else {
            panic!()
        };
        suite(&node.body).unwrap()
    }

    #[test]
    fn async_parameters_annotations_defaults_and_pep695_variants_are_preserved() {
        let source = "async def f[T: int, *Ts, **P](x: T = 1, /, y: str = 's', *items: Ts, flag: bool = False, needed: int, **options: P) -> T:\n    async for row in rows:\n        async with manager() as resource:\n            return x\n";
        let body = converted(source);
        let p::Stmt::AsyncFunctionDef(function) = &body[0] else {
            panic!("async function was lost")
        };
        assert_eq!(function.name.as_str(), "f");
        assert_eq!(function.args.posonlyargs.len(), 1);
        assert_eq!(function.args.args.len(), 1);
        assert_eq!(function.args.kwonlyargs.len(), 2);
        assert!(function.args.posonlyargs[0].default.is_some());
        assert!(function.args.kwonlyargs[0].default.is_some());
        assert!(function.args.kwonlyargs[1].default.is_none());
        assert_eq!(function.args.vararg.as_ref().unwrap().arg.as_str(), "items");
        assert_eq!(
            function.args.kwarg.as_ref().unwrap().arg.as_str(),
            "options"
        );
        assert!(function.args.vararg.as_ref().unwrap().annotation.is_some());
        assert!(function.returns.is_some());
        assert!(
            matches!(&function.type_params[0], p::TypeParam::TypeVar(node) if node.bound.is_some())
        );
        assert!(matches!(
            &function.type_params[1],
            p::TypeParam::TypeVarTuple(_)
        ));
        assert!(matches!(
            &function.type_params[2],
            p::TypeParam::ParamSpec(_)
        ));
        let p::Stmt::AsyncFor(node) = &function.body[0] else {
            panic!("async for was lost")
        };
        assert!(matches!(&node.body[0], p::Stmt::AsyncWith(_)));
        assert_eq!(u32::from(function.range.start()), 0);
        assert_eq!(
            u32::from(function.range.end()),
            source.trim_end().len() as u32
        );
    }

    #[test]
    fn elif_ranges_include_the_remaining_else_chain_and_try_star_is_distinct() {
        let source = "if first:\n    pass\nelif second:\n    pass\nelif third:\n    pass\nelse:\n    pass\ntry:\n    action()\nexcept* (ValueError, TypeError) as error:\n    raise error from None\nfinally:\n    pass\n";
        let body = converted(source);
        let p::Stmt::If(first) = &body[0] else {
            panic!()
        };
        let p::Stmt::If(second) = &first.orelse[0] else {
            panic!()
        };
        let p::Stmt::If(third) = &second.orelse[0] else {
            panic!()
        };
        assert_eq!(
            u32::from(second.range.start()),
            source.find("elif second").unwrap() as u32
        );
        assert_eq!(second.range.end(), first.range.end());
        assert_eq!(third.range.end(), first.range.end());
        assert!(matches!(&third.orelse[0], p::Stmt::Pass(_)));
        let p::Stmt::TryStar(star) = &body[1] else {
            panic!("except* was flattened to except")
        };
        let p::ExceptHandler::ExceptHandler(handler) = &star.handlers[0];
        assert_eq!(handler.name.as_ref().unwrap().as_str(), "error");
        assert!(matches!(&handler.body[0], p::Stmt::Raise(node) if node.cause.is_some()));
        assert_eq!(star.finalbody.len(), 1);
    }

    #[test]
    fn imports_aliases_class_keywords_and_match_patterns_are_not_dropped() {
        let source = "from ...pkg import name as alias, other\nimport a.b as c, d\n@decorate\nclass C[T](Base, *mixins, metaclass=Meta, **options):\n    item: T = value\n    def f(self):\n        global shared\n        return self.item\nmatch subject:\n    case {'key': [first, *rest], **remaining} if guard:\n        result = first\n";
        let body = converted(source);
        let p::Stmt::ImportFrom(import) = &body[0] else {
            panic!()
        };
        assert_eq!(import.level.unwrap().to_u32(), 3);
        assert_eq!(import.module.as_ref().unwrap().as_str(), "pkg");
        assert_eq!(import.names[0].asname.as_ref().unwrap().as_str(), "alias");
        let p::Stmt::ClassDef(class) = &body[2] else {
            panic!()
        };
        assert_eq!(class.bases.len(), 2);
        assert_eq!(class.keywords.len(), 2);
        assert_eq!(class.decorator_list.len(), 1);
        assert_eq!(class.type_params.len(), 1);
        let p::Stmt::Match(node) = &body[3] else {
            panic!()
        };
        assert!(matches!(node.cases[0].pattern, p::Pattern::MatchMapping(_)));
        assert!(node.cases[0].guard.is_some());
        assert_eq!(node.cases[0].body.len(), 1);
    }

    #[test]
    fn unrepresentable_type_defaults_and_lazy_imports_return_precise_errors() {
        for source in [
            "type Alias[T=int] = T",
            "def f[*Ts=*tuple[int, ...]](): pass",
            "class C[**P=[int]]: pass",
        ] {
            let node = parsed(source);
            let error = module(&node).unwrap_err();
            assert!(error.message.contains("PEP 696"));
            assert!(!error.range.is_empty());
        }
        let r::Mod::Module(mut node) = parsed("import package") else {
            panic!()
        };
        let r::Stmt::Import(import) = &mut node.body[0] else {
            panic!()
        };
        import.is_lazy = true;
        assert!(
            stmt(&node.body[0])
                .unwrap_err()
                .message
                .contains("lazy imports")
        );
    }

    #[test]
    fn decorated_definition_headers_use_exact_original_keyword_tokens() {
        let source = "@decorate(\n    'def class async'\n)\n# comment containing def fake\nasync \\\n  def f():\n    @other\n    class Inner: pass\n";
        let parsed = ruff_python_parser::parse_unchecked(
            source,
            ParseOptions::from(Mode::Module).with_target_version(r::PythonVersion::PY314),
        );
        assert!(parsed.has_no_syntax_errors(), "{:?}", parsed.errors());
        let mut converted = module(parsed.syntax()).unwrap();
        normalize_definition_ranges(&mut converted, parsed.tokens()).unwrap();
        let p::Mod::Module(node) = converted else {
            panic!()
        };
        let p::Stmt::AsyncFunctionDef(function) = &node.body[0] else {
            panic!()
        };
        assert_eq!(
            u32::from(function.range.start()),
            source.find("async \\\n").unwrap() as u32
        );
        let p::Stmt::ClassDef(class) = &function.body[0] else {
            panic!()
        };
        assert_eq!(
            u32::from(class.range.start()),
            source.find("class Inner").unwrap() as u32
        );
        assert_eq!(function.decorator_list.len(), 1);
        assert_eq!(class.decorator_list.len(), 1);
    }
}
