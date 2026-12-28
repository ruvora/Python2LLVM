//! Separate native initializers and source spans for the closed source graph.
use super::*;

/// An immediately invoked native Rust function bounds debug-build stack locals.
/// It does not create a Python frame or keep a closure in the traced heap.
fn module_step(mut body: Vec<r::Stmt>, span: Span) -> r::Stmt {
    body.push(r::Stmt { id: r::DUMMY_NODE_ID, span,
        kind: r::StmtKind::Expr(result(none(span), span)) });
    let closure = b::expr(r::ExprKind::Closure(Box::new(r::Closure {
        binder: r::ClosureBinder::NotPresent,
        capture_clause: r::CaptureBy::Ref,
        constness: r::Const::No,
        coroutine_marker: None,
        movability: r::Movability::Movable,
        fn_decl: Box::new(r::FnDecl { inputs: vec![].into(),
            output: r::FnRetTy::Ty(b::ty_path(&path("RuntimeResult"),
                vec![b::ty_path(&path("Value"), vec![], span)], span)) }),
        body: b::block_expr(body, None, span),
        fn_decl_span: span,
        fn_arg_span: span,
    })), span);
    b::stmt(b::try_expr(b::expr(r::ExprKind::Call(closure, vec![].into()), span), span), span)
}

fn module_steps_enabled() -> Result<bool, String> {
    match std::env::var("PYRUSTC_COMPAT_MODULE_STEPS") {
        Ok(value) if value == "0" => Ok(false),
        Ok(value) if value == "1" => Ok(true),
        Err(std::env::VarError::NotPresent) => Ok(true),
        _ => Err("PYRUSTC_COMPAT_MODULE_STEPS must be 0 or 1".into()),
    }
}
use crate::compat_imports::{
    ChildCandidate, ImportKind, ModuleGraph, NativeProvider, SourceModule, SourceOrigin,
};
use crate::package_sources::SourceKind;

