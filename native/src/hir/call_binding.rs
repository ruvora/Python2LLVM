use super::*;

impl Module {
    pub(super) fn parameters(
        &self,
        function: &py::StmtFunctionDef,
        bindings: &BTreeSet<String>,
        receiver: Option<usize>,
    ) -> Result<Vec<Parameter>, Diagnostic> {
        let args = &function.args;
        if args.vararg.is_some() || args.kwarg.is_some() {
            return Err(unsupported(function, "native calls require fixed parameters"));
        }
        if receiver.is_some() && args.posonlyargs.is_empty() && args.args.is_empty() {
            return Err(unsupported(function, "an instance method needs a positional receiver"));
        }
        let mut seen = BTreeSet::new();
        let mut params = Vec::new();
        for (kind, args) in [
            (ParameterKind::PositionOnly, &args.posonlyargs),
            (ParameterKind::PositionOrKeyword, &args.args),
            (ParameterKind::KeywordOnly, &args.kwonlyargs),
        ] {
            for arg in args {
                let def = &arg.def;
                let name = def.arg.to_string();
                if !seen.insert(name.clone()) {
                    return Err(unsupported(def, "duplicate parameter"));
                }
                let annotation = |value: &py::Expr| {
                    if annotation_shadowed(value, bindings) {
                        return Err(unsupported(value, "annotation refers to a rebound builtin"));
                    }
                    self.annotation(value)
                };
                let ty = match receiver.filter(|_| params.is_empty()) {
                    Some(class) => {
                        let ty = Ty::Record(class);
                        if arg.default.is_some() {
                            return Err(unsupported(def, "a receiver cannot have a default"));
                        }
                        if let Some(value) = &def.annotation {
                            let provided = annotation(value)?;
                            if provided != ty {
                                return Err(mismatch(span(def), &ty, &provided));
                            }
                        }
                        ty
                    }
                    None => annotation(def.annotation.as_deref().ok_or_else(|| {
                        unsupported(def, "parameter requires a supported type annotation")
                    })?)?,
                };
                let default = arg.default.as_deref().map(|value| default_value(&ty, value)).transpose()?;
                params.push(Parameter { name, ty, kind, default });
            }
        }
        Ok(params)
    }

    pub(super) fn prepare_defaults(
        &mut self,
        params: &mut [Parameter],
        entry: &mut Body,
        statements: &mut Vec<Statement>,
    ) -> Result<(), Diagnostic> {
        for param in params {
            let Some(DefaultValue::Definition(source)) = &param.default else { continue };
            let value = entry.expr_with_expected_type(self, source, Some(&param.ty))?;
            if value.ty != param.ty {
                return Err(mismatch(value.span, &param.ty, &value.ty));
            }
            let slot = LocalId(entry.locals.len());
            entry.locals.push(param.ty.clone());
            entry.initialized.insert(slot);
            statements.push(Statement::Assign(slot, value));
            let root = DefaultRoot { slot, ty: param.ty.clone() };
            self.default_roots.push(root.clone());
            param.default = Some(DefaultValue::Root(root));
        }
        Ok(())
    }
}

fn default_value(ty: &Ty, value: &py::Expr) -> Result<DefaultValue, Diagnostic> {
    let at = span(value);
    let result = if let Some(value) = literal(value) {
        constant(at, value)
    } else if let py::Expr::Constant(value) = value
        && let py::Constant::Str(text) = &value.value
    {
        Expression { ty: Ty::Str, span: at, kind: Expr::String(text.clone()) }
    } else {
        return Ok(DefaultValue::Definition(value.clone()));
    };
    let result = Body::coerce_optional(ty, result);
    if &result.ty != ty {
        return Err(mismatch(at, ty, &result.ty));
    }
    Ok(DefaultValue::Constant(result))
}

impl Body {
    fn default_root(&self, root: &DefaultRoot, at: Span) -> Result<Expression, Diagnostic> {
        let slot = if self.entry { Some(root.slot) } else { self.captured_roots.get(&root.slot).copied() };
        let slot = slot.filter(|slot| self.initialized.contains(slot)).ok_or_else(|| {
            Diagnostic::new("E1609 PossiblyUnbound", at, "the definition-time default is unavailable")
        })?;
        Ok(Expression { ty: root.ty.clone(), span: at, kind: Expr::Read(slot) })
    }

    pub(super) fn bind_call(
        &self,
        module: &Module,
        call: &py::ExprCall,
        params: &[Parameter],
        receiver: Option<Expression>,
        captured_roots: &[DefaultRoot],
    ) -> Result<CallArguments, Diagnostic> {
        let first = usize::from(receiver.is_some());
        let mut order = vec![None; params.len()];
        let mut inputs = Vec::with_capacity(call.args.len() + call.keywords.len());
        let mut valid = true;
        if let Some(value) = &receiver {
            if value.ty != params[0].ty {
                return Err(mismatch(value.span, &params[0].ty, &value.ty));
            }
            order[0] = Some(0);
        }
        let mut bind = |node, slot: Option<usize>| {
            if let Some(slot) = slot.filter(|&slot| order[slot].is_none()) {
                order[slot] = Some(inputs.len() + first);
            } else {
                valid = false;
            }
            inputs.push((node, slot));
        };
        for (offset, node) in call.args.iter().enumerate() {
            if matches!(node, py::Expr::Starred(_)) {
                return Err(unsupported(node, "expanded positional arguments are unsupported"));
            }
            let index = first + offset;
            let slot = params.get(index)
                .filter(|param| param.kind != ParameterKind::KeywordOnly)
                .map(|_| index);
            bind(node, slot);
        }
        let mut keywords = BTreeSet::new();
        for keyword in &call.keywords {
            let name = keyword.arg.as_ref().ok_or_else(|| {
                unsupported(keyword, "expanded keyword arguments are unsupported")
            })?;
            if !keywords.insert(name.as_str()) {
                return Err(unsupported(keyword, "repeated keyword argument"));
            }
            let slot = params.iter().position(|param| {
                param.name == name.as_str() && param.kind != ParameterKind::PositionOnly
            });
            bind(&keyword.value, slot);
        }
        valid &= params.iter().zip(&order).all(|(param, slot)| slot.is_some() || param.default.is_some());

        let mut source_order: Vec<_> = receiver.into_iter().collect();
        for (node, slot) in inputs {
            let expected = valid.then(|| slot.map(|slot| &params[slot].ty)).flatten();
            let value = self.expr_with_expected_type(module, node, expected)?;
            if let Some(ty) = expected && &value.ty != ty {
                return Err(mismatch(value.span, ty, &value.ty));
            }
            source_order.push(value);
        }
        if !valid {
            return Ok(CallArguments { source_order, parameter_order: None });
        }
        let mut parameter_order = Vec::with_capacity(params.len() + captured_roots.len());
        for (param, slot) in params.iter().zip(order) {
            if let Some(slot) = slot {
                parameter_order.push(slot);
                continue;
            }
            let value = match param.default.as_ref().expect("binding supplies a default") {
                DefaultValue::Constant(value) => value.clone(),
                DefaultValue::Root(root) => self.default_root(root, span(call))?,
                DefaultValue::Definition(_) => {
                    return Err(unsupported(call, "default has not completed initialization"));
                }
            };
            parameter_order.push(source_order.len());
            source_order.push(value);
        }
        for root in captured_roots {
            parameter_order.push(source_order.len());
            source_order.push(self.default_root(root, span(call))?);
        }
        Ok(CallArguments { source_order, parameter_order: Some(parameter_order) })
    }
}
