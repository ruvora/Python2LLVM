//! Prove a small, closed synchronous module's leading definitions immutable.
//!
//! No user code runs while these default-free definitions are installed. After
//! the prefix, all their flags stay true. Dynamic module epochs, callbacks,
//! suspended cleanup and nested definitions keep the checked shared ABI.
use crate::frontend::Program;
use rustpython_ast::Visitor;
use rustpython_parser::Parse;
use rustpython_parser::ast as p;
use std::collections::{BTreeMap, BTreeSet};

pub fn report(program: &Program) -> BTreeSet<String> {
    if !program.module_initializers.is_empty()
        || program
            .source_map
            .as_ref()
            .is_some_and(|map| map.files().len() > 1)
        || !program.sdk.functions.is_empty()
        || !program.sdk.types.is_empty()
        || !program.classes.is_empty()
        || !program.generic_instances.is_empty()
        || !program.async_functions.is_empty()
        || !program.generator_functions.is_empty()
    {
        return BTreeSet::new();
    }
    let mut leading = BTreeSet::new();
    for statement in &program.body {
        let p::Stmt::FunctionDef(function) = statement else {
            break;
        };
        if !function.decorator_list.is_empty()
            || !function.type_params.is_empty()
            || function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .chain(&function.args.kwonlyargs)
                .any(|argument| argument.default.is_some())
        {
            break;
        }
        leading.insert(function.name.to_string());
    }
    #[derive(Default)]
    struct Scan {
        counts: BTreeMap<String, usize>,
        written: BTreeSet<String>,
        depth: usize,
        open: bool,
    }
    impl Visitor for Scan {
        fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
            *self.counts.entry(node.name.to_string()).or_default() += 1;
            if self.depth != 0 {
                self.open = true;
            }
            self.depth += 1;
            self.generic_visit_stmt_function_def(node);
            self.depth -= 1;
        }
        fn visit_expr_name(&mut self, node: p::ExprName) {
            if node.ctx != p::ExprContext::Load {
                self.written.insert(node.id.to_string());
            }
        }
        fn visit_stmt_import(&mut self, _: p::StmtImport) {
            self.open = true;
        }
        fn visit_stmt_import_from(&mut self, _: p::StmtImportFrom) {
            self.open = true;
        }
        fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
            self.open = true;
        }
        fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {
            self.open = true;
        }
    }
    let mut scan = Scan::default();
    for statement in &program.body {
        scan.visit_stmt(statement.clone());
    }
    if scan.open {
        return BTreeSet::new();
    }
    // The module loader erases builtin imports into Pass. Inspect the source as
    // well, so a nested thread/async import cannot silently open this proof.
    if let Some(module) = program
        .source_map
        .as_ref()
        .and_then(|map| map.files().first())
    {
        let Ok(original) = p::Suite::parse(&module.source, &module.filename) else {
            return BTreeSet::new();
        };
        let mut original_scan = Scan::default();
        for statement in original {
            original_scan.visit_stmt(statement);
        }
        if original_scan.open {
            return BTreeSet::new();
        }
    }
    leading.retain(|name| {
        scan.counts.get(name) == Some(&1)
            && !scan.written.contains(name)
            && program.functions.contains_key(name)
    });
    leading
}
