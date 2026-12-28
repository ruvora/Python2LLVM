use super::{owned_lists_with_transfers, owned_maps, summaries};
use crate::frontend::{Diagnostic, OwnershipMarker, Program, diagnostic, ownership_marker};
use crate::types::Type;
use rustpython_ast::{Ranged, Visitor};
use rustpython_parser::ast;
use std::collections::{BTreeMap, BTreeSet};

const SHARED: &str = r#"Annotated[T, "pyrustc:shared"]"#;
const TRANSFER: &str = r#"Annotated[T, "pyrustc:transfer"]"#;

pub fn enforce(program: &mut Program) -> Result<(), Vec<Diagnostic>> {
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&program.body, &mut declarations);
    let mut definitions = BTreeMap::new();
    for statement in declarations {
        let name = match statement {
            ast::Stmt::FunctionDef(function) => function.name,
            ast::Stmt::AsyncFunctionDef(function) => function.name,
            _ => continue,
        };
        *definitions.entry(name.to_string()).or_insert(0) += 1;
    }
    let effects = summaries(program);
    let mut checker = Checker {
        program,
        effects,
        definitions,
        scope: Scope::Module,
        diagnostics: Vec::new(),
        transfers: BTreeMap::new(),
    };
    for statement in &program.body {
        checker.visit_stmt(statement.clone());
    }
    if checker.diagnostics.is_empty() {
        program.ownership_transfers = checker.transfers;
        Ok(())
    } else {
        Err(checker.diagnostics)
    }
}

fn container(ty: &Type) -> bool {
    matches!(ty, Type::List(_) | Type::Dict(_, _) | Type::Set(_))
}

enum Scope {
    Module,
    Unverified,
    Function(BTreeSet<String>),
}

struct Body<'a> {
    program: &'a Program,
    locals: BTreeMap<String, Type>,
    shared: BTreeSet<String>,
    outside: BTreeSet<String>,
    returns: Vec<ast::StmtReturn>,
}

impl Visitor for Body<'_> {
    fn visit_stmt_ann_assign(&mut self, node: ast::StmtAnnAssign) {
        if let ast::Expr::Name(name) = node.target.as_ref()
            && let Some(ty) = self.program.expression_type(&node.target)
        {
            self.locals.insert(name.id.to_string(), ty.clone());
            if matches!(
                ownership_marker(&node.annotation),
                Some(OwnershipMarker::Shared)
            ) {
                self.shared.insert(name.id.to_string());
            }
        }
    }

    fn visit_stmt_global(&mut self, node: ast::StmtGlobal) {
        self.outside
            .extend(node.names.into_iter().map(|name| name.to_string()));
    }

    fn visit_stmt_nonlocal(&mut self, node: ast::StmtNonlocal) {
        self.outside
            .extend(node.names.into_iter().map(|name| name.to_string()));
    }

    fn visit_stmt_return(&mut self, node: ast::StmtReturn) {
        self.returns.push(node);
    }

    fn visit_stmt_function_def(&mut self, _: ast::StmtFunctionDef) {}
    fn visit_stmt_async_function_def(&mut self, _: ast::StmtAsyncFunctionDef) {}
    fn visit_stmt_class_def(&mut self, _: ast::StmtClassDef) {}
}

struct Checker<'a> {
    program: &'a Program,
    effects: BTreeMap<String, super::FunctionEffects>,
    definitions: BTreeMap<String, usize>,
    scope: Scope,
    diagnostics: Vec<Diagnostic>,
    transfers: BTreeMap<String, BTreeSet<String>>,
}

