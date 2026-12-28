//! Static source code metadata and live locations for actual native callbacks.
use super::*;
use rustpython_ast::Visitor;

impl Generator {
    fn source_line(&self, offset: u32) -> u32 {
        self.line_starts.partition_point(|start| *start <= offset) as u32
    }
    pub(super) fn rust_offset(&self, offset: u32) -> u32 {
        offset
            .saturating_sub(
                self.crlf_positions
                    .partition_point(|position| *position < offset) as u32,
            )
            .saturating_sub(self.bom_len.min(offset))
    }
    pub(super) fn full_span(&self) -> Span {
        Span::with_root_ctxt(
            self.base,
            self.base + BytePos(self.rust_offset(self.source.len() as u32)),
        )
    }
    pub(super) fn frame_line(&self, node: &impl Ranged) -> r::Stmt {
        let span = self.span(node);
        let offset = u32::from(node.start());
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "set_frame_line",
                    vec![
                        unsigned(self.source_line(offset), span),
                        unsigned(offset, span),
                    ],
                    span,
                ),
                span,
            ),
            span,
        )
    }
    pub(super) fn function_scope(&self, node: &p::StmtFunctionDef, parent: &Scope) -> Scope {
        self.resolved_function_scope(node, parent)
    }
    fn metadata(
        &self,
        native_key: &str,
        name: &str,
        qualname: &str,
        first: u32,
        counts: [usize; 3],
        flags: u32,
        varnames: Vec<String>,
        cellvars: Vec<String>,
        freevars: Vec<String>,
        span: Span,
    ) -> Box<r::Expr> {
        structure(
            "NativeCodeMetadata",
            vec![
                ("native_key", text(native_key, span)),
                ("filename", text(&self.filename, span)),
                ("name", text(name, span)),
                ("qualname", text(qualname, span)),
                ("first_lineno", unsigned(self.source_line(first), span)),
                ("argcount", unsigned(counts[0] as u32, span)),
                ("posonlyargcount", unsigned(counts[1] as u32, span)),
                ("kwonlyargcount", unsigned(counts[2] as u32, span)),
                ("flags", unsigned(flags, span)),
                (
                    "varnames",
                    vector(varnames.iter().map(|name| text(name, span)).collect(), span),
                ),
                (
                    "cellvars",
                    vector(cellvars.iter().map(|name| text(name, span)).collect(), span),
                ),
                (
                    "freevars",
                    vector(freevars.iter().map(|name| text(name, span)).collect(), span),
                ),
            ],
            span,
        )
    }
    pub(super) fn function_code_with_kind(
        &self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        kind: &str,
    ) -> Box<r::Expr> {
        let span = self.span(node);
        let kind = if kind == "async"
            && suspension_analysis::body_suspension(&node.body)
                .first_yield
                .is_some()
        {
            "asyncgen"
        } else {
            kind
        };
        let scope = self.function_scope(node, parent);
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for name in node
            .args
            .posonlyargs
            .iter()
            .chain(&node.args.args)
            .chain(&node.args.kwonlyargs)
            .map(|argument| argument.def.arg.as_str())
            .chain(
                [&node.args.vararg, &node.args.kwarg]
                    .into_iter()
                    .flatten()
                    .map(|argument| argument.arg.as_str()),
            )
        {
            let name = scope.mangle(name);
            if seen.insert(name.clone()) {
                order.push(name);
            }
        }
        struct Names<'a> {
            scope: &'a Scope,
            order: &'a mut Vec<String>,
            seen: &'a mut BTreeSet<String>,
        }
        impl Names<'_> {
            fn add(&mut self, name: &str) {
                if self.scope.locals.contains(&self.scope.mangle(name))
                    && !self.scope.cellvars.contains(&self.scope.mangle(name))
                {
                    let name = self.scope.mangle(name);
                    if self.seen.insert(name.clone()) {
                        self.order.push(name);
                    }
                }
            }
            fn comprehension(&mut self, generators: Vec<p::Comprehension>, values: Vec<p::Expr>) {
                for generator in generators {
                    self.visit_expr(generator.iter);
                    self.comprehension_target(&generator.target);
                    for filter in generator.ifs {
                        self.visit_expr(filter);
                    }
                }
                for value in values {
                    self.visit_expr(value);
                }
            }
            fn comprehension_target(&mut self, target: &p::Expr) {
                match target {
                    p::Expr::Name(node) => {
                        let name = self.scope.mangle(node.id.as_str());
                        if self.seen.insert(name.clone()) {
                            self.order.push(name);
                        }
                    }
                    p::Expr::Tuple(node) => {
                        for target in &node.elts {
                            self.comprehension_target(target);
                        }
                    }
                    p::Expr::List(node) => {
                        for target in &node.elts {
                            self.comprehension_target(target);
                        }
                    }
                    p::Expr::Starred(node) => self.comprehension_target(&node.value),
                    _ => {}
                }
            }
        }
        impl Visitor for Names<'_> {
            walk_match_cases!();
            fn visit_pattern_match_star(&mut self, node: p::PatternMatchStar) {
                if let Some(name) = node.name {
                    self.add(name.as_str());
                }
            }
            fn visit_pattern_match_mapping(&mut self, node: p::PatternMatchMapping) {
                for key in node.keys {
                    self.visit_expr(key);
                }
                for pattern in node.patterns {
                    self.visit_pattern(pattern);
                }
                if let Some(name) = node.rest {
                    self.add(name.as_str());
                }
            }
            fn visit_pattern_match_as(&mut self, node: p::PatternMatchAs) {
                if let Some(pattern) = node.pattern {
                    self.visit_pattern(*pattern);
                }
                if let Some(name) = node.name {
                    self.add(name.as_str());
                }
            }
            fn visit_stmt_async_for(&mut self, node: p::StmtAsyncFor) {
                self.visit_stmt_for(asyncs::async_for(&node));
            }
            fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
                self.visit_stmt_function_def(asyncs::async_function(&node));
            }
            fn visit_expr_list_comp(&mut self, node: p::ExprListComp) {
                self.comprehension(node.generators, vec![*node.elt]);
            }
            fn visit_expr_set_comp(&mut self, node: p::ExprSetComp) {
                self.comprehension(node.generators, vec![*node.elt]);
            }
            fn visit_expr_dict_comp(&mut self, node: p::ExprDictComp) {
                self.comprehension(node.generators, vec![*node.key, *node.value]);
            }
            fn visit_expr_named_expr(&mut self, node: p::ExprNamedExpr) {
                self.visit_expr(*node.value);
                self.visit_expr(*node.target);
            }
            fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
                if let Some(generator) = node.generators.first() {
                    self.visit_expr(generator.iter.clone());
                }
            }
            fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
                if let Some(value) = node.value {
                    self.visit_expr(*value);
                    self.visit_expr(*node.target);
                } else if !matches!(&*node.target, p::Expr::Name(_)) {
                    self.visit_expr(*node.target);
                }
            }
            fn visit_keyword(&mut self, node: p::Keyword) {
                self.visit_expr(node.value);
            }
            fn visit_withitem(&mut self, node: p::WithItem) {
                self.visit_expr(node.context_expr);
                if let Some(target) = node.optional_vars {
                    self.visit_expr(*target);
                }
            }
            fn visit_stmt_assign(&mut self, node: p::StmtAssign) {
                self.visit_expr(*node.value);
                for target in node.targets {
                    self.visit_expr(target);
                }
            }
            fn visit_stmt_for(&mut self, node: p::StmtFor) {
                self.visit_expr(*node.iter);
                self.visit_expr(*node.target);
                for statement in node.body.into_iter().chain(node.orelse) {
                    self.visit_stmt(statement);
                }
            }
            fn visit_expr_dict(&mut self, node: p::ExprDict) {
                for (key, value) in node.keys.into_iter().zip(node.values) {
                    if let Some(key) = key {
                        self.visit_expr(key);
                    }
                    self.visit_expr(value);
                }
            }
            fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
                for argument in node
                    .args
                    .posonlyargs
                    .into_iter()
                    .chain(node.args.args)
                    .chain(node.args.kwonlyargs)
                {
                    if let Some(value) = argument.default {
                        self.visit_expr(*value);
                    }
                }
            }
            fn visit_expr_name(&mut self, node: p::ExprName) {
                self.add(node.id.as_str());
            }
            fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
                for decorator in node.decorator_list {
                    self.visit_expr(decorator);
                }
                for argument in node
                    .args
                    .posonlyargs
                    .into_iter()
                    .chain(node.args.args)
                    .chain(node.args.kwonlyargs)
                {
                    if let Some(value) = argument.default {
                        self.visit_expr(*value);
                    }
                }
                self.add(node.name.as_str());
            }
            fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
                for value in node.decorator_list.into_iter().chain(node.bases) {
                    self.visit_expr(value);
                }
                for keyword in node.keywords {
                    self.visit_expr(keyword.value);
                }
                self.add(node.name.as_str());
            }
            fn visit_stmt_type_alias(&mut self, node: p::StmtTypeAlias) {
                self.add(type_parameters::alias_name(&node));
            }
            fn visit_stmt_import(&mut self, node: p::StmtImport) {
                for alias in node.names {
                    self.add(alias.asname.as_ref().map_or_else(
                        || alias.name.split('.').next().unwrap(),
                        |name| name.as_str(),
                    ));
                }
            }
            fn visit_stmt_import_from(&mut self, node: p::StmtImportFrom) {
                for alias in node.names {
                    self.add(alias.asname.as_ref().unwrap_or(&alias.name).as_str());
                }
            }
            fn visit_stmt_try(&mut self, node: p::StmtTry) {
                for statement in node.body {
                    self.visit_stmt(statement);
                }
                for handler in node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(value) = handler.type_ {
                        self.visit_expr(*value);
                    }
                    if let Some(name) = handler.name {
                        self.add(name.as_str());
                    }
                    for statement in handler.body {
                        self.visit_stmt(statement);
                    }
                }
                for statement in node.orelse.into_iter().chain(node.finalbody) {
                    self.visit_stmt(statement);
                }
            }
        }
        let mut names = Names {
            scope: &scope,
            order: &mut order,
            seen: &mut seen,
        };
        for statement in &node.body {
            names.visit_stmt(statement.clone());
        }
        let first = node
            .decorator_list
            .first()
            .map_or(u32::from(node.start()), |value| u32::from(value.start()));
        let flags = 3
            + if scope.future_annotations {
                0x1000000
            } else {
                0
            }
            + if node.args.vararg.is_some() { 4 } else { 0 }
            + if node.args.kwarg.is_some() { 8 } else { 0 }
            + if parent.function || parent.inside_function {
                16
            } else {
                0
            }
            + if parent.class_body && !annotations::is_thunk(node) {
                0x8000000
            } else {
                0
            }
            + if matches!(node.body.first(),Some(p::Stmt::Expr(node)) if matches!(&*node.value,p::Expr::Constant(node) if matches!(node.value,p::Constant::Str(_))))
            {
                0x4000000
            } else {
                0
            }
            + if matches!(kind, "genexpr" | "generator") {
                32
            } else {
                0
            }
            + if kind == "asyncgen" { 512 } else { 0 }
            + if kind == "async" { 128 } else { 0 };
        let parameter_count = node.args.posonlyargs.len()
            + node.args.args.len()
            + node.args.kwonlyargs.len()
            + usize::from(node.args.vararg.is_some())
            + usize::from(node.args.kwarg.is_some());
        let cells = scope
            .cellvars
            .iter()
            .map(|name| scope.mangle(name))
            .collect::<BTreeSet<_>>();
        let mut cell_order = order
            .iter()
            .take(parameter_count)
            .filter(|name| cells.contains(*name))
            .cloned()
            .collect::<Vec<_>>();
        cell_order.extend(
            cells
                .iter()
                .filter(|name| !cell_order.contains(name))
                .cloned()
                .collect::<Vec<_>>(),
        );
        let inline_targets = comprehension_varnames(&node.body, &scope);
        order = order
            .into_iter()
            .enumerate()
            .filter_map(|(index, name)| {
                (index < parameter_count
                    || !cells.contains(&name)
                    || inline_targets.contains(&name))
                .then_some(name)
            })
            .collect();
        self.metadata(
            &self.symbol(
                if kind == "asyncgen" { "async" } else { kind },
                u32::from(node.start()),
            ),
            node.name.as_str(),
            &if type_parameters::is_factory(node) {
                parent.qualify(node.name.as_str())
            } else {
                scope.qualname.clone()
            },
            first,
            [
                node.args.posonlyargs.len() + node.args.args.len(),
                if kind == "genexpr" {
                    0
                } else {
                    node.args.posonlyargs.len()
                },
                node.args.kwonlyargs.len(),
            ],
            flags,
            order,
            cell_order,
            scope
                .freevars
                .iter()
                .map(|name| scope.mangle(name))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            span,
        )
    }
    pub(super) fn class_code(&self, node: &p::StmtClassDef, scope: &Scope) -> Box<r::Expr> {
        let first = node
            .decorator_list
            .first()
            .map_or(u32::from(node.start()), |value| u32::from(value.start()));
        self.metadata(
            &self.symbol("class_body", u32::from(node.start())),
            node.name.as_str(),
            &scope.qualname,
            first,
            [0; 3],
            if scope.future_annotations {
                0x1000000
            } else {
                0
            },
            comprehension_varnames(&node.body, scope),
            scope.cellvars.iter().cloned().collect(),
            scope.freevars.iter().cloned().collect(),
            self.span(node),
        )
    }
    pub(super) fn module_code(&self, body: &[p::Stmt], scope: &Scope) -> Box<r::Expr> {
        self.metadata(
            &self.symbol("module", 0),
            "<module>",
            "<module>",
            0,
            [0; 3],
            if scope.future_annotations {
                0x1000000
            } else {
                0
            },
            comprehension_varnames(body, scope),
            closures::inlined_cellvars(body, scope)
                .into_iter()
                .chain(
                    (!scope.annotation_ids.is_empty())
                        .then(|| "__conditional_annotations__".into()),
                )
                .collect(),
            Vec::new(),
            self.full_span(),
        )
    }
    pub(super) fn frame_entry(
        &self,
        metadata: Box<r::Expr>,
        offset: u32,
        scope: &Scope,
        span: Span,
    ) -> r::Stmt {
        let globals = object(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "module_dict",
                    vec![b::name("globals", span)],
                    span,
                ),
                span,
            ),
            span,
        );
        let locals = if scope.class_body {
            object(b::name("namespace", span), span)
        } else if scope.function {
            object(b::name("locals", span), span)
        } else {
            globals.clone()
        };
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "set_frame_code",
                    vec![
                        metadata,
                        unsigned(self.source_line(offset), span),
                        unsigned(offset, span),
                        globals,
                        locals,
                    ],
                    span,
                ),
                span,
            ),
            span,
        )
    }
    pub(super) fn attach_code(
        &self,
        function: Box<r::Expr>,
        metadata: Box<r::Expr>,
        span: Span,
    ) -> r::Stmt {
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "attach_function_code",
                    vec![
                        function,
                        b::try_expr(
                            b::method(b::name("heap", span), "native_code", vec![metadata], span),
                            span,
                        ),
                    ],
                    span,
                ),
                span,
            ),
            span,
        )
    }
}

