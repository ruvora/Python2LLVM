//! Bounded, borrowed AST inspection before recursive compiler passes.
//!
//! RustPython's generated Visitor consumes nodes and some auxiliary visitor
//! methods are intentionally empty. The validator therefore enumerates every
//! recursive field explicitly and never clones an AST. Rejected suites can be
//! dismantled with a separate owned queue instead of Rust's recursive drop.
use ast::{Ranged, Visitor};
use rustpython_parser::{ast, text_size::TextSize};

enum NodeRef<'a> {
    Stmt(&'a ast::Stmt),
    Expr(&'a ast::Expr),
    Pattern(&'a ast::Pattern),
    Arguments(&'a ast::Arguments, TextSize),
    Argument(&'a ast::Arg),
    DefaultArgument(&'a ast::ArgWithDefault),
    Keyword(&'a ast::Keyword),
    Comprehension(&'a ast::Comprehension),
    Handler(&'a ast::ExceptHandler),
    WithItem(&'a ast::WithItem),
    MatchCase(&'a ast::MatchCase),
    TypeParam(&'a ast::TypeParam),
    Constant(&'a ast::Constant, TextSize),
}

impl<'a> NodeRef<'a> {
    fn start(&self) -> TextSize {
        match self {
            Self::Stmt(node) => node.start(),
            Self::Expr(node) => node.start(),
            Self::Pattern(node) => node.start(),
            Self::Arguments(_, start) | Self::Constant(_, start) => *start,
            Self::Argument(node) => node.start(),
            Self::DefaultArgument(node) => node.def.start(),
            Self::Keyword(node) => node.start(),
            Self::Comprehension(node) => node.target.start(),
            Self::Handler(node) => node.start(),
            Self::WithItem(node) => node.context_expr.start(),
            Self::MatchCase(node) => node.pattern.start(),
            Self::TypeParam(node) => node.start(),
        }
    }

    fn push_children(self, pending: &mut Vec<(Self, usize)>, depth: usize) {
        macro_rules! push {
            ($kind:ident, $value:expr) => {{
                pending.push((Self::$kind($value), depth));
            }};
        }
        macro_rules! expr {
            ($value:expr) => {{
                push!(Expr, $value);
            }};
        }
        macro_rules! exprs {
            ($values:expr) => {
                for value in $values {
                    expr!(value);
                }
            };
        }
        macro_rules! optional {
            ($value:expr) => {
                if let Some(value) = $value {
                    expr!(value);
                }
            };
        }
        macro_rules! stmts {
            ($values:expr) => {
                for value in $values {
                    push!(Stmt, value);
                }
            };
        }
        macro_rules! patterns {
            ($values:expr) => {
                for value in $values {
                    push!(Pattern, value);
                }
            };
        }
        macro_rules! keywords {
            ($values:expr) => {
                for value in $values {
                    push!(Keyword, value);
                }
            };
        }
        macro_rules! params {
            ($values:expr) => {
                for value in $values {
                    push!(TypeParam, value);
                }
            };
        }
        macro_rules! generators {
            ($values:expr) => {
                for value in $values {
                    push!(Comprehension, value);
                }
            };
        }
        match self {
            Self::Stmt(node) => match node {
                ast::Stmt::FunctionDef(n) => {
                    pending.push((Self::Arguments(&n.args, n.start()), depth));
                    stmts!(&n.body);
                    exprs!(&n.decorator_list);
                    optional!(n.returns.as_deref());
                    params!(&n.type_params);
                }
                ast::Stmt::AsyncFunctionDef(n) => {
                    pending.push((Self::Arguments(&n.args, n.start()), depth));
                    stmts!(&n.body);
                    exprs!(&n.decorator_list);
                    optional!(n.returns.as_deref());
                    params!(&n.type_params);
                }
                ast::Stmt::ClassDef(n) => {
                    exprs!(&n.bases);
                    keywords!(&n.keywords);
                    stmts!(&n.body);
                    exprs!(&n.decorator_list);
                    params!(&n.type_params);
                }
                ast::Stmt::Return(n) => optional!(n.value.as_deref()),
                ast::Stmt::Delete(n) => exprs!(&n.targets),
                ast::Stmt::Assign(n) => {
                    exprs!(&n.targets);
                    expr!(&n.value);
                }
                ast::Stmt::TypeAlias(n) => {
                    expr!(&n.name);
                    params!(&n.type_params);
                    expr!(&n.value);
                }
                ast::Stmt::AugAssign(n) => {
                    expr!(&n.target);
                    expr!(&n.value);
                }
                ast::Stmt::AnnAssign(n) => {
                    expr!(&n.target);
                    expr!(&n.annotation);
                    optional!(n.value.as_deref());
                }
                ast::Stmt::For(n) => {
                    expr!(&n.target);
                    expr!(&n.iter);
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                }
                ast::Stmt::AsyncFor(n) => {
                    expr!(&n.target);
                    expr!(&n.iter);
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                }
                ast::Stmt::While(n) => {
                    expr!(&n.test);
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                }
                ast::Stmt::If(n) => {
                    expr!(&n.test);
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                }
                ast::Stmt::With(n) => {
                    for value in &n.items {
                        push!(WithItem, value);
                    }
                    stmts!(&n.body);
                }
                ast::Stmt::AsyncWith(n) => {
                    for value in &n.items {
                        push!(WithItem, value);
                    }
                    stmts!(&n.body);
                }
                ast::Stmt::Match(n) => {
                    expr!(&n.subject);
                    for value in &n.cases {
                        push!(MatchCase, value);
                    }
                }
                ast::Stmt::Raise(n) => {
                    optional!(n.exc.as_deref());
                    optional!(n.cause.as_deref());
                }
                ast::Stmt::Try(n) => {
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                    stmts!(&n.finalbody);
                    for value in &n.handlers {
                        push!(Handler, value);
                    }
                }
                ast::Stmt::TryStar(n) => {
                    stmts!(&n.body);
                    stmts!(&n.orelse);
                    stmts!(&n.finalbody);
                    for value in &n.handlers {
                        push!(Handler, value);
                    }
                }
                ast::Stmt::Assert(n) => {
                    expr!(&n.test);
                    optional!(n.msg.as_deref());
                }
                ast::Stmt::Expr(n) => expr!(&n.value),
                ast::Stmt::Import(_)
                | ast::Stmt::ImportFrom(_)
                | ast::Stmt::Global(_)
                | ast::Stmt::Nonlocal(_)
                | ast::Stmt::Pass(_)
                | ast::Stmt::Break(_)
                | ast::Stmt::Continue(_) => {}
            },
            Self::Expr(node) => match node {
                ast::Expr::BoolOp(n) => exprs!(&n.values),
                ast::Expr::NamedExpr(n) => {
                    expr!(&n.target);
                    expr!(&n.value);
                }
                ast::Expr::BinOp(n) => {
                    expr!(&n.left);
                    expr!(&n.right);
                }
                ast::Expr::UnaryOp(n) => expr!(&n.operand),
                ast::Expr::Lambda(n) => {
                    pending.push((Self::Arguments(&n.args, n.start()), depth));
                    expr!(&n.body);
                }
                ast::Expr::IfExp(n) => {
                    expr!(&n.test);
                    expr!(&n.body);
                    expr!(&n.orelse);
                }
                ast::Expr::Dict(n) => {
                    exprs!(n.keys.iter().flatten());
                    exprs!(&n.values);
                }
                ast::Expr::Set(n) => exprs!(&n.elts),
                ast::Expr::ListComp(n) => {
                    expr!(&n.elt);
                    generators!(&n.generators);
                }
                ast::Expr::SetComp(n) => {
                    expr!(&n.elt);
                    generators!(&n.generators);
                }
                ast::Expr::DictComp(n) => {
                    expr!(&n.key);
                    expr!(&n.value);
                    generators!(&n.generators);
                }
                ast::Expr::GeneratorExp(n) => {
                    expr!(&n.elt);
                    generators!(&n.generators);
                }
                ast::Expr::Await(n) => expr!(&n.value),
                ast::Expr::Yield(n) => optional!(n.value.as_deref()),
                ast::Expr::YieldFrom(n) => expr!(&n.value),
                ast::Expr::Compare(n) => {
                    expr!(&n.left);
                    exprs!(&n.comparators);
                }
                ast::Expr::Call(n) => {
                    expr!(&n.func);
                    exprs!(&n.args);
                    keywords!(&n.keywords);
                }
                ast::Expr::FormattedValue(n) => {
                    expr!(&n.value);
                    optional!(n.format_spec.as_deref());
                }
                ast::Expr::JoinedStr(n) => exprs!(&n.values),
                ast::Expr::Constant(n) => {
                    pending.push((Self::Constant(&n.value, n.start()), depth))
                }
                ast::Expr::Attribute(n) => expr!(&n.value),
                ast::Expr::Subscript(n) => {
                    expr!(&n.value);
                    expr!(&n.slice);
                }
                ast::Expr::Starred(n) => expr!(&n.value),
                ast::Expr::Name(_) => {}
                ast::Expr::List(n) => exprs!(&n.elts),
                ast::Expr::Tuple(n) => exprs!(&n.elts),
                ast::Expr::Slice(n) => {
                    optional!(n.lower.as_deref());
                    optional!(n.upper.as_deref());
                    optional!(n.step.as_deref());
                }
            },
            Self::Pattern(node) => match node {
                ast::Pattern::MatchValue(n) => expr!(&n.value),
                ast::Pattern::MatchSingleton(n) => {
                    pending.push((Self::Constant(&n.value, n.start()), depth))
                }
                ast::Pattern::MatchSequence(n) => patterns!(&n.patterns),
                ast::Pattern::MatchMapping(n) => {
                    exprs!(&n.keys);
                    patterns!(&n.patterns);
                }
                ast::Pattern::MatchClass(n) => {
                    expr!(&n.cls);
                    patterns!(&n.patterns);
                    patterns!(&n.kwd_patterns);
                }
                ast::Pattern::MatchStar(_) => {}
                ast::Pattern::MatchAs(n) => {
                    if let Some(value) = n.pattern.as_deref() {
                        push!(Pattern, value);
                    }
                }
                ast::Pattern::MatchOr(n) => patterns!(&n.patterns),
            },
            Self::Arguments(node, _) => {
                for value in node
                    .posonlyargs
                    .iter()
                    .chain(&node.args)
                    .chain(&node.kwonlyargs)
                {
                    push!(DefaultArgument, value);
                }
                if let Some(value) = node.vararg.as_deref() {
                    push!(Argument, value);
                }
                if let Some(value) = node.kwarg.as_deref() {
                    push!(Argument, value);
                }
            }
            Self::Argument(node) => optional!(node.annotation.as_deref()),
            Self::DefaultArgument(node) => {
                push!(Argument, &node.def);
                optional!(node.default.as_deref());
            }
            Self::Keyword(node) => expr!(&node.value),
            Self::Comprehension(node) => {
                expr!(&node.target);
                expr!(&node.iter);
                exprs!(&node.ifs);
            }
            Self::Handler(ast::ExceptHandler::ExceptHandler(node)) => {
                optional!(node.type_.as_deref());
                stmts!(&node.body);
            }
            Self::WithItem(node) => {
                expr!(&node.context_expr);
                optional!(node.optional_vars.as_deref());
            }
            Self::MatchCase(node) => {
                push!(Pattern, &node.pattern);
                optional!(node.guard.as_deref());
                stmts!(&node.body);
            }
            Self::TypeParam(node) => match node {
                ast::TypeParam::TypeVar(n) => optional!(n.bound.as_deref()),
                ast::TypeParam::ParamSpec(_) | ast::TypeParam::TypeVarTuple(_) => {}
            },
            Self::Constant(node, start) => match node {
                ast::Constant::Tuple(values) => {
                    for value in values {
                        pending.push((Self::Constant(value, start), depth));
                    }
                }
                ast::Constant::None
                | ast::Constant::Bool(_)
                | ast::Constant::Str(_)
                | ast::Constant::Bytes(_)
                | ast::Constant::Int(_)
                | ast::Constant::Float(_)
                | ast::Constant::Complex { .. }
                | ast::Constant::Ellipsis => {}
            },
        }
    }
}

/// Return the source offset of an AST node exceeding `limit` nesting levels.
/// Top-level statements have depth one; auxiliary nodes also consume a level.
/// Traversal order is an implementation detail, not source/diagnostic priority.
pub fn excessive_ast_depth(body: &ast::Suite, limit: usize) -> Option<TextSize> {
    let mut pending = body
        .iter()
        .map(|node| (NodeRef::Stmt(node), 1))
        .collect::<Vec<_>>();
    while let Some((node, depth)) = pending.pop() {
        if depth > limit {
            return Some(node.start());
        }
        node.push_children(&mut pending, depth.saturating_add(1));
    }
    None
}

enum OwnedNode {
    Stmt(ast::Stmt),
    Expr(ast::Expr),
    Pattern(ast::Pattern),
    Handler(ast::ExceptHandler),
    TypeParam(ast::TypeParam),
    Constant(ast::Constant),
}
struct DropQueue(Vec<OwnedNode>);

impl Visitor for DropQueue {
    fn visit_stmt(&mut self, node: ast::Stmt) {
        self.0.push(OwnedNode::Stmt(node));
    }
    fn visit_expr(&mut self, node: ast::Expr) {
        self.0.push(OwnedNode::Expr(node));
    }
    fn visit_pattern(&mut self, node: ast::Pattern) {
        self.0.push(OwnedNode::Pattern(node));
    }
    fn visit_excepthandler(&mut self, node: ast::ExceptHandler) {
        self.0.push(OwnedNode::Handler(node));
    }
    fn visit_type_param(&mut self, node: ast::TypeParam) {
        self.0.push(OwnedNode::TypeParam(node));
    }
    fn visit_expr_constant(&mut self, node: ast::ExprConstant) {
        self.0.push(OwnedNode::Constant(node.value));
    }
    fn visit_pattern_match_singleton(&mut self, node: ast::PatternMatchSingleton) {
        self.0.push(OwnedNode::Constant(node.value));
    }
    // RustPython 0.4's generated methods for these auxiliary nodes are empty.
    // Explicitly detach every recursive field before their ordinary drop runs.
    fn visit_arguments(&mut self, node: ast::Arguments) {
        for arg in node
            .posonlyargs
            .into_iter()
            .chain(node.args)
            .chain(node.kwonlyargs)
        {
            self.visit_arg(arg.def);
            if let Some(default) = arg.default {
                self.visit_expr(*default);
            }
        }
        if let Some(arg) = node.vararg {
            self.visit_arg(*arg);
        }
        if let Some(arg) = node.kwarg {
            self.visit_arg(*arg);
        }
    }
    fn visit_arg(&mut self, node: ast::Arg) {
        if let Some(annotation) = node.annotation {
            self.visit_expr(*annotation);
        }
    }
    fn visit_keyword(&mut self, node: ast::Keyword) {
        self.visit_expr(node.value);
    }
    fn visit_comprehension(&mut self, node: ast::Comprehension) {
        self.visit_expr(node.target);
        self.visit_expr(node.iter);
        for value in node.ifs {
            self.visit_expr(value);
        }
    }
    fn visit_withitem(&mut self, node: ast::WithItem) {
        self.visit_expr(node.context_expr);
        if let Some(value) = node.optional_vars {
            self.visit_expr(*value);
        }
    }
    fn visit_match_case(&mut self, node: ast::MatchCase) {
        self.visit_pattern(node.pattern);
        if let Some(value) = node.guard {
            self.visit_expr(*value);
        }
        for value in node.body {
            self.visit_stmt(value);
        }
    }
}

/// Dismantle a suite without recursively dropping nested AST/constant fields.
/// Intended for rejected depth-limit inputs on the dedicated parser worker.
pub fn drop_suite_iteratively(body: ast::Suite) {
    let mut queue = DropQueue(body.into_iter().map(OwnedNode::Stmt).collect());
    while let Some(node) = queue.0.pop() {
        match node {
            OwnedNode::Stmt(node) => queue.generic_visit_stmt(node),
            OwnedNode::Expr(node) => queue.generic_visit_expr(node),
            OwnedNode::Pattern(node) => queue.generic_visit_pattern(node),
            OwnedNode::Handler(node) => queue.generic_visit_excepthandler(node),
            OwnedNode::TypeParam(node) => queue.generic_visit_type_param(node),
            OwnedNode::Constant(ast::Constant::Tuple(values)) => {
                queue.0.extend(values.into_iter().map(OwnedNode::Constant));
            }
            OwnedNode::Constant(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpython_parser::{Parse, text_size::TextRange};

    fn deep_expression(depth: usize) -> ast::Expr {
        let range = TextRange::new(7.into(), 8.into());
        let mut value = ast::Expr::Name(ast::ExprName {
            range,
            id: "leaf".into(),
            ctx: ast::ExprContext::Load,
        });
        for _ in 0..depth {
            value = ast::Expr::UnaryOp(ast::ExprUnaryOp {
                range,
                op: ast::UnaryOp::USub,
                operand: Box::new(value),
            });
        }
        value
    }

    #[test]
    fn depth_limits_are_inclusive_and_offsets_come_from_original_nodes() {
        let body = ast::Suite::parse("value = -source\n", "depth.py").unwrap();
        assert!(excessive_ast_depth(&body, 4).is_none());
        assert_eq!(excessive_ast_depth(&body, 2), Some(9.into()));
        assert_eq!(excessive_ast_depth(&body, 0), Some(0.into()));
        assert!(excessive_ast_depth(&Vec::new(), 0).is_none());
        drop_suite_iteratively(body);
    }

    #[test]
    fn borrowed_validation_and_owned_disposal_do_not_recurse_on_small_stacks() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let expression = deep_expression(30_000);
                let body = vec![ast::Stmt::Expr(ast::StmtExpr {
                    range: TextRange::new(0.into(), 8.into()),
                    value: Box::new(expression),
                })];
                assert_eq!(excessive_ast_depth(&body, 64), Some(7.into()));
                drop_suite_iteratively(body);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn argument_annotation_defaults_keywords_comprehensions_and_patterns_are_visited() {
        let sources = [
            "@decorator(-x)\ndef f[T: -x](a: -x = -x, /, *v: -x, flag: -x = -x, **kw: -x) -> -x:\n return a\n",
            "async def f(a=-x):\n async for a in -x:\n  async with -x as a:\n   yield -x\n",
            "class C[T: -x](-x, key=-x):\n pass\n",
            "result = f(key=-x)\n",
            "result = [x for x in -source if -x]\n",
            "result = {x: -x for x in -source if -x}\n",
            "result = lambda a: -a\n",
            "try:\n pass\nexcept* -x:\n pass\nfinally:\n pass\n",
            "with -x as target:\n pass\n",
            "match x:\n case [C(field=value), *tail] if -guard:\n  pass\n",
            "type Alias[T: -x] = -x\n",
            "result = f'{-x:{-width}}'\n",
        ];
        for source in sources {
            let body = ast::Suite::parse(source, "children.py").unwrap();
            assert!(excessive_ast_depth(&body, 32).is_none(), "{source}");
            assert!(excessive_ast_depth(&body, 2).is_some(), "{source}");
            drop_suite_iteratively(body);
        }
    }
}
