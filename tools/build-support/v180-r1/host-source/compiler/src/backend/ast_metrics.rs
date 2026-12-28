//! Optional measurements of the Rust AST before rustc lowers it to HIR.
use rustc_ast::{
    ast as r,
    visit::{self, Visitor},
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Default)]
struct Counts {
    items: usize,
    statements: usize,
    expressions: usize,
    patterns: usize,
    types: usize,
    blocks: usize,
}

impl Counts {
    fn delta(self, start: Self) -> Value {
        json!({
            "items": self.items - start.items,
            "statements": self.statements - start.statements,
            "expressions": self.expressions - start.expressions,
            "patterns": self.patterns - start.patterns,
            "types": self.types - start.types,
            "blocks": self.blocks - start.blocks,
        })
    }
}

#[derive(Default)]
struct Metrics {
    counts: Counts,
    functions: Vec<Value>,
}

impl<'a> Visitor<'a> for Metrics {
    fn visit_item(&mut self, item: &'a r::Item) {
        let start = self.counts;
        self.counts.items += 1;
        visit::walk_item(self, item);
        if let r::ItemKind::Fn(function) = &item.kind {
            self.functions.push(json!({
                "name": function.ident.name.as_str(),
                "counts_including_nested_items": self.counts.delta(start),
            }));
        }
    }

    fn visit_stmt(&mut self, statement: &'a r::Stmt) {
        self.counts.statements += 1;
        visit::walk_stmt(self, statement);
    }

    fn visit_expr(&mut self, expression: &'a r::Expr) {
        self.counts.expressions += 1;
        visit::walk_expr(self, expression);
    }

    fn visit_pat(&mut self, pattern: &'a r::Pat) {
        self.counts.patterns += 1;
        visit::walk_pat(self, pattern);
    }

    fn visit_ty(&mut self, ty: &'a r::Ty) {
        self.counts.types += 1;
        visit::walk_ty(self, ty);
    }

    fn visit_block(&mut self, block: &'a r::Block) {
        self.counts.blocks += 1;
        visit::walk_block(self, block);
    }
}

pub(super) fn install(krate: &mut r::Crate, items: Vec<Box<r::Item>>) {
    if std::env::var_os("PYRUSTC_TRACE_AST_SIZE").is_some() {
        let mut metrics = Metrics::default();
        for item in &items {
            metrics.visit_item(item);
        }
        eprintln!(
            "pyrustc-ast-metrics {}",
            json!({
                "totals": metrics.counts.delta(Counts::default()),
                "functions": metrics.functions,
            })
        );
    }
    krate.items = items.into();
}
