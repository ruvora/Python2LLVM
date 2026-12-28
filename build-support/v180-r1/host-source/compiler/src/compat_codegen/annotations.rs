//! Native compiler-created annotation functions. Annotation expressions remain
//! compiled expressions and never become runtime source/bytecode evaluation.
use super::*;
use rustpython_ast::Visitor;
const MARKER: &str = "\0pyrust-native-annotation";
pub(super) const FUTURE: &str = "\0pyrust-future-annotation";
pub(super) const CLASS_OWNER: &str = "\0pyrust-class-annotations";
pub(super) const MODULE_OWNER: &str = "\0pyrust-module-annotations";
impl CompatProgram {
    pub(super) fn validate_annotation_syntax(&self, value: &p::Expr) -> Result<(), String> {
        #[derive(Default)]
        struct Forbidden {
            found: Option<(u32, &'static str)>,
        }
        impl Forbidden {
            fn record(&mut self, node: &impl Ranged, message: &'static str) {
                let offset = u32::from(node.start());
                if self.found.is_none_or(|(prior, _)| offset < prior) {
                    self.found = Some((offset, message));
                }
            }
        }
        impl Visitor for Forbidden {
            walk_match_cases!();
            fn visit_expr_named_expr(&mut self, node: p::ExprNamedExpr) {
                self.record(
                    &node,
                    "named expression cannot be used within an annotation",
                );
            }
            fn visit_expr_yield(&mut self, node: p::ExprYield) {
                self.record(
                    &node,
                    "yield expression cannot be used within an annotation",
                );
            }
            fn visit_expr_yield_from(&mut self, node: p::ExprYieldFrom) {
                self.record(
                    &node,
                    "yield expression cannot be used within an annotation",
                );
            }
            fn visit_expr_await(&mut self, node: p::ExprAwait) {
                self.record(
                    &node,
                    "await expression cannot be used within an annotation",
                );
            }
            fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
                for arg in node
                    .args
                    .posonlyargs
                    .into_iter()
                    .chain(node.args.args)
                    .chain(node.args.kwonlyargs)
                {
                    if let Some(value) = arg.default {
                        self.visit_expr(*value);
                    }
                }
            }
            fn visit_keyword(&mut self, node: p::Keyword) {
                self.visit_expr(node.value);
            }
            fn visit_comprehension(&mut self, node: p::Comprehension) {
                self.visit_expr(node.iter);
                for value in node.ifs {
                    self.visit_expr(value);
                }
            }
        }
        let mut forbidden = Forbidden::default();
        forbidden.visit_expr(value.clone());
        if let Some((offset, message)) = forbidden.found {
            return Err(self.at(offset, message));
        }
        Ok(())
    }
}
pub(super) fn is_thunk(node: &p::StmtFunctionDef) -> bool {
    matches!(
        node.type_comment.as_deref(),
        Some(MARKER) | Some(FUTURE) | Some(CLASS_OWNER) | Some(MODULE_OWNER)
    )
}
pub(super) fn annotation_function(
    node: &p::StmtFunctionDef,
    class_name: Option<&str>,
    future: bool,
    templates: &crate::compat_parser::TemplatePlans,
) -> Option<p::StmtFunctionDef> {
    let scope = Scope {
        class_name: class_name.map(str::to_owned),
        ..Default::default()
    };
    let mut entries = Vec::new();
    for arg in node
        .args
        .posonlyargs
        .iter()
        .chain(&node.args.args)
        .map(|arg| &arg.def)
        .chain(node.args.vararg.as_deref())
        .chain(node.args.kwonlyargs.iter().map(|arg| &arg.def))
        .chain(node.args.kwarg.as_deref())
    {
        if let Some(annotation) = &arg.annotation {
            entries.push((
                scope.mangle(arg.arg.as_str()),
                if future {
                    future_annotations::string_expression(annotation, templates)
                } else {
                    (**annotation).clone()
                },
            ));
        }
    }
    if let Some(annotation) = &node.returns {
        entries.push((
            "return".into(),
            if future {
                future_annotations::string_expression(annotation, templates)
            } else {
                (**annotation).clone()
            },
        ));
    }
    if entries.is_empty() {
        return None;
    }
    Some(annotation_node(
        entries
            .into_iter()
            .map(|(name, value)| {
                let range = value.range();
                (name, value, range)
            })
            .collect(),
        node.range,
        if future { FUTURE } else { MARKER },
    ))
}
pub(super) fn annotation_node(
    entries: Vec<(String, p::Expr, p::text_size::TextRange)>,
    range: p::text_size::TextRange,
    marker: &str,
) -> p::StmtFunctionDef {
    let keys = entries
        .iter()
        .map(|(name, _, range)| {
            Some(p::Expr::Constant(p::ExprConstant {
                range: *range,
                value: p::Constant::Str(name.clone()),
                kind: None,
            }))
        })
        .collect();
    let values = entries.into_iter().map(|(_, value, _)| value).collect();
    let dictionary = p::Expr::Dict(p::ExprDict {
        range,
        keys,
        values,
    });
    let args = p::Arguments {
        range: Default::default(),
        posonlyargs: vec![p::ArgWithDefault {
            range: Default::default(),
            def: p::Arg {
                range,
                arg: "format".into(),
                annotation: None,
                type_comment: None,
            },
            default: None,
        }],
        args: vec![],
        vararg: None,
        kwonlyargs: vec![],
        kwarg: None,
    };
    p::StmtFunctionDef {
        range,
        name: "__annotate__".into(),
        args: Box::new(args),
        body: vec![p::Stmt::Return(p::StmtReturn {
            range,
            value: Some(Box::new(dictionary)),
        })],
        decorator_list: vec![],
        returns: None,
        type_comment: Some(marker.into()),
        type_params: vec![],
    }
}

