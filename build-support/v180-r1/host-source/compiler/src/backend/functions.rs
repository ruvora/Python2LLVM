use std::collections::{BTreeMap, BTreeSet};

use rustpython_ast::{Ranged, Visitor};

use super::{Lowering, Span, Type, b, p, r};

impl Lowering<'_> {
    pub(super) fn suspension_checks(&self, span: Span) -> Vec<r::Stmt> {
        self.capture_graph
            .as_ref()
            .map(|graph| {
                vec![b::stmt(
                    b::try_expr(
                        b::method(b::name(graph, span), "validate_suspend", vec![], span),
                        span,
                    ),
                    span,
                )]
            })
            .unwrap_or_default()
    }
    pub(super) fn traced_binding(
        &mut self,
        name: &str,
        native: Option<Box<r::Ty>>,
        value: Box<r::Expr>,
        semantic: &Type,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let Some(graph) = self
            .capture_graph
            .clone()
            .filter(|_| semantic.graph_bearing())
        else {
            return Ok(vec![b::binding(name, native, Some(value), span)]);
        };
        let native = native.unwrap_or(self.native_type(semantic, span)?);
        let cell = format!("py_graph_{name}");
        let unique = self.temporary();
        let key = unique
            .strip_prefix("py_tmp_")
            .and_then(|value| value.parse::<i64>().ok())
            .ok_or("generated graph temporary identifier is invalid")?;
        let key = (1_i64 << 62) + key;
        Ok(vec![
            b::binding(
                &cell,
                Some(b::ty_path(
                    "pyrustc_runtime::Global",
                    vec![native.clone()],
                    span,
                )),
                Some(b::try_expr(
                    b::call(
                        "pyrustc_runtime::Global::graph_from_value",
                        vec![value],
                        span,
                    ),
                    span,
                )),
                span,
            ),
            b::stmt(
                b::method(
                    b::name(&graph, span),
                    "register_named",
                    vec![b::lit_int(key, span), b::borrow(b::name(&cell, span), span)],
                    span,
                ),
                span,
            ),
            b::binding(
                name,
                Some(native),
                Some(b::try_expr(
                    b::method(b::name(&cell, span), "get", vec![], span),
                    span,
                )),
                span,
            ),
        ])
    }
    pub(super) fn refresh_traced_binding(
        &self,
        name: &str,
        semantic: &Type,
        span: Span,
    ) -> Vec<r::Stmt> {
        if self.capture_graph.is_some() && semantic.graph_bearing() {
            vec![b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&format!("py_graph_{name}"), span),
                        "replace_snapshot",
                        vec![b::method(b::name(name, span), "clone", vec![], span)],
                        span,
                    ),
                    span,
                ),
                span,
            )]
        } else {
            vec![]
        }
    }
    pub(super) fn source_symbol_name(&self, name: &str) -> String {
        let diagnostic = crate::frontend::Diagnostic {
            filename: self.program.filename.clone(),
            offset: 0,
            line: 1,
            column: 1,
            message: name.into(),
        };
        self.program
            .source_map
            .as_ref()
            .map(|map| map.remap_diagnostic(&diagnostic).message)
            .unwrap_or_else(|| name.into())
    }
    pub(super) fn prepare_suspended_state(
        &mut self,
        parameters: &[(String, Type)],
        suspended: bool,
    ) {
        self.capture_parameters = parameters.iter().map(|(name, _)| name.clone()).collect();
        self.capture_graph = if suspended {
            Some(self.temporary())
        } else {
            None
        };
        if suspended {
            self.cells.extend(
                self.variables
                    .iter()
                    .filter(|(_, ty)| ty.graph_bearing())
                    .map(|(name, _)| name.clone()),
            );
        }
    }

    pub(super) fn suspended_graph_body(
        &self,
        body: Vec<r::Stmt>,
        span: Span,
    ) -> Result<(Vec<r::Stmt>, Vec<r::Stmt>, Option<String>), String> {
        let Some(graph) = &self.capture_graph else {
            return Ok((vec![], body, None));
        };
        let mut outer = vec![b::binding(
            graph,
            None,
            Some(b::call("pyrustc_runtime::CaptureGraph::new", vec![], span)),
            span,
        )];
        let mut inner = Vec::new();
        let register = |name: &str| {
            b::stmt(
                b::method(
                    b::name(graph, span),
                    "register",
                    vec![b::borrow(b::name(&format!("py_v_{name}"), span), span)],
                    span,
                ),
                span,
            )
        };
        for statement in body {
            let name = match &statement.kind {
                r::StmtKind::Let(local) => match &local.pat.kind {
                    r::PatKind::Ident(_, name, _) => {
                        name.name.as_str().strip_prefix("py_v_").map(str::to_owned)
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(name) = name {
                if self.capture_parameters.contains(&name) && self.cells.contains(&name) {
                    outer.push(statement);
                    outer.push(register(&name));
                    continue;
                }
                let captured = self.cells.contains(&name);
                inner.push(statement);
                if captured {
                    inner.push(register(&name));
                }
            } else {
                inner.push(statement);
            }
        }
        for name in &self.captured_cells {
            outer.push(register(name));
        }
        let preserved = self
            .capture_parameters
            .iter()
            .chain(self.captured_cells.iter())
            .filter(|name| self.cells.contains(*name))
            .map(|name| {
                b::method(
                    b::name(&format!("py_v_{name}"), span),
                    "clone",
                    vec![],
                    span,
                )
            })
            .collect::<Vec<_>>();
        inner.insert(
            0,
            b::binding(
                "_py_suspended_parameters",
                None,
                Some(b::expr(r::ExprKind::Tup(preserved.into()), span)),
                span,
            ),
        );
        let trace_name = format!("{graph}_trace");
        outer.push(b::binding(
            &trace_name,
            None,
            Some(b::method(b::name(graph, span), "clone", vec![], span)),
            span,
        ));
        Ok((outer, inner, Some(trace_name)))
    }

    pub(super) fn attach_graph_probe(
        &self,
        value: Box<r::Expr>,
        probe: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let target = "py_graph_target";
        let traced = b::call(
            "pyrustc_runtime::PyGraph::reaches",
            vec![b::borrow(b::name(probe, span), span), b::name(target, span)],
            span,
        );
        let closure = closure(
            target,
            b::ty_path("pyrustc_runtime::GraphId", vec![], span),
            self.result_type(&Type::Bool, span)?,
            traced,
            span,
        );
        Ok(b::method(value, "with_graph_trace", vec![closure], span))
    }

    fn captured_graph_trace(
        &mut self,
        cells: &[String],
        span: Span,
    ) -> Result<(Vec<r::Stmt>, Box<r::Expr>), String> {
        let mut captures = Vec::new();
        let mut body = Vec::new();
        let target = "py_graph_target";
        for cell in cells {
            let name = self.temporary();
            captures.push(b::binding(
                &name,
                None,
                Some(b::method(
                    b::name(&format!("py_v_{cell}"), span),
                    "clone",
                    vec![],
                    span,
                )),
                span,
            ));
            let reaches = b::try_expr(
                b::call(
                    "pyrustc_runtime::PyGraph::reaches",
                    vec![b::borrow(b::name(&name, span), span), b::name(target, span)],
                    span,
                ),
                span,
            );
            let returned = b::expr(
                r::ExprKind::Ret(Some(b::call("Ok", vec![b::lit_bool(true, span)], span))),
                span,
            );
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::If(reaches, b::block(vec![b::stmt(returned, span)], span), None),
                    span,
                ),
                span,
            ));
        }
        let body = b::block_expr(
            body,
            Some(b::call("Ok", vec![b::lit_bool(false, span)], span)),
            span,
        );
        let trace = closure(
            target,
            b::ty_path("pyrustc_runtime::GraphId", vec![], span),
            self.result_type(&Type::Bool, span)?,
            body,
            span,
        );
        Ok((captures, trace))
    }
    pub(super) fn collect_nested_binding(
        &mut self,
        function: &p::StmtFunctionDef,
    ) -> Result<(), String> {
        let info = self
            .program
            .nested_functions
            .get(&u32::from(function.start()))
            .ok_or_else(|| self.error(function, "nested function has no checked signature"))?;
        self.variables
            .insert(function.name.to_string(), info.callable_type());
        Ok(())
    }

    pub(super) fn prepare_closure_frame(
        &mut self,
        body: &[p::Stmt],
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let mut finder = NestedFinder::default();
        for statement in body {
            finder.visit_stmt(statement.clone());
        }
        if !finder.found {
            return Ok(Vec::new());
        }
        let parent = self.closure_frame.clone();
        let name = self.temporary();
        let mut statements = vec![b::binding(
            &name,
            None,
            Some(b::call("pyrustc_runtime::ClosureFrame::new", vec![], span)),
            span,
        )];
        if let Some(parent) = parent {
            statements.push(b::stmt(
                b::method(
                    b::name(&name, span),
                    "keep",
                    vec![b::method(b::name(&parent, span), "clone", vec![], span)],
                    span,
                ),
                span,
            ));
        }
        self.closure_frame = Some(name);
        Ok(statements)
    }

    pub(super) fn closure_store_value(
        &self,
        name: &str,
        value: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if matches!(self.variables.get(name), Some(Type::Function(..))) {
            if let Some(frame) = &self.closure_frame {
                return Ok(b::method(
                    value,
                    "weak_for_frame",
                    vec![b::borrow(b::name(frame, span), span)],
                    span,
                ));
            }
        }
        Ok(value)
    }

    pub(super) fn nested_function_statement(
        &mut self,
        function: &p::StmtFunctionDef,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(function);
        let info = self
            .program
            .nested_functions
            .get(&u32::from(function.start()))
            .cloned()
            .ok_or_else(|| self.error(function, "nested function signature is unavailable"))?;
        let outer_frame = self
            .closure_frame
            .clone()
            .ok_or_else(|| self.error(function, "nested function has no owning closure frame"))?;
        let free = function_free_names(function);
        let mut captured = BTreeMap::new();
        for name in free {
            if let Some(ty) = self.variables.get(&name) {
                if !self.cells.contains(&name) {
                    return Err(self.error(
                        function,
                        &format!("captured local '{name}' has no shared cell"),
                    ));
                }
                captured.insert(name, ty.clone());
            }
        }
        let needs_frame = captured.values().any(has_function_value);
        let (context_capture, mut prefix) = self.weak_context(span)?;
        let weak_frame = self.temporary();
        let parent_frame = self.temporary();
        let mut captures = vec![context_capture];
        if needs_frame {
            captures.push(b::binding(
                &weak_frame,
                None,
                Some(b::method(
                    b::name(&outer_frame, span),
                    "downgrade",
                    vec![],
                    span,
                )),
                span,
            ));
        }
        for name in captured.keys() {
            let native = format!("py_v_{name}");
            let weak = b::method(b::name(&native, span), "downgrade", vec![], span);
            captures.push(b::binding(
                &native,
                None,
                Some(b::try_expr(b::method(weak, "upgrade", vec![], span), span)),
                span,
            ));
        }
        if needs_frame {
            prefix.push(b::binding(
                &parent_frame,
                None,
                Some(b::try_expr(
                    b::method(b::name(&weak_frame, span), "upgrade", vec![], span),
                    span,
                )),
                span,
            ));
        }
        for name in captured.keys() {
            let native = format!("py_v_{name}");
            prefix.push(b::binding(
                &native,
                None,
                Some(b::method(b::name(&native, span), "clone", vec![], span)),
                span,
            ));
        }
        let previous_variables = std::mem::replace(&mut self.variables, captured.clone());
        let previous_cells = std::mem::replace(&mut self.cells, captured.keys().cloned().collect());
        let previous_captured =
            std::mem::replace(&mut self.captured_cells, captured.keys().cloned().collect());
        let previous_protected = std::mem::take(&mut self.protected_locals);
        let previous_loops = std::mem::take(&mut self.loops);
        let previous_depths = std::mem::take(&mut self.protected_loop_depths);
        let previous_entry = std::mem::replace(&mut self.entry_scope, false);
        let previous_return = std::mem::replace(
            &mut self.return_type,
            info.generator
                .as_ref()
                .map(|(_, _, result)| result.clone())
                .unwrap_or_else(|| info.signature.return_type.clone()),
        );
        let previous_generator =
            std::mem::replace(&mut self.generator_types, info.generator.clone());
        let previous_frame = std::mem::replace(
            &mut self.closure_frame,
            needs_frame.then(|| parent_frame.clone()),
        );
        let previous_owned = std::mem::take(&mut self.owned_lists);
        let previous_owned_maps = std::mem::take(&mut self.owned_maps);
        let previous_nonnegative = std::mem::take(&mut self.nonnegative_subscripts);
        let previous_graph = self.capture_graph.take();
        let previous_capture_parameters = std::mem::take(&mut self.capture_parameters);
        let lowered = (|| {
            let parameters = info
                .signature
                .parameters
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<BTreeSet<_>>();
            self.variables
                .extend(info.signature.parameters.iter().cloned());
            self.collect_locals(&function.body)?;
            let captured_here = self.captured_locals(&function.body);
            self.cells.extend(
                captured_here
                    .into_iter()
                    .filter(|name| self.variables.contains_key(name)),
            );
            self.prepare_suspended_state(
                &info.signature.parameters,
                info.is_async || info.generator.is_some(),
            );
            if super::contains_protected_block(&function.body) {
                self.protected_locals = self
                    .variables
                    .keys()
                    .filter(|name| !parameters.contains(*name) && !captured.contains_key(*name))
                    .cloned()
                    .collect();
            }
            let mut body = if needs_frame {
                vec![b::binding(
                    "_py_closure_lifetime",
                    None,
                    Some(b::method(
                        b::name(&parent_frame, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                )]
            } else {
                vec![]
            };
            for (name, ty) in &self.variables {
                if parameters.contains(name) || captured.contains_key(name) {
                    continue;
                }
                let native = self.native_type(ty, span)?;
                let (native, initial) = if self.cells.contains(name) {
                    (
                        b::ty_path("pyrustc_runtime::Cell", vec![native], span),
                        Some(b::call("pyrustc_runtime::Cell::graph_new", vec![], span)),
                    )
                } else if self.protected_locals.contains(name) {
                    (
                        b::ty_path("Option", vec![native], span),
                        Some(b::name("None", span)),
                    )
                } else {
                    (native, None)
                };
                body.push(b::binding(
                    &format!("py_v_{name}"),
                    Some(native),
                    initial,
                    span,
                ));
            }
            for (index, (name, ty)) in info.signature.parameters.iter().enumerate() {
                let mut native = self.native_type(ty, span)?;
                let mut value = tuple_field("py_nested_arguments", index, span);
                if self.cells.contains(name) {
                    native = b::ty_path("pyrustc_runtime::Cell", vec![native], span);
                    value = b::try_expr(
                        b::call("pyrustc_runtime::Cell::graph_from_value", vec![value], span),
                        span,
                    );
                }
                body.push(b::binding(
                    &format!("py_v_{name}"),
                    Some(native),
                    Some(value),
                    span,
                ));
            }
            body.extend(self.prepare_closure_frame(&function.body, span)?);
            body.extend(self.statements(&function.body)?);
            let fallback = if self.return_type == Type::None {
                b::call("Ok", vec![b::unit(span)], span)
            } else {
                b::call(
                    "pyrustc_runtime::missing_return",
                    vec![b::lit_str(function.name.as_str(), span)],
                    span,
                )
            };
            body.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(fallback),
                span,
            });
            if let Some((yielded, sent, returned)) = info.generator.as_ref() {
                self.wrap_generator_body(body, yielded, sent, returned, span)
            } else if info.is_async {
                self.wrap_async_body(body, &info.signature.return_type, span)
            } else {
                Ok(body)
            }
        })();
        self.variables = previous_variables;
        self.cells = previous_cells;
        self.captured_cells = previous_captured;
        self.protected_locals = previous_protected;
        self.loops = previous_loops;
        self.protected_loop_depths = previous_depths;
        self.entry_scope = previous_entry;
        self.return_type = previous_return;
        self.generator_types = previous_generator;
        self.closure_frame = previous_frame;
        self.owned_lists = previous_owned;
        self.owned_maps = previous_owned_maps;
        self.nonnegative_subscripts = previous_nonnegative;
        self.capture_graph = previous_graph;
        self.capture_parameters = previous_capture_parameters;
        let body = lowered?;
        prefix.extend(body);
        let result = match info.callable_type() {
            Type::Function(_, result) => *result,
            _ => unreachable!(),
        };
        let parameter_types = info
            .signature
            .parameters
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let body = b::block_expr(prefix, None, span);
        let closure = closure(
            "py_nested_arguments",
            self.argument_tuple_type(&parameter_types, span)?,
            self.result_type(&result, span)?,
            body,
            span,
        );
        let value = b::call("pyrustc_runtime::Callable::new", vec![closure], span);
        let (metadata, trace) =
            self.captured_graph_trace(&captured.keys().cloned().collect::<Vec<_>>(), span)?;
        captures.extend(metadata);
        let value = b::method(value, "with_graph_trace", vec![trace], span);
        let value = if needs_frame {
            b::try_expr(
                b::method(
                    value,
                    "in_frame_checked",
                    vec![
                        b::borrow(b::name(&outer_frame, span), span),
                        b::lit_str(function.name.as_str(), span),
                    ],
                    span,
                ),
                span,
            )
        } else {
            value
        };
        let value = b::block_expr(captures, Some(value), span);
        let target = p::Expr::Name(p::ExprName {
            range: function.range,
            id: function.name.clone(),
            ctx: p::ExprContext::Store,
        });
        Ok(vec![b::stmt(self.store(&target, value)?, span)])
    }

    pub(super) fn callable_type(
        &self,
        parameters: &[Type],
        result: &Type,
        span: Span,
    ) -> Result<Box<r::Ty>, String> {
        Ok(b::ty_path(
            "pyrustc_runtime::Callable",
            vec![
                self.argument_tuple_type(parameters, span)?,
                self.native_type(result, span)?,
            ],
            span,
        ))
    }

    fn argument_tuple_type(&self, parameters: &[Type], span: Span) -> Result<Box<r::Ty>, String> {
        let types = parameters
            .iter()
            .map(|parameter| self.native_type(parameter, span))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(types.into()),
            span,
        }))
    }

    pub(super) fn captured_locals(&self, body: &[p::Stmt]) -> BTreeSet<String> {
        let mut captures = CaptureFinder::default();
        for statement in body {
            captures.visit_stmt(statement.clone());
        }
        captures.names
    }

    pub(super) fn named_function_value(
        &self,
        name: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let index = self
            .function_slots
            .get(name)
            .ok_or_else(|| format!("function {name} has no context slot"))?;
        let flag = self
            .function_flags
            .get(name)
            .ok_or("function definition flag is missing")?;
        let check = b::try_expr(
            b::call(
                "pyrustc_runtime::ensure_function_defined",
                vec![
                    b::borrow(self.context_slot(*flag, span), span),
                    b::lit_str(&self.source_symbol_name(name), span),
                ],
                span,
            ),
            span,
        );
        let value = b::try_expr(
            b::call(
                "pyrustc_runtime::read_function",
                vec![
                    b::borrow(self.context_slot(*index, span), span),
                    b::lit_str(&self.source_symbol_name(name), span),
                ],
                span,
            ),
            span,
        );
        let value = if let Some(epoch) = self.module_epoch_for_symbol(name, span)? {
            b::method(
                value,
                "with_module_epoch",
                vec![b::call("Some", vec![epoch], span)],
                span,
            )
        } else {
            value
        };
        Ok(b::block_expr(vec![b::stmt(check, span)], Some(value), span))
    }

    pub(super) fn define_named_function(
        &mut self,
        function: &p::StmtFunctionDef,
    ) -> Result<Vec<r::Stmt>, String> {
        self.define_named_function_impl(function, true)
    }

    pub(super) fn define_local_named_function(
        &mut self,
        function: &p::StmtFunctionDef,
    ) -> Result<Vec<r::Stmt>, String> {
        self.define_named_function_impl(function, false)
    }

    fn define_named_function_impl(
        &mut self,
        function: &p::StmtFunctionDef,
        threaded: bool,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(function);
        let signature = self
            .program
            .functions
            .get(function.name.as_str())
            .ok_or("function has no checked signature")?;
        let parameter_types = signature
            .parameters
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let result_type = self.effective_function_result(function.name.as_str(), signature);
        let (capture, mut body) = self.weak_context(span)?;
        let arguments_name = "py_callable_arguments";
        let mut arguments = parameter_types
            .iter()
            .enumerate()
            .map(|(index, _)| tuple_field(arguments_name, index, span))
            .collect::<Vec<_>>();
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let call = b::call(&format!("py_fn_{}", function.name), arguments, span);
        let body = b::block_expr(std::mem::take(&mut body), Some(call), span);
        let closure = closure(
            arguments_name,
            self.argument_tuple_type(&parameter_types, span)?,
            self.result_type(&result_type, span)?,
            body,
            span,
        );
        let thread_template = if threaded {
            self.thread_named_template(function.name.as_str(), span)?
        } else {
            None
        };
        let value = if let Some(thread_template) = thread_template {
            b::call(
                "pyrustc_runtime::Callable::with_traced_thread_factory",
                vec![closure, thread_template],
                span,
            )
        } else {
            b::call("pyrustc_runtime::Callable::new", vec![closure], span)
        };
        let value = b::block_expr(vec![capture], Some(value), span);
        let index = *self
            .function_slots
            .get(function.name.as_str())
            .ok_or("function has no context slot")?;
        let store = b::try_expr(
            b::method(self.context_slot(index, span), "set", vec![value], span),
            span,
        );
        Ok(vec![b::stmt(store, span)])
    }

    pub(super) fn lambda_value(&mut self, lambda: &p::ExprLambda) -> Result<Box<r::Expr>, String> {
        let span = self.span(lambda);
        let Type::Function(parameters, result) = self.kind(&p::Expr::Lambda(lambda.clone()))?
        else {
            return Err(self.error(lambda, "lambda has no checked Callable type"));
        };
        let arguments = lambda
            .args
            .posonlyargs
            .iter()
            .chain(&lambda.args.args)
            .collect::<Vec<_>>();
        if arguments.iter().any(|argument| argument.default.is_some()) {
            return Err(self.error(
                lambda,
                "lambda default argument lowering requires callable default metadata",
            ));
        }
        let thread_template = self.thread_lambda_template(lambda)?;
        let free = lambda_free_names(lambda);
        let mut captured = BTreeMap::new();
        for name in free {
            if let Some(ty) = self.variables.get(&name) {
                if !self.cells.contains(&name) {
                    return Err(self.error(
                        lambda,
                        &format!("captured local {name:?} has no shared cell"),
                    ));
                }
                captured.insert(name, ty.clone());
            }
        }
        let (context_capture, mut body) = self.weak_context(span)?;
        let mut captures = vec![context_capture];
        let graph_capture_names = captured.keys().cloned().collect::<Vec<_>>();
        let enclosing_frame = captured
            .values()
            .any(has_function_value)
            .then(|| self.closure_frame.clone())
            .flatten();
        let active_frame = if let Some(frame) = &enclosing_frame {
            let weak = self.temporary();
            let strong = self.temporary();
            captures.push(b::binding(
                &weak,
                None,
                Some(b::method(b::name(frame, span), "downgrade", vec![], span)),
                span,
            ));
            body.push(b::binding(
                &strong,
                None,
                Some(b::try_expr(
                    b::method(b::name(&weak, span), "upgrade", vec![], span),
                    span,
                )),
                span,
            ));
            Some(strong)
        } else {
            None
        };
        for name in captured.keys() {
            let native = format!("py_v_{name}");
            captures.push(b::binding(
                &native,
                None,
                Some(b::try_expr(
                    b::method(
                        b::method(b::name(&native, span), "downgrade", vec![], span),
                        "upgrade",
                        vec![],
                        span,
                    ),
                    span,
                )),
                span,
            ));
        }

        let mut nested = CaptureFinder::default();
        nested.visit_expr(*lambda.body.clone());
        let mut cells = captured.keys().cloned().collect::<BTreeSet<_>>();
        let capture_names = cells.clone();
        let mut variables = captured;
        let arguments_name = "py_callable_arguments";
        for (index, (argument, ty)) in arguments.iter().zip(&parameters).enumerate() {
            let name = argument.def.arg.to_string();
            let native = format!("py_v_{name}");
            let mut value = tuple_field(arguments_name, index, span);
            let mut native_type = self.native_type(ty, span)?;
            if nested.names.contains(&name) {
                cells.insert(name.clone());
                native_type = b::ty_path("pyrustc_runtime::Cell", vec![native_type], span);
                value = b::try_expr(
                    b::call("pyrustc_runtime::Cell::graph_from_value", vec![value], span),
                    span,
                );
            } else {
                cells.remove(&name);
            }
            body.push(b::binding(&native, Some(native_type), Some(value), span));
            variables.insert(name, ty.clone());
        }

        let previous_variables = std::mem::replace(&mut self.variables, variables);
        let previous_cells = std::mem::replace(&mut self.cells, cells);
        let previous_captured = std::mem::replace(&mut self.captured_cells, capture_names);
        let previous_protected = std::mem::take(&mut self.protected_locals);
        let previous_entry = std::mem::replace(&mut self.entry_scope, false);
        let previous_return = std::mem::replace(&mut self.return_type, (*result).clone());
        let previous_generator = self.generator_types.take();
        let previous_frame = std::mem::replace(&mut self.closure_frame, active_frame);
        let previous_owned = std::mem::take(&mut self.owned_lists);
        let previous_owned_maps = std::mem::take(&mut self.owned_maps);
        let previous_nonnegative = std::mem::take(&mut self.nonnegative_subscripts);
        let previous_graph = self.capture_graph.take();
        let previous_capture_parameters = std::mem::take(&mut self.capture_parameters);
        let expression = self.expression(&lambda.body);
        self.variables = previous_variables;
        self.cells = previous_cells;
        self.captured_cells = previous_captured;
        self.protected_locals = previous_protected;
        self.entry_scope = previous_entry;
        self.return_type = previous_return;
        self.generator_types = previous_generator;
        self.closure_frame = previous_frame;
        self.owned_lists = previous_owned;
        self.owned_maps = previous_owned_maps;
        self.nonnegative_subscripts = previous_nonnegative;
        self.capture_graph = previous_graph;
        self.capture_parameters = previous_capture_parameters;
        let expression = expression?;
        let expression = self.coerce(expression, &self.kind(&lambda.body)?, &result, span)?;
        let body = b::block_expr(body, Some(b::call("Ok", vec![expression], span)), span);
        let closure = closure(
            arguments_name,
            self.argument_tuple_type(&parameters, span)?,
            self.result_type(&result, span)?,
            body,
            span,
        );
        let value = if let Some(thread_template) = thread_template {
            let template_name = self.temporary();
            captures.push(b::binding(
                &template_name,
                None,
                Some(thread_template),
                span,
            ));
            b::call(
                "pyrustc_runtime::Callable::with_traced_thread_factory",
                vec![closure, b::name(&template_name, span)],
                span,
            )
        } else {
            b::call("pyrustc_runtime::Callable::new", vec![closure], span)
        };
        let (metadata, trace) = self.captured_graph_trace(&graph_capture_names, span)?;
        captures.extend(metadata);
        let value = b::method(value, "with_graph_trace", vec![trace], span);
        let value = if let Some(frame) = enclosing_frame {
            b::try_expr(
                b::method(
                    value,
                    "in_frame_checked",
                    vec![
                        b::borrow(b::name(&frame, span), span),
                        b::lit_str(&format!("lambda_{}", u32::from(lambda.start())), span),
                    ],
                    span,
                ),
                span,
            )
        } else {
            value
        };
        Ok(b::block_expr(captures, Some(value), span))
    }

    pub(super) fn invoke_callable(&mut self, call: &p::ExprCall) -> Result<Box<r::Expr>, String> {
        let span = self.span(call);
        let callee_type = self.kind(&call.func)?;
        let Type::Function(parameters, _) = callee_type.clone() else {
            return Err(self.error(call, "call target does not have a Callable type"));
        };
        let callee = self.expression(&call.func)?;
        let callee_name = self.temporary();
        let mut statements = self.traced_binding(&callee_name, None, callee, &callee_type, span)?;
        let mut evaluated = self.evaluate_call_arguments(call)?;
        statements.append(&mut evaluated.statements);
        let parameters = parameters
            .into_iter()
            .enumerate()
            .map(|(index, ty)| (format!("arg{index}"), ty))
            .collect::<Vec<_>>();
        let names = parameters
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let layout = crate::frontend::CallLayout {
            positional: names.clone(),
            positional_only: names.into_iter().collect(),
            ..Default::default()
        };
        let arguments = self.bind_checked_arguments(
            &parameters,
            Some(&layout),
            &evaluated,
            span,
            |parameter, _| Err(format!("Callable requires argument '{parameter}'")),
        )?;
        statements.push(b::stmt(
            self.validate_dynamic_arguments(&parameters, Some(&layout), &evaluated, span)?,
            span,
        ));
        let tuple = b::expr(r::ExprKind::Tup(arguments.into()), span);
        let call = b::try_expr(
            b::method(b::name(&callee_name, span), "call", vec![tuple], span),
            span,
        );
        Ok(b::block_expr(statements, Some(call), span))
    }

    pub(super) fn weak_context(&self, span: Span) -> Result<(r::Stmt, Vec<r::Stmt>), String> {
        let name = "py_callable_context";
        let total = self.context_slot_count();
        let weak = (0..total)
            .map(|index| b::method(self.context_slot(index, span), "downgrade", vec![], span))
            .collect::<Vec<_>>();
        let capture = b::binding(
            name,
            None,
            Some(b::expr(r::ExprKind::Tup(weak.into()), span)),
            span,
        );
        let strong = (0..total)
            .map(|index| {
                b::try_expr(
                    b::method(tuple_field(name, index, span), "upgrade", vec![], span),
                    span,
                )
            })
            .collect::<Vec<_>>();
        let context = b::expr(r::ExprKind::Tup(strong.into()), span);
        let binding = b::binding(
            "py_ctx",
            Some(self.context_type(span)?),
            Some(context),
            span,
        );
        Ok((capture, vec![binding]))
    }
}