impl Checker<'_> {
    fn error(&mut self, node: &impl Ranged, message: String) {
        let diagnostic = diagnostic(
            &self.program.source,
            &self.program.filename,
            self.program.source_offset(node.start().into()),
            message,
        );
        self.diagnostics
            .push(if let Some(map) = &self.program.source_map {
                map.remap_diagnostic(&diagnostic)
            } else {
                diagnostic
            });
    }

    fn binding(&mut self, annotation: &ast::Expr, description: &str, proven: bool) {
        let ty = self.program.expression_type(annotation);
        match ownership_marker(annotation) {
            Some(OwnershipMarker::Transfer) => self.error(
                annotation,
                format!("{TRANSFER} is only valid on a container return annotation"),
            ),
            Some(OwnershipMarker::Shared) if !ty.is_some_and(container) => self.error(
                annotation,
                format!("{SHARED} requires a list, dict, or set type"),
            ),
            None if !proven && ty.is_some_and(container) => self.error(
                annotation,
                format!("{description} requires {SHARED} because ownership could not be proven"),
            ),
            _ => {}
        }
    }

    fn parameter(&mut self, argument: &ast::Arg, borrowed: bool) {
        if let Some(annotation) = &argument.annotation {
            self.binding(
                annotation,
                &format!("parameter '{}'", argument.arg),
                borrowed,
            );
        }
    }

    fn return_transfer(&mut self, annotation: &ast::Expr, supported: bool) -> bool {
        let ty = self.program.expression_type(annotation);
        match ownership_marker(annotation) {
            Some(OwnershipMarker::Transfer) => {
                if !supported || !ty.is_some_and(super::effects::scalar_list) {
                    self.error(
                        annotation,
                        "ownership transfer requires a scalar list return in a single synchronous module-level function definition".into(),
                    );
                    return false;
                }
                true
            }
            Some(OwnershipMarker::Shared) => {
                self.binding(annotation, "return type", false);
                false
            }
            None => {
                if ty.is_some_and(container) {
                    self.error(
                        annotation,
                        format!("container return requires {SHARED} or {TRANSFER}"),
                    );
                }
                false
            }
        }
    }

    fn transferred_names(&mut self, body: &Body<'_>, annotation: &ast::Expr) -> BTreeSet<String> {
        if body.returns.is_empty() {
            self.error(
                annotation,
                "ownership transfer requires a return of a fresh local list by name".into(),
            );
        }
        let mut names = BTreeSet::new();
        for returned in &body.returns {
            match returned.value.as_deref() {
                Some(ast::Expr::Name(name))
                    if body
                        .locals
                        .get(name.id.as_str())
                        .is_some_and(super::effects::scalar_list)
                        && !body.shared.contains(name.id.as_str()) =>
                {
                    names.insert(name.id.to_string());
                }
                _ => self.error(
                    returned,
                    "ownership transfer requires returning a fresh local list by name".into(),
                ),
            }
        }
        names
    }

    fn function(
        &mut self,
        name: &str,
        args: &ast::Arguments,
        returns: Option<&ast::Expr>,
        statements: Vec<ast::Stmt>,
        synchronous: bool,
    ) {
        let program = self.program;
        let signature = (matches!(self.scope, Scope::Module) && synchronous)
            .then(|| program.functions.get(name))
            .flatten()
            .filter(|_| !program.generator_functions.contains_key(name));
        let borrowed = signature
            .and_then(|_| self.effects.get(name))
            .map(|effect| effect.borrowed_parameters.clone())
            .unwrap_or_default();
        for arg in args
            .posonlyargs
            .iter()
            .chain(&args.args)
            .chain(&args.kwonlyargs)
        {
            self.parameter(
                &arg.def,
                arg.default.is_none() && borrowed.contains(arg.def.arg.as_str()),
            );
        }
        for arg in [args.vararg.as_deref(), args.kwarg.as_deref()]
            .into_iter()
            .flatten()
        {
            self.parameter(arg, false);
        }
        let transfer = returns.filter(|annotation| {
            self.return_transfer(
                annotation,
                signature.is_some() && self.definitions.get(name) == Some(&1),
            )
        });

        let scope = if let Some(signature) = signature {
            let mut body = Body {
                program,
                locals: BTreeMap::new(),
                shared: BTreeSet::new(),
                outside: BTreeSet::new(),
                returns: Vec::new(),
            };
            for statement in &statements {
                body.visit_stmt(statement.clone());
            }
            body.locals.retain(|name, _| {
                !body.outside.contains(name)
                    && !signature.parameters.iter().any(|(param, _)| param == name)
            });
            let names = transfer.map_or_else(BTreeSet::new, |annotation| {
                self.transferred_names(&body, annotation)
            });
            let mut variables = body.locals.clone();
            variables.extend(signature.parameters.iter().cloned());
            let mut proven = owned_lists_with_transfers(&statements, &variables, program, &names);
            if let Some(annotation) = transfer {
                for name in names.difference(&proven) {
                    self.error(annotation, format!("cannot transfer '{name}' because it may alias, escape, or have an unsupported lifetime"));
                }
                if !names.is_empty() && names.is_subset(&proven) {
                    self.transfers.insert(name.to_owned(), names);
                }
            }
            proven.extend(owned_maps(&statements, &variables, program));
            proven.retain(|name| body.locals.contains_key(name));
            Scope::Function(proven)
        } else {
            Scope::Unverified
        };
        self.visit_body(scope, statements);
    }

    fn visit_body(&mut self, scope: Scope, statements: Vec<ast::Stmt>) {
        let previous = std::mem::replace(&mut self.scope, scope);
        for statement in statements {
            self.visit_stmt(statement);
        }
        self.scope = previous;
    }
}