impl Generator {
    pub(super) fn class_annotation_load(
        &self,
        name: &str,
        scope: &Scope,
        span: Span,
    ) -> Box<r::Expr> {
        let selected = "compat_annotation_lookup";
        let lookup = b::try_expr(
            b::method(
                b::name("heap", span),
                "annotation_class_lookup",
                vec![
                    b::name("locals", span),
                    b::lit_str(&scope.mangle(name), span),
                ],
                span,
            ),
            span,
        );
        let mut fallback = scope.clone();
        fallback.class_annotation = false;
        let fallback = self.load(name, &fallback, span);
        b::block_expr(
            vec![b::binding(selected, None, Some(lookup), span)],
            Some(b::expr(
                r::ExprKind::If(
                    b::method(b::name(selected, span), "is_some", vec![], span),
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            span,
                            kind: r::StmtKind::Expr(b::method(
                                b::name(selected, span),
                                "expect",
                                vec![b::lit_str("present class annotation name", span)],
                                span,
                            )),
                        }],
                        span,
                    ),
                    Some(b::block_expr(vec![], Some(fallback), span)),
                ),
                span,
            )),
            span,
        )
    }
    pub(super) fn local_annotated_assignment(
        &mut self,
        node: &p::StmtAnnAssign,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        if let Some(value) = &node.value {
            let expression = self.expression(value, scope)?;
            let value = self.rooted(expression, &mut statements, self.span(&**value));
            statements.extend(self.assign_target(&node.target, b::name(&value, span), scope)?);
        } else {
            match &*node.target {
                p::Expr::Name(_) => {}
                p::Expr::Attribute(node) => {
                    let value = self.expression(&node.value, scope)?;
                    self.rooted(value, &mut statements, self.span(&*node.value));
                }
                p::Expr::Subscript(node) => {
                    let value = self.expression(&node.value, scope)?;
                    self.rooted(value, &mut statements, self.span(&*node.value));
                    if let p::Expr::Slice(slice) = &*node.slice {
                        for value in [&slice.lower, &slice.upper, &slice.step]
                            .into_iter()
                            .flatten()
                        {
                            let expression = self.expression(value, scope)?;
                            self.rooted(expression, &mut statements, self.span(&**value));
                        }
                    } else {
                        let value = self.expression(&node.slice, scope)?;
                        self.rooted(value, &mut statements, self.span(&*node.slice));
                    }
                }
                _ => unreachable!("validated annotated target"),
            }
        }
        Ok(statements)
    }
    pub(super) fn annotation_body(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let format = b::method(
            b::method(
                b::name("arguments", span),
                "get",
                vec![b::lit_str("format", span)],
                span,
            ),
            "expect",
            vec![b::lit_str("bound annotation format", span)],
            span,
        );
        let format = b::method(format, "clone", vec![], span);
        statements.push(b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "check_annotation_format",
                    vec![format],
                    span,
                ),
                span,
            ),
            span,
        ));
        let dictionary = self.temporary();
        statements.push(b::binding(
            &dictionary,
            None,
            Some(b::try_expr(
                b::method(b::name("heap", span), "dict", vec![], span),
                span,
            )),
            span,
        ));
        let p::Stmt::Return(returned) = &node.body[0] else {
            unreachable!()
        };
        let p::Expr::Dict(values) = returned.value.as_deref().unwrap() else {
            unreachable!()
        };
        for (key, value) in values.keys.iter().zip(&values.values) {
            let mut record = vec![self.frame_line(value)];
            let value_expr = self.expression(value, scope)?;
            let name = self.rooted(value_expr, &mut record, self.span(value));
            let key_expr = self.expression(key.as_ref().unwrap(), scope)?;
            record.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "dict_set",
                        vec![b::name(&dictionary, span), key_expr, b::name(&name, span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            let owner = matches!(
                node.type_comment.as_deref(),
                Some(CLASS_OWNER) | Some(MODULE_OWNER)
            );
            if owner
                && scope
                    .annotation_ids
                    .contains_key(&u32::from(key.as_ref().unwrap().start()))
            {
                let id = scope.annotation_ids[&u32::from(key.as_ref().unwrap().start())];
                let state = if node.type_comment.as_deref() == Some(CLASS_OWNER) {
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "annotation_state_value",
                            vec![b::name("locals", span), b::lit_bool(true, span)],
                            span,
                        ),
                        span,
                    )
                } else {
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "source_load_global",
                            vec![
                                b::name("globals", span),
                                b::lit_str("__conditional_annotations__", span),
                            ],
                            span,
                        ),
                        span,
                    )
                };
                let enabled = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "annotation_enabled",
                        vec![state, b::lit_int(i64::from(id), span)],
                        span,
                    ),
                    span,
                );
                statements.push(b::stmt(
                    b::expr(r::ExprKind::If(enabled, b::block(record, span), None), span),
                    span,
                ));
            } else {
                statements.extend(record);
            }
        }
        statements.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(b::expr(
                r::ExprKind::Ret(Some(result(object(b::name(&dictionary, span), span), span))),
                span,
            )),
        });
        Ok(statements)
    }
    fn annotation_parent(&self, node: &p::StmtFunctionDef, parent: &Scope) -> Scope {
        Scope {
            qualname: parent.qualify(node.name.as_str()),
            annotation_qualifier: true,
            ..parent.clone()
        }
    }
    pub(super) fn annotation_items(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        if let Some(thunk) = annotation_function(
            node,
            parent.class_name.as_deref(),
            parent.future_annotations,
            &parent.annotation_templates,
        ) {
            let parent = self.annotation_parent(node, parent);
            items.push(self.function_with_kind(&thunk, &parent, "annotate")?);
            let scope = self.function_scope(&thunk, &parent);
            self.definition_items(&thunk.body, &scope, items)?;
        }
        Ok(())
    }
    pub(super) fn attach_annotations(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        function: Box<r::Expr>,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> Result<(), String> {
        if let Some(thunk) = annotation_function(
            node,
            parent.class_name.as_deref(),
            parent.future_annotations,
            &parent.annotation_templates,
        ) {
            let parent = self.annotation_parent(node, parent);
            let value = b::block_expr(
                self.function_definition_with_kind(&thunk, &parent, false, "annotate")?,
                None,
                span,
            );
            let thunk = self.rooted(value, statements, span);
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "set_attribute",
                        vec![
                            object(function, span),
                            b::lit_str("__annotate__", span),
                            b::method(b::name(&thunk, span), "clone", vec![], span),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        Ok(())
    }
}
