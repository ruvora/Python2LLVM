//! Source deletion is distinct from exception-handler binding cleanup: missing
//! bindings raise errors, and partially completed multi-target deletes persist.
use super::*;
impl CompatProgram {
    pub(super) fn validate_delete_target(&self, target: &p::Expr) -> Result<(), String> {
        match target {
            p::Expr::Name(_) => Ok(()),
            p::Expr::Tuple(node) => node
                .elts
                .iter()
                .try_for_each(|value| self.validate_delete_target(value)),
            p::Expr::List(node) => node
                .elts
                .iter()
                .try_for_each(|value| self.validate_delete_target(value)),
            p::Expr::Attribute(node) => self.validate_expr(&node.value),
            p::Expr::Subscript(_) => self.validate_target(target),
            _ => Err(self.diagnostic(
                target,
                "this deletion target requires native slice-deletion support",
            )),
        }
    }
}
impl Generator {
    pub(super) fn delete_target(
        &mut self,
        target: &p::Expr,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(target);
        let mut statements = Vec::new();
        let call = match target {
            p::Expr::Name(node) => {
                let name = scope.mangle(node.id.as_str());
                let (method, namespace, lexical) = if (scope.function
                    || (scope.class_body && scope.nonlocals.contains(&name)))
                    && !scope.globals.contains(&name)
                {
                    ("source_delete_lexical", "locals", true)
                } else if scope.class_body && !scope.globals.contains(&name) {
                    ("class_namespace_delete", "namespace", false)
                } else {
                    ("source_delete_global", "globals", false)
                };
                let mut arguments = vec![b::name(namespace, span), b::lit_str(&name, span)];
                if lexical {
                    arguments.push(b::lit_bool(scope.locals.contains(&name), span));
                }
                b::method(b::name("heap", span), method, arguments, span)
            }
            p::Expr::Tuple(node) => {
                for value in &node.elts {
                    statements.extend(self.delete_target(value, scope)?);
                }
                return Ok(statements);
            }
            p::Expr::List(node) => {
                for value in &node.elts {
                    statements.extend(self.delete_target(value, scope)?);
                }
                return Ok(statements);
            }
            p::Expr::Attribute(node) => {
                let value = self.expression(&node.value, scope)?;
                let value = self.rooted(value, &mut statements, span);
                b::method(
                    b::name("heap", span),
                    "delete_attribute",
                    vec![
                        b::name(&value, span),
                        b::lit_str(&scope.mangle(node.attr.as_str()), span),
                    ],
                    span,
                )
            }
            p::Expr::Subscript(node) => {
                let value = self.expression(&node.value, scope)?;
                let value = self.rooted(value, &mut statements, span);
                if let p::Expr::Slice(slice) = &*node.slice {
                    let mut args = vec![self.heap_ref(span), b::name(&value, span)];
                    for part in [&slice.lower, &slice.upper, &slice.step] {
                        args.push(if let Some(part) = part {
                            let expression = self.expression(part, scope)?;
                            let name = self.rooted(expression, &mut statements, span);
                            b::call("Some", vec![b::name(&name, span)], span)
                        } else {
                            b::name("None", span)
                        });
                    }
                    statements.push(b::stmt(
                        b::try_expr(b::call(&path("delete_slice"), args, span), span),
                        span,
                    ));
                    return Ok(statements);
                }
                let index = self.expression(&node.slice, scope)?;
                let index = self.rooted(index, &mut statements, span);
                b::call(
                    &path("delete_item"),
                    vec![
                        self.heap_ref(span),
                        b::name(&value, span),
                        b::name(&index, span),
                    ],
                    span,
                )
            }
            _ => unreachable!("validated deletion target"),
        };
        statements.push(b::stmt(b::try_expr(call, span), span));
        Ok(statements)
    }
}
