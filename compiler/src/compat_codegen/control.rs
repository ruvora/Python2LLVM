use super::*;
use rustpython_ast::Visitor;

pub(super) fn target_binding_names(target: &p::Expr, names: &mut BTreeSet<String>) {
    match target {
        p::Expr::Name(name) => {
            names.insert(name.id.to_string());
        }
        p::Expr::Tuple(node) => {
            for value in &node.elts {
                target_binding_names(value, names);
            }
        }
        p::Expr::List(node) => {
            for value in &node.elts {
                target_binding_names(value, names);
            }
        }
        p::Expr::Starred(node) => target_binding_names(&node.value, names),
        _ => {}
    }
}

impl CompatProgram {
    pub(super) fn validate_augmented(&self, node: &p::StmtAugAssign) -> Result<(), String> {
        if !matches!(
            &*node.target,
            p::Expr::Name(_) | p::Expr::Attribute(_) | p::Expr::Subscript(_)
        ) {
            return Err(self.diagnostic(node, "invalid augmented assignment target"));
        }
        if matches!(&*node.target, p::Expr::Subscript(subscript) if matches!(&*subscript.slice, p::Expr::Slice(_)))
        {
            return Err(self.diagnostic(
                node,
                "augmented slice assignment requires preserving a first-class slice object",
            ));
        }
        self.validate_target(&node.target)?;
        self.validate_expr(&node.value)
    }
    pub(super) fn validate_control_contexts(&self, body: &[p::Stmt]) -> Result<(), String> {
        struct Context {
            depth: usize,
            invalid: Option<p::Stmt>,
            asynchronous: bool,
            invalid_await: Option<p::ExprAwait>,
            invalid_async: Option<p::Stmt>,
            yield_scope: bool,
            invalid_yield: Option<p::Expr>,
        }
        impl Context {
            fn header(
                &mut self,
                args: &p::Arguments,
                decorators: &[p::Expr],
                returns: Option<&p::Expr>,
            ) {
                for value in decorators {
                    self.visit_expr(value.clone());
                }
                for arg in args
                    .posonlyargs
                    .iter()
                    .chain(&args.args)
                    .chain(&args.kwonlyargs)
                {
                    if let Some(value) = &arg.default {
                        self.visit_expr((**value).clone());
                    }
                    if let Some(value) = &arg.def.annotation {
                        self.visit_expr((**value).clone());
                    }
                }
                for arg in [&args.vararg, &args.kwarg].into_iter().flatten() {
                    if let Some(value) = &arg.annotation {
                        self.visit_expr((**value).clone());
                    }
                }
                if let Some(value) = returns {
                    self.visit_expr(value.clone());
                }
            }
            fn suite(&mut self, body: Vec<p::Stmt>, asynchronous: bool, yield_scope: bool) {
                let saved = (self.depth, self.asynchronous, self.yield_scope);
                self.depth = 0;
                self.asynchronous = asynchronous;
                self.yield_scope = yield_scope;
                for statement in body {
                    self.visit_stmt(statement);
                }
                (self.depth, self.asynchronous, self.yield_scope) = saved;
            }
            fn function(&mut self, node: p::StmtFunctionDef, asynchronous: bool) {
                self.header(&node.args, &node.decorator_list, node.returns.as_deref());
                self.suite(node.body, asynchronous, true);
            }
            fn comprehension_scope(
                &mut self,
                generators: Vec<p::Comprehension>,
                body: Vec<p::Expr>,
            ) {
                if let Some(first) = generators.first() {
                    self.visit_expr(first.iter.clone());
                }
                let saved = self.yield_scope;
                self.yield_scope = false;
                for (index, part) in generators.into_iter().enumerate() {
                    if index != 0 {
                        self.visit_expr(part.iter);
                    }
                    self.visit_expr(part.target);
                    for value in part.ifs {
                        self.visit_expr(value);
                    }
                }
                for value in body {
                    self.visit_expr(value);
                }
                self.yield_scope = saved;
            }
        }
        impl Visitor for Context {
            walk_match_cases!();
            fn visit_expr_yield(&mut self, node: p::ExprYield) {
                if !self.yield_scope && self.invalid_yield.is_none() {
                    self.invalid_yield = Some(p::Expr::Yield(node.clone()));
                }
                if let Some(value) = node.value {
                    self.visit_expr(*value);
                }
            }
            fn visit_expr_yield_from(&mut self, node: p::ExprYieldFrom) {
                if (!self.yield_scope || self.asynchronous) && self.invalid_yield.is_none() {
                    self.invalid_yield = Some(p::Expr::YieldFrom(node.clone()));
                }
                self.visit_expr(*node.value);
            }
            fn visit_expr_list_comp(&mut self, node: p::ExprListComp) {
                self.comprehension_scope(node.generators, vec![*node.elt]);
            }
            fn visit_expr_set_comp(&mut self, node: p::ExprSetComp) {
                self.comprehension_scope(node.generators, vec![*node.elt]);
            }
            fn visit_expr_dict_comp(&mut self, node: p::ExprDictComp) {
                self.comprehension_scope(node.generators, vec![*node.key, *node.value]);
            }
            fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
                self.comprehension_scope(node.generators, vec![*node.elt]);
            }
            fn visit_stmt_async_for(&mut self, node: p::StmtAsyncFor) {
                if !self.asynchronous && self.invalid_async.is_none() {
                    self.invalid_async = Some(p::Stmt::AsyncFor(node.clone()));
                }
                self.visit_stmt_for(asyncs::async_for(&node));
            }
            fn visit_stmt_async_with(&mut self, node: p::StmtAsyncWith) {
                if !self.asynchronous && self.invalid_async.is_none() {
                    self.invalid_async = Some(p::Stmt::AsyncWith(node.clone()));
                }
                for item in node.items {
                    self.visit_withitem(item);
                }
                for statement in node.body {
                    self.visit_stmt(statement);
                }
            }
            fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
                self.function(asyncs::async_function(&node), true);
            }
            fn visit_expr_await(&mut self, node: p::ExprAwait) {
                if !self.asynchronous && self.invalid_await.is_none() {
                    self.invalid_await = Some(node.clone());
                }
                self.visit_expr(*node.value);
            }
            fn visit_keyword(&mut self, node: p::Keyword) {
                self.visit_expr(node.value);
            }
            fn visit_withitem(&mut self, node: p::WithItem) {
                self.visit_expr(node.context_expr);
                if let Some(value) = node.optional_vars {
                    self.visit_expr(*value);
                }
            }
            fn visit_comprehension(&mut self, node: p::Comprehension) {
                if node.is_async && !self.asynchronous && self.invalid_await.is_none() {
                    self.invalid_await=Some(p::ExprAwait{range:node.target.range(),value:Box::new(node.iter.clone())});
                }
                self.visit_expr(node.iter);
                self.visit_expr(node.target);
                for value in node.ifs {
                    self.visit_expr(value);
                }
            }
            fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
                self.header(&node.args, &[], None);
                let saved = (self.depth, self.asynchronous, self.yield_scope);
                self.depth = 0;
                self.asynchronous = false;
                self.yield_scope = true;
                self.visit_expr(*node.body);
                (self.depth, self.asynchronous, self.yield_scope) = saved;
            }
            fn visit_stmt_while(&mut self, node: p::StmtWhile) {
                self.visit_expr(*node.test);
                self.depth += 1;
                for s in node.body {
                    self.visit_stmt(s);
                }
                self.depth -= 1;
                for s in node.orelse {
                    self.visit_stmt(s);
                }
            }
            fn visit_stmt_for(&mut self, node: p::StmtFor) {
                self.visit_expr(*node.iter);
                self.visit_expr(*node.target);
                self.depth += 1;
                for s in node.body {
                    self.visit_stmt(s);
                }
                self.depth -= 1;
                for s in node.orelse {
                    self.visit_stmt(s);
                }
            }
            fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
                self.function(node, false);
            }
            fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
                for value in node.decorator_list.into_iter().chain(node.bases) {
                    self.visit_expr(value);
                }
                for keyword in node.keywords {
                    self.visit_expr(keyword.value);
                }
                self.suite(node.body, false, false);
            }
            fn visit_stmt_break(&mut self, node: p::StmtBreak) {
                if self.depth == 0 {
                    self.invalid.get_or_insert(p::Stmt::Break(node));
                }
            }
            fn visit_stmt_continue(&mut self, node: p::StmtContinue) {
                if self.depth == 0 {
                    self.invalid.get_or_insert(p::Stmt::Continue(node));
                }
            }
        }
        let mut context = Context {
            depth: 0,
            invalid: None,
            asynchronous: false,
            invalid_await: None,
            invalid_async: None,
            yield_scope: false,
            invalid_yield: None,
        };
        for statement in body {
            context.visit_stmt(statement.clone());
        }
        if let Some(node) = context.invalid_async {
            return Err(self.diagnostic(
                &node,
                "async for/async with must be inside an async function body",
            ));
        }
        if let Some(node) = context.invalid_await {
            return Err(self.diagnostic(&node,"await must be inside an async function body or an expression evaluated in that body"));
        }
        if let Some(node) = context.invalid_yield {
            return Err(self.diagnostic(&node,"yield requires its own function body; comprehensions, class bodies, and async yield from cannot use this suspension form"));
        }
        match context.invalid {
            Some(node) => Err(self.diagnostic(
                &node,
                "break/continue must be inside a loop in the same function or class body",
            )),
            None => Ok(()),
        }
    }
    pub(super) fn validate_target(&self, target: &p::Expr) -> Result<(), String> {
        match target {
            p::Expr::Name(_) => Ok(()),
            p::Expr::Tuple(node) => self.validate_unpack_targets(&node.elts),
            p::Expr::List(node) => self.validate_unpack_targets(&node.elts),
            p::Expr::Attribute(node) => self.validate_expr(&node.value),
            p::Expr::Subscript(node) => {
                self.validate_expr(&node.value)?;
                if let p::Expr::Slice(slice) = &*node.slice {
                    for part in [&slice.lower, &slice.upper, &slice.step]
                        .into_iter()
                        .flatten()
                    {
                        self.validate_expr(part)?;
                    }
                    Ok(())
                } else {
                    self.validate_expr(&node.slice)
                }
            }
            _ => Err(self.diagnostic(
                target,
                "this assignment target needs unpacking or slice assignment support",
            )),
        }
    }
    fn validate_unpack_targets(&self, targets: &[p::Expr]) -> Result<(), String> {
        let mut starred = false;
        for target in targets {
            if let p::Expr::Starred(node) = target {
                if starred {
                    return Err(self.diagnostic(node, "multiple starred expressions in assignment"));
                }
                starred = true;
                self.validate_target(&node.value)?;
            } else {
                self.validate_target(target)?;
            }
        }
        Ok(())
    }
    pub(super) fn validate_control(
        &self,
        node: &p::Stmt,
        function: bool,
        top: bool,
    ) -> Option<Result<(), String>> {
        if let p::Stmt::AsyncFor(node) = node {
            return self.validate_control(&p::Stmt::For(asyncs::async_for(node)), function, top);
        }
        Some(match node {
            p::Stmt::Delete(node) => node
                .targets
                .iter()
                .try_for_each(|target| self.validate_delete_target(target)),
            p::Stmt::Assert(node) => (|| {
                self.validate_expr(&node.test)?;
                if let Some(message) = &node.msg {
                    self.validate_expr(message)?;
                }
                Ok(())
            })(),
            p::Stmt::While(node) => (|| {
                self.validate_expr(&node.test)?;
                self.validate_suite(&node.body, function, top)?;
                self.validate_suite(&node.orelse, function, top)
            })(),
            p::Stmt::For(node) => (|| {
                self.validate_target(&node.target)?;
                self.validate_expr(&node.iter)?;
                self.validate_suite(&node.body, function, top)?;
                self.validate_suite(&node.orelse, function, top)
            })(),
            p::Stmt::Break(_) | p::Stmt::Continue(_) => Ok(()),
            _ => return None,
        })
    }
}
impl Generator {
    pub(super) fn augmented_statement(
        &mut self,
        node: &p::StmtAugAssign,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut output = Vec::new();
        let mut receiver = None;
        let mut index = None;
        let left = match &*node.target {
            p::Expr::Name(name) => self.load(name.id.as_str(), scope, span),
            p::Expr::Attribute(attribute) => {
                let value = self.expression(&attribute.value, scope)?;
                let name = self.rooted(value, &mut output, span);
                receiver = Some(name.clone());
                let guard = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "get_attribute",
                        vec![
                            b::method(b::name(&name, span), "clone", vec![], span),
                            b::lit_str(&scope.mangle(attribute.attr.as_str()), span),
                        ],
                        span,
                    ),
                    span,
                );
                b::try_expr(b::method(guard, "get", vec![], span), span)
            }
            p::Expr::Subscript(subscript) => {
                let value = self.expression(&subscript.value, scope)?;
                let name = self.rooted(value, &mut output, span);
                receiver = Some(name.clone());
                let value = self.expression(&subscript.slice, scope)?;
                let key = self.rooted(value, &mut output, span);
                index = Some(key.clone());
                b::try_expr(
                    b::call(
                        &path("get_item"),
                        vec![
                            self.heap_ref(span),
                            b::method(b::name(&name, span), "clone", vec![], span),
                            b::method(b::name(&key, span), "clone", vec![], span),
                        ],
                        span,
                    ),
                    span,
                )
            }
            _ => unreachable!("validated augmented assignment target"),
        };
        let left = self.rooted(left, &mut output, span);
        let right = self.expression(&node.value, scope)?;
        let right = self.rooted(right, &mut output, span);
        let operator = operations::binary_operator_name(node.op);
        let result = b::try_expr(
            b::call(
                &path("inplace_operation"),
                vec![
                    self.heap_ref(span),
                    b::name(&left, span),
                    b::name(&right, span),
                    b::name(&path(&format!("BinaryOperator::{operator}")), span),
                ],
                span,
            ),
            span,
        );
        let result = self.rooted(result, &mut output, span);
        output.push(match &*node.target {
            p::Expr::Name(name) => {
                self.store(name.id.as_str(), b::name(&result, span), scope, span)
            }
            p::Expr::Attribute(attribute) => b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "set_attribute",
                        vec![
                            b::name(receiver.as_deref().unwrap(), span),
                            b::lit_str(&scope.mangle(attribute.attr.as_str()), span),
                            b::name(&result, span),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            ),
            p::Expr::Subscript(_) => b::stmt(
                b::try_expr(
                    b::call(
                        &path("set_item"),
                        vec![
                            self.heap_ref(span),
                            b::name(receiver.as_deref().unwrap(), span),
                            b::name(index.as_deref().unwrap(), span),
                            b::name(&result, span),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            ),
            _ => unreachable!(),
        });
        Ok(output)
    }
    pub(super) fn assign_target(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(target);
        let mut output = Vec::new();
        let value = self.rooted(value, &mut output, span);
        match target {
            p::Expr::Tuple(_) | p::Expr::List(_) => {
                let elements = match target {
                    p::Expr::Tuple(node) => &node.elts,
                    p::Expr::List(node) => &node.elts,
                    _ => unreachable!(),
                };
                let star = elements
                    .iter()
                    .position(|value| matches!(value, p::Expr::Starred(_)));
                let mut arguments = vec![self.heap_ref(span), b::name(&value, span)];
                if let Some(index) = star {
                    arguments.push(b::lit_int(index as i64, span));
                    arguments.push(b::lit_int((elements.len() - index - 1) as i64, span));
                } else {
                    arguments.push(b::lit_int(elements.len() as i64, span));
                }
                let unpacked = self.temporary();
                output.push(b::binding(
                    &unpacked,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path(if star.is_some() {
                                "unpack_extended"
                            } else {
                                "unpack_sequence"
                            }),
                            arguments,
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                for (index, target) in elements.iter().enumerate() {
                    let element = b::try_expr(
                        b::method(
                            b::name(&unpacked, span),
                            "get",
                            vec![b::lit_int(index as i64, span)],
                            span,
                        ),
                        span,
                    );
                    let target = if let p::Expr::Starred(node) = target {
                        &*node.value
                    } else {
                        target
                    };
                    output.extend(self.assign_target(target, element, scope)?);
                }
            }
            p::Expr::Name(node) => {
                output.push(self.store(node.id.as_str(), b::name(&value, span), scope, span))
            }
            p::Expr::Attribute(node) => {
                let expression = self.expression(&node.value, scope)?;
                let receiver = self.rooted(expression, &mut output, span);
                output.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "set_attribute",
                            vec![
                                b::name(&receiver, span),
                                b::lit_str(&scope.mangle(node.attr.as_str()), span),
                                b::name(&value, span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            p::Expr::Subscript(node) => {
                let expression = self.expression(&node.value, scope)?;
                let receiver = self.rooted(expression, &mut output, span);
                if let p::Expr::Slice(slice) = &*node.slice {
                    let mut args = vec![self.heap_ref(span), b::name(&receiver, span)];
                    for part in [&slice.lower, &slice.upper, &slice.step] {
                        args.push(if let Some(part) = part {
                            let expression = self.expression(part, scope)?;
                            let name = self.rooted(expression, &mut output, span);
                            b::call("Some", vec![b::name(&name, span)], span)
                        } else {
                            b::name("None", span)
                        });
                    }
                    args.push(b::name(&value, span));
                    output.push(b::stmt(
                        b::try_expr(b::call(&path("set_slice"), args, span), span),
                        span,
                    ));
                    return Ok(output);
                }
                let expression = self.expression(&node.slice, scope)?;
                let index = self.rooted(expression, &mut output, span);
                output.push(b::stmt(
                    b::try_expr(
                        b::call(
                            &path("set_item"),
                            vec![
                                self.heap_ref(span),
                                b::name(&receiver, span),
                                b::name(&index, span),
                                b::name(&value, span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            _ => unreachable!("validated assignment target"),
        }
        Ok(output)
    }
    pub(super) fn control_statement(
        &mut self,
        node: &p::Stmt,
        scope: &Scope,
    ) -> Result<Option<Vec<r::Stmt>>, String> {
        let span = self.span(node);
        let mut output = Vec::new();
        match node {
            p::Stmt::Delete(node) => {
                for target in &node.targets {
                    output.extend(self.delete_target(target, scope)?);
                }
            }
            p::Stmt::Assert(node) => {
                let condition = self.condition(&node.test, scope)?;
                let mut failure = Vec::new();
                let arguments = if let Some(message) = &node.msg {
                    let value = self.expression(message, scope)?;
                    let name = self.rooted(value, &mut failure, self.span(&**message));
                    vec![b::name(&name, span)]
                } else {
                    vec![]
                };
                let exception = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "builtin_exception",
                        vec![
                            b::name(&path("BuiltinType::AssertionError"), span),
                            vector(arguments, span),
                            b::name("None", span),
                        ],
                        span,
                    ),
                    span,
                );
                let exception = self.rooted(object(exception, span), &mut failure, span);
                let error = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "raised_value",
                        vec![b::name(&exception, span), b::name("None", span)],
                        span,
                    ),
                    span,
                );
                failure.push(b::stmt(
                    b::expr(
                        r::ExprKind::Ret(Some(b::call("Err", vec![error], span))),
                        span,
                    ),
                    span,
                ));
                output.push(b::stmt(
                    b::expr(
                        r::ExprKind::If(
                            b::expr(r::ExprKind::Unary(r::UnOp::Not, condition), span),
                            b::block(failure, span),
                            None,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            p::Stmt::Break(_) => {
                let flag = self.loop_stack.last().expect("validated break context");
                if !self
                    .protected_loop_depths
                    .last()
                    .is_some_and(|depth| self.loop_stack.len() <= *depth)
                {
                    output.push(b::stmt(
                        b::assign(b::name(flag, span), b::lit_bool(true, span), span),
                        span,
                    ));
                }
                output.push(b::stmt(b::expr(r::ExprKind::Break(None, None), span), span));
            }
            p::Stmt::Continue(_) => {
                output.push(b::stmt(b::expr(r::ExprKind::Continue(None), span), span))
            }
            p::Stmt::While(node) => {
                let flag = self.temporary();
                output.push(b::binding(
                    &flag,
                    None,
                    Some(b::lit_bool(false, span)),
                    span,
                ));
                let condition = self.condition(&node.test, scope)?;
                self.loop_stack.push(flag.clone());
                let body = self.statements(&node.body, scope)?;
                self.loop_stack.pop();
                output.push(b::stmt(
                    b::expr(
                        r::ExprKind::While(condition, b::block(body, span), None),
                        span,
                    ),
                    span,
                ));
                if !node.orelse.is_empty() {
                    let body = self.statements(&node.orelse, scope)?;
                    output.push(b::stmt(
                        b::expr(
                            r::ExprKind::If(
                                b::expr(
                                    r::ExprKind::Unary(r::UnOp::Not, b::name(&flag, span)),
                                    span,
                                ),
                                b::block(body, span),
                                None,
                            ),
                            span,
                        ),
                        span,
                    ));
                }
            }
            p::Stmt::For(node) => output.extend(self.for_statement(node, scope, false)?),
            p::Stmt::AsyncFor(node) => {
                output.extend(self.for_statement(&asyncs::async_for(node), scope, true)?)
            }
            _ => return Ok(None),
        }
        Ok(Some(output))
    }
}

impl Generator {
    fn for_statement(
        &mut self,
        node: &p::StmtFor,
        scope: &Scope,
        asynchronous: bool,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut output = Vec::new();
        let value = self.expression(&node.iter, scope)?;
        let source = if asynchronous {
            self.rooted(value, &mut output, span)
        } else {
            let source = self.temporary();
            output.push(b::binding(&source, None, Some(value), span));
            source
        };
        let iterator = self.temporary();
        output.push(b::binding(
            &iterator,
            None,
            Some(b::try_expr(
                b::call(
                    &path(if asynchronous {
                        "get_async_iterator"
                    } else {
                        "SourceLoop::new"
                    }),
                    vec![self.heap_ref(span), b::name(&source, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let flag = self.temporary();
        output.push(b::binding(
            &flag,
            None,
            Some(b::lit_bool(false, span)),
            span,
        ));
        let mut body = vec![self.frame_line(node)];
        let next = self.temporary();
        let advance = if asynchronous {
            b::call(
                &path("async_iterator_next_no_suspend"),
                vec![self.heap_ref(span), b::borrow(self.guard_get(&iterator, span), span)],
                span,
            )
        } else {
            b::method(b::name(&iterator, span), "next", vec![self.heap_ref(span)], span)
        };
        body.push(b::binding(&next, None, Some(b::try_expr(advance, span)), span));
        let is_none = b::method(b::name(&next, span), "is_none", vec![], span);
        body.push(b::stmt(
            b::expr(
                r::ExprKind::If(
                    is_none,
                    b::block(
                        vec![b::stmt(b::expr(r::ExprKind::Break(None, None), span), span)],
                        span,
                    ),
                    None,
                ),
                span,
            ),
            span,
        ));
        let value = b::method(b::name(&next, span), "expect", vec![b::lit_str("checked iterator result", span)], span);
        let value = if asynchronous {
            b::try_expr(b::method(value, "get", vec![], span), span)
        } else {
            value
        };
        body.extend(self.assign_target(&node.target, value, scope)?);
        self.loop_stack.push(flag.clone());
        body.extend(self.statements(&node.body, scope)?);
        self.loop_stack.pop();
        output.push(b::stmt(
            b::expr(r::ExprKind::Loop(b::block(body, span), None, span), span),
            span,
        ));
        if !node.orelse.is_empty() {
            let body = self.statements(&node.orelse, scope)?;
            output.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, b::name(&flag, span)), span),
                        b::block(body, span),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }

        Ok(output)
    }
}