fn tuple_field(name: &str, index: usize, span: Span) -> Box<r::Expr> {
    let field = rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span);
    b::expr(r::ExprKind::Field(b::name(name, span), field), span)
}

pub(super) fn closure(
    argument: &str,
    argument_type: Box<r::Ty>,
    result_type: Box<r::Ty>,
    body: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    let parameter = r::Param {
        attrs: Default::default(),
        ty: argument_type,
        pat: b::pattern(argument, false, span),
        id: r::DUMMY_NODE_ID,
        span,
        is_placeholder: false,
        has_const_keyword: false,
    };
    b::expr(
        r::ExprKind::Closure(Box::new(r::Closure {
            binder: r::ClosureBinder::NotPresent,
            capture_clause: r::CaptureBy::Value { move_kw: span },
            constness: r::Const::No,
            coroutine_marker: None,
            movability: r::Movability::Movable,
            fn_decl: Box::new(r::FnDecl {
                inputs: vec![parameter].into(),
                output: r::FnRetTy::Ty(result_type),
            }),
            body,
            fn_decl_span: span,
            fn_arg_span: span,
        })),
        span,
    )
}

#[derive(Default)]
struct CaptureFinder {
    names: BTreeSet<String>,
}

#[derive(Default)]
struct NestedFinder {
    found: bool,
}
impl Visitor for NestedFinder {
    fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {
        self.found = true;
    }
    fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {
        self.found = true;
    }
    fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {}
    fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
        self.found = true;
    }
}

