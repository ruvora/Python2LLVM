use std::collections::{BTreeMap, BTreeSet};

use rustpython_ast::Visitor;

use super::{Lowering, Span, Type, b, p, r};
use rustpython_ast::Ranged;

impl Lowering<'_> {
    fn spawn_callable_worker(&mut self, call: &p::ExprCall) -> Result<Box<r::Expr>, String> {
        let span = self.span(call);
        let worker = call.args.first().ok_or("spawn requires a worker")?;
        let Type::Function(parameters, result) = self.kind(worker)? else {
            return Err(self.error(worker, "thread worker has no Callable type"));
        };
        let adapter_name = self.temporary();
        let worker_value = self.expression(worker)?;
        let offset = self.program.source_offset(worker.start().into());
        let location = self
            .program
            .source_map
            .as_ref()
            .and_then(|mapping| mapping.resolve(offset));
        let (filename, line) = if let Some(location) = location {
            (location.filename, location.line)
        } else {
            (
                self.program.filename.clone(),
                self.program.source[..offset as usize]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1,
            )
        };
        let adapter = b::try_expr(
            b::method(
                worker_value,
                "thread_callable_at",
                vec![b::lit_str(&filename, span), b::lit_int(line as i64, span)],
                self.span(worker),
            ),
            self.span(worker),
        );
        let adapter_native = b::ty_path(
            "pyrustc_runtime::ThreadCallable",
            vec![
                Box::new(r::Ty {
                    id: r::DUMMY_NODE_ID,
                    kind: r::TyKind::Tup(
                        parameters
                            .iter()
                            .map(|parameter| self.native_type(parameter, span))
                            .collect::<Result<Vec<_>, _>>()?
                            .into(),
                    ),
                    span,
                }),
                self.native_type(&result, span)?,
            ],
            span,
        );
        let adapter_semantic = Type::Function(parameters.clone(), result.clone());
        let mut statements = self.traced_binding(
            &adapter_name,
            Some(adapter_native),
            adapter,
            &adapter_semantic,
            self.span(worker),
        )?;
        let mut arguments = Vec::new();
        for (argument, expected) in call.args.iter().skip(1).zip(parameters.iter()) {
            let value = self.expression(argument)?;
            let value = self.coerce(value, &self.kind(argument)?, expected, self.span(argument))?;
            let name = self.temporary();
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                expected,
                self.span(argument),
            )?);
            arguments.push(b::name(&name, span));
        }
        for argument in &arguments {
            statements.push(b::stmt(
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::ensure_transferable",
                        vec![b::borrow(argument.clone(), span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        let tuple = b::expr(r::ExprKind::Tup(arguments.into()), span);
        let called = b::method(b::name(&adapter_name, span), "call", vec![tuple], span);
        let called = b::call("pyrustc_runtime::check_transfer_result", vec![called], span);
        let closure = move_closure(self.result_type(&result, span)?, called, span);
        let spawned = b::try_expr(
            b::call("pyrustc_runtime::spawn_thread", vec![closure], span),
            span,
        );
        Ok(b::block_expr(statements, Some(spawned), span))
    }

    pub(super) fn thread_named_template(
        &mut self,
        name: &str,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let signature = self
            .program
            .functions
            .get(name)
            .cloned()
            .ok_or("thread function signature is missing")?;
        let result = self.effective_function_result(name, &signature);
        if !result.is_thread_safe_in(&self.program.classes)
            || signature
                .parameters
                .iter()
                .any(|(_, ty)| !ty.is_thread_safe_in(&self.program.classes))
        {
            return Ok(None);
        }
        let definition = super::module_function_definitions(&self.program.body)
            .into_iter()
            .find(|definition| definition.name.as_str() == name)
            .ok_or("thread function definition is missing")?;
        let Ok(dependencies) = self.resolve_worker_dependencies(
            vec![name.to_owned()],
            BTreeSet::new(),
            BTreeSet::new(),
            &definition,
        ) else {
            return Ok(None);
        };
        if dependencies
            .slots
            .iter()
            .any(|(_, ty, _)| !ty.is_thread_safe_in(&self.program.classes))
        {
            return Ok(None);
        }
        let (captures, checks, child) = self.thread_template_context(&dependencies, span, false)?;
        let mut arguments = signature
            .parameters
            .iter()
            .enumerate()
            .map(|(index, _)| tuple_field("py_thread_arguments", index, span))
            .collect::<Vec<_>>();
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let call = b::call(&format!("py_fn_{name}"), arguments, span);
        let call = b::call("pyrustc_runtime::check_transfer_result", vec![call], span);
        let body = b::block_expr(child, Some(call), span);
        let parameters = signature
            .parameters
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let closure = self.thread_argument_closure(&parameters, &result, body, span)?;
        Ok(Some(self.thread_template_factory(
            captures,
            checks,
            &parameters,
            &result,
            closure,
            span,
        )?))
    }

    pub(super) fn thread_lambda_template(
        &mut self,
        lambda: &p::ExprLambda,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(lambda);
        let Type::Function(parameters, result) = self.kind(&p::Expr::Lambda(lambda.clone()))?
        else {
            return Ok(None);
        };
        if !result.is_thread_safe_in(&self.program.classes)
            || parameters
                .iter()
                .any(|ty| !ty.is_thread_safe_in(&self.program.classes))
        {
            return Ok(None);
        }
        let free = super::functions::lambda_free_names(lambda);
        let mut captured = BTreeMap::new();
        let mut pending = Vec::new();
        let mut globals = BTreeSet::new();
        let mut class_slots = BTreeMap::new();
        for name in &free {
            if let Some(ty) = self.variables.get(name) {
                if !ty.is_thread_safe_in(&self.program.classes) || !self.cells.contains(name) {
                    return Ok(None);
                }
                captured.insert(name.clone(), ty.clone());
                self.worker_type_effects(ty, &mut pending, &mut class_slots, &mut BTreeSet::new());
            } else if self.program.globals.contains_key(name) {
                globals.insert(name.clone());
                self.worker_type_effects(
                    &self.program.globals[name],
                    &mut pending,
                    &mut class_slots,
                    &mut BTreeSet::new(),
                );
            } else if self.program.functions.contains_key(name) {
                pending.push(name.clone());
            } else if let Some(exception) = self.program.exception_classes.get(name) {
                let index = self
                    .program
                    .globals
                    .keys()
                    .position(|name| name == &exception.flag)
                    .ok_or("exception definition flag slot is missing")?;
                class_slots.insert(index, (Type::Bool, format!("definition state of {name}")));
            } else if self.program.classes.contains_key(name) {
                if !Type::Class(name.clone()).is_thread_safe_in(&self.program.classes) {
                    return Ok(None);
                }
                self.worker_class_effects(name, Some("__init__"), &mut pending, &mut class_slots);
                self.worker_type_effects(
                    &Type::Class(name.clone()),
                    &mut pending,
                    &mut class_slots,
                    &mut BTreeSet::new(),
                );
            }
        }
        let mut finder = WorkerNames::default();
        finder.visit_expr(*lambda.body.clone());
        for attribute in &finder.attributes {
            if let Ok(Type::Class(class) | Type::ClassObject(class)) = self.kind(&attribute.value) {
                self.worker_class_effects(
                    &class,
                    Some(attribute.attr.as_str()),
                    &mut pending,
                    &mut class_slots,
                );
            }
        }
        let mut defaults = BTreeSet::new();
        for called in finder.calls {
            if let p::Expr::Name(name) = &*called.func {
                if free.contains(name.id.as_str()) && !self.variables.contains_key(name.id.as_str())
                {
                    self.worker_default_slots(
                        name.id.as_str(),
                        self.worker_positional_count(&called.args),
                        &called.keywords,
                        &mut defaults,
                    );
                }
            }
        }
        let Ok(mut dependencies) =
            self.resolve_worker_dependencies(pending, globals, defaults, lambda)
        else {
            return Ok(None);
        };
        for (index, (ty, label)) in class_slots {
            if !dependencies.slots.iter().any(|(slot, _, _)| *slot == index) {
                dependencies.slots.push((index, ty, label));
            }
        }
        if dependencies
            .slots
            .iter()
            .any(|(_, ty, _)| !ty.is_thread_safe_in(&self.program.classes))
        {
            return Ok(None);
        }
        let (mut captures, mut checks, mut child) =
            self.thread_template_context(&dependencies, span, false)?;
        for name in captured.keys() {
            let native = format!("py_v_{name}");
            captures.push(b::binding(
                &native,
                None,
                Some(b::method(b::name(&native, span), "clone", vec![], span)),
                span,
            ));
            checks.push(b::binding(
                &native,
                None,
                Some(b::try_expr(
                    b::method(b::name(&native, span), "share_checked", vec![], span),
                    span,
                )),
                span,
            ));
        }
        let nested = self.captured_locals(&[p::Stmt::Expr(p::StmtExpr {
            range: lambda.range,
            value: lambda.body.clone(),
        })]);
        let mut cells = captured.keys().cloned().collect::<BTreeSet<_>>();
        let mut variables = captured;
        for (index, (argument, ty)) in lambda
            .args
            .posonlyargs
            .iter()
            .chain(&lambda.args.args)
            .zip(parameters.iter())
            .enumerate()
        {
            let name = argument.def.arg.to_string();
            let mut value = tuple_field("py_thread_arguments", index, span);
            let mut native = self.native_type(ty, span)?;
            if nested.contains(&name) {
                cells.insert(name.clone());
                native = b::ty_path("pyrustc_runtime::Cell", vec![native], span);
                value = b::call("pyrustc_runtime::Cell::from_value", vec![value], span);
            } else {
                cells.remove(&name);
            }
            child.push(b::binding(
                &format!("py_v_{name}"),
                Some(native),
                Some(value),
                span,
            ));
            variables.insert(name, ty.clone());
        }
        let previous_variables = std::mem::replace(&mut self.variables, variables);
        let previous_cells = std::mem::replace(&mut self.cells, cells);
        let previous_protected = std::mem::take(&mut self.protected_locals);
        let previous_entry = std::mem::replace(&mut self.entry_scope, false);
        let previous_return = std::mem::replace(&mut self.return_type, (*result).clone());
        let previous_generator = self.generator_types.take();
        let expression = self.expression(&lambda.body);
        self.variables = previous_variables;
        self.cells = previous_cells;
        self.protected_locals = previous_protected;
        self.entry_scope = previous_entry;
        self.return_type = previous_return;
        self.generator_types = previous_generator;
        let expression = expression?;
        let expression = self.coerce(expression, &self.kind(&lambda.body)?, &result, span)?;
        let returned = b::call("Ok", vec![expression], span);
        let body = b::block_expr(
            child,
            Some(b::call(
                "pyrustc_runtime::check_transfer_result",
                vec![returned],
                span,
            )),
            span,
        );
        let closure = self.thread_argument_closure(&parameters, &result, body, span)?;
        Ok(Some(self.thread_template_factory(
            captures,
            checks,
            &parameters,
            &result,
            closure,
            span,
        )?))
    }

    fn thread_template_context(
        &mut self,
        dependencies: &WorkerDependencies,
        span: Span,
        weak: bool,
    ) -> Result<(Vec<r::Stmt>, Vec<r::Stmt>, Vec<r::Stmt>), String> {
        let mut captures = Vec::new();
        let mut checks = Vec::new();
        let mut captured_slots = BTreeMap::new();
        for (index, _, _) in &dependencies.slots {
            let name = self.temporary();
            captures.push(b::binding(
                &name,
                None,
                Some(b::method(
                    self.context_slot(*index, span),
                    if weak { "weak_view" } else { "clone" },
                    vec![],
                    span,
                )),
                span,
            ));
            let checked = b::try_expr(
                b::method(b::name(&name, span), "share_checked", vec![], span),
                span,
            );
            let checked = if weak {
                b::method(checked, "weak_view", vec![], span)
            } else {
                checked
            };
            checks.push(b::binding(&name, None, Some(checked), span));
            captured_slots.insert(*index, name);
        }
        let slots = (0..self.context_slot_count())
            .map(|index| match captured_slots.get(&index) {
                Some(name) => {
                    if weak {
                        b::try_expr(
                            b::method(b::name(name, span), "share_checked", vec![], span),
                            span,
                        )
                    } else {
                        b::method(b::name(name, span), "clone", vec![], span)
                    }
                }
                None => b::call("pyrustc_runtime::Global::new", vec![], span),
            })
            .collect::<Vec<_>>();
        let context = b::expr(r::ExprKind::Tup(slots.into()), span);
        let mut child = vec![b::binding(
            "py_ctx",
            Some(self.context_type(span)?),
            Some(context),
            span,
        )];
        let guard = self.temporary();
        child.push(b::binding(
            &guard,
            None,
            Some(b::call("pyrustc_runtime::ProgramGuard::new", vec![], span)),
            span,
        ));
        for name in &dependencies.functions {
            let definition = super::module_function_definitions(&self.program.body)
                .into_iter()
                .find(|definition| definition.name.as_str() == name)
                .ok_or("thread function dependency is missing")?;
            child.extend(self.define_worker_local_named_function(&definition)?);
        }
        Ok((captures, checks, child))
    }

    // These statements execute in a child-thread constructor, not in the
    // suspended caller that requested the adapter. Do not capture its graph.
    fn define_worker_local_named_function(
        &mut self,
        definition: &p::StmtFunctionDef,
    ) -> Result<Vec<r::Stmt>, String> {
        let previous = self.capture_graph.take();
        let result = self.define_local_named_function(definition);
        self.capture_graph = previous;
        result
    }

    fn thread_template_factory(
        &mut self,
        mut captures: Vec<r::Stmt>,
        mut checks: Vec<r::Stmt>,
        parameters: &[Type],
        result: &Type,
        closure: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let names = captures
            .iter()
            .filter_map(|statement| match &statement.kind {
                r::StmtKind::Let(local) => match &local.pat.kind {
                    r::PatKind::Ident(_, name, None) => Some(name.name.as_str().to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        let factory_trace_name = self.temporary();
        let factory_trace = self.thread_graph_tracer(&names, span);
        captures.push(b::binding(
            &factory_trace_name,
            None,
            Some(factory_trace),
            span,
        ));
        let core_trace_name = self.temporary();
        let core_trace = self.thread_graph_tracer(&names, span);
        checks.push(b::binding(&core_trace_name, None, Some(core_trace), span));
        let parameters = parameters
            .iter()
            .map(|ty| self.native_type(ty, span))
            .collect::<Result<Vec<_>, _>>()?;
        let arguments = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(parameters.into()),
            span,
        });
        let callable = b::ty_path(
            "pyrustc_runtime::ThreadCallable",
            vec![arguments, self.native_type(result, span)?],
            span,
        );
        let result = b::ty_path("pyrustc_runtime::PyResult", vec![callable], span);
        let template = b::call("pyrustc_runtime::ThreadCallable::new", vec![closure], span);
        let template = b::method(
            template,
            "with_graph_trace",
            vec![b::name(&core_trace_name, span)],
            span,
        );
        let body = b::block_expr(checks, Some(b::call("Ok", vec![template], span)), span);
        let factory = move_closure(result, body, span);
        let factory = b::call(
            "pyrustc_runtime::TracedThreadFactory::new",
            vec![factory, b::name(&factory_trace_name, span)],
            span,
        );
        Ok(b::block_expr(captures, Some(factory), span))
    }

    fn thread_graph_tracer(&mut self, names: &[String], span: Span) -> Box<r::Expr> {
        let mut captures = Vec::new();
        let target = self.temporary();
        let mut condition = b::lit_bool(false, span);
        for name in names {
            let capture = self.temporary();
            captures.push(b::binding(
                &capture,
                None,
                Some(b::method(b::name(name, span), "clone", vec![], span)),
                span,
            ));
            let reaches = b::try_expr(
                b::call(
                    "pyrustc_runtime::PyGraph::reaches",
                    vec![
                        b::borrow(b::name(&capture, span), span),
                        b::name(&target, span),
                    ],
                    span,
                ),
                span,
            );
            condition = b::binary(r::BinOpKind::Or, condition, reaches, span);
        }
        let body = b::call("Ok", vec![condition], span);
        let result = b::ty_path(
            "pyrustc_runtime::PyResult",
            vec![b::ty_path("bool", vec![], span)],
            span,
        );
        let mut closure = move_closure(result, body, span);
        if let r::ExprKind::Closure(closure) = &mut closure.kind {
            closure.fn_decl.inputs = vec![r::Param {
                attrs: Default::default(),
                ty: b::ty_path("pyrustc_runtime::GraphId", vec![], span),
                pat: b::pattern(&target, false, span),
                id: r::DUMMY_NODE_ID,
                span,
                is_placeholder: false,
                has_const_keyword: false,
            }]
            .into();
        }
        b::block_expr(captures, Some(closure), span)
    }

    fn thread_argument_closure(
        &self,
        parameters: &[Type],
        result: &Type,
        body: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let types = parameters
            .iter()
            .map(|ty| self.native_type(ty, span))
            .collect::<Result<Vec<_>, _>>()?;
        let argument_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(types.into()),
            span,
        });
        let parameter = r::Param {
            attrs: Default::default(),
            ty: argument_type,
            pat: b::pattern("py_thread_arguments", false, span),
            id: r::DUMMY_NODE_ID,
            span,
            is_placeholder: false,
            has_const_keyword: false,
        };
        let mut closure = move_closure(self.result_type(result, span)?, body, span);
        if let r::ExprKind::Closure(value) = &mut closure.kind {
            value.fn_decl.inputs = vec![parameter].into();
        }
        Ok(closure)
    }

    pub(super) fn thread_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(name) = &*call.func else {
            return Ok(None);
        };
        let Some(name) = name.id.as_str().strip_prefix("_pyrust_concurrent_") else {
            return Ok(None);
        };
        let span = self.span(call);
        match name {
            "Queue" => {
                let result = if let Some(capacity) = call.args.first() {
                    let capacity = self.expression(capacity)?;
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::Queue::with_capacity",
                            vec![capacity],
                            span,
                        ),
                        span,
                    )
                } else {
                    b::call("pyrustc_runtime::Queue::new", vec![], span)
                };
                Ok(Some(result))
            }
            "spawn" => {
                let named = matches!(call.args.first(), Some(p::Expr::Name(name)) if self.program.functions.contains_key(name.id.as_str()) && !self.variables.contains_key(name.id.as_str()));
                if named {
                    self.spawn_named_worker(call).map(Some)
                } else {
                    self.spawn_callable_worker(call).map(Some)
                }
            }
            _ => Ok(None),
        }
    }

    pub(super) fn thread_method_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = &*call.func else {
            return Ok(None);
        };
        let receiver_type = self.kind(&attribute.value)?;
        let supported = matches!(
            (&receiver_type, attribute.attr.as_str()),
            (Type::Thread(_), "join") | (Type::Queue(_), "send" | "recv" | "close")
        );
        if !supported {
            return Ok(None);
        }
        let span = self.span(call);
        let receiver_name = self.temporary();
        let receiver = self.expression(&attribute.value)?;
        let mut statements =
            self.traced_binding(&receiver_name, None, receiver, &receiver_type, span)?;
        let mut arguments = Vec::new();
        for argument in &call.args {
            let value = self.expression(argument)?;
            let value = if let Type::Queue(item) = &receiver_type {
                self.coerce(value, &self.kind(argument)?, item, self.span(argument))?
            } else {
                value
            };
            let name = self.temporary();
            let semantic = if let Type::Queue(item) = &receiver_type {
                item.as_ref().clone()
            } else {
                self.kind(argument)?
            };
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                &semantic,
                self.span(argument),
            )?);
            arguments.push(b::name(&name, span));
        }
        let method = b::method(
            b::name(&receiver_name, span),
            attribute.attr.as_str(),
            arguments,
            span,
        );
        Ok(Some(b::block_expr(
            statements,
            Some(b::try_expr(method, span)),
            span,
        )))
    }

    fn spawn_named_worker(&mut self, call: &p::ExprCall) -> Result<Box<r::Expr>, String> {
        let span = self.span(call);
        let Some(p::Expr::Name(worker)) = call.args.first() else {
            return Err(self.error(call, "thread worker must be a statically named function"));
        };
        let worker_name = worker.id.as_str();
        let signature = self
            .program
            .functions
            .get(worker_name)
            .cloned()
            .ok_or("thread worker signature is unavailable")?;
        let batch = crate::join_reads::append_batches(self.program)
            .get(&u32::from(call.start()))
            .cloned()
            .filter(|batch| {
                batch.worker == worker_name
                    && crate::ownership::summaries(self.program)
                        .get(worker_name)
                        .is_some_and(|effect| {
                            effect
                                .borrowed_parameters
                                .contains(&signature.parameters[batch.list_parameter].0)
                        })
            });
        let dependencies = self.worker_dependencies(worker_name, call)?;
        let callee_name = format!("_{}", self.temporary());
        let callee = self.named_function_value(worker_name, span)?;
        let callee_type = Type::Function(
            signature
                .parameters
                .iter()
                .map(|(_, ty)| ty.clone())
                .collect(),
            Box::new(self.effective_function_result(worker_name, &signature)),
        );
        let mut statements = self.traced_binding(&callee_name, None, callee, &callee_type, span)?;
        let arguments_call = p::ExprCall {
            range: call.range,
            func: Box::new(p::Expr::Name(worker.clone())),
            args: call.args.iter().skip(1).cloned().collect(),
            keywords: call.keywords.clone(),
        };
        let mut evaluated = self.evaluate_call_arguments(&arguments_call)?;
        statements.append(&mut evaluated.statements);
        for argument in evaluated
            .positional
            .iter()
            .chain(evaluated.keywords.values())
        {
            statements.push(b::stmt(
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::ensure_transferable",
                        vec![b::borrow(b::name(&argument.name, span), span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        let validation = self.validate_dynamic_arguments(
            &signature.parameters,
            self.program.call_layouts.get(worker_name),
            &evaluated,
            span,
        )?;
        statements.push(b::stmt(validation, span));
        let checked_arguments = self.bind_checked_arguments(
            &signature.parameters,
            self.program.call_layouts.get(worker_name),
            &evaluated,
            span,
            |parameter, expected| {
                let default = self
                    .defaults
                    .get(&(worker_name.to_owned(), parameter.to_owned()))
                    .ok_or("thread worker default is unavailable")?;
                let value = b::try_expr(
                    b::method(self.context_slot(default.index, span), "get", vec![], span),
                    span,
                );
                self.coerce(value, &default.ty, expected, span)
            },
        )?;
        let mut transferred_arguments = Vec::new();
        for (value, (_, ty)) in checked_arguments.into_iter().zip(&signature.parameters) {
            let name = self.temporary();
            statements.push(b::binding(
                &name,
                Some(self.native_type(ty, span)?),
                Some(value),
                span,
            ));
            statements.push(b::stmt(
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::ensure_transferable",
                        vec![b::borrow(b::name(&name, span), span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            transferred_arguments.push(b::name(&name, span));
        }
        let mut captured_slots = BTreeMap::new();
        for (index, ty, label) in &dependencies.slots {
            if !ty.is_thread_safe_in(&self.program.classes) {
                return Err(self.error(
                    call,
                    &format!("worker context {label:?} has thread-local type {ty}"),
                ));
            }
            let name = self.temporary();
            statements.push(b::binding(
                &name,
                None,
                Some(b::try_expr(
                    b::method(
                        self.context_slot(*index, span),
                        "share_checked",
                        vec![],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            captured_slots.insert(*index, name);
        }
        let mut slots = Vec::new();
        for index in 0..self.context_slot_count() {
            slots.push(match captured_slots.get(&index) {
                Some(name) => b::name(name, span),
                None => b::call("pyrustc_runtime::Global::new", vec![], span),
            });
        }
        let context = b::expr(r::ExprKind::Tup(slots.into()), span);
        let mut child = vec![b::binding(
            "py_ctx",
            Some(self.context_type(span)?),
            Some(context),
            span,
        )];
        let guard = self.temporary();
        child.push(b::binding(
            &guard,
            None,
            Some(b::call("pyrustc_runtime::ProgramGuard::new", vec![], span)),
            span,
        ));
        for function in &dependencies.functions {
            let definition = super::module_function_definitions(&self.program.body)
                .into_iter()
                .find(|definition| definition.name.as_str() == function)
                .ok_or_else(|| format!("worker dependency {function} has no definition"))?;
            child.extend(self.define_worker_local_named_function(&definition)?);
        }
        let mut arguments = transferred_arguments;
        let mut batch_guard = None;
        let native_worker = if let Some(batch) = batch {
            let guard = self.temporary();
            child.push(b::binding(
                &guard,
                None,
                Some(b::try_expr(
                    b::method(
                        arguments[batch.list_parameter].clone(),
                        "append_batch",
                        vec![],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            arguments[batch.list_parameter] = b::call(
                "pyrustc_runtime::borrow_list",
                vec![b::borrow(b::name(&guard, span), span)],
                span,
            );
            batch_guard = Some(guard);
            format!("py_owned_fn_{worker_name}")
        } else {
            format!("py_fn_{worker_name}")
        };
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let mut returned = b::call(&native_worker, arguments, span);
        if let Some(guard) = batch_guard {
            let result = self.temporary();
            child.push(b::binding(&result, None, Some(returned), span));
            child.push(b::stmt(
                b::call("drop", vec![b::name(&guard, span)], span),
                span,
            ));
            returned = b::name(&result, span);
        }
        let returned = b::call(
            "pyrustc_runtime::check_transfer_result",
            vec![returned],
            span,
        );
        let body = b::block_expr(child, Some(returned), span);
        let result = self.kind(&p::Expr::Call(call.clone()))?;
        let Type::Thread(result) = result else {
            return Err(self.error(call, "spawn has no checked Thread result"));
        };
        let closure = move_closure(self.result_type(&result, span)?, body, span);
        let spawned = b::try_expr(
            b::call("pyrustc_runtime::spawn_thread", vec![closure], span),
            span,
        );
        Ok(b::block_expr(statements, Some(spawned), span))
    }

    fn worker_dependencies(
        &self,
        worker: &str,
        call: &p::ExprCall,
    ) -> Result<WorkerDependencies, String> {
        let pending = vec![worker.to_owned()];
        let globals = BTreeSet::new();
        self.resolve_worker_dependencies(pending, globals, BTreeSet::new(), call)
    }

    fn resolve_worker_dependencies(
        &self,
        mut pending: Vec<String>,
        mut globals: BTreeSet<String>,
        mut omitted_defaults: BTreeSet<usize>,
        site: &impl p::Ranged,
    ) -> Result<WorkerDependencies, String> {
        let mut functions = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut slots = BTreeMap::new();
        while let Some(function) = pending.pop() {
            if !visited.insert(function.clone()) {
                continue;
            }
            let mut effect_types = Vec::new();
            let definition = if self.program.functions.contains_key(&function) {
                functions.insert(function.clone());
                let signature = &self.program.functions[&function];
                effect_types.extend(signature.parameters.iter().map(|(_, ty)| ty.clone()));
                effect_types.push(signature.return_type.clone());
                super::module_function_definitions(&self.program.body)
                    .into_iter()
                    .find(|definition| definition.name.as_str() == function)
                    .ok_or_else(|| format!("worker dependency {function} has no definition"))?
            } else {
                let (owner, method) = function
                    .split_once("::")
                    .ok_or_else(|| format!("worker dependency {function} is unknown"))?;
                let method = if let Some(class) = self.program.classes.get(owner) {
                    for (index, ty, label) in self.class_worker_slots(owner) {
                        slots.insert(index, (ty, label));
                    }
                    class.own_methods.get(method).or_else(|| {
                        class.own_properties.values().find_map(|property| {
                            if property.getter.name == method {
                                Some(&property.getter)
                            } else {
                                property
                                    .setter
                                    .as_ref()
                                    .filter(|setter| setter.name == method)
                            }
                        })
                    })
                } else if let Some(class) = self.program.exception_classes.get(owner) {
                    for ancestor in &class.mro {
                        if let Some(info) = self.program.exception_classes.get(ancestor) {
                            if let Some(index) = self
                                .program
                                .globals
                                .keys()
                                .position(|name| name == &info.flag)
                            {
                                slots.insert(index, (Type::Bool, info.flag.clone()));
                            }
                        }
                    }
                    class.own_methods.get(method).or_else(|| {
                        class.own_properties.values().find_map(|property| {
                            if property.getter.name == method {
                                Some(&property.getter)
                            } else {
                                property
                                    .setter
                                    .as_ref()
                                    .filter(|setter| setter.name == method)
                            }
                        })
                    })
                } else {
                    return Err(format!("worker dependency class {owner} is unknown"));
                }
                .ok_or_else(|| format!("worker method dependency {function} is unknown"))?;
                if self.program.exception_classes.contains_key(owner) {
                    for parameter in method.defaults.keys() {
                        let name = crate::classes::exception_method_default(
                            owner,
                            &method.name,
                            parameter,
                        );
                        if let Some(index) = self
                            .program
                            .globals
                            .keys()
                            .position(|candidate| candidate == &name)
                        {
                            slots.insert(index, (self.program.globals[&name].clone(), name));
                        }
                    }
                }
                effect_types.extend(method.signature.parameters.iter().map(|(_, ty)| ty.clone()));
                effect_types.push(method.signature.return_type.clone());
                method.definition.clone()
            };
            for ty in effect_types {
                self.worker_type_effects(&ty, &mut pending, &mut slots, &mut BTreeSet::new());
            }
            let mut finder = WorkerNames::default();
            for argument in definition
                .args
                .posonlyargs
                .iter()
                .chain(&definition.args.args)
                .chain(&definition.args.kwonlyargs)
            {
                finder.bound.insert(argument.def.arg.to_string());
            }
            for statement in &definition.body {
                finder.visit_stmt(statement.clone());
            }
            let mut module_pending = finder.modules.iter().copied().collect::<Vec<_>>();
            let mut module_seen = BTreeSet::new();
            while let Some(id) = module_pending.pop() {
                if !module_seen.insert(id) {
                    continue;
                }
                let module = self
                    .program
                    .module_initializers
                    .get(&id)
                    .ok_or("worker module initializer missing")?;
                for (index, ty, label) in self.module_effect_slots(id)? {
                    if ty.is_thread_safe_in(&self.program.classes) {
                        slots.insert(index, (ty, label));
                    }
                }
                functions.extend(module.functions.iter().cloned());
                let mut module_finder = WorkerNames {
                    initialization_only: true,
                    ..WorkerNames::default()
                };
                for statement in &module.body {
                    module_finder.visit_stmt(statement.clone());
                }
                module_pending.extend(module_finder.modules);
                for name in module_finder.names {
                    if self.program.functions.contains_key(&name) {
                        functions.insert(name);
                    }
                }
            }
            if let Some(module) = self.program.module_initializers.values().find(|module| {
                module.functions.contains(&function)
                    || function
                        .split_once("::")
                        .is_some_and(|(owner, _)| module.classes.contains(owner))
            }) {
                let index = self
                    .program
                    .globals
                    .keys()
                    .position(|name| name == &module.state)
                    .ok_or("module state slot missing")?;
                slots.insert(index, (Type::ModuleState, module.state.clone()));
            }
            for global in &finder.global {
                finder.bound.remove(global);
            }
            for name in finder.names.difference(&finder.bound) {
                if self.program.globals.contains_key(name) {
                    globals.insert(name.clone());
                    self.worker_type_effects(
                        &self.program.globals[name],
                        &mut pending,
                        &mut slots,
                        &mut BTreeSet::new(),
                    );
                }
                if self.program.functions.contains_key(name) {
                    pending.push(name.clone());
                }
                if let Some(exception) = self.program.exception_classes.get(name) {
                    let index = self
                        .program
                        .globals
                        .keys()
                        .position(|name| name == &exception.flag)
                        .ok_or("exception definition flag slot is missing")?;
                    slots.insert(index, (Type::Bool, format!("definition state of {name}")));
                }
                if self.program.classes.contains_key(name) {
                    if !Type::Class(name.clone()).is_thread_safe_in(&self.program.classes) {
                        return Err(self.error(
                            site,
                            "class contains fields that cannot cross a native thread boundary",
                        ));
                    }
                    for (index, ty, label) in self.class_worker_slots(name) {
                        slots.insert(index, (ty, label));
                    }
                    for class in self
                        .program
                        .classes
                        .values()
                        .filter(|class| class.mro.contains(name))
                    {
                        if let Some(initializer) = class.methods.get("__init__") {
                            pending.push(format!("{}::{}", initializer.owner, initializer.name));
                        }
                        for protocol in ["__str__", "__repr__", "__bool__", "__len__", "__eq__"] {
                            if let Some(method) = class.methods.get(protocol) {
                                pending.push(format!("{}::{}", method.owner, method.name));
                            }
                        }
                    }
                }
            }
            for attribute in &finder.attributes {
                if let Ok(Type::Class(class) | Type::ClassObject(class)) =
                    self.kind(&attribute.value)
                {
                    self.worker_class_effects(
                        &class,
                        Some(attribute.attr.as_str()),
                        &mut pending,
                        &mut slots,
                    );
                }
            }
            for called in finder.calls {
                if let Ok(Type::ClassObject(class)) = self.kind(&called.func) {
                    self.worker_class_effects(&class, Some("__init__"), &mut pending, &mut slots);
                    self.worker_type_effects(
                        &Type::Class(class),
                        &mut pending,
                        &mut slots,
                        &mut BTreeSet::new(),
                    );
                }
                if let p::Expr::Name(callee) = &*called.func {
                    if self.program.functions.contains_key(callee.id.as_str())
                        && !finder.bound.contains(callee.id.as_str())
                    {
                        self.worker_default_slots(
                            callee.id.as_str(),
                            self.worker_positional_count(&called.args),
                            &called.keywords,
                            &mut omitted_defaults,
                        );
                    }
                    if matches!(callee.id.as_str(), "getattr" | "setattr" | "hasattr") {
                        if let Some(receiver) = called.args.first() {
                            if let Ok(Type::Class(class) | Type::ClassObject(class)) =
                                self.kind(receiver)
                            {
                                self.worker_class_effects(&class, None, &mut pending, &mut slots);
                            }
                        }
                    }
                }
            }
        }
        for global in globals {
            let index = self
                .program
                .globals
                .keys()
                .position(|name| name == &global)
                .unwrap();
            slots.insert(index, (self.program.globals[&global].clone(), global));
        }
        for slot in omitted_defaults {
            let default = self
                .defaults
                .values()
                .find(|default| default.index == slot)
                .ok_or("worker default slot is missing")?;
            slots.insert(
                slot,
                (default.ty.clone(), format!("default argument slot {slot}")),
            );
        }
        for function in &functions {
            let index = *self
                .function_flags
                .get(function)
                .ok_or("worker definition flag is missing")?;
            slots.insert(
                index,
                (Type::Bool, format!("definition state of {function}")),
            );
        }
        Ok(WorkerDependencies {
            functions,
            slots: slots
                .into_iter()
                .map(|(index, (ty, label))| (index, ty, label))
                .collect(),
        })
    }

    fn worker_class_effects(
        &self,
        base: &str,
        attribute: Option<&str>,
        pending: &mut Vec<String>,
        slots: &mut BTreeMap<usize, (Type, String)>,
    ) {
        for (index, ty, label) in self.class_worker_slots(base) {
            slots.insert(index, (ty, label));
        }
        for class in self
            .program
            .classes
            .values()
            .filter(|class| class.mro.contains(&base.to_owned()))
        {
            for (name, method) in &class.methods {
                if attribute.is_none_or(|attribute| attribute == name) {
                    pending.push(format!("{}::{}", method.owner, method.name));
                }
            }
            for (name, property) in &class.properties {
                if attribute.is_none_or(|attribute| attribute == name) {
                    pending.push(format!(
                        "{}::{}",
                        property.getter.owner, property.getter.name
                    ));
                    if let Some(setter) = &property.setter {
                        pending.push(format!("{}::{}", setter.owner, setter.name));
                    }
                }
            }
        }
    }

    fn worker_type_effects(
        &self,
        ty: &Type,
        pending: &mut Vec<String>,
        slots: &mut BTreeMap<usize, (Type, String)>,
        visited: &mut BTreeSet<String>,
    ) {
        match ty {
            Type::Class(base) => {
                if !visited.insert(base.clone()) {
                    return;
                }
                for protocol in ["__str__", "__repr__", "__bool__", "__len__", "__eq__"] {
                    self.worker_class_effects(base, Some(protocol), pending, slots);
                }
                for class in self
                    .program
                    .classes
                    .values()
                    .filter(|class| class.mro.contains(base))
                {
                    for ty in class.fields.values() {
                        self.worker_type_effects(ty, pending, slots, visited);
                    }
                }
            }
            Type::List(item)
            | Type::Set(item)
            | Type::TupleVar(item)
            | Type::Thread(item)
            | Type::Queue(item) => self.worker_type_effects(item, pending, slots, visited),
            Type::Dict(key, value) => {
                self.worker_type_effects(key, pending, slots, visited);
                self.worker_type_effects(value, pending, slots, visited);
            }
            Type::Tuple(items) | Type::Union(items) => {
                for item in items {
                    self.worker_type_effects(item, pending, slots, visited);
                }
            }
            _ => {}
        }
    }

    pub(super) fn thread_context_for_methods(
        &mut self,
        methods: &[crate::classes::MethodInfo],
        span: Span,
    ) -> Result<Option<(Vec<r::Stmt>, Vec<r::Stmt>, Vec<r::Stmt>)>, String> {
        let dependencies = if let Some(method) = methods.first() {
            let roots = methods
                .iter()
                .map(|method| format!("{}::{}", method.owner, method.name))
                .collect();
            let Ok(dependencies) = self.resolve_worker_dependencies(
                roots,
                BTreeSet::new(),
                BTreeSet::new(),
                &method.definition,
            ) else {
                return Ok(None);
            };
            dependencies
        } else {
            WorkerDependencies {
                functions: BTreeSet::new(),
                slots: Vec::new(),
            }
        };
        if dependencies
            .slots
            .iter()
            .any(|(_, ty, _)| !ty.is_thread_safe_in(&self.program.classes))
        {
            return Ok(None);
        }
        self.thread_template_context(&dependencies, span, true)
            .map(Some)
    }

    fn worker_default_slots(
        &self,
        name: &str,
        positional: usize,
        keywords: &[p::Keyword],
        slots: &mut BTreeSet<usize>,
    ) {
        let Some(signature) = self.program.functions.get(name) else {
            return;
        };
        let layout = self.program.call_layouts.get(name);
        for (index, (parameter, _)) in signature.parameters.iter().enumerate() {
            let position = layout
                .and_then(|layout| layout.positional.iter().position(|name| name == parameter))
                .or_else(|| layout.is_none().then_some(index));
            if position.is_some_and(|index| index < positional)
                || keywords.iter().any(|keyword| {
                    keyword.arg.as_ref().is_some_and(|name| {
                        name.as_str() == parameter
                            && layout
                                .is_none_or(|layout| !layout.positional_only.contains(parameter))
                    })
                })
            {
                continue;
            }
            if let Some(default) = self.defaults.get(&(name.to_owned(), parameter.clone())) {
                slots.insert(default.index);
            }
        }
    }

    fn worker_positional_count(&self, arguments: &[p::Expr]) -> usize {
        arguments
            .iter()
            .map(|argument| match argument {
                p::Expr::Starred(star) => match self.kind(&star.value) {
                    Ok(Type::Tuple(items)) => items.len(),
                    _ => 1,
                },
                _ => 1,
            })
            .sum()
    }
}

struct WorkerDependencies {
    functions: BTreeSet<String>,
    slots: Vec<(usize, Type, String)>,
}

#[derive(Default)]
struct WorkerNames {
    names: BTreeSet<String>,
    bound: BTreeSet<String>,
    global: BTreeSet<String>,
    calls: Vec<p::ExprCall>,
    attributes: Vec<p::ExprAttribute>,
    modules: BTreeSet<u32>,
    initialization_only: bool,
}

impl Visitor for WorkerNames {
    fn visit_stmt_function_def(&mut self, function: p::StmtFunctionDef) {
        if self.initialization_only {
            for argument in function
                .args
                .posonlyargs
                .into_iter()
                .chain(function.args.args)
                .chain(function.args.kwonlyargs)
            {
                if let Some(default) = argument.default {
                    self.visit_expr(*default);
                }
            }
            for decorator in function.decorator_list {
                self.visit_expr(decorator);
            }
        } else {
            self.generic_visit_stmt_function_def(function);
        }
    }
    fn visit_stmt_async_function_def(&mut self, function: p::StmtAsyncFunctionDef) {
        if self.initialization_only {
            for argument in function
                .args
                .posonlyargs
                .into_iter()
                .chain(function.args.args)
                .chain(function.args.kwonlyargs)
            {
                if let Some(default) = argument.default {
                    self.visit_expr(*default);
                }
            }
        } else {
            self.generic_visit_stmt_async_function_def(function);
        }
    }

    fn visit_expr_name(&mut self, name: p::ExprName) {
        self.names.insert(name.id.to_string());
        if name.ctx == p::ExprContext::Store {
            self.bound.insert(name.id.to_string());
        }
    }
    fn visit_expr_call(&mut self, call: p::ExprCall) {
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_import_module") {
            if let Some(p::Expr::Constant(value)) = call.args.first() {
                if let p::Constant::Int(value) = &value.value {
                    if let Ok(id) = value.to_string().parse() {
                        self.modules.insert(id);
                    }
                }
            }
        }

        if matches!(&*call.func,p::Expr::Name(name) if matches!(name.id.as_str(),"_pyrust_import_value"|"_pyrust_module_get"|"_pyrust_check_import_symbol"))
        {
            if let Some(p::Expr::Constant(value)) = call.args.first() {
                if let p::Constant::Str(source) = &value.value {
                    self.names.insert(source.clone());
                }
            }
        }
        self.calls.push(call.clone());
        self.generic_visit_expr_call(call);
    }
    fn visit_expr_attribute(&mut self, attribute: p::ExprAttribute) {
        self.attributes.push(attribute.clone());
        self.generic_visit_expr_attribute(attribute);
    }
    fn visit_stmt_global(&mut self, declaration: p::StmtGlobal) {
        self.global
            .extend(declaration.names.iter().map(ToString::to_string));
    }
    fn visit_stmt_ann_assign(&mut self, assignment: p::StmtAnnAssign) {
        self.visit_expr(*assignment.target);
        if let Some(value) = assignment.value {
            self.visit_expr(*value);
        }
    }
}

fn move_closure(result_type: Box<r::Ty>, body: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Closure(Box::new(r::Closure {
            binder: r::ClosureBinder::NotPresent,
            capture_clause: r::CaptureBy::Value { move_kw: span },
            constness: r::Const::No,
            coroutine_marker: None,
            movability: r::Movability::Movable,
            fn_decl: Box::new(r::FnDecl {
                inputs: Default::default(),
                output: r::FnRetTy::Ty(result_type),
            }),
            body,
            fn_decl_span: span,
            fn_arg_span: span,
        })),
        span,
    )
}

fn tuple_field(name: &str, index: usize, span: Span) -> Box<r::Expr> {
    let field = rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span);
    b::expr(r::ExprKind::Field(b::name(name, span), field), span)
}
