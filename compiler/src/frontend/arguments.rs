use super::*;

impl Checker<'_> {
    pub(super) fn check_opaque_unpacking(
        &mut self,
        call: &ast::ExprCall,
        parameters: &[(String, Type)],
        scope: &mut Scope,
    ) -> bool {
        if !call
            .args
            .iter()
            .any(|argument| matches!(argument, ast::Expr::Starred(_)))
            && !call.keywords.iter().any(|keyword| keyword.arg.is_none())
        {
            return false;
        }
        let names = parameters
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let layout = CallLayout {
            positional: names.clone(),
            positional_only: names.into_iter().collect(),
            ..CallLayout::default()
        };
        self.check_shaped_arguments(call, parameters, scope, "_pyrust_opaque_callable", &layout);
        true
    }
    pub(super) fn check_shaped_arguments(
        &mut self,
        call: &ast::ExprCall,
        parameters: &[(String, Type)],
        scope: &mut Scope,
        function: &str,
        layout: &CallLayout,
    ) {
        let mut stars = BTreeMap::new();
        let mut dynamic = call.keywords.iter().any(|keyword| keyword.arg.is_none());
        for (index, argument) in call.args.iter().enumerate() {
            if let ast::Expr::Starred(star) = argument {
                let empty_context = match &*star.value {
                    ast::Expr::List(value) if value.elts.is_empty() => {
                        Some(Type::List(Box::new(Type::None)))
                    }
                    ast::Expr::Dict(value) if value.keys.is_empty() => {
                        Some(Type::Dict(Box::new(Type::None), Box::new(Type::None)))
                    }
                    _ => None,
                };
                let actual = self.expression(&star.value, scope, empty_context.as_ref());
                self.remember(argument, actual.clone());
                dynamic |= !matches!(actual, Type::Tuple(_));
                stars.insert(index, actual);
            }
        }
        if dynamic {
            self.check_dynamic_arguments(call, parameters, scope, layout, &stars);
            return;
        }
        let positional = layout
            .positional
            .iter()
            .filter_map(|name| parameters.iter().find(|(parameter, _)| parameter == name))
            .collect::<Vec<_>>();
        let vararg = layout
            .vararg
            .as_ref()
            .and_then(|name| parameters.iter().find(|(parameter, _)| parameter == name));
        let kwarg = layout
            .kwarg
            .as_ref()
            .and_then(|name| parameters.iter().find(|(parameter, _)| parameter == name));
        let varitem = vararg.and_then(|(_, ty)| match ty {
            Type::TupleVar(item) => Some(item.as_ref()),
            _ => None,
        });
        let kwitem = kwarg.and_then(|(_, ty)| match ty {
            Type::Dict(_, value) => Some(value.as_ref()),
            _ => None,
        });
        let mut supplied = BTreeSet::new();
        let mut index = 0;
        for (argument_index, argument) in call.args.iter().enumerate() {
            let expected = positional.get(index).map(|(_, ty)| ty).or(varitem);
            if let ast::Expr::Starred(_) = argument {
                let actual = stars[&argument_index].clone();
                if let Type::Tuple(items) = actual {
                    for item in items {
                        if let Some((name, expected)) = positional.get(index) {
                            self.require(argument, expected, &item);
                            supplied.insert(name.clone());
                        } else if let Some(expected) = varitem {
                            self.require(argument, expected, &item);
                        } else {
                            self.error(argument, "too many positional arguments");
                        }
                        index += 1;
                    }
                } else {
                    self.error(
                        argument,
                        "positional unpacking requires a fixed tuple at this call boundary",
                    );
                }
                continue;
            }
            let actual = self.expression(argument, scope, expected);
            if let Some(expected) = expected {
                self.require(argument, expected, &actual);
            } else {
                self.error(argument, "too many positional arguments");
            }
            if let Some((name, _)) = positional.get(index) {
                supplied.insert(name.clone());
            }
            index += 1;
        }
        for keyword in &call.keywords {
            let Some(name) = keyword.arg.as_ref().map(|name| name.as_str()) else {
                self.expression(&keyword.value, scope, None);
                self.error(
                    &keyword.value,
                    "dynamic keyword unpacking requires a checked keyword pack",
                );
                continue;
            };
            let positional_only = self
                .positional_only
                .get(function)
                .is_some_and(|names| names.contains(name));
            let parameter = parameters.iter().find(|(parameter, _)| {
                parameter == name
                    && Some(parameter) != layout.vararg.as_ref()
                    && Some(parameter) != layout.kwarg.as_ref()
                    && !positional_only
            });
            let expected = parameter.map(|(_, ty)| ty).or(kwitem);
            let actual = self.expression(&keyword.value, scope, expected);
            if let Some(expected) = expected {
                self.require(&keyword.value, expected, &actual);
            } else {
                self.error(
                    &keyword.value,
                    if positional_only {
                        format!("'{name}' is a positional-only parameter")
                    } else {
                        format!("unknown parameter '{name}'")
                    },
                );
            }
            if parameter.is_some() && !supplied.insert(name.to_owned()) {
                self.error(
                    &keyword.value,
                    format!("multiple values for parameter '{name}'"),
                );
            }
        }
        for (parameter, _) in parameters {
            let implicit = layout.vararg.as_ref() == Some(parameter)
                || layout.kwarg.as_ref() == Some(parameter);
            if !implicit
                && !supplied.contains(parameter)
                && !self
                    .defaults
                    .get(function)
                    .is_some_and(|defaults| defaults.contains(parameter))
            {
                self.error(call, format!("missing argument '{parameter}'"));
            }
        }
    }

    fn check_dynamic_arguments(
        &mut self,
        call: &ast::ExprCall,
        parameters: &[(String, Type)],
        scope: &mut Scope,
        layout: &CallLayout,
        stars: &BTreeMap<usize, Type>,
    ) {
        let positional = layout
            .positional
            .iter()
            .filter_map(|name| parameters.iter().find(|(parameter, _)| parameter == name))
            .collect::<Vec<_>>();
        let varitem = layout
            .vararg
            .as_ref()
            .and_then(|name| parameters.iter().find(|(parameter, _)| parameter == name))
            .and_then(|(_, ty)| {
                if let Type::TupleVar(item) = ty {
                    Some(item.as_ref())
                } else {
                    None
                }
            });
        let kwitem = layout
            .kwarg
            .as_ref()
            .and_then(|name| parameters.iter().find(|(parameter, _)| parameter == name))
            .and_then(|(_, ty)| {
                if let Type::Dict(_, item) = ty {
                    Some(item.as_ref())
                } else {
                    None
                }
            });
        let mut index = Some(0);
        for (argument_index, argument) in call.args.iter().enumerate() {
            if matches!(argument, ast::Expr::Starred(_)) {
                let actual = &stars[&argument_index];
                match actual {
                    Type::Tuple(items) => index = index.map(|value| value + items.len()),
                    other if other.iterable_element().is_some() => index = None,
                    other => self.error(
                        argument,
                        format!("positional unpacking requires an iterable, found {other}"),
                    ),
                }
            } else {
                let expected = index
                    .and_then(|index| positional.get(index).map(|(_, ty)| ty))
                    .or(varitem);
                self.expression(argument, scope, expected);
                index = index.map(|value| value + 1);
            }
        }
        let keyword_values = parameters
            .iter()
            .filter(|(name, _)| {
                layout.vararg.as_ref() != Some(name) && layout.kwarg.as_ref() != Some(name)
            })
            .map(|(_, ty)| ty.clone())
            .chain(kwitem.cloned())
            .collect::<Vec<_>>();
        let keyword_context = Type::Dict(
            Box::new(Type::Str),
            Box::new(if keyword_values.is_empty() {
                Type::None
            } else {
                Type::union(keyword_values)
            }),
        );
        for keyword in &call.keywords {
            if let Some(name) = &keyword.arg {
                let expected = parameters
                    .iter()
                    .find(|(parameter, _)| {
                        parameter == name.as_str()
                            && !layout.positional_only.contains(parameter)
                            && layout.vararg.as_ref() != Some(parameter)
                            && layout.kwarg.as_ref() != Some(parameter)
                    })
                    .map(|(_, ty)| ty)
                    .or(kwitem);
                self.expression(&keyword.value, scope, expected);
            } else {
                let context =
                    matches!(&keyword.value,ast::Expr::Dict(value) if value.keys.is_empty())
                        .then_some(&keyword_context);
                let actual = self.expression(&keyword.value, scope, context);
                if !matches!(actual, Type::Dict(..)) {
                    self.error(
                        &keyword.value,
                        format!("keyword unpacking requires a dictionary, found {actual}"),
                    );
                }
            }
        }
    }
}
