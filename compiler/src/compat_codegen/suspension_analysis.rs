//! Suspension belongs to the executing lexical body. Nested callable headers
//! execute here; their bodies belong to separate eventual invocations.
use super::*;
use rustpython_ast::Visitor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct BodySuspension {
    pub first_yield: Option<u32>,
    pub first_yield_from: Option<u32>,
    pub first_value_return: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FunctionKind {
    Function,
    Generator,
    Coroutine,
    AsyncGenerator,
}
impl BodySuspension {
    pub fn kind(self, asynchronous: bool) -> FunctionKind {
        match (asynchronous, self.first_yield.is_some()) {
            (false, false) => FunctionKind::Function,
            (false, true) => FunctionKind::Generator,
            (true, false) => FunctionKind::Coroutine,
            (true, true) => FunctionKind::AsyncGenerator,
        }
    }
}
pub(super) fn sync_factory_kind(node: &p::StmtFunctionDef) -> &'static str {
    if body_suspension(&node.body).kind(false) == FunctionKind::Generator {
        "generator"
    } else {
        "fn"
    }
}
pub(super) fn body_suspension(body: &[p::Stmt]) -> BodySuspension {
    #[derive(Default)]
    struct OwnBody(BodySuspension);
    impl OwnBody {
        fn record(slot: &mut Option<u32>, node: &impl Ranged) {
            let offset = u32::from(node.start());
            *slot = Some(slot.map_or(offset, |previous| previous.min(offset)));
        }
        fn defaults(&mut self, args: p::Arguments) {
            for arg in args
                .posonlyargs
                .into_iter()
                .chain(args.args)
                .chain(args.kwonlyargs)
            {
                if let Some(value) = arg.default {
                    self.visit_expr(*value);
                }
            }
        }
        fn first_iter(&mut self, generators: Vec<p::Comprehension>) {
            if let Some(first) = generators.into_iter().next() {
                self.visit_expr(first.iter);
            }
        }
    }
    impl Visitor for OwnBody {
        walk_match_cases!();
        fn visit_expr_yield(&mut self, node: p::ExprYield) {
            Self::record(&mut self.0.first_yield, &node);
            if let Some(value) = node.value {
                self.visit_expr(*value);
            }
        }
        fn visit_expr_yield_from(&mut self, node: p::ExprYieldFrom) {
            Self::record(&mut self.0.first_yield, &node);
            Self::record(&mut self.0.first_yield_from, &node);
            self.visit_expr(*node.value);
        }
        fn visit_stmt_return(&mut self, node: p::StmtReturn) {
            if node.value.is_some() {
                Self::record(&mut self.0.first_value_return, &node);
            }
            if let Some(value) = node.value {
                self.visit_expr(*value);
            }
        }
        fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
            for value in node.decorator_list {
                self.visit_expr(value);
            }
            self.defaults(*node.args);
        }
        fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
            for value in node.decorator_list {
                self.visit_expr(value);
            }
            self.defaults(*node.args);
        }
        fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
            for value in node.decorator_list.into_iter().chain(node.bases) {
                self.visit_expr(value);
            }
            for keyword in node.keywords {
                self.visit_expr(keyword.value);
            }
        }
        fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
            self.defaults(*node.args);
        }
        fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
            self.first_iter(node.generators);
        }
        fn visit_expr_list_comp(&mut self, node: p::ExprListComp) {
            self.first_iter(node.generators);
        }
        fn visit_expr_set_comp(&mut self, node: p::ExprSetComp) {
            self.first_iter(node.generators);
        }
        fn visit_expr_dict_comp(&mut self, node: p::ExprDictComp) {
            self.first_iter(node.generators);
        }
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            self.visit_expr(*node.target);
            if let Some(value) = node.value {
                self.visit_expr(*value);
            }
        }
        // Generated ASDL auxiliary visitors are empty, not recursive walkers.
        fn visit_keyword(&mut self, node: p::Keyword) {
            self.visit_expr(node.value);
        }
        fn visit_withitem(&mut self, node: p::WithItem) {
            self.visit_expr(node.context_expr);
            if let Some(target) = node.optional_vars {
                self.visit_expr(*target);
            }
        }
    }
    let mut visitor = OwnBody::default();
    for statement in body {
        visitor.visit_stmt(statement.clone());
    }
    visitor.0
}

