//! Conditional module/class annotation records are native compiled thunks.
use super::*;

pub(super) fn records(body: &[p::Stmt]) -> Vec<&p::StmtAnnAssign> {
    fn collect<'a>(body: &'a [p::Stmt], out: &mut Vec<&'a p::StmtAnnAssign>) {
        for statement in body {
            match statement {
                p::Stmt::AnnAssign(node)
                    if node.simple && matches!(&*node.target, p::Expr::Name(_)) =>
                {
                    out.push(node)
                }
                p::Stmt::If(node) => {
                    collect(&node.body, out);
                    collect(&node.orelse, out);
                }
                p::Stmt::For(node) => {
                    collect(&node.body, out);
                    collect(&node.orelse, out);
                }
                p::Stmt::While(node) => {
                    collect(&node.body, out);
                    collect(&node.orelse, out);
                }
                p::Stmt::Try(node) => {
                    collect(&node.body, out);
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        collect(&handler.body, out);
                    }
                    collect(&node.orelse, out);
                    collect(&node.finalbody, out);
                }
                p::Stmt::TryStar(node) => {
                    collect(&node.body, out);
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        collect(&handler.body, out);
                    }
                    collect(&node.orelse, out);
                    collect(&node.finalbody, out);
                }
                p::Stmt::With(node) => collect(&node.body, out),
                p::Stmt::Match(node) => {
                    for case in &node.cases {
                        collect(&case.body, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    collect(body, &mut out);
    out
}
pub(super) fn ids(body: &[p::Stmt]) -> BTreeMap<u32, u32> {
    records(body)
        .into_iter()
        .enumerate()
        .map(|(id, node)| (u32::from(node.start()), id as u32))
        .collect()
}
pub(super) fn class_ids(body: &[p::Stmt]) -> BTreeMap<u32, u32> {
    fn collect(body: &[p::Stmt], conditional: bool, out: &mut Vec<u32>) {
        for statement in body {
            match statement {
                p::Stmt::AnnAssign(node)
                    if conditional && node.simple && matches!(&*node.target, p::Expr::Name(_)) =>
                {
                    out.push(node.start().into())
                }
                p::Stmt::If(node) => {
                    collect(&node.body, true, out);
                    collect(&node.orelse, true, out);
                }
                p::Stmt::For(node) => {
                    collect(&node.body, true, out);
                    collect(&node.orelse, true, out);
                }
                p::Stmt::While(node) => {
                    collect(&node.body, true, out);
                    collect(&node.orelse, true, out);
                }
                p::Stmt::Try(node) => {
                    collect(&node.body, true, out);
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        collect(&handler.body, true, out);
                    }
                    collect(&node.orelse, true, out);
                    collect(&node.finalbody, true, out);
                }
                p::Stmt::TryStar(node) => {
                    collect(&node.body, true, out);
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        collect(&handler.body, true, out);
                    }
                    collect(&node.orelse, true, out);
                    collect(&node.finalbody, true, out);
                }
                p::Stmt::With(node) => collect(&node.body, true, out),
                p::Stmt::Match(node) => {
                    for case in &node.cases {
                        collect(&case.body, true, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut offsets = Vec::new();
    collect(body, false, &mut offsets);
    offsets
        .into_iter()
        .enumerate()
        .map(|(id, offset)| (offset, id as u32))
        .collect()
}
pub(super) fn owner_function(
    body: &[p::Stmt],
    range: p::text_size::TextRange,
    scope: &Scope,
    class: bool,
) -> Option<p::StmtFunctionDef> {
    if scope.future_annotations {
        return None;
    }
    let entries = records(body)
        .into_iter()
        .map(|node| {
            let p::Expr::Name(name) = &*node.target else {
                unreachable!()
            };
            (
                scope.mangle(name.id.as_str()),
                (*node.annotation).clone(),
                node.range,
            )
        })
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return None;
    }
    Some(annotations::annotation_node(
        entries,
        range,
        if class {
            annotations::CLASS_OWNER
        } else {
            annotations::MODULE_OWNER
        },
    ))
}
impl Generator {
    fn owner_parent(&self, body: &[p::Stmt], scope: &Scope) -> Scope {
        Scope {
            annotation_ids: if scope.class_body {
                class_ids(body)
            } else {
                ids(body)
            },
            annotation_qualifier: true,
            ..scope.clone()
        }
    }
    pub(super) fn owner_annotation_items(
        &mut self,
        body: &[p::Stmt],
        range: p::text_size::TextRange,
        scope: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        if let Some(thunk) = owner_function(body, range, scope, scope.class_body) {
            let parent = self.owner_parent(body, scope);
            let kind = if scope.class_body {
                "class_annotate"
            } else {
                "module_annotate"
            };
            items.push(self.function_with_kind(&thunk, &parent, kind)?);
            let child = self.function_scope(&thunk, &parent);
            self.definition_items(&thunk.body, &child, items)?;
        }
        Ok(())
    }
    pub(super) fn install_owner_annotations(
        &mut self,
        body: &[p::Stmt],
        range: p::text_size::TextRange,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
    ) -> Result<(), String> {
        if let Some(thunk) = owner_function(body, range, scope, scope.class_body) {
            let parent = self.owner_parent(body, scope);
            let kind = if scope.class_body {
                "class_annotate"
            } else {
                "module_annotate"
            };
            let span = self.span(&thunk);
            let value = b::block_expr(
                self.function_definition_with_kind(&thunk, &parent, false, kind)?,
                None,
                span,
            );
            let name = self.rooted(value, statements, span);
            statements.push(if scope.class_body {
                self.class_namespace_store("__annotate_func__", b::name(&name, span), span)
            } else {
                self.store("__annotate__", b::name(&name, span), scope, span)
            });
        }
        Ok(())
    }
    pub(super) fn initialize_annotation_state(
        &mut self,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) {
        if scope.annotation_ids.is_empty()
            && !(scope.class_body && scope.cellvars.contains("__conditional_annotations__"))
        {
            return;
        }
        if scope.future_annotations && !scope.annotation_ids.is_empty() {
            let namespace = if scope.class_body {
                b::name("namespace", span)
            } else {
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "module_dict",
                        vec![b::name("globals", span)],
                        span,
                    ),
                    span,
                )
            };
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "setup_source_annotations",
                        vec![namespace],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        if scope.class_body
            && scope.future_annotations
            && !scope.cellvars.contains("__conditional_annotations__")
        {
            return;
        }
        let state = b::try_expr(
            b::method(
                b::name("heap", span),
                "set_from_values",
                vec![vector(vec![], span)],
                span,
            ),
            span,
        );
        let value = object(state, span);
        let name = self.rooted(value, statements, span);
        if scope.class_body {
            let cell = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "locals_cell",
                    vec![
                        b::name("locals", span),
                        b::lit_str("__conditional_annotations__", span),
                    ],
                    span,
                ),
                span,
            );
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "cell_set",
                        vec![cell, b::call("Some", vec![b::name(&name, span)], span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        } else {
            statements.push(self.store(
                "__conditional_annotations__",
                b::name(&name, span),
                scope,
                span,
            ));
        }
    }
    pub(super) fn annotated_assignment(
        &mut self,
        node: &p::StmtAnnAssign,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let mut statements = self.local_annotated_assignment(node, scope)?;
        if scope.future_annotations && !scope.function {
            if node.simple {
                let p::Expr::Name(target) = &*node.target else {
                    unreachable!("simple annotation is a name")
                };
                let span = self.span(node);
                let dictionary = self.load("__annotations__", scope, span);
                let dictionary = self.rooted(dictionary, &mut statements, span);
                let string = b::call(
                    &path("Value::from"),
                    vec![b::lit_str(
                        &future_annotations::string(&node.annotation, &scope.annotation_templates),
                        span,
                    )],
                    span,
                );
                statements.push(b::stmt(
                    b::try_expr(
                        b::call(
                            &path("set_item"),
                            vec![
                                self.heap_ref(span),
                                b::name(&dictionary, span),
                                b::call(
                                    &path("Value::from"),
                                    vec![b::lit_str(&scope.mangle(target.id.as_str()), span)],
                                    span,
                                ),
                                string,
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            return Ok(statements);
        }
        if !scope.function {
            if let Some(id) = scope.annotation_ids.get(&u32::from(node.start())) {
                let span = self.span(node);
                let state = if scope.class_body {
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "annotation_state_value",
                            vec![b::name("locals", span), b::lit_bool(false, span)],
                            span,
                        ),
                        span,
                    )
                } else {
                    self.load("__conditional_annotations__", scope, span)
                };
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "annotation_mark",
                            vec![state, b::lit_int(i64::from(*id), span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        Ok(statements)
    }
}
