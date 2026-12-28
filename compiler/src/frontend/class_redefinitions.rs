use super::ast;
use rustpython_ast::{Ranged, Visitor};

pub(super) fn validate(body: &[ast::Stmt]) -> Vec<(u32, String)> {
    #[derive(Default)]
    struct Definitions {
        repeated: usize,
        errors: Vec<(u32, String)>,
    }
    impl Visitor for Definitions {
        fn visit_stmt_class_def(&mut self, node: ast::StmtClassDef) {
            if self.repeated > 0 {
                self.errors.push((node.start().into(), "class definitions cannot execute repeatedly inside a loop; define the class once outside the loop".into()));
            }
            self.generic_visit_stmt_class_def(node);
        }
        fn visit_stmt_for(&mut self, node: ast::StmtFor) {
            self.repeated += 1;
            for statement in node.body {
                self.visit_stmt(statement);
            }
            self.repeated -= 1;
            for statement in node.orelse {
                self.visit_stmt(statement);
            }
        }
        fn visit_stmt_while(&mut self, node: ast::StmtWhile) {
            self.repeated += 1;
            for statement in node.body {
                self.visit_stmt(statement);
            }
            self.repeated -= 1;
            for statement in node.orelse {
                self.visit_stmt(statement);
            }
        }
        fn visit_stmt_async_for(&mut self, node: ast::StmtAsyncFor) {
            self.repeated += 1;
            for statement in node.body {
                self.visit_stmt(statement);
            }
            self.repeated -= 1;
            for statement in node.orelse {
                self.visit_stmt(statement);
            }
        }
        fn visit_stmt_function_def(&mut self, node: ast::StmtFunctionDef) {
            let repeated = std::mem::replace(&mut self.repeated, 0);
            self.generic_visit_stmt_function_def(node);
            self.repeated = repeated;
        }
        fn visit_stmt_async_function_def(&mut self, node: ast::StmtAsyncFunctionDef) {
            let repeated = std::mem::replace(&mut self.repeated, 0);
            self.generic_visit_stmt_async_function_def(node);
            self.repeated = repeated;
        }
    }
    let mut definitions = Definitions::default();
    for statement in body {
        definitions.visit_stmt(statement.clone());
    }
    definitions.errors
}