impl Visitor for CaptureFinder {
    fn visit_stmt_async_function_def(&mut self, function: p::StmtAsyncFunctionDef) {
        self.visit_stmt_function_def(normalize_async_function(function));
    }
    fn visit_expr_lambda(&mut self, lambda: p::ExprLambda) {
        self.names.extend(lambda_free_names(&lambda));
    }

    fn visit_stmt_function_def(&mut self, function: p::StmtFunctionDef) {
        self.names.extend(function_free_names(&function));
        for argument in function.args.posonlyargs.iter().chain(&function.args.args) {
            if let Some(default) = &argument.default {
                self.visit_expr(*default.clone());
            }
        }
    }
}

#[derive(Default)]
struct ScopeNames {
    names: BTreeSet<String>,
    bound: BTreeSet<String>,
    global: BTreeSet<String>,
    nonlocal: BTreeSet<String>,
}

impl ScopeNames {
    fn free(mut self) -> BTreeSet<String> {
        for name in &self.nonlocal {
            self.bound.remove(name);
        }
        self.names
            .retain(|name| !self.bound.contains(name) && !self.global.contains(name));
        self.names
    }
}

impl Visitor for ScopeNames {
    fn visit_expr_call(&mut self, call: p::ExprCall) {
        if matches!(&*call.func,p::Expr::Name(name) if matches!(name.id.as_str(),"_pyrust_import_value"|"_pyrust_module_get"|"_pyrust_check_import_symbol"))
        {
            if let Some(p::Expr::Constant(value)) = call.args.first() {
                if let p::Constant::Str(name) = &value.value {
                    self.names.insert(name.clone());
                }
            }
        }
        self.generic_visit_expr_call(call);
    }
    fn visit_stmt_async_function_def(&mut self, function: p::StmtAsyncFunctionDef) {
        self.visit_stmt_function_def(normalize_async_function(function));
    }
    fn visit_expr_name(&mut self, name: p::ExprName) {
        if name.ctx == p::ExprContext::Store {
            self.bound.insert(name.id.to_string());
        }
        self.names.insert(name.id.to_string());
    }

