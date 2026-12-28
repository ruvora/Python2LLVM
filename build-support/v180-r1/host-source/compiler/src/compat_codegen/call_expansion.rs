//! Evaluation-order preserving lowering for Python *args and **kwargs calls.
use super::*;
impl Generator {
    pub(super) fn expanded_sequence(
        &mut self,
        values: &[p::Expr],
        method: &str,
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let first = values
            .iter()
            .position(|value| matches!(value, p::Expr::Starred(_)))
            .expect("starred sequence");
        let mut statements = Vec::new();
        let mut prefix = Vec::new();
        for value in &values[..first] {
            let expression = self.expression(value, scope)?;
            let value = self.rooted(expression, &mut statements, self.span(value));
            prefix.push(b::name(&value, span));
        }
        let builder = self.temporary();
        let is_set = method == "set_from_values";
        statements.push(b::binding(
            &builder,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    if is_set { method } else { "list" },
                    vec![vector(prefix, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        self.rooted(object(b::name(&builder, span), span), &mut statements, span);
        for value in &values[first..] {
            let (expression, starred) = match value {
                p::Expr::Starred(node) => (node.value.as_ref(), true),
                other => (other, false),
            };
            let expression = self.expression(expression, scope)?;
            let name = self.rooted(expression, &mut statements, self.span(value));
            let arguments = vec![b::name(&builder, span), b::name(&name, span)];
            let call = if starred && !is_set {
                let mut arguments = arguments;
                arguments.insert(0, self.heap_ref(span));
                b::call(&path("extend_list_literal"), arguments, span)
            } else {
                b::method(
                    b::name("heap", span),
                    match (starred, is_set) {
                        (true, true) => "set_update",
                        (false, true) => "set_add",
                        _ => "list_append",
                    },
                    arguments,
                    span,
                )
            };
            statements.push(b::stmt(b::try_expr(call, span), span));
        }
        let result = if method == "tuple" {
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "tuple",
                    vec![b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "list_items",
                            vec![b::name(&builder, span)],
                            span,
                        ),
                        span,
                    )],
                    span,
                ),
                span,
            )
        } else {
            b::name(&builder, span)
        };
        Ok(b::block_expr(statements, Some(object(result, span)), span))
    }
    pub(super) fn dictionary_expression(
        &mut self,
        node: &p::ExprDict,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let name = self.temporary();
        let mut statements = vec![b::binding(
            &name,
            None,
            Some(b::try_expr(
                b::method(b::name("heap", span), "dict", vec![], span),
                span,
            )),
            span,
        )];
        self.rooted(object(b::name(&name, span), span), &mut statements, span);
        let mut index = 0;
        while index < node.keys.len() {
            if node.keys[index].is_none() {
                let value = self.expression(&node.values[index], scope)?;
                let value = self.rooted(value, &mut statements, self.span(&node.values[index]));
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "dictionary_merge_into",
                            vec![b::name(&name, span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                index += 1;
                continue;
            }
            let mut entries = Vec::new();
            while index < node.keys.len() && node.keys[index].is_some() {
                let key = node.keys[index].as_ref().unwrap();
                let value = &node.values[index];
                let key_expression = self.expression(key, scope)?;
                let key_name = self.rooted(key_expression, &mut statements, self.span(key));
                let value_expression = self.expression(value, scope)?;
                let value_name = self.rooted(value_expression, &mut statements, self.span(value));
                entries.push((key_name, value_name));
                index += 1;
            }
            for (key, value) in entries {
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "dict_set",
                            vec![
                                b::name(&name, span),
                                b::name(&key, span),
                                b::name(&value, span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        Ok(b::block_expr(
            statements,
            Some(object(b::name(&name, span), span)),
            span,
        ))
    }
    pub(super) fn expanded_call(
        &mut self,
        node: &p::ExprCall,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let callable = self.expression(&node.func, scope)?;
        let callable = self.rooted(callable, &mut statements, self.span(&*node.func));
        let builder = self.temporary();
        statements.push(b::binding(
            &builder,
            None,
            Some(b::try_expr(
                b::call(
                    &path("ExpandedCall::new"),
                    vec![
                        self.heap_ref(span),
                        b::method(b::name(&callable, span), "clone", vec![], span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        ));
        let single_star = node.args.len() == 1 && matches!(&node.args[0], p::Expr::Starred(_));
        let mut deferred = None;
        for argument in &node.args {
            let (value, starred) = match argument {
                p::Expr::Starred(star) => (star.value.as_ref(), true),
                other => (other, false),
            };
            let value = self.expression(value, scope)?;
            let value = self.rooted(value, &mut statements, self.span(argument));
            if single_star {
                deferred = Some(value);
                continue;
            }
            let mut args = vec![b::name(&value, span)];
            if starred {
                args.push(b::lit_bool(false, span));
            }
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&builder, span),
                        if starred { "star" } else { "positional" },
                        args,
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        let mut index = 0;
        while index < node.keywords.len() {
            let keyword = &node.keywords[index];
            if keyword.arg.is_none() {
                let value = self.expression(&keyword.value, scope)?;
                let value = self.rooted(value, &mut statements, self.span(&keyword.value));
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name(&builder, span),
                            "mapping",
                            vec![b::name(&value, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                index += 1;
                continue;
            }
            // CPython builds each consecutive explicit-keyword dictionary
            // before merging it. A collision must not skip later values in
            // that run, while following ** mappings stay unevaluated.
            let mut run = Vec::new();
            while index < node.keywords.len() && node.keywords[index].arg.is_some() {
                let keyword = &node.keywords[index];
                let value = self.expression(&keyword.value, scope)?;
                let value = self.rooted(value, &mut statements, self.span(&keyword.value));
                run.push((keyword.arg.as_ref().unwrap().as_str(), value));
                index += 1;
            }
            for (name, value) in run {
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name(&builder, span),
                            "keyword",
                            vec![b::lit_str(name, span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        if let Some(value) = deferred {
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&builder, span),
                        "star",
                        vec![b::name(&value, span), b::lit_bool(true, span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        let result = self.temporary();
        statements.push(b::binding(
            &result,
            None,
            Some(b::try_expr(
                b::method(b::name(&builder, span), "invoke", vec![], span),
                span,
            )),
            span,
        ));
        let value = b::try_expr(b::method(b::name(&result, span), "get", vec![], span), span);
        Ok(b::block_expr(statements, Some(value), span))
    }
}