#[cfg(test)]
mod tests {
    use super::*;
    fn function(source: &str) -> p::StmtFunctionDef {
        let parsed = crate::compat_parser::parse_suite(source, "suspension.py").unwrap();
        match parsed.body.into_iter().next().unwrap() {
            p::Stmt::FunctionDef(node) => node,
            p::Stmt::AsyncFunctionDef(node) => asyncs::async_function(&node),
            _ => panic!("fixture is not a function"),
        }
    }
    #[test]
    fn own_yield_kinds_preserve_source_offsets() {
        for (source, asynchronous, expected) in [
            ("def f():\n return 1\n", false, FunctionKind::Function),
            ("def f():\n yield 1\n", false, FunctionKind::Generator),
            (
                "async def f():\n await ready()\n",
                true,
                FunctionKind::Coroutine,
            ),
            (
                "async def f():\n yield 1\n",
                true,
                FunctionKind::AsyncGenerator,
            ),
        ] {
            let info = body_suspension(&function(source).body);
            assert_eq!(info.kind(asynchronous), expected, "{source}");
            assert_eq!(
                info.first_yield,
                source.find("yield").map(|offset| offset as u32)
            );
        }
        let source = "def f():\n yield 1\n yield from other\n";
        let info = body_suspension(&function(source).body);
        assert_eq!(info.first_yield, Some(source.find("yield").unwrap() as u32));
        assert_eq!(
            info.first_yield_from,
            Some(source.find("yield from").unwrap() as u32)
        );
    }
    #[test]
    fn nested_bodies_are_excluded() {
        for source in [
            "def f():\n def g():\n  yield 1\n return g\n",
            "def f():\n async def g():\n  yield 1\n return g\n",
            "def f():\n class C:\n  def method(self):\n   yield 1\n return C\n",
            "def f():\n return lambda: (yield 1)\n",
            "def f():\n return (x for x in values)\n",
            // Invalid annotation syntax is diagnosed by the annotation pass;
            // it must not change the enclosing function's suspension kind.
            "def f():\n def g(x: (yield 1)):\n  pass\n",
        ] {
            assert_eq!(
                body_suspension(&function(source).body).first_yield,
                None,
                "{source}"
            );
        }
    }
    #[test]
    fn headers_keyword_and_with_expressions_are_in_the_owner() {
        for source in [
            "def f():\n def g(x=(yield 1)):\n  pass\n",
            "def f():\n async def g(*, x=(yield 1)):\n  pass\n",
            "def f():\n return lambda x=(yield 1): x\n",
            "def f():\n class C((yield 1)):\n  pass\n",
            "def f():\n class C(metaclass=(yield 1)):\n  pass\n",
            "def f():\n helper(value=(yield 1))\n",
            "def f():\n with (yield 1):\n  pass\n",
            "def f():\n return (x for x in (yield 1))\n",
            "def f():\n return [x for x in (yield 1)]\n",
        ] {
            assert_eq!(
                body_suspension(&function(source).body).first_yield,
                source.find("yield").map(|offset| offset as u32),
                "{source}"
            );
        }
    }
    #[test]
    fn generator_lambda_uses_its_own_body() {
        let parsed =
            crate::compat_parser::parse_suite("result = lambda: (yield 1)\n", "lambda.py").unwrap();
        let p::Stmt::Assign(node) = &parsed.body[0] else {
            panic!()
        };
        let p::Expr::Lambda(lambda) = &*node.value else {
            panic!()
        };
        assert_eq!(
            body_suspension(&closures::lambda_function(lambda).body).kind(false),
            FunctionKind::Generator
        );
    }
    #[test]
    fn async_generator_return_value_diagnostics_can_use_the_own_return_offset() {
        let source = "async def f():\n yield 1\n return None\n";
        let info = body_suspension(&function(source).body);
        assert_eq!(info.kind(true), FunctionKind::AsyncGenerator);
        assert_eq!(
            info.first_value_return,
            Some(source.find("return").unwrap() as u32)
        );
        let node = function("async def f():\n def nested():\n  return 1\n yield 1\n return\n");
        assert_eq!(body_suspension(&node.body).first_value_return, None);
    }
}