    fn visit_expr_lambda(&mut self, lambda: p::ExprLambda) {
        self.names.extend(lambda_free_names(&lambda));
    }

    fn visit_stmt_function_def(&mut self, function: p::StmtFunctionDef) {
        self.bound.insert(function.name.to_string());
        self.names.extend(function_free_names(&function));
    }

    fn visit_stmt_ann_assign(&mut self, assignment: p::StmtAnnAssign) {
        self.visit_expr(*assignment.target);
        if let Some(value) = assignment.value {
            self.visit_expr(*value);
        }
    }

    fn visit_stmt_global(&mut self, declaration: p::StmtGlobal) {
        self.global
            .extend(declaration.names.into_iter().map(|name| name.to_string()));
    }

    fn visit_stmt_nonlocal(&mut self, declaration: p::StmtNonlocal) {
        self.nonlocal
            .extend(declaration.names.into_iter().map(|name| name.to_string()));
    }

    fn visit_expr_list_comp(&mut self, comprehension: p::ExprListComp) {
        self.names.extend(comprehension_free_names(
            &comprehension.generators,
            &[&comprehension.elt],
        ));
    }

    fn visit_expr_set_comp(&mut self, comprehension: p::ExprSetComp) {
        self.names.extend(comprehension_free_names(
            &comprehension.generators,
            &[&comprehension.elt],
        ));
    }

