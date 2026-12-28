use super::{Lowering, b, p, r};
use rustc_ast::mut_visit::{self, MutVisitor};
use rustc_span::Span;
use rustpython_ast::Visitor;
use rustpython_parser::ast::Ranged;

#[derive(Clone)]
pub(super) struct FunctionLocation {
    start: u32,
    end: u32,
    name: String,
}

pub(super) fn function_locations(program: &crate::frontend::Program) -> Vec<FunctionLocation> {
    #[derive(Default)]
    struct Functions {
        locations: Vec<FunctionLocation>,
        scopes: Vec<String>,
    }
    impl Visitor for Functions {
        fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
            let name = self
                .scopes
                .iter()
                .cloned()
                .chain([node.name.to_string()])
                .collect::<Vec<_>>()
                .join(".");
            if let (Some(first), Some(last)) = (node.body.first(), node.body.last()) {
                self.locations.push(FunctionLocation {
                    start: first.start().into(),
                    end: last.end().into(),
                    name,
                });
            }
            self.scopes.push(node.name.to_string());
            self.generic_visit_stmt_function_def(node);
            self.scopes.pop();
        }
        fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
            let name = self
                .scopes
                .iter()
                .cloned()
                .chain([node.name.to_string()])
                .collect::<Vec<_>>()
                .join(".");
            if let (Some(first), Some(last)) = (node.body.first(), node.body.last()) {
                self.locations.push(FunctionLocation {
                    start: first.start().into(),
                    end: last.end().into(),
                    name,
                });
            }
            self.scopes.push(node.name.to_string());
            self.generic_visit_stmt_async_function_def(node);
            self.scopes.pop();
        }
        fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
            self.scopes.push(node.name.to_string());
            self.generic_visit_stmt_class_def(node);
            self.scopes.pop();
        }
    }
    let mut functions = Functions::default();
    for statement in &program.body {
        functions.visit_stmt(statement.clone());
    }
    for module in program.module_initializers.values() {
        for statement in &module.body {
            functions.visit_stmt(statement.clone());
        }
    }
    functions.locations
}

impl Lowering<'_> {
    fn source_annotation(&self, node: &impl Ranged) -> SourceAnnotation {
        let generated = u32::from(node.start());
        let offset = self.program.source_offset(generated);
        let location = self
            .program
            .source_map
            .as_ref()
            .and_then(|map| map.resolve(offset));
        let (filename, line) = location
            .map(|location| (location.filename, location.line))
            .unwrap_or_else(|| {
                (
                    self.program.filename.clone(),
                    self.program.source[..(offset as usize).min(self.program.source.len())]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1,
                )
            });
        let mut function = self
            .source_functions
            .iter()
            .filter(|function| function.start <= generated && generated < function.end)
            .min_by_key(|function| function.end - function.start)
            .map(|function| function.name.clone())
            .unwrap_or_else(|| "<module>".to_owned());
        let mut instances = self.program.generic_instances.iter().collect::<Vec<_>>();
        instances.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        for (native, original) in instances {
            function = function.replace(native, original);
        }
        if let Some(map) = &self.program.source_map {
            let diagnostic = crate::frontend::Diagnostic {
                filename: filename.clone(),
                offset,
                line,
                column: 1,
                message: function,
            };
            function = map.remap_diagnostic(&diagnostic).message;
        }
        SourceAnnotation {
            filename,
            line,
            function,
            explicit_raise: false,
        }
    }

    pub(super) fn annotate_expression(
        &self,
        node: &p::Expr,
        value: Box<r::Expr>,
    ) -> Box<r::Expr> {
        self.annotate_expression_at(node, value)
    }

    pub(super) fn annotate_expression_at(
        &self,
        node: &impl Ranged,
        mut value: Box<r::Expr>,
    ) -> Box<r::Expr> {
        self.source_annotation(node).visit_expr(&mut value);
        value
    }

    pub(super) fn annotate_statements(
        &self,
        node: &p::Stmt,
        statements: Vec<r::Stmt>,
    ) -> Vec<r::Stmt> {
        let mut annotation = self.source_annotation(node);
        annotation.explicit_raise = matches!(node, p::Stmt::Raise(value) if value.exc.is_some())
            || matches!(node, p::Stmt::Assert(_));
        let mut block = b::block(statements, self.span(node));
        annotation.visit_block(&mut block);
        block.stmts.iter().cloned().collect()
    }
}

struct SourceAnnotation {
    filename: String,
    line: usize,
    function: String,
    explicit_raise: bool,
}
impl SourceAnnotation {
    fn wrap(&self, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
        b::call(
            "pyrustc_runtime::at_source",
            vec![
                value,
                b::lit_str(&self.filename, span),
                b::lit_int(self.line as i64, span),
                b::lit_str(&self.function, span),
            ],
            span,
        )
    }
}
fn is_source_call(expression: &r::Expr) -> bool {
    matches!(&expression.kind, r::ExprKind::Call(function, _) if matches!(&function.kind, r::ExprKind::Path(_, path) if path.segments.last().is_some_and(|segment| segment.ident.name.as_str() == "at_source")))
}
impl MutVisitor for SourceAnnotation {
    fn visit_expr(&mut self, expression: &mut r::Expr) {
        if is_source_call(expression) {
            return;
        }
        if matches!(&expression.kind, r::ExprKind::Try(value) if is_source_call(value)) {
            return;
        }
        mut_visit::walk_expr(self, expression);
        let span = expression.span;
        match &mut expression.kind {
            r::ExprKind::Try(value) => *value = self.wrap(value.clone(), span),
            r::ExprKind::Ret(Some(value))
                if self.explicit_raise
                    && matches!(&value.kind, r::ExprKind::Call(function, _) if matches!(&function.kind,r::ExprKind::Path(_,path) if path.segments.last().is_some_and(|segment|segment.ident.name.as_str()=="Err"))) =>
            {
                *value = self.wrap(value.clone(), span)
            }
            _ => {}
        }
    }
}