fn comprehension_varnames(body: &[p::Stmt], scope: &Scope) -> Vec<String> {
    struct Targets<'a> {
        scope: &'a Scope,
        names: Vec<String>,
        seen: BTreeSet<String>,
    }
    impl Targets<'_> {
        fn target(&mut self, value: &p::Expr) {
            match value {
                p::Expr::Name(node) => {
                    let name = self.scope.mangle(node.id.as_str());
                    if self.seen.insert(name.clone()) {
                        self.names.push(name);
                    }
                }
                p::Expr::Tuple(node) => {
                    for value in &node.elts {
                        self.target(value);
                    }
                }
                p::Expr::List(node) => {
                    for value in &node.elts {
                        self.target(value);
                    }
                }
                p::Expr::Starred(node) => self.target(&node.value),
                _ => {}
            }
        }
        fn comprehension(&mut self, generators: Vec<p::Comprehension>, values: Vec<p::Expr>) {
            for generator in generators {
                self.visit_expr(generator.iter);
                self.target(&generator.target);
                for filter in generator.ifs {
                    self.visit_expr(filter);
                }
            }
            for value in values {
                self.visit_expr(value);
            }
        }
        fn defaults(&mut self, args: &p::Arguments) {
            for argument in args
                .posonlyargs
                .iter()
                .chain(&args.args)
                .chain(&args.kwonlyargs)
            {
                if let Some(value) = &argument.default {
                    self.visit_expr((**value).clone());
                }
            }
        }
    }
    impl Visitor for Targets<'_> {
        walk_match_cases!();
        fn visit_expr_list_comp(&mut self, node: p::ExprListComp) {
            self.comprehension(node.generators, vec![*node.elt]);
        }
        fn visit_expr_set_comp(&mut self, node: p::ExprSetComp) {
            self.comprehension(node.generators, vec![*node.elt]);
        }
        fn visit_expr_dict_comp(&mut self, node: p::ExprDictComp) {
            self.comprehension(node.generators, vec![*node.key, *node.value]);
        }
        fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
            if let Some(first) = node.generators.into_iter().next() {
                self.visit_expr(first.iter);
            }
        }
        fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
            self.defaults(&node.args);
        }
        fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
            self.visit_stmt_function_def(asyncs::async_function(&node));
        }
        fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
            for value in node.decorator_list {
                self.visit_expr(value);
            }
            self.defaults(&node.args);
        }
        fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
            for value in node.decorator_list.into_iter().chain(node.bases) {
                self.visit_expr(value);
            }
            for keyword in node.keywords {
                self.visit_expr(keyword.value);
            }
        }
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            self.visit_expr(*node.target);
            if let Some(value) = node.value {
                self.visit_expr(*value);
            }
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
    }
    let mut visitor = Targets {
        scope,
        names: vec![],
        seen: BTreeSet::new(),
    };
    for statement in body {
        visitor.visit_stmt(statement.clone());
    }
    visitor.names
}
pub(super) fn source_offsets(source: &str) -> (Vec<u32>, Vec<u32>, u32) {
    let bytes = source.as_bytes();
    let mut lines = vec![0];
    let mut crlf = Vec::new();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push((index + 1) as u32);
        }
        if *byte == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            crlf.push(index as u32);
        }
    }
    (
        lines,
        crlf,
        if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        },
    )
}
pub(super) fn source_length(source: &str) -> u32 {
    let (_, crlf, bom) = source_offsets(source);
    (source.len() as u32)
        .saturating_sub(crlf.len() as u32)
        .saturating_sub(bom)
}
pub(super) fn unsigned(value: u32, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Cast(
            b::lit_int(i64::from(value), span),
            b::ty_path("u32", vec![], span),
        ),
        span,
    )
}

