//! An additional native ABI for proven nonescaping scalar-list parameters.
//! Source functions and saved Callable values retain their ordinary shared ABI.
use super::{Lowering, Span, Type, b, p, r};
use std::collections::BTreeSet;

impl Lowering<'_> {
    pub(super) fn ownership_parameters(
        &self,
        function: &str,
        native_name: &str,
    ) -> BTreeSet<String> {
        if native_name != format!("py_owned_fn_{function}") {
            return BTreeSet::new();
        }
        crate::ownership::summaries(self.program)
            .get(function)
            .map(|effect| effect.borrowed_parameters.clone())
            .unwrap_or_default()
    }
    pub(super) fn ownership_parameter_type(
        &self,
        ty: &Type,
        span: Span,
    ) -> Result<Box<r::Ty>, String> {
        let Type::List(item) = ty else {
            return Err("borrow ABI requires a list parameter".into());
        };
        Ok(b::ty_path(
            "pyrustc_runtime::ListBorrow",
            vec![self.native_type(item, span)?],
            span,
        ))
    }
    pub(super) fn owned_function_items(&self) -> Result<Vec<Box<r::Item>>, String> {
        let summaries = crate::ownership::summaries(self.program);
        let mut lowering = self.clone();
        let mut items = Vec::new();
        for function in super::module_function_definitions(&self.program.body) {
            if summaries
                .get(function.name.as_str())
                .is_none_or(|effect| effect.borrowed_parameters.is_empty())
            {
                continue;
            }
            let signature = &self.program.functions[function.name.as_str()];
            items.push(lowering.lower_function_item(
                &function,
                signature,
                &format!("py_owned_fn_{}", function.name),
            )?);
        }
        Ok(items)
    }
    pub(super) fn ownership_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        let function = function.id.as_str();
        if self.variables.contains_key(function) || self.program.globals.contains_key(function) {
            return Ok(None);
        }
        let summaries = crate::ownership::summaries(self.program);
        let Some(summary) = summaries.get(function) else {
            return Ok(None);
        };
        if summary.borrowed_parameters.is_empty() {
            return Ok(None);
        }
        let Some(bound) = crate::ownership::call_parameters(self.program, function, call) else {
            return Ok(None);
        };
        let uses_owned=bound.iter().any(|(argument,parameter)| {
            summary.borrowed_parameters.contains(parameter)&&matches!(argument,p::Expr::Name(name) if self.owned_lists.contains(name.id.as_str()))
        });
        if !uses_owned {
            return Ok(None);
        }
        let span = self.span(call);
        let signature = &self.program.functions[function];
        let mut statements = vec![b::stmt(
            b::try_expr(
                b::call(
                    "pyrustc_runtime::ensure_function_defined",
                    vec![
                        b::borrow(self.context_slot(self.function_flags[function], span), span),
                        b::lit_str(&self.source_symbol_name(function), span),
                    ],
                    span,
                ),
                span,
            ),
            span,
        )];
        let evaluated = self.evaluate_call_arguments(call)?;
        let arguments = self.bind_checked_arguments(
            &signature.parameters,
            self.program.call_layouts.get(function),
            &evaluated,
            span,
            |parameter, expected| {
                let default = self
                    .defaults
                    .get(&(function.to_owned(), parameter.to_owned()))
                    .ok_or_else(|| format!("missing argument {parameter:?} for {function}"))?;
                let value = b::try_expr(
                    b::method(self.context_slot(default.index, span), "get", vec![], span),
                    span,
                );
                self.coerce(value, &default.ty, expected, span)
            },
        )?;
        statements.extend(evaluated.statements);
        let mut arguments = arguments
            .into_iter()
            .zip(&signature.parameters)
            .map(|(value, (name, _))| {
                if summary.borrowed_parameters.contains(name) {
                    b::call(
                        "pyrustc_runtime::borrow_list",
                        vec![b::borrow(value, span)],
                        span,
                    )
                } else {
                    value
                }
            })
            .collect::<Vec<_>>();
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let result = b::try_expr(
            b::call(&format!("py_owned_fn_{function}"), arguments, span),
            span,
        );
        Ok(Some(b::block_expr(statements, Some(result), span)))
    }
}
