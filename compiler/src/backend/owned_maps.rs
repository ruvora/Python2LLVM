use super::{Lowering, Type, b, p, r};
use rustc_span::Span;

impl Lowering<'_> {
    pub(super) fn owned_map_type(&self, ty: &Type, span: Span) -> Result<Box<r::Ty>, String> {
        Ok(match ty {
            Type::Dict(k, v) if k.as_ref() == &Type::Int => b::ty_path(
                "pyrustc_runtime::OwnedIntDict",
                vec![self.native_type(v, span)?],
                span,
            ),
            Type::Dict(k, v) => b::ty_path(
                "pyrustc_runtime::OwnedDict",
                vec![self.native_type(k, span)?, self.native_type(v, span)?],
                span,
            ),
            Type::Set(t) if t.as_ref() == &Type::Int => {
                b::ty_path("pyrustc_runtime::OwnedIntSet", vec![], span)
            }
            Type::Set(t) => b::ty_path(
                "pyrustc_runtime::OwnedSet",
                vec![self.native_type(t, span)?],
                span,
            ),
            _ => return Err("owned map has non-map type".into()),
        })
    }
    pub(super) fn owned_map_literal(&mut self, e: &p::Expr) -> Result<Box<r::Expr>, String> {
        let span = self.span(e);
        match e {
            p::Expr::Dict(d) => {
                let Type::Dict(kt, vt) = self.kind(e)? else {
                    return Err("invalid owned dictionary type".into());
                };
                let name = self.temporary();
                let native = self.owned_map_type(&self.kind(e)?, span)?;
                let constructor = if kt.as_ref() == &Type::Int {
                    "pyrustc_runtime::OwnedIntDict::new"
                } else {
                    "pyrustc_runtime::OwnedDict::new"
                };
                let mut statements = vec![b::binding(
                    &name,
                    Some(native),
                    Some(b::call(constructor, vec![], span)),
                    span,
                )];
                for (key, value) in d.keys.iter().zip(&d.values) {
                    let key = key
                        .as_ref()
                        .ok_or("owned dictionary unpacking is not selected")?;
                    let lowered = self.expression(key)?;
                    let lowered = self.coerce(lowered, &self.kind(key)?, &kt, self.span(key))?;
                    let key_name = self.temporary();
                    statements.push(b::binding(&key_name, None, Some(lowered), span));
                    let lowered = self.expression(value)?;
                    let lowered =
                        self.coerce(lowered, &self.kind(value)?, &vt, self.span(value))?;
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(
                                b::name(&name, span),
                                "set",
                                vec![b::name(&key_name, span), lowered],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ));
                }
                Ok(b::block_expr(statements, Some(b::name(&name, span)), span))
            }
            p::Expr::Set(s) => {
                let Type::Set(t) = self.kind(e)? else {
                    return Err("invalid owned set type".into());
                };
                let mut statements = Vec::new();
                let mut values = Vec::new();
                for item in &s.elts {
                    let value = self.expression(item)?;
                    let value = self.coerce(value, &self.kind(item)?, &t, self.span(item))?;
                    let name = self.temporary();
                    statements.push(b::binding(&name, None, Some(value), span));
                    values.push(b::name(&name, span));
                }
                let array = b::expr(r::ExprKind::Array(values.into()), span);
                let constructor = if t.as_ref() == &Type::Int {
                    "pyrustc_runtime::OwnedIntSet::from_vec"
                } else {
                    "pyrustc_runtime::OwnedSet::from_vec"
                };
                let value = b::try_expr(
                    b::call(
                        constructor,
                        vec![b::call("Vec::from", vec![array], span)],
                        span,
                    ),
                    span,
                );
                Ok(b::block_expr(statements, Some(value), span))
            }
            p::Expr::Call(_) => {
                let constructor = if self.kind(e)? == Type::Set(Box::new(Type::Int)) {
                    "pyrustc_runtime::OwnedIntSet::new"
                } else {
                    "pyrustc_runtime::OwnedSet::new"
                };
                Ok(b::call(constructor, vec![], span))
            }
            _ => Err("owned map initialization is not selected".into()),
        }
    }
    pub(super) fn owned_map_iterable(
        &mut self,
        e: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(e);
        let (name, method) = match e {
            p::Expr::Name(n) if self.owned_maps.contains(n.id.as_str()) => (n.id.as_str(), "iter"),
            p::Expr::Call(c) if c.args.is_empty() && c.keywords.is_empty() => {
                let p::Expr::Attribute(a) = &*c.func else {
                    return Ok(None);
                };
                let p::Expr::Name(n) = &*a.value else {
                    return Ok(None);
                };
                if !self.owned_maps.contains(n.id.as_str()) {
                    return Ok(None);
                }
                let method = match a.attr.as_str() {
                    "keys" => "iter",
                    "values" => "values_iter",
                    "items" => "items_iter",
                    _ => return Ok(None),
                };
                (n.id.as_str(), method)
            }
            _ => return Ok(None),
        };
        Ok(Some(b::try_expr(
            b::method(
                b::borrow(b::name(&format!("py_v_{name}"), span), span),
                method,
                vec![],
                span,
            ),
            span,
        )))
    }
}