    fn visit_expr_dict_comp(&mut self, comprehension: p::ExprDictComp) {
        self.names.extend(comprehension_free_names(
            &comprehension.generators,
            &[&comprehension.key, &comprehension.value],
        ));
    }

    fn visit_expr_generator_exp(&mut self, comprehension: p::ExprGeneratorExp) {
        self.names.extend(comprehension_free_names(
            &comprehension.generators,
            &[&comprehension.elt],
        ));
    }
}

fn normalize_async_function(function: p::StmtAsyncFunctionDef) -> p::StmtFunctionDef {
    p::StmtFunctionDef {
        range: function.range,
        name: function.name,
        args: function.args,
        body: function.body,
        decorator_list: function.decorator_list,
        returns: function.returns,
        type_comment: function.type_comment,
        type_params: function.type_params,
    }
}

fn has_function_value(ty: &Type) -> bool {
    match ty {
        Type::Function(..) => true,
        Type::Union(items) => items.iter().any(has_function_value),
        _ => false,
    }
}

fn parameter_names(arguments: &p::Arguments) -> BTreeSet<String> {
    arguments
        .posonlyargs
        .iter()
        .chain(&arguments.args)
        .chain(&arguments.kwonlyargs)
        .map(|argument| argument.def.arg.to_string())
        .chain(
            arguments
                .vararg
                .iter()
                .map(|argument| argument.arg.to_string()),
        )
        .chain(
            arguments
                .kwarg
                .iter()
                .map(|argument| argument.arg.to_string()),
        )
        .collect()
}

