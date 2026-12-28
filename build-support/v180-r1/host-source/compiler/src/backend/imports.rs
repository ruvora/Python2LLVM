use super::{Lowering, b, p, r};
impl Lowering<'_> {
    pub(super) fn import_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        if !matches!(
            function.id.as_str(),
            "_pyrust_import_value" | "_pyrust_module_get" | "_pyrust_check_import_symbol"
        ) {
            return Ok(None);
        }
        let strings = call
            .args
            .iter()
            .map(|argument| match argument {
                p::Expr::Constant(value) => match &value.value {
                    p::Constant::Str(value) => Ok(value.as_str()),
                    _ => Err("import metadata must be literal strings"),
                },
                _ => Err("import metadata must be literal strings"),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let [source, module, name] = strings.as_slice() else {
            return Err("invalid import metadata".into());
        };
        let span = self.span(call);
        let offset = self.program.source_offset(call.range.start().into());
        let location = self
            .program
            .source_map
            .as_ref()
            .and_then(|mapping| mapping.resolve(offset));
        let (filename, line) = location
            .map(|location| (location.filename, location.line))
            .unwrap_or_else(|| {
                (
                    self.program.filename.clone(),
                    self.program.source[..offset as usize]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1,
                )
            });
        let checked = |value| {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::at_source",
                    vec![
                        value,
                        b::lit_str(&filename, span),
                        b::lit_int(line as i64, span),
                        b::lit_str("<module>", span),
                    ],
                    span,
                ),
                span,
            )
        };
        let module_value = function.id.as_str() == "_pyrust_module_get";
        let module_path = self
            .program
            .source_map
            .as_ref()
            .and_then(|map| map.files().iter().find(|file| file.name == *module))
            .map(|file| b::call("Some", vec![b::lit_str(&file.filename, span)], span))
            .unwrap_or_else(|| b::name("None", span));
        let result = if function.id.as_str() == "_pyrust_check_import_symbol" {
            if let Some(flag) = self.function_flags.get(*source) {
                checked(b::call(
                    "pyrustc_runtime::ensure_import_defined_with_path",
                    vec![
                        b::borrow(self.context_slot(*flag, span), span),
                        b::lit_str(module, span),
                        b::lit_str(name, span),
                        module_path.clone(),
                    ],
                    span,
                ))
            } else if self
                .program
                .globals
                .contains_key(&format!("_pyrust_generic_defined_{source}"))
            {
                checked(b::call(
                    "pyrustc_runtime::ensure_import_defined_with_path",
                    vec![
                        b::borrow(
                            self.global_slot(&format!("_pyrust_generic_defined_{source}"), span)?,
                            span,
                        ),
                        b::lit_str(module, span),
                        b::lit_str(name, span),
                        module_path.clone(),
                    ],
                    span,
                ))
            } else if let Some(info) = self.program.exception_classes.get(*source) {
                checked(b::call(
                    "pyrustc_runtime::ensure_import_defined_with_path",
                    vec![
                        b::borrow(self.global_slot(&info.flag, span)?, span),
                        b::lit_str(module, span),
                        b::lit_str(name, span),
                        module_path.clone(),
                    ],
                    span,
                ))
            } else if self.program.classes.contains_key(*source) {
                let value = checked(b::call(
                    "pyrustc_runtime::import_value_with_path",
                    vec![
                        b::borrow(self.class_token_slot(source, span)?, span),
                        b::lit_str(module, span),
                        b::lit_str(name, span),
                        module_path.clone(),
                    ],
                    span,
                ));
                b::block_expr(vec![b::stmt(value, span)], Some(b::unit(span)), span)
            } else {
                return Err(self.error(call, "imported symbol metadata is missing"));
            }
        } else {
            checked(b::call(
                if module_value {
                    "pyrustc_runtime::module_value_with_path"
                } else {
                    "pyrustc_runtime::import_value_with_path"
                },
                vec![
                    b::borrow(self.global_slot(source, span)?, span),
                    b::lit_str(module, span),
                    b::lit_str(name, span),
                    module_path.clone(),
                ],
                span,
            ))
        };
        Ok(Some(result))
    }
}
