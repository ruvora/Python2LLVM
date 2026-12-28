//! Classes, lexical private names, descriptors and definition-time decorators.
use super::*;
use rustpython_ast::Visitor;

impl CompatProgram {
    pub(super) fn validate_class(&self, node: &p::StmtClassDef) -> Result<(), String> {
        self.validate_type_parameters(node)?;
        for expression in node.decorator_list.iter().chain(&node.bases) {
            self.validate_expr(expression)?;
        }
        if !node.type_params.is_empty() {
            for base in &node.bases {
                self.validate_annotation_syntax(base)?;
            }
        }
        let mut keywords = BTreeSet::new();
        for keyword in &node.keywords {
            let name = keyword.arg.as_ref().ok_or_else(|| {
                self.diagnostic(
                    &keyword.value,
                    "class keyword mapping expansion is not supported yet",
                )
            })?;
            if !keywords.insert(name.as_str()) {
                return Err(self.diagnostic(&keyword.value, "duplicate class keyword argument"));
            }
            self.validate_expr(&keyword.value)?;
            if !node.type_params.is_empty() {
                self.validate_annotation_syntax(&keyword.value)?;
            }
        }
        let class_scope = Scope {
            class_name: Some(node.name.to_string()),
            ..Default::default()
        };
        fn parameter_names(body: &[p::Stmt], output: &mut Vec<p::StmtFunctionDef>) {
            for statement in body {
                match statement {
                    p::Stmt::FunctionDef(node) => output.push(node.clone()),
                    p::Stmt::AsyncFunctionDef(node) => output.push(asyncs::async_function(node)),
                    p::Stmt::If(node) => {
                        parameter_names(&node.body, output);
                        parameter_names(&node.orelse, output);
                    }
                    p::Stmt::For(node) => {
                        parameter_names(&node.body, output);
                        parameter_names(&node.orelse, output);
                    }
                    p::Stmt::While(node) => {
                        parameter_names(&node.body, output);
                        parameter_names(&node.orelse, output);
                    }
                    p::Stmt::Try(node) => {
                        parameter_names(&node.body, output);
                        parameter_names(&node.orelse, output);
                        parameter_names(&node.finalbody, output);
                        for handler in &node.handlers {
                            let p::ExceptHandler::ExceptHandler(handler) = handler;
                            parameter_names(&handler.body, output);
                        }
                    }
                    p::Stmt::TryStar(node) => {
                        parameter_names(&node.body, output);
                        parameter_names(&node.orelse, output);
                        parameter_names(&node.finalbody, output);
                        for handler in &node.handlers {
                            let p::ExceptHandler::ExceptHandler(handler) = handler;
                            parameter_names(&handler.body, output);
                        }
                    }
                    p::Stmt::With(node) => parameter_names(&node.body, output),
                    p::Stmt::Match(node) => {
                        for case in &node.cases {
                            parameter_names(&case.body, output);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut methods = Vec::new();
        parameter_names(&node.body, &mut methods);
        for method in methods {
            let mut names = BTreeSet::new();
            for parameter in method
                .args
                .posonlyargs
                .iter()
                .chain(&method.args.args)
                .chain(&method.args.kwonlyargs)
                .map(|argument| &argument.def)
                .chain(
                    [&method.args.vararg, &method.args.kwarg]
                        .into_iter()
                        .flatten()
                        .map(|argument| &**argument),
                )
            {
                if !names.insert(class_scope.mangle(parameter.arg.as_str())) {
                    return Err(self.diagnostic(
                        parameter,
                        "duplicate parameter after class private-name mangling",
                    ));
                }
            }
        }
        struct StarImports {
            statement: Option<p::StmtImportFrom>,
        }
        impl Visitor for StarImports {
            walk_match_cases!();
            fn visit_stmt_import_from(&mut self, node: p::StmtImportFrom) {
                if node.names.iter().any(|alias| alias.name.as_str() == "*") {
                    self.statement.get_or_insert(node);
                }
            }
        }
        let mut imports = StarImports { statement: None };
        for statement in &node.body {
            imports.visit_stmt(statement.clone());
        }
        if let Some(import) = imports.statement {
            return Err(self.diagnostic(&import, "star imports are only allowed at module scope"));
        }
        self.validate_suite(&node.body, false, true)
    }
}

impl Generator {
    pub(super) fn evaluated_decorators(
        &mut self,
        decorators: &[p::Expr],
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
    ) -> Result<Vec<String>, String> {
        decorators
            .iter()
            .map(|decorator| {
                let value = self.expression(decorator, scope)?;
                Ok(self.rooted(value, statements, self.span(decorator)))
            })
            .collect()
    }
    fn invoke_value(
        &mut self,
        callee: Box<r::Expr>,
        values: Vec<Box<r::Expr>>,
        span: Span,
    ) -> Box<r::Expr> {
        let arguments = structure(
            "CallArgs",
            vec![(
                "arguments",
                vector(
                    values
                        .into_iter()
                        .map(|value| b::call(&path("Argument::Positional"), vec![value], span))
                        .collect(),
                    span,
                ),
            )],
            span,
        );
        let handle = b::try_expr(
            b::method(
                b::method(callee, "object", vec![], span),
                "ok_or",
                vec![b::call(
                    &path("RuntimeError::TypeError"),
                    vec![text("decorator is not callable", span)],
                    span,
                )],
                span,
            ),
            span,
        );
        let returned = self.temporary();
        b::block_expr(
            vec![b::binding(
                &returned,
                None,
                Some(b::try_expr(
                    b::method(b::name("heap", span), "call", vec![handle, arguments], span),
                    span,
                )),
                span,
            )],
            Some(b::try_expr(
                b::method(b::name(&returned, span), "get", vec![], span),
                span,
            )),
            span,
        )
    }
    pub(super) fn decorated_value(
        &mut self,
        value: Box<r::Expr>,
        decorators: Vec<String>,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> Box<r::Expr> {
        let mut current = self.rooted(value, statements, span);
        for decorator in decorators.into_iter().rev() {
            let call = self.invoke_value(
                b::method(b::name(&decorator, span), "clone", vec![], span),
                vec![b::method(b::name(&current, span), "clone", vec![], span)],
                span,
            );
            current = self.rooted(call, statements, span);
        }
        b::name(&current, span)
    }
    fn class_scope(&self, node: &p::StmtClassDef, parent: &Scope) -> Scope {
        closures::resolved_class(node, parent).expect("class lexical scopes were validated")
    }
    pub(super) fn definition_items(
        &mut self,
        body: &[p::Stmt],
        scope: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        self.lambda_items(body, scope, items)?;
        for statement in body {
            match statement {
                p::Stmt::AsyncFunctionDef(node) => {
                    if !node.type_params.is_empty() {
                        self.generic_function_items(
                            &asyncs::async_function(node),
                            scope,
                            items,
                            "async",
                        )?;
                    } else {
                        self.async_items(node, scope, items)?;
                    }
                }
                p::Stmt::FunctionDef(node) => {
                    if !node.type_params.is_empty() {
                        self.generic_function_items(
                            node,
                            scope,
                            items,
                            suspension_analysis::sync_factory_kind(node),
                        )?;
                        continue;
                    }
                    items.push(self.function(node, scope)?);
                    if suspension_analysis::sync_factory_kind(node) == "generator" {
                        items.push(self.resumable_body(node, scope, "generator")?);
                    }
                    self.annotation_items(node, scope, items)?;
                    let child = self.function_scope(node, scope);
                    self.definition_items(&node.body, &child, items)?;
                }
                p::Stmt::TypeAlias(node) => self.type_alias_items(node, scope, items)?,
                p::Stmt::ClassDef(node) => {
                    if !node.type_params.is_empty() {
                        self.generic_class_items(node, scope, items)?;
                        continue;
                    }
                    let class_scope = self.class_scope(node, scope);
                    self.owner_annotation_items(&node.body, node.range, &class_scope, items)?;
                    items.push(self.class_body(node, &class_scope)?);
                    self.definition_items(&node.body, &class_scope, items)?;
                }
                p::Stmt::If(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                }
                p::Stmt::For(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                }
                p::Stmt::AsyncFor(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                }
                p::Stmt::While(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                }
                p::Stmt::Try(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                    self.definition_items(&node.finalbody, scope, items)?;
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        self.definition_items(&handler.body, scope, items)?;
                    }
                }
                p::Stmt::TryStar(node) => {
                    self.definition_items(&node.body, scope, items)?;
                    self.definition_items(&node.orelse, scope, items)?;
                    self.definition_items(&node.finalbody, scope, items)?;
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        self.definition_items(&handler.body, scope, items)?;
                    }
                }
                p::Stmt::With(node) => self.definition_items(&node.body, scope, items)?,
                p::Stmt::Match(node) => {
                    for case in &node.cases {
                        self.definition_items(&case.body, scope, items)?;
                    }
                }
                p::Stmt::AsyncWith(node) => self.definition_items(&node.body, scope, items)?,
                _ => {}
            }
        }
        Ok(())
    }
    pub(super) fn class_definition(
        &mut self,
        node: &p::StmtClassDef,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        if !node.type_params.is_empty() {
            return self.generic_class_definition(node, scope);
        }
        let (mut statements, value) = self.class_value(node, scope)?;
        statements.push(self.store(node.name.as_str(), value, scope, self.span(node)));
        Ok(statements)
    }
    pub(super) fn class_value(
        &mut self,
        node: &p::StmtClassDef,
        scope: &Scope,
    ) -> Result<(Vec<r::Stmt>, Box<r::Expr>), String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let decorators = self.evaluated_decorators(&node.decorator_list, scope, &mut statements)?;
        let mut bases = Vec::new();
        for base in &node.bases {
            let value = self.expression(base, scope)?;
            bases.push(self.rooted(value, &mut statements, self.span(base)));
        }
        let mut keywords = Vec::new();
        let mut metaclass = None;
        for keyword in &node.keywords {
            let value = self.expression(&keyword.value, scope)?;
            let value = self.rooted(value, &mut statements, self.span(&keyword.value));
            if keyword.arg.as_ref().unwrap().as_str() == "metaclass" {
                metaclass = Some(value);
            } else {
                keywords.push((keyword.arg.as_ref().unwrap().to_string(), value));
            }
        }
        let object_handle = |name: &str, reason: &str| {
            b::try_expr(
                b::method(
                    b::method(b::name(name, span), "object", vec![], span),
                    "ok_or",
                    vec![b::call(
                        &path("RuntimeError::TypeError"),
                        vec![text(reason, span)],
                        span,
                    )],
                    span,
                ),
                span,
            )
        };
        let specification = structure(
            "ClassSpec",
            vec![
                ("name", text(node.name.as_str(), span)),
                ("module", self.metadata_module(span)),
                (
                    "bases",
                    vector(
                        bases
                            .iter()
                            .map(|name| object_handle(name, "class base must be a native type"))
                            .collect(),
                        span,
                    ),
                ),
                (
                    "metaclass",
                    metaclass.map_or_else(
                        || b::name("None", span),
                        |name| {
                            b::call(
                                "Some",
                                vec![object_handle(&name, "metaclass must be a native type")],
                                span,
                            )
                        },
                    ),
                ),
                (
                    "keywords",
                    vector(
                        keywords
                            .into_iter()
                            .map(|(name, value)| {
                                b::expr(
                                    r::ExprKind::Tup(
                                        vec![text(&name, span), b::name(&value, span)].into(),
                                    ),
                                    span,
                                )
                            })
                            .collect(),
                        span,
                    ),
                ),
            ],
            span,
        );
        let metadata = structure(
            "FunctionMetadata",
            vec![
                ("name", text(node.name.as_str(), span)),
                ("qualname", text(&scope.qualify(node.name.as_str()), span)),
                ("module", self.metadata_module(span)),
                (
                    "signature",
                    structure(
                        "Signature",
                        vec![
                            (
                                "parameters",
                                vector(
                                    vec![b::call(
                                        &path("Parameter::required"),
                                        vec![
                                            b::lit_str("namespace", span),
                                            b::name(&path("ParameterKind::PositionalOnly"), span),
                                        ],
                                        span,
                                    )],
                                    span,
                                ),
                            ),
                            ("varargs", b::name("None", span)),
                            ("varkw", b::name("None", span)),
                        ],
                        span,
                    ),
                ),
                ("annotations", vector(vec![], span)),
                ("wrapped", b::name("None", span)),
            ],
            span,
        );
        let class_scope = self.class_scope(node, scope);
        let (environment, closure) =
            self.environment_creation(&class_scope.freevars, scope, &mut statements, span);
        let callback = structure(
            "NativeFunction",
            vec![
                (
                    "code",
                    b::name(&self.symbol("class_body", u32::from(node.start())), span),
                ),
                ("environment", environment),
                ("metadata", metadata),
            ],
            span,
        );
        let callback_value = object(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_function",
                    vec![callback, b::name("globals", span), closure],
                    span,
                ),
                span,
            ),
            span,
        );
        let callback_name = self.rooted(callback_value, &mut statements, span);
        let returned = self.temporary();
        statements.push(b::binding(
            &returned,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "build_source_class",
                    vec![
                        specification,
                        object_handle(&callback_name, "classbody callback must be callable"),
                    ],
                    span,
                ),
                span,
            )),
            span,
        ));
        let value = b::try_expr(
            b::method(b::name(&returned, span), "get", vec![], span),
            span,
        );
        let value = self.decorated_value(value, decorators, &mut statements, span);
        Ok((statements, value))
    }
    fn class_body(
        &mut self,
        node: &p::StmtClassDef,
        scope: &Scope,
    ) -> Result<Box<r::Item>, String> {
        let span = self.span(node);
        let argument = b::method(
            b::method(
                b::name("arguments", span),
                "get",
                vec![b::lit_str("namespace", span)],
                span,
            ),
            "expect",
            vec![b::lit_str("bound class namespace", span)],
            span,
        );
        let namespace = b::try_expr(
            b::method(
                b::method(argument, "object", vec![], span),
                "ok_or",
                vec![b::call(
                    &path("RuntimeError::TypeError"),
                    vec![text("class namespace must be a native mapping", span)],
                    span,
                )],
                span,
            ),
            span,
        );
        let mut body = vec![
            b::binding(
                "globals",
                None,
                Some(b::method(
                    b::name("environment", span),
                    "expect",
                    vec![b::lit_str("compiled class module environment", span)],
                    span,
                )),
                span,
            ),
            b::binding("namespace", None, Some(namespace), span),
        ];
        if !scope.freevars.is_empty() {
            body[0] = b::binding(
                "closure_parts",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "closure_parts",
                        vec![b::method(
                            b::name("environment", span),
                            "expect",
                            vec![b::lit_str("compiled class closure environment", span)],
                            span,
                        )],
                        span,
                    ),
                    span,
                )),
                span,
            );
            body.insert(
                1,
                b::binding(
                    "globals",
                    None,
                    Some(field(b::name("closure_parts", span), "0", span)),
                    span,
                ),
            );
        }
        if !scope.cellvars.is_empty() || !scope.freevars.is_empty() {
            body.push(b::binding(
                "locals",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_storage",
                        vec![vector(
                            scope.cellvars.iter().map(|name| text(name, span)).collect(),
                            span,
                        )],
                        span,
                    ),
                    span,
                )),
                span,
            ));
        }
        if !scope.freevars.is_empty() {
            body.push(b::binding(
                "closure_cells",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "tuple_items",
                        vec![field(b::name("closure_parts", span), "1", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            for (index, name) in scope.freevars.iter().enumerate() {
                let index = b::expr(
                    r::ExprKind::Cast(
                        b::lit_int(index as i64, span),
                        b::ty_path("usize", vec![], span),
                    ),
                    span,
                );
                let value = b::expr(
                    r::ExprKind::Index(b::name("closure_cells", span), index, span),
                    span,
                );
                let handle = b::method(
                    b::method(value, "object", vec![], span),
                    "expect",
                    vec![b::lit_str("validated class closure cell", span)],
                    span,
                );
                body.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "locals_bind_free_cell",
                            vec![b::name("locals", span), b::lit_str(name, span), handle],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        if scope.cellvars.contains("__classdict__") {
            let cell = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "locals_cell",
                    vec![b::name("locals", span), b::lit_str("__classdict__", span)],
                    span,
                ),
                span,
            );
            body.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "cell_set",
                        vec![
                            cell,
                            b::call("Some", vec![object(b::name("namespace", span), span)], span),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        self.initialize_annotation_state(scope, &mut body, span);
        let module = self.load(
            "__name__",
            &Scope {
                class_body: true,
                ..Default::default()
            },
            span,
        );
        body.push(self.class_namespace_store("__module__", module, span));
        body.push(self.class_namespace_store(
            "__qualname__",
            b::call(
                &path("Value::from"),
                vec![b::lit_str(&scope.qualname, span)],
                span,
            ),
            span,
        ));
        if node
            .body
            .iter()
            .any(type_parameters::is_type_params_binding)
        {
            body.push(self.class_namespace_store(
                "__type_params__",
                self.load(".type_params", scope, span),
                span,
            ));
        }
        let doc = match node.body.first() {
            Some(p::Stmt::Expr(p::StmtExpr { value, .. }))
                if matches!(
                    &**value,
                    p::Expr::Constant(p::ExprConstant {
                        value: p::Constant::Str(_),
                        ..
                    })
                ) =>
            {
                Some(self.expression(value, scope)?)
            }
            _ => None,
        };
        if let Some(doc) = doc {
            body.push(self.class_namespace_store("__doc__", doc, span));
        }
        body.push(self.frame_entry(
            self.class_code(node, scope),
            u32::from(node.start()),
            scope,
            span,
        ));
        let source_body = node
            .body
            .iter()
            .filter(|statement| !type_parameters::is_type_params_binding(statement))
            .cloned()
            .collect::<Vec<_>>();
        body.extend(self.statements(&source_body, scope)?);
        self.install_owner_annotations(&node.body, node.range, scope, &mut body)?;
        if scope.cellvars.contains("__classdict__") {
            let cell = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "locals_cell",
                    vec![b::name("locals", span), b::lit_str("__classdict__", span)],
                    span,
                ),
                span,
            );
            body.push(self.class_namespace_store("__classdictcell__", object(cell, span), span));
        }
        let returned = if scope.cellvars.contains("__class__") {
            body.push(b::binding(
                "class_cell",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_cell",
                        vec![b::name("locals", span), b::lit_str("__class__", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            body.push(self.class_namespace_store(
                "__classcell__",
                object(b::name("class_cell", span), span),
                span,
            ));
            object(b::name("class_cell", span), span)
        } else {
            none(span)
        };
        body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(result(returned, span)),
        });
        let heap_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&path("Heap"), vec![], span),
                r::Mutability::Mut,
            ),
        });
        Ok(b::function(
            &self.symbol("class_body", u32::from(node.start())),
            vec![
                ("heap".into(), heap_type),
                (
                    "environment".into(),
                    b::ty_path(
                        "Option",
                        vec![b::ty_path(&path("ObjectHandle"), vec![], span)],
                        span,
                    ),
                ),
                (
                    "arguments".into(),
                    b::ty_path(&path("BoundCall"), vec![], span),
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
    pub(super) fn class_namespace_store(
        &self,
        name: &str,
        value: Box<r::Expr>,
        span: Span,
    ) -> r::Stmt {
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "class_namespace_store",
                    vec![
                        b::name("namespace", span),
                        b::lit_str(name, span),
                        value,
                    ],
                    span,
                ),
                span,
            ),
            span,
        )
    }
}
