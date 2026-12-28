use super::{Lowering, Type, b, p, r};
use rustc_span::{DUMMY_SP, Span};
use rustpython_parser::ast::Visitor;
use std::collections::{BTreeMap, BTreeSet};

impl Lowering<'_> {
    pub(super) fn module_epoch_for_symbol(
        &self,
        name: &str,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let owner = self.program.module_initializers.values().find(|module| {
            module.functions.contains(name)
                || module.classes.contains(
                    name.split_once("::")
                        .map(|(owner, _)| owner)
                        .unwrap_or(name),
                )
        });
        owner
            .map(|module| {
                Ok(b::try_expr(
                    b::method(
                        b::try_expr(
                            b::call(
                                "pyrustc_runtime::module_state",
                                vec![b::borrow(self.global_slot(&module.state, span)?, span)],
                                span,
                            ),
                            span,
                        ),
                        "epoch",
                        vec![],
                        span,
                    ),
                    span,
                ))
            })
            .transpose()
    }
    fn module_checked(&self, value: Box<r::Expr>, call: &p::ExprCall) -> Box<r::Expr> {
        let span = self.span(call);
        let offset = self.program.source_offset(call.range.start().into());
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
                    self.program.source[..offset as usize]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1,
                )
            });
        b::try_expr(
            b::call(
                "pyrustc_runtime::at_source",
                vec![
                    value,
                    b::lit_str(&filename, span),
                    b::lit_int(line as i64, span),
                    b::lit_str("<import>", span),
                ],
                span,
            ),
            span,
        )
    }
    pub(super) fn module_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if !matches!(&*call.func,p::Expr::Name(name) if matches!(name.id.as_str(),"_pyrust_import_module"|"_pyrust_export_epoch"|"_pyrust_alias_epoch_guard"|"_pyrust_unbound_epoch"|"_pyrust_module_boundary"|"_pyrust_native_epoch"))
        {
            return Ok(None);
        }
        let span = self.span(call);
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_native_epoch") {
            return Ok(Some(b::call(
                "pyrustc_runtime::ModuleEpoch::permanent",
                vec![],
                span,
            )));
        }
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_module_boundary")
        {
            return Ok(Some(b::unit(span)));
        }
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_unbound_epoch") {
            let arguments = call
                .args
                .iter()
                .map(|argument| self.expression(argument))
                .collect::<Result<Vec<_>, _>>()?;
            let name = arguments
                .first()
                .ok_or("unbound import name missing")?
                .clone();
            let local = arguments
                .get(1)
                .ok_or("unbound import scope missing")?
                .clone();
            return Ok(Some(b::call(
                "pyrustc_runtime::ModuleEpoch::unbound",
                vec![b::borrow(name, span), local],
                span,
            )));
        }
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_alias_epoch_guard")
        {
            let epoch = self.expression(call.args.first().ok_or("alias epoch missing")?)?;
            return Ok(Some(self.module_checked(
                b::method(epoch, "ensure_current", vec![], span),
                call,
            )));
        }
        let Some(p::Expr::Constant(value)) = call.args.first() else {
            return Err(self.error(call, "module identifier must be a literal"));
        };
        let p::Constant::Int(value) = &value.value else {
            return Err(self.error(call, "module identifier must be an integer"));
        };
        let id = value
            .to_string()
            .parse::<u32>()
            .map_err(|_| self.error(call, "invalid module identifier"))?;
        if !self.program.module_initializers.contains_key(&id) {
            return Err(self.error(call, "module initializer is missing"));
        }
        if matches!(&*call.func,p::Expr::Name(name) if name.id.as_str()=="_pyrust_export_epoch") {
            let module = &self.program.module_initializers[&id];
            let state = b::try_expr(
                b::call(
                    "pyrustc_runtime::module_state",
                    vec![b::borrow(self.global_slot(&module.state, span)?, span)],
                    span,
                ),
                span,
            );
            return Ok(Some(b::try_expr(
                b::method(state, "epoch", vec![], span),
                span,
            )));
        }
        let initialized = b::call(
            &format!("py_init_module_{id}"),
            vec![b::borrow(b::name("py_ctx", span), span)],
            span,
        );
        Ok(Some(self.module_checked(initialized, call)))
    }
    pub(super) fn module_entry_statements(&mut self) -> Result<Option<Vec<r::Stmt>>, String> {
        let Some(entry) = self.program.entry_module else {
            return Ok(None);
        };
        let span = DUMMY_SP;
        let mut body = Vec::new();
        // Origin states exist before a worker can attempt first import.
        for module in self.program.module_initializers.values() {
            body.push(b::stmt(
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::module_state",
                        vec![b::borrow(self.global_slot(&module.state, span)?, span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        // Callable caches are per-thread metadata. Definition flags/defaults still execute at source def.
        for function in super::module_function_definitions(&self.program.body) {
            body.extend(self.define_local_named_function(&function)?);
        }
        body.push(b::stmt(
            b::try_expr(
                b::call(
                    &format!("py_init_module_{entry}"),
                    vec![b::borrow(b::name("py_ctx", span), span)],
                    span,
                ),
                span,
            ),
            span,
        ));
        Ok(Some(body))
    }
    pub(super) fn module_effect_slots(
        &self,
        id: u32,
    ) -> Result<Vec<(usize, Type, String)>, String> {
        let module = self
            .program
            .module_initializers
            .get(&id)
            .ok_or("module initializer is missing")?;
        let mut slots = BTreeMap::new();
        for name in module.globals.iter().chain(std::iter::once(&module.state)) {
            if let Some(index) = self
                .program
                .globals
                .keys()
                .position(|candidate| candidate == name)
            {
                slots.insert(index, (self.program.globals[name].clone(), name.clone()));
            }
        }
        for function in &module.functions {
            if let Some(index) = self.function_flags.get(function) {
                slots.insert(*index, (Type::Bool, format!("definition of {function}")));
            }
            for ((owner, _), default) in &self.defaults {
                if owner == function {
                    slots.insert(
                        default.index,
                        (default.ty.clone(), format!("default of {function}")),
                    );
                }
            }
        }
        for (index, ty, label) in self.module_class_slots(&module.classes) {
            slots.insert(index, (ty, label));
        }
        let mut finder = InitializerNames {
            initialization_only: true,
            ..InitializerNames::default()
        };
        for statement in &module.body {
            finder.visit_stmt(statement.clone());
        }
        let mut pending = finder.names.clone();
        let mut visited = BTreeSet::new();
        loop {
            for name in &finder.names {
                if let Some(index) = self
                    .program
                    .globals
                    .keys()
                    .position(|candidate| candidate == name)
                {
                    slots.insert(index, (self.program.globals[name].clone(), name.clone()));
                }
                if let Some(index) = self.function_flags.get(name) {
                    slots.insert(*index, (Type::Bool, format!("definition of {name}")));
                }
                if let Some(info) = self.program.exception_classes.get(name) {
                    if let Some(index) = self
                        .program
                        .globals
                        .keys()
                        .position(|candidate| candidate == &info.flag)
                    {
                        slots.insert(index, (Type::Bool, info.flag.clone()));
                    }
                }
                if self.program.classes.contains_key(name) {
                    for (index, ty, label) in self.class_worker_slots(name) {
                        slots.insert(index, (ty, label));
                    }
                }
            }
            for call in &finder.calls {
                if let p::Expr::Attribute(attribute) = &*call.func {
                    if let Ok(Type::Class(base) | Type::ClassObject(base)) =
                        self.kind(&attribute.value)
                    {
                        for class in self
                            .program
                            .classes
                            .values()
                            .filter(|class| class.mro.contains(&base))
                        {
                            if let Some(method) = class.methods.get(attribute.attr.as_str()) {
                                pending.insert(format!("{}::{}", method.owner, method.name));
                            }
                            for (index, ty, label) in self.class_worker_slots(&class.name) {
                                slots.insert(index, (ty, label));
                            }
                        }
                    }
                }
            }
            let Some(name) = pending
                .iter()
                .find(|name| !visited.contains(*name))
                .cloned()
            else {
                break;
            };
            visited.insert(name.clone());
            let definition = if let Some((owner, method)) = name.split_once("::") {
                self.program
                    .classes
                    .get(owner)
                    .and_then(|class| class.own_methods.get(method))
                    .map(|method| method.definition.clone())
            } else {
                super::module_function_definitions(&self.program.body)
                    .into_iter()
                    .find(|definition| definition.name.as_str() == name)
            };
            finder = InitializerNames::default();
            if let Some(definition) = definition {
                for ((owner, _), default) in &self.defaults {
                    if owner == &name {
                        slots.insert(
                            default.index,
                            (default.ty.clone(), format!("default of {name}")),
                        );
                    }
                }
                if let Some(owner) = self.program.module_initializers.values().find(|module| {
                    module.functions.contains(&name)
                        || name
                            .split_once("::")
                            .is_some_and(|(class, _)| module.classes.contains(class))
                }) {
                    let index = self
                        .program
                        .globals
                        .keys()
                        .position(|candidate| candidate == &owner.state)
                        .unwrap();
                    slots.insert(index, (Type::ModuleState, owner.state.clone()));
                }
                for statement in definition.body {
                    finder.visit_stmt(statement);
                }
                pending.extend(finder.names.iter().cloned());
            }
        }
        Ok(slots
            .into_iter()
            .map(|(index, (ty, label))| (index, ty, label))
            .collect())
    }
    pub(super) fn module_initializer_items(&mut self) -> Result<Vec<Box<r::Item>>, String> {
        let mut items = Vec::new();
        for (id, module) in &self.program.module_initializers.clone() {
            self.variables.clear();
            self.protected_locals.clear();
            self.cells.clear();
            self.owned_lists.clear();
            self.owned_maps.clear();
            self.nonnegative_subscripts.clear();
            self.captured_cells.clear();
            self.capture_graph = None;
            self.capture_parameters.clear();
            self.closure_frame = None;
            self.entry_scope = true;
            self.return_type = Type::None;
            self.generator_types = None;
            self.loops.clear();
            self.protected_loop_depths.clear();
            let span = module
                .body
                .first()
                .map(|statement| self.span(statement))
                .unwrap_or(DUMMY_SP);
            let effects = self.module_effect_slots(*id)?;
            let thread_affine = effects
                .iter()
                .any(|(_, ty, _)| !ty.is_thread_safe_in(&self.program.classes));
            let mut user = self.statements(&module.body)?;
            user.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(b::call("Ok", vec![b::unit(span)], span)),
                span,
            });
            let mut reset = Vec::new();
            let mut owned = module
                .globals
                .iter()
                .filter_map(|name| {
                    self.program
                        .globals
                        .keys()
                        .position(|candidate| candidate == name)
                })
                .collect::<BTreeSet<_>>();
            for function in &module.functions {
                if let Some(index) = self.function_flags.get(function) {
                    owned.insert(*index);
                }
                for ((owner, _), default) in &self.defaults {
                    if owner == function {
                        owned.insert(default.index);
                    }
                }
            }
            owned.extend(
                self.module_class_slots(&module.classes)
                    .into_iter()
                    .map(|(index, _, _)| index),
            );
            for (index, _, _) in effects {
                if !owned.contains(&index) {
                    continue;
                }
                reset.push(b::stmt(
                    b::try_expr(
                        b::method(self.context_slot(index, span), "clear", vec![], span),
                        span,
                    ),
                    span,
                ));
            }
            reset.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(b::call("Ok", vec![b::unit(span)], span)),
                span,
            });
            let closure = |body| {
                b::expr(
                    r::ExprKind::Closure(Box::new(r::Closure {
                        binder: r::ClosureBinder::NotPresent,
                        capture_clause: r::CaptureBy::Ref,
                        constness: r::Const::No,
                        coroutine_marker: None,
                        movability: r::Movability::Movable,
                        fn_decl: Box::new(r::FnDecl {
                            inputs: Default::default(),
                            output: r::FnRetTy::Ty(self.result_type(&Type::None, span).unwrap()),
                        }),
                        body: b::block_expr(body, None, span),
                        fn_decl_span: span,
                        fn_arg_span: span,
                    })),
                    span,
                )
            };
            let state = b::try_expr(
                b::call(
                    "pyrustc_runtime::module_state",
                    vec![b::borrow(self.global_slot(&module.state, span)?, span)],
                    span,
                ),
                span,
            );
            let result = b::call(
                "pyrustc_runtime::initialize_module_checked",
                vec![
                    b::borrow(state, span),
                    b::lit_bool(thread_affine, span),
                    closure(user),
                    closure(reset),
                ],
                span,
            );
            let body = vec![r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(result),
                span,
            }];
            let ctx = Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Ref(None, self.context_type(span)?, r::Mutability::Not),
                span,
            });
            items.push(b::function(
                &format!("py_init_module_{id}"),
                vec![("py_ctx".into(), ctx)],
                self.result_type(&Type::None, span)?,
                b::block(body, span),
                span,
            ));
        }
        Ok(items)
    }
}

#[derive(Default)]
struct InitializerNames {
    names: BTreeSet<String>,
    calls: Vec<p::ExprCall>,
    initialization_only: bool,
}
impl Visitor for InitializerNames {
    fn visit_expr_name(&mut self, name: p::ExprName) {
        self.names.insert(name.id.to_string());
    }
    fn visit_expr_call(&mut self, call: p::ExprCall) {
        if matches!(&*call.func,p::Expr::Name(name) if matches!(name.id.as_str(),"_pyrust_import_value"|"_pyrust_module_get"|"_pyrust_check_import_symbol"))
        {
            if let Some(p::Expr::Constant(value)) = call.args.first() {
                if let p::Constant::Str(name) = &value.value {
                    self.names.insert(name.clone());
                }
            }
        }
        self.calls.push(call.clone());
        self.generic_visit_expr_call(call);
    }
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
}