pub(super) fn lambda_free_names(lambda: &p::ExprLambda) -> BTreeSet<String> {
    let mut scope = ScopeNames {
        bound: parameter_names(&lambda.args),
        ..ScopeNames::default()
    };
    scope.visit_expr(*lambda.body.clone());
    scope.free()
}

fn function_free_names(function: &p::StmtFunctionDef) -> BTreeSet<String> {
    let mut scope = ScopeNames {
        bound: parameter_names(&function.args),
        ..ScopeNames::default()
    };
    for statement in &function.body {
        scope.visit_stmt(statement.clone());
    }
    scope.free()
}

fn expression_free_names(expression: &p::Expr) -> BTreeSet<String> {
    let mut scope = ScopeNames::default();
    scope.visit_expr(expression.clone());
    scope.free()
}

fn comprehension_free_names(
    generators: &[p::Comprehension],
    values: &[&p::Expr],
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut bound = BTreeSet::new();
    for generator in generators {
        names.extend(
            expression_free_names(&generator.iter)
                .difference(&bound)
                .cloned(),
        );
        let mut targets = ScopeNames::default();
        targets.visit_expr(generator.target.clone());
        bound.extend(targets.bound);
        for condition in &generator.ifs {
            names.extend(expression_free_names(condition).difference(&bound).cloned());
        }
    }
    for value in values {
        names.extend(expression_free_names(value).difference(&bound).cloned());
    }
    names
}
