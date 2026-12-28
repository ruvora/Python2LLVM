//! Lazy native coroutine factories. Body callbacks are compiled Rust functions;
//! coroutine suspension/await support is an explicit separate validation gate.
use super::*;

pub(super) fn async_function(node: &p::StmtAsyncFunctionDef) -> p::StmtFunctionDef {
    p::StmtFunctionDef {
        range: node.range,
        name: node.name.clone(),
        args: node.args.clone(),
        body: node.body.clone(),
        decorator_list: node.decorator_list.clone(),
        returns: node.returns.clone(),
        type_comment: node.type_comment.clone(),
        type_params: node.type_params.clone(),
    }
}

pub(super) fn async_for(node: &p::StmtAsyncFor) -> p::StmtFor {
    p::StmtFor {
        range: node.range,
        target: node.target.clone(),
        iter: node.iter.clone(),
        body: node.body.clone(),
        orelse: node.orelse.clone(),
        type_comment: node.type_comment.clone(),
    }
}
pub(super) fn async_with(node: &p::StmtAsyncWith) -> p::StmtWith {
    p::StmtWith {
        range: node.range,
        items: node.items.clone(),
        body: node.body.clone(),
        type_comment: node.type_comment.clone(),
    }
}
impl Generator {
    pub(super) fn await_expression(
        &mut self,
        node: &p::ExprAwait,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let value = self.expression(&node.value, scope)?;
        let value = self.rooted(value, &mut statements, span);
        statements.push(self.frame_line(node));
        let completed = b::try_expr(
            b::call(
                &path("await_no_suspend"),
                vec![self.heap_ref(span), b::name(&value, span)],
                span,
            ),
            span,
        );
        Ok(b::block_expr(statements, Some(completed), span))
    }
    pub(super) fn async_items(
        &mut self,
        node: &p::StmtAsyncFunctionDef,
        parent: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        let node = async_function(node);
        items.push(self.function_with_kind(&node, parent, "async")?);
        items.push(
            if suspension_analysis::body_suspension(&node.body)
                .first_yield
                .is_some()
            {
                self.resumable_body(&node, parent, "asyncgen")?
            } else if suspension::use_resumable_async(&node, Some(&self.filename)) {
                self.resumable_body(&node, parent, "async")?
            } else {
                self.async_body(&node, parent)?
            },
        );
        self.annotation_items(&node, parent, items)?;
        let scope = self.function_scope(&node, parent);
        self.definition_items(&node.body, &scope, items)
    }
    pub(super) fn async_factory_result(
        &self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        span: Span,
    ) -> Box<r::Expr> {
        let offset = b::expr(
            r::ExprKind::Cast(
                b::lit_int(i64::from(u32::from(node.start())), span),
                b::ty_path("u32", vec![], span),
            ),
            span,
        );
        let coroutine = b::try_expr(
            b::method(
                b::name("heap", span),
                "coroutine_new",
                vec![
                    b::name(&self.symbol("async_body", u32::from(node.start())), span),
                    self.function_code_with_kind(node, parent, "async"),
                    b::name("globals", span),
                    b::name("locals", span),
                    offset,
                ],
                span,
            ),
            span,
        );
        result(object(coroutine, span), span)
    }
    fn async_body(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
    ) -> Result<Box<r::Item>, String> {
        let span = self.span(node);
        let scope = self.function_scope(node, parent);
        let mut body = vec![
            b::binding(
                "coroutine_state",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "coroutine_info",
                        vec![b::name("coroutine", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ),
            b::binding(
                "globals",
                None,
                Some(b::method(
                    field(b::name("coroutine_state", span), "globals", span),
                    "expect",
                    vec![b::lit_str("active coroutine globals", span)],
                    span,
                )),
                span,
            ),
            b::binding(
                "locals",
                None,
                Some(b::method(
                    field(b::name("coroutine_state", span), "locals", span),
                    "expect",
                    vec![b::lit_str("active coroutine locals", span)],
                    span,
                )),
                span,
            ),
        ];
        let outer_loops = std::mem::take(&mut self.loop_stack);
        let outer_protected = std::mem::take(&mut self.protected_loop_depths);
        let statements = self.statements(&node.body, &scope);
        self.loop_stack = outer_loops;
        self.protected_loop_depths = outer_protected;
        body.extend(statements?);
        body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(result(none(span), span)),
        });
        let heap_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&path("Heap"), vec![], span),
                r::Mutability::Mut,
            ),
            span,
        });
        Ok(b::function(
            &self.symbol("async_body", u32::from(node.start())),
            vec![
                ("heap".into(), heap_type),
                (
                    "coroutine".into(),
                    b::ty_path(&path("ObjectHandle"), vec![], span),
                ),
            ],
            b::ty_path(
                &path("RuntimeResult"),
                vec![b::ty_path(&path("Value"), vec![], span)],
                span,
            ),
            b::block(body, span),
            span,
        ))
    }
}