pub(super) fn executable_main(body: Vec<r::Stmt>, span: Span) -> Vec<Box<r::Item>> {
    let heap_type = Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::TyKind::Ref(
            None,
            b::ty_path(&path("Heap"), vec![], span),
            r::Mutability::Mut,
        ),
    });
    let entry = b::function(
        "compat_entry",
        vec![("heap".into(), heap_type)],
        b::ty_path(
            &path("RuntimeResult"),
            vec![Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::TyKind::Tup(Default::default()),
            })],
            span,
        ),
        b::block(body, span),
        span,
    );
    let borrow_mut = |value| {
        b::expr(
            r::ExprKind::AddrOf(r::BorrowKind::Ref, r::Mutability::Mut, value),
            span,
        )
    };
    let arm = |pat, body| r::Arm {
        attrs: Default::default(),
        pat,
        guard: None,
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    };
    let ok = Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::PatKind::TupleStruct(
            None,
            b::path("Ok", span),
            vec![r::Pat {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::PatKind::Wild,
            }]
            .into(),
        ),
    });
    let err = Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::PatKind::TupleStruct(
            None,
            b::path("Err", span),
            vec![*b::pattern("error", false, span)].into(),
        ),
    });
    let report_error = |tail| b::block_expr(
        vec![
            b::binding(
                "message",
                None,
                Some(b::method(
                    b::name("heap", span),
                    "render_error",
                    vec![b::borrow(b::name("error", span), span)],
                    span,
                )),
                span,
            ),
            b::stmt(
                b::call(
                    "std::io::Write::write_all",
                    vec![
                        borrow_mut(b::call("std::io::stderr", vec![], span)),
                        b::method(b::name("message", span), "as_bytes", vec![], span),
                    ],
                    span,
                ),
                span,
            ),
        ],
        Some(tail),
        span,
    );
    let cleanup_error = report_error(b::name("std::process::ExitCode::FAILURE", span));
    let cleanup = |success: &str| b::block_expr(
        vec![b::binding(
            "exit_result", None,
            Some(b::method(b::name("heap", span), "run_atexit", vec![], span)), span,
        )],
        Some(b::expr(
            r::ExprKind::Match(
                b::method(b::name("heap", span), "finish_process_output", vec![b::name("exit_result", span)], span),
                vec![
                    arm(ok.clone(), b::name(success, span)),
                    arm(err.clone(), cleanup_error.clone()),
                ].into(),
                r::MatchKind::Prefix,
            ), span,
        )), span,
    );
    let successful_cleanup = cleanup("std::process::ExitCode::SUCCESS");
    let failed_cleanup = cleanup("std::process::ExitCode::FAILURE");
    let execute = b::expr(
        r::ExprKind::Match(
            b::method(
                b::name("heap", span),
                "finish_process_output",
                vec![b::name("entry_result", span)],
                span,
            ),
            vec![
                arm(ok, successful_cleanup),
                // Report the original uncaught error first, as CPython does,
                // then run exit callbacks without losing that failure status.
                arm(err, report_error(failed_cleanup)),
            ]
            .into(),
            r::MatchKind::Prefix,
        ),
        span,
    );
    let mut process = vec![
        b::binding("heap", None, Some(b::call(&path("Heap::new"), vec![], span)), span),
    ];
    let profile = std::env::var_os("PYRUSTC_EMIT_LANGUAGE_PROFILE").is_some();
    let profile_call = |method, message| {
        b::stmt(b::method(
            b::method(b::name("heap", span), method, vec![], span),
            "expect", vec![b::lit_str(message, span)], span,
        ), span)
    };
    if profile {
        process.push(profile_call("enable_request_profile", "enable language profile"));
    }
    process.push(b::binding(
        "entry_result", None,
        Some(b::call("compat_entry", vec![borrow_mut(b::name("heap", span))], span)), span,
    ));
    if profile {
        process.push(profile_call("write_language_profile", "report language profile"));
    }
    process.push(r::Stmt { id: r::DUMMY_NODE_ID, span, kind: r::StmtKind::Expr(execute) });
    let main = b::function(
        "main",
        vec![],
        b::ty_path("std::process::ExitCode", vec![], span),
        b::block(process, span),
        span,
    );
    vec![entry, main]
}