impl CompatProgram {
    pub(super) fn validate_import(
        &self,
        statement: &p::Stmt,
        function: bool,
    ) -> Result<(), String> {
        if let p::Stmt::ImportFrom(node) = statement {
            if function && node.names.iter().any(|alias| alias.name.as_str() == "*") {
                return Err(self.diagnostic(node, "star imports are only allowed at module scope"));
            }
        }
        Ok(())
    }
}
impl Generator {
    fn dispatch_import(
        &mut self,
        name: &str,
        fromlist: Box<r::Expr>,
        level: usize,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> String {
        let globals = self.temporary();
        statements.push(b::binding(
            &globals,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_global_dictionary",
                    vec![b::name("globals", span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let locals = if scope.function {
            none(span)
        } else if scope.class_body {
            object(b::name("namespace", span), span)
        } else {
            object(b::name(&globals, span), span)
        };
        let fromlist = self.rooted(fromlist, statements, span);
        let mut arguments = vec![
            b::lit_str(name, span),
            object(b::name(&globals, span), span),
            locals,
            b::name(&fromlist, span),
            b::lit_int(level as i64, span),
        ];
        let method = if !scope.function && !scope.class_body {
            arguments.insert(
                0,
                b::method(
                    b::name("module_builtins_snapshot", span),
                    "clone",
                    vec![],
                    span,
                ),
            );
            "import_statement_with_builtins"
        } else {
            "import_statement"
        };
        self.imported_value(method, arguments, statements, span)
    }
    fn imported_value(
        &mut self,
        method: &str,
        arguments: Vec<Box<r::Expr>>,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> String {
        let guard = self.temporary();
        statements.push(b::binding(
            &guard,
            None,
            Some(b::try_expr(
                b::method(b::name("heap", span), method, arguments, span),
                span,
            )),
            span,
        ));
        guard
    }
    pub(super) fn import_statement(
        &mut self,
        statement: &p::Stmt,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(statement);
        let kind = self
            .import_sites
            .get(&u32::from(statement.start()))
            .cloned()
            .ok_or("native import has no matching original graph site")?;
        self.graph
            .as_ref()
            .ok_or("native imports require a source graph")?;
        let mut statements = Vec::new();
        match kind {
            ImportKind::Import(aliases) => {
                for alias in aliases {
                    let mut value = self.dispatch_import(
                        &alias.name,
                        none(span),
                        0,
                        scope,
                        &mut statements,
                        span,
                    );
                    if alias.asname.is_some() {
                        for component in alias.name.split('.').skip(1) {
                            value = self.imported_value(
                                "import_attribute",
                                vec![self.guard_get(&value, span), b::lit_str(component, span)],
                                &mut statements,
                                span,
                            );
                        }
                    }
                    statements.push(self.store(
                        &alias.binding,
                        self.guard_get(&value, span),
                        scope,
                        span,
                    ));
                }
            }
            ImportKind::From {
                original_module,
                level,
                names,
                ..
            } => {
                let fromlist = object(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "tuple",
                            vec![vector(
                                names
                                    .iter()
                                    .map(|alias| {
                                        b::call(
                                            &path("Value::from"),
                                            vec![b::lit_str(&alias.name, span)],
                                            span,
                                        )
                                    })
                                    .collect(),
                                span,
                            )],
                            span,
                        ),
                        span,
                    ),
                    span,
                );
                let value = self.dispatch_import(
                    original_module.as_deref().unwrap_or(""),
                    fromlist,
                    level,
                    scope,
                    &mut statements,
                    span,
                );
                for alias in names {
                    if alias.name == "*" {
                        statements.push(b::stmt(
                            b::try_expr(
                                b::method(
                                    b::name("heap", span),
                                    "import_star_attributes",
                                    vec![self.guard_get(&value, span), b::name("globals", span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ));
                        continue;
                    }
                    let mut arguments =
                        vec![self.guard_get(&value, span), b::lit_str(&alias.name, span)];
                    let method = if let ChildCandidate::Unavailable(boundary) = alias.child {
                        arguments.push(b::lit_str(&boundary, span));
                        "import_attribute_unavailable"
                    } else {
                        "import_attribute"
                    };
                    let imported = self.imported_value(method, arguments, &mut statements, span);
                    statements.push(self.store(
                        &alias.binding,
                        self.guard_get(&imported, span),
                        scope,
                        span,
                    ));
                }
            }
        }
        Ok(statements)
    }
    fn source_module_items(
        &mut self,
        module: &SourceModule,
        items: &mut Vec<Box<r::Item>>,
        public: bool,
    ) -> Result<(), String> {
        let scope = Scope {
            future_annotations: future_annotations::enabled(&module.body),
            annotation_templates: module.templates.clone(),
            ..Default::default()
        };
        self.definition_items(&module.body, &scope, items)?;
        let range = p::text_size::TextRange::new(0.into(), (module.source.len() as u32).into());
        self.owner_annotation_items(&module.body, range, &scope, items)?;
        let mut initializer = self.module_initializer(module)?;
        if public {
            initializer.vis.kind = r::VisibilityKind::Public;
        }
        items.push(initializer);
        self.emit_native_integer_functions(items);
        self.emit_native_record_functions(items);
        items.append(&mut self.pending_generators);
        Ok(())
    }
    fn module_initializer(&mut self, module: &SourceModule) -> Result<Box<r::Item>, String> {
        let span = self.full_span();
        let mut body = vec![
            b::binding(
                "globals",
                None,
                Some(b::method(
                    b::name("environment", span),
                    "expect",
                    vec![b::lit_str("registered module environment", span)],
                    span,
                )),
                span,
            ),
            b::binding(
                "canonical_builtins",
                None,
                Some(b::try_expr(
                    b::method(b::name("heap", span), "builtins", vec![], span),
                    span,
                )),
                span,
            ),
        ];
        body.push(b::binding(
            "module_builtins_snapshot",
            None,
            Some(object(b::name("canonical_builtins", span), span)),
            span,
        ));
        let scope = Scope {
            annotation_ids: owner_annotations::ids(&module.body),
            future_annotations: future_annotations::enabled(&module.body),
            annotation_templates: module.templates.clone(),
            ..Default::default()
        };
        let source_builtins = if module.name == "__main__" {
            let guard = self.temporary();
            body.push(b::binding(
                &guard,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "ensure_builtins_module",
                        vec![],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            self.guard_get(&guard, span)
        } else {
            object(b::name("canonical_builtins", span), span)
        };
        body.push(self.store("__builtins__", source_builtins, &scope, span));
        let doc = match module.body.first() {
            Some(p::Stmt::Expr(p::StmtExpr { value, .. }))
                if matches!(
                    &**value,
                    p::Expr::Constant(p::ExprConstant {
                        value: p::Constant::Str(_),
                        ..
                    })
                ) =>
            {
                self.expression(value, &scope)?
            }
            _ => none(span),
        };
        body.push(self.store("__doc__", doc, &scope, span));
        body.push(self.frame_entry(self.module_code(&module.body, &scope), 0, &scope, span));
        if module.native_provider == Some(NativeProvider::Types) && !module.body.is_empty() {
            body.push(b::stmt(b::try_expr(b::call(&path("initialize_types"), vec![
                b::name("heap",span), b::call("Some",vec![b::name("globals",span)],span),
                b::name("arguments",span),
            ],span),span),span));
        }
        self.initialize_annotation_state(&scope, &mut body, span);
        let range = p::text_size::TextRange::new(0.into(), (module.source.len() as u32).into());
        self.install_owner_annotations(&module.body, range, &scope, &mut body)?;
        if module_steps_enabled()? {
            for statement in &module.body {
                let emitted = self.statements(std::slice::from_ref(statement), &scope)?;
                body.push(module_step(emitted, self.span(statement)));
            }
        } else {
            body.extend(self.statements(&module.body, &scope)?);
        }
        if module.origin == SourceOrigin::PinnedInventory
            && module.name == "importlib._bootstrap"
            && module.source_sha256 == "aa63c5a5332ca24a56f088fec5f24fdd2c96bd6e27443ff352cd20b4a0e9294b"
        {
            body.push(b::stmt(b::try_expr(b::method(
                b::name("heap", span),
                "source_install_aot_find_spec",
                vec![b::name("globals", span)],
                span,
            ), span), span));
        }
        body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(result(none(span), span)),
        });
        Ok(b::function(
            &self.symbol("module", 0),
            native_parameters(span),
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
fn native_parameters(span: Span) -> Vec<(String, Box<r::Ty>)> {
    let heap = Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::TyKind::Ref(
            None,
            b::ty_path(&path("Heap"), vec![], span),
            r::Mutability::Mut,
        ),
    });
    vec![
        ("heap".into(), heap),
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
    ]
}
pub(super) fn project_items(
    program: &CompatProgram,
    bases: &BTreeMap<usize, BytePos>,
) -> Result<Vec<Box<r::Item>>, String> {
    project_items_emission(program, bases, &ProjectEmission::Entire)
}

/// Real crate-level modules give rustc's CGU partitioner source-module seeds.
/// Public reexports retain the existing external initializer Rust path.
fn source_rust_module(
    module: &SourceModule,
    generator: &mut Generator,
    span: Span,
) -> Result<Vec<Box<r::Item>>, String> {
    let name = format!("compat_source_{}", module.id);
    let initializer = generator.symbol("module", 0);
    let mut inner = Vec::new();
    generator.source_module_items(module, &mut inner, true)?;
    let wrapper = b::item(
        r::ItemKind::Mod(
            r::Safety::Default,
            Ident::new(Symbol::intern(&name), span),
            r::ModKind::Loaded(
                inner.into(),
                r::Inline::Yes,
                r::ModSpans {
                    inner_span: span,
                    inject_use_span: span.shrink_to_lo(),
                },
            ),
        ),
        span,
    );
    let mut reexport = b::item(
        r::ItemKind::Use(r::UseTree {
            prefix: b::path(&format!("self::{name}::{initializer}"), span),
            kind: r::UseTreeKind::Simple(None),
        }),
        span,
    );
    reexport.vis.kind = r::VisibilityKind::Public;
    Ok(vec![wrapper, reexport])
}

pub(super) fn project_items_emission(
    program: &CompatProgram,
    bases: &BTreeMap<usize, BytePos>,
    emission: &ProjectEmission,
) -> Result<Vec<Box<r::Item>>, String> {
    let graph = if let Some(graph) = &program.graph {
        graph.clone()
    } else {
        // The raw-source API retains its syntax contract. It shares the same
        // canonical runtime builtins and initializer ABI as on-disk projects.
        program.validate_control_contexts(&program.body)?;
        program.validate_suite(&program.body, false, true)?;
        let path = std::path::PathBuf::from(&program.filename);
        Arc::new(ModuleGraph {
            entry: 0,
            project_root: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            by_name: BTreeMap::from([("__main__".into(), 0)]),
            pending_imports: BTreeMap::new(),
            modules: vec![SourceModule {
                id: 0,
                name: "__main__".into(),
                package: String::new(),
                parent: None,
                kind: SourceKind::Module,
                path: path.clone(),
                root: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
                origin: SourceOrigin::Project,
                native_provider: None,
                source_sha256: crate::package_sources::sha256(program.source.as_bytes()),
                source: program.source.clone(),
                body: program.body.clone(),
                templates: program.templates.clone(),
                search_paths: Vec::new(),
                imports: Vec::new(),
            }],
        })
    };
    let entry = graph
        .modules
        .get(graph.entry)
        .ok_or("native graph entry is missing")?;
    let source_module = |module: &SourceModule| {
        module.native_provider.is_none() && module.kind != SourceKind::Namespace
    };
    match emission {
        ProjectEmission::Modules(ids) => {
            for id in ids {
                if !graph.modules.iter().any(|module| module.id == *id) {
                    return Err(format!("native selected module ID {id} is missing"));
                }
            }
        }
        ProjectEmission::Entrypoint(external) => {
            for (id, alias) in external {
                if !graph
                    .modules
                    .iter()
                    .any(|module| module.id == *id && source_module(module))
                {
                    return Err(format!(
                        "native external module ID {id} is not a source module"
                    ));
                }
                if alias.is_empty()
                    || !alias.bytes().enumerate().all(|(i, byte)| {
                        byte == b'_'
                            || byte.is_ascii_alphabetic()
                            || (i != 0 && byte.is_ascii_digit())
                    })
                {
                    return Err(format!(
                        "native external crate alias '{alias}' is not a Rust crate identifier"
                    ));
                }
            }
        }
        ProjectEmission::Entire => {}
    }
    let definitions_only = matches!(emission, ProjectEmission::Modules(_));
    let rust_modules = if definitions_only {
        match std::env::var("PYRUSTC_COMPAT_RUST_MODULES") {
            Ok(value) if value == "0" => false,
            Ok(value) if value == "1" => true,
            Ok(_) | Err(std::env::VarError::NotUnicode(_)) => {
                return Err("PYRUSTC_COMPAT_RUST_MODULES must be 0 or 1".into());
            }
            Err(std::env::VarError::NotPresent) => true,
        }
    } else {
        false
    };
    let anchor = if let ProjectEmission::Modules(ids) = emission {
        let Some(module) = graph
            .modules
            .iter()
            .find(|module| ids.contains(&module.id) && source_module(module))
        else {
            return Ok(Vec::new());
        };
        module
    } else {
        entry
    };
    let base = *bases
        .get(&anchor.id)
        .ok_or("native entry source span is missing")?;
    let span = Span::with_root_ctxt(
        base,
        base + BytePos(super::frames::source_length(&anchor.source)),
    );
    let mut items = Vec::new();
    let mut main = Vec::new();
    if !definitions_only {
        main.push(b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "ensure_builtins_module",
                    vec![],
                    span,
                ),
                span,
            ),
            span,
        ));
        for failure in graph.pending_imports.values() {
            if let Some(name) = &failure.name {
                let kind = match failure.kind {
                    crate::compat_imports::ImportFailureKind::Missing => "Missing",
                    crate::compat_imports::ImportFailureKind::ImportError => "ImportError",
                };
                main.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "register_import_failure",
                            vec![
                                b::lit_str(name, span),
                                b::name(&path(&format!("ImportFailureKind::{kind}")), span),
                                b::lit_str(&failure.message, span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
    }
    for module in &graph.modules {
        if let ProjectEmission::Modules(ids) = emission {
            if !ids.contains(&module.id) || !source_module(module) {
                continue;
            }
        }
        if let Some(provider) = &module.native_provider {
            match provider {
                NativeProvider::Builtins
                | NativeProvider::TypingCore
                | NativeProvider::Abc
                | NativeProvider::Atexit
                | NativeProvider::Thread
                | NativeProvider::Operator
                | NativeProvider::Time
                | NativeProvider::Itertools
                | NativeProvider::Sre
                | NativeProvider::Codecs
                | NativeProvider::Array
                | NativeProvider::Ast
                | NativeProvider::Imp
                | NativeProvider::Warnings
                | NativeProvider::Marshal
                | NativeProvider::Tokenize
                | NativeProvider::Struct
                | NativeProvider::Binascii
                | NativeProvider::Unicodedata
                | NativeProvider::StringFormat
                | NativeProvider::Random
                | NativeProvider::Zlib
                | NativeProvider::Md5
                | NativeProvider::Sha1
                | NativeProvider::Sha2
                | NativeProvider::Sha3
                | NativeProvider::Blake2
                | NativeProvider::Opcode
                | NativeProvider::PosixSubprocess
                | NativeProvider::Signal
                | NativeProvider::Select
                | NativeProvider::Socket
                | NativeProvider::Sqlite
                | NativeProvider::Weakref
                | NativeProvider::Collections
                | NativeProvider::Math
                | NativeProvider::ContextVars => continue,
                NativeProvider::PydanticCore => {
                    if !definitions_only {
                        main.push(b::stmt(
                            b::try_expr(
                                b::method(b::name("heap", span), "register_pydantic_core_module", vec![], span),
                                span,
                            ),
                            span,
                        ));
                    }
                    continue;
                }
                NativeProvider::Sys => {
                    main.push(b::stmt(
                        b::try_expr(
                            b::method(b::name("heap", span), "ensure_sys_module", vec![], span),
                            span,
                        ),
                        span,
                    ));
                    continue;
                }
                NativeProvider::Importlib
                | NativeProvider::Platform
                | NativeProvider::Errno
                | NativeProvider::Io
                | NativeProvider::Future
                | NativeProvider::CompatWeb
                | NativeProvider::Types
                | NativeProvider::Annotationlib => {}
            }
        }
        let base = *bases
            .get(&module.id)
            .ok_or("native module source span is missing")?;
        let (line_starts, crlf_positions, bom_len) = super::frames::source_offsets(&module.source);
        let mut generator = Generator {
            templates: module.templates.clone(),
            base,
            next: 0,
            loop_stack: Vec::new(),
            protected_loop_depths: Vec::new(),
            emitted_lambdas: BTreeSet::new(),
            emitted_generators: BTreeSet::new(),
            pending_generators: Vec::new(),
            module_id: module.id,
            pinned_collections: module.origin == SourceOrigin::PinnedInventory
                && module.name == "collections"
                && module.source_sha256 == "a1dd5a9f08768eb72b8fc0e11aa1be3973cf9ad7ae104bba566e431c1fe3a507",
            pinned_dataclasses: module.origin == SourceOrigin::PinnedInventory
                && module.name == "dataclasses"
                && module.source_sha256 == "4f3dcfd5c64170e1f69a385c53b305e8cc1b265c328eb4debea58556b0b21839",
            pinned_typing: module.origin == SourceOrigin::PinnedInventory
                && module.name == "typing"
                && matches!(module.source_sha256.as_str(),
                    "310f6639a30056951eb50b7b8bc4fcf781842112aaf2adec8b4f033d432ff721"
                    | "de569368c2c4958b7aaddbe755056860a89b1d313f69d437177864f37cb2503b"),
            pinned_typing_inspection: module.origin == SourceOrigin::PinnedInventory
                && module.name == "typing_inspection.typing_objects"
                && module.source_sha256 == "a778d6290d51581c9c9a23e0263af2a4604c76def5c4d40a7cd1a375b0046ff6",
            import_sites: module
                .imports
                .iter()
                .map(|site| (site.start, site.kind.clone()))
                .collect(),
            graph: Some(graph.clone()),
            owned_text: (module.origin == SourceOrigin::Project).then(|| owned_text::Module::new(&module.body)),
            semantic_functions: crate::semantic_ir::Module::new(&module.body),
            native_integer_functions: BTreeSet::new(),
            native_integer_regions: Vec::new(),
            record_functions: if crate::semantic_ir::enabled() {
                crate::semantic_ir::records::RecordModule::new(&module.body)
            } else {
                Default::default()
            },
            native_record_functions: BTreeSet::new(),
            native_record_layouts: BTreeSet::new(),
            native_record_entries: Vec::new(),
            filename: module.path.to_string_lossy().into_owned(),
            source: Arc::from(module.source.as_str()),
            line_starts,
            crlf_positions,
            bom_len,
        };
        let view = CompatProgram {
            templates: module.templates.clone(),
            source: module.source.clone(),
            filename: module.path.to_string_lossy().into_owned(),
            body: module.body.clone(),
            graph: Some(graph.clone()),
        };
        view.validate_control_contexts(&module.body)?;
        view.validate_futures(&module.body)?;
        view.validate_suite(&module.body, false, true)?;
        let source_span = generator.full_span();
        if definitions_only {
            if rust_modules {
                items.extend(source_rust_module(module, &mut generator, source_span)?);
            } else {
                generator.source_module_items(module, &mut items, true)?;
            }
            continue;
        }
        let paths = vector(
            module
                .search_paths
                .iter()
                .map(|path| text(&path.to_string_lossy(), source_span))
                .collect(),
            source_span,
        );
        let native_initializer = match module.native_provider {
            Some(NativeProvider::Importlib) => Some(path("initialize_importlib")),
            Some(NativeProvider::Platform) => Some(path("initialize_platform")),
            Some(NativeProvider::Errno) => Some(path("initialize_errno")),
            Some(NativeProvider::Io) => Some(path("initialize_io")),
            Some(NativeProvider::Future) => Some(path("initialize_future")),
            Some(NativeProvider::Annotationlib) => Some(path("initialize_annotationlib")),
            Some(NativeProvider::Types) if module.body.is_empty() => Some(path("initialize_types")),
            Some(NativeProvider::CompatWeb) => Some("pyrustc_web_compat_server::initialize_module".into()),
            _ => None,
        };
        let spec = if native_initializer.is_some() && module.source_sha256.is_empty() {
            structure(
                "ModuleSpec",
                vec![
                    ("name", text(&module.name, source_span)),
                    ("filename", b::name("None", source_span)),
                    ("package", text(&module.package, source_span)),
                    (
                        "search_paths",
                        if module.kind == SourceKind::Package {
                            b::call("Some", vec![paths], source_span)
                        } else {
                            b::name("None", source_span)
                        },
                    ),
                ],
                source_span,
            )
        } else if module.kind == SourceKind::Namespace {
            b::call(
                &path("ModuleSpec::namespace"),
                vec![b::lit_str(&module.name, source_span), paths],
                source_span,
            )
        } else {
            let spec = b::call(
                &path("ModuleSpec::source"),
                vec![
                    b::lit_str(&module.name, source_span),
                    b::lit_str(&module.path.to_string_lossy(), source_span),
                    b::lit_str(&module.package, source_span),
                ],
                source_span,
            );
            if module.kind == SourceKind::Package {
                b::method(spec, "with_search_paths", vec![paths], source_span)
            } else {
                spec
            }
        };
        let registration = if let Some(initialize) = native_initializer {
            let mut arguments = vec![spec, b::name(&initialize, source_span)];
            let method = if module.source_sha256.is_empty() {
                "register_module"
            } else {
                arguments.push(b::call(
                    &path("ModuleProvenance::source"),
                    vec![
                        b::lit_str(&module.source_sha256, source_span),
                        b::lit_str("pinned-inventory", source_span),
                    ],
                    source_span,
                ));
                "register_module_with_provenance"
            };
            b::method(b::name("heap", source_span), method, arguments, source_span)
        } else if module.kind == SourceKind::Namespace {
            b::method(
                b::name("heap", source_span),
                "register_namespace",
                vec![spec],
                source_span,
            )
        } else {
            let initializer = if let ProjectEmission::Entrypoint(external) = emission {
                external
                    .get(&module.id)
                    .map(|alias| format!("{alias}::{}", generator.symbol("module", 0)))
            } else {
                None
            };
            let initializer = if let Some(initializer) = initializer {
                initializer
            } else {
                generator.source_module_items(module, &mut items, false)?;
                generator.symbol("module", 0)
            };
            b::method(
                b::name("heap", source_span),
                "register_module_with_provenance",
                vec![
                    spec,
                    b::name(&initializer, source_span),
                    b::call(
                        &path("ModuleProvenance::source"),
                        vec![
                            b::lit_str(&module.source_sha256, source_span),
                            b::lit_str(
                                match module.origin {
                                    SourceOrigin::Project => "project",
                                    SourceOrigin::PinnedInventory => "pinned-inventory",
                                    SourceOrigin::Native if module.native_provider == Some(NativeProvider::Types) => {
                                        if module.path.to_string_lossy().starts_with("<pyrustc-stdlib/") {
                                            "embedded-cpython-stdlib"
                                        } else { "pinned-inventory" }
                                    }
                                    SourceOrigin::Native => "native",
                                },
                                source_span,
                            ),
                        ],
                        source_span,
                    ),
                ],
                source_span,
            )
        };
        main.push(b::stmt(b::try_expr(registration, source_span), source_span));
    }
    if definitions_only {
        return Ok(items);
    }
    main.push(b::stmt(
        b::try_expr(
            b::method(
                b::name("heap", span),
                "import_module",
                vec![b::lit_str(&entry.name, span)],
                span,
            ),
            span,
        ),
        span,
    ));
    main.push(r::Stmt {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::StmtKind::Expr(result(b::unit(span), span)),
    });
    if module_steps_enabled()? {
        let tail = main.pop().expect("entrypoint has its result expression");
        main = main.into_iter().map(|statement| {
            let source_span = statement.span;
            module_step(vec![statement], source_span)
        }).collect();
        main.push(tail);
    }
    items.extend(super::frames::executable_main(main, span));
    Ok(items)
}
