use super::{Lowering, b, p, r};
use rustpython_ast::Ranged;

impl Lowering<'_> {
    pub(super) fn joined_read_for_statement(
        &mut self,
        node: &p::StmtFor,
    ) -> Result<Option<Vec<r::Stmt>>, String> {
        if self.capture_graph.is_some()
            || !self.protected_locals.is_empty()
            || !crate::join_reads::report(self.program).contains_key(&u32::from(node.start()))
        {
            return Ok(None);
        }
        let span = self.span(node);
        let source = self.temporary();
        let value = self.expression(&node.iter)?;
        let source_binding = b::binding(&source, None, Some(value), span);
        let iterator = b::try_expr(
            b::method(b::name(&source, span), "locked_iter", vec![], span),
            span,
        );
        let temporary = self.temporary();
        let flag = (!node.orelse.is_empty()).then(|| self.temporary());
        self.loops.push(flag.clone());
        let yielded = b::try_expr(b::name(&temporary, span), span);
        let source_type = self.kind(&node.iter)?;
        let yielded = self.coerce(
            yielded,
            &source_type.iterable_element().ok_or("not an iterable")?,
            &self.target_type(&node.target)?,
            span,
        )?;
        let mut body = vec![b::stmt(self.store(&node.target, yielded)?, span)];
        body.extend(self.statements(&node.body)?);
        self.loops.pop();
        let for_loop = b::expr(
            r::ExprKind::ForLoop(Box::new(r::ForLoop {
                pat: b::pattern(&temporary, false, span),
                iter: iterator,
                body: b::block(body, span),
                label: None,
                kind: r::ForLoopKind::For,
            })),
            span,
        );
        let mut output = Vec::new();
        if let Some(name) = &flag {
            output.push(b::binding(name, None, Some(b::lit_bool(true, span)), span));
        }
        // Keep the list owner alive outside the borrowed iterator, and release
        // the guard before a for-else clause or any subsequent source statement.
        output.push(b::stmt(
            b::block_expr(vec![source_binding, b::stmt(for_loop, span)], None, span),
            span,
        ));
        if let Some(name) = flag {
            let else_body = b::block(self.statements(&node.orelse)?, span);
            output.push(b::stmt(
                b::expr(r::ExprKind::If(b::name(&name, span), else_body, None), span),
                span,
            ));
        }
        Ok(Some(output))
    }
}