impl Visitor for Checker<'_> {
    fn visit_stmt_ann_assign(&mut self, node: ast::StmtAnnAssign) {
        let (description, proven) = match node.target.as_ref() {
            ast::Expr::Name(name) => match &self.scope {
                Scope::Module => (format!("global container '{}'", name.id), false),
                Scope::Unverified => (format!("binding '{}'", name.id), false),
                Scope::Function(owned) => (
                    format!("binding '{}'", name.id),
                    owned.contains(name.id.as_str()),
                ),
            },
            ast::Expr::Attribute(attribute) => (format!("field '{}'", attribute.attr), false),
            _ => ("binding".to_owned(), false),
        };
        self.binding(&node.annotation, &description, proven);
    }

    fn visit_stmt_function_def(&mut self, node: ast::StmtFunctionDef) {
        self.function(
            node.name.as_str(),
            &node.args,
            node.returns.as_deref(),
            node.body,
            true,
        );
    }

    fn visit_stmt_async_function_def(&mut self, node: ast::StmtAsyncFunctionDef) {
        self.function(
            node.name.as_str(),
            &node.args,
            node.returns.as_deref(),
            node.body,
            false,
        );
    }

    fn visit_stmt_class_def(&mut self, node: ast::StmtClassDef) {
        self.visit_body(Scope::Unverified, node.body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::analyze;

    fn checked(source: &str) -> Program {
        analyze(source, "strict.py").unwrap_or_else(|errors| panic!("{errors:?}"))
    }

    #[test]
    fn accepts_borrowed_parameters_owned_locals_and_explicit_sharing() {
        let mut program = checked(
            r#"from typing import Annotated
saved: Annotated[list[int], "pyrustc:shared"] = []
def size(items: list[int]) -> int:
    return len(items)
def work() -> int:
    values: list[int] = [1]
    counts: dict[int, int] = {1: 2}
    return size(values) + counts[1]
def alias(values: Annotated[list[int], "pyrustc:shared"]) -> Annotated[list[int], "pyrustc:shared"]:
    return values
"#,
        );
        enforce(&mut program).unwrap();
        assert!(program.ownership_transfers.is_empty());
    }

    #[test]
    fn requires_sharing_for_global_container_and_unproven_local_and_parameter() {
        let mut program = checked(
            r#"saved: list[int] = []
def alias(values: list[int]) -> list[int]:
    copy: list[int] = values
    return copy
"#,
        );
        let errors = enforce(&mut program).unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        for (message, line) in [
            ("global container 'saved'", 1),
            ("parameter 'values'", 2),
            ("container return", 2),
            ("binding 'copy'", 3),
        ] {
            assert!(
                errors.iter().any(|err| {
                    err.filename == "strict.py" && err.line == line && err.message.contains(message)
                }),
                "{message} line {line}: {errors:?}"
            );
        }
        assert!(program.ownership_transfers.is_empty());
    }

    #[test]
    fn records_proven_local_names_on_each_return_branch() {
        let mut program = checked(
            r#"from typing import Annotated
def make(flag: bool) -> Annotated[list[int], "pyrustc:transfer"]:
    first: list[int] = [1]
    second: list[int] = [2]
    if flag:
        return first
    second.append(3)
    return second
"#,
        );
        enforce(&mut program).unwrap();
        assert_eq!(
            program.ownership_transfers,
            BTreeMap::from([(
                "make".into(),
                BTreeSet::from(["first".into(), "second".into()]),
            )])
        );
    }

    #[test]
    fn transfer_rejects_aliasing_and_leaves_no_partial_plan() {
        let mut program = checked(
            r#"from typing import Annotated
def good() -> Annotated[list[int], "pyrustc:transfer"]:
    owned: list[int] = [1]
    return owned
def bad() -> Annotated[list[int], "pyrustc:transfer"]:
    values: list[int] = [2]
    share: Annotated[list[int], "pyrustc:shared"] = values
    return values
"#,
        );
        let errors = enforce(&mut program).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|err| err.message.contains("cannot transfer 'values'")),
            "{errors:?}"
        );
        assert!(program.ownership_transfers.is_empty());
    }

    #[test]
    fn transfer_requires_local_name_and_rejects_async_functions() {
        for (declaration, body, expected) in [
            (
                "def make()",
                "    return [1]",
                "returning a fresh local list by name",
            ),
            (
                "def make(values: Annotated[list[int], \"pyrustc:shared\"])",
                "    return values",
                "returning a fresh local list by name",
            ),
            (
                "async def make()",
                "    return [1]",
                "single synchronous module-level function definition",
            ),
        ] {
            let source = format!(
                "from typing import Annotated\n{declaration} -> Annotated[list[int], \"pyrustc:transfer\"]:\n{body}\n"
            );
            let mut program = checked(&source);
            let errors = enforce(&mut program).unwrap_err();
            assert!(
                errors.iter().any(|error| error.message.contains(expected)),
                "{errors:?}"
            );
        }
    }
}
