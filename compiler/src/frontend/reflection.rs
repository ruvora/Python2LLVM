use std::collections::BTreeMap;

use super::{Checker, Scope, Type, ast, method_result};

impl Checker<'_> {
    pub(super) fn reflection_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        if !matches!(name, "type" | "getattr" | "hasattr" | "setattr") {
            return None;
        }
        let arguments = call
            .args
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                let context = if name == "setattr"
                    && index == 2
                    && matches!(argument,ast::Expr::List(list) if list.elts.is_empty())
                {
                    Some(Type::List(Box::new(Type::None)))
                } else {
                    None
                };
                self.expression(argument, scope, context.as_ref())
            })
            .collect::<Vec<_>>();
        for keyword in &call.keywords {
            self.expression(&keyword.value, scope, None);
            self.error(
                &keyword.value,
                format!("{name} requires positional arguments"),
            );
        }
        self.remember(&call.func, Type::Function(vec![], Box::new(Type::None)));
        if name == "type" {
            self.require_arity(expression, arguments.len(), 1);
            return Some(match arguments.first() {
                Some(Type::Class(class)) => Type::ClassObject(class.clone()),
                Some(actual) if actual.is_exception() => Type::ErrorType,
                Some(actual) => {
                    self.error(
                        expression,
                        format!("type reflection is not yet implemented for {actual}"),
                    );
                    Type::None
                }
                None => Type::None,
            });
        }
        let expected_arity = if name == "setattr" { 3 } else { 2 };
        if !(arguments.len() == expected_arity || name == "getattr" && arguments.len() == 3) {
            self.error(
                expression,
                format!(
                    "{name} requires {expected_arity} argument(s){}",
                    if name == "getattr" {
                        " and an optional default"
                    } else {
                        ""
                    }
                ),
            );
        }
        if let (Some(argument), Some(actual)) = (call.args.get(1), arguments.get(1)) {
            self.require(argument, &Type::Str, actual);
        }
        let Some(receiver) = arguments.first() else {
            return Some(Type::None);
        };
        self.exception_attribute_types
            .entry("name".into())
            .or_default()
            .insert(Type::Str);
        self.exception_attribute_types
            .entry("obj".into())
            .or_default()
            .insert(receiver.clone());
        if receiver.is_exception() && name == "setattr" {
            if let Some(actual) = arguments.get(2) {
                let field = match call.args.get(1) {
                    Some(ast::Expr::Constant(value)) => {
                        if let ast::Constant::Str(value) = &value.value {
                            Some(value.as_str())
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if field.is_none() || field == Some("value") {
                    self.exception_payload_types.insert(actual.clone());
                }
                for attribute in [
                    "name",
                    "obj",
                    "path",
                    "name_from",
                    "msg",
                    "errno",
                    "strerror",
                    "filename",
                    "filename2",
                    "winerror",
                    "characters_written",
                    "encoding",
                    "object",
                    "start",
                    "end",
                    "reason",
                ] {
                    if field.is_none() || field == Some(attribute) {
                        self.exception_attribute_types
                            .entry(attribute.into())
                            .or_default()
                            .insert(actual.clone());
                    }
                }
                if field.is_none() || field == Some("args") {
                    let variants = if let Type::Union(items) = actual {
                        items.clone()
                    } else {
                        vec![actual.clone()]
                    };
                    for variant in variants {
                        if let Some(element) = variant.iterable_element() {
                            self.exception_argument_types.insert(element);
                        }
                    }
                }
            }
        }
        let schema = self.reflection_schema(receiver);
        let literal = match call.args.get(1) {
            Some(ast::Expr::Constant(value)) => match &value.value {
                ast::Constant::Str(value) => Some(value.as_str()),
                _ => None,
            },
            _ => None,
        };
        let Some((readable, writable)) = schema else {
            self.error(
                expression,
                format!(
                    "{name} requires a declared class instance or class object, found {receiver}"
                ),
            );
            return Some(if name == "hasattr" {
                Type::Bool
            } else {
                Type::None
            });
        };
        match name {
            "hasattr" => Some(Type::Bool),
            "getattr" => {
                let default = arguments.get(2).cloned();
                let selected = if let Some(literal) = literal {
                    readable.get(literal).cloned()
                } else if readable.is_empty() {
                    None
                } else {
                    Some(Type::union(readable.values().cloned()))
                };
                Some(match (selected, default) {
                    (Some(selected), Some(default)) => Type::union([selected, default]),
                    (Some(selected), None) => selected,
                    (None, Some(default)) => default,
                    // A missing attribute raises before producing a value. None
                    // keeps the expression typed while the runtime reports the
                    // precise AttributeError at this source location.
                    (None, None) => Type::None,
                })
            }
            "setattr" => {
                if let (Some(value), Some(actual)) = (call.args.get(2), arguments.get(2)) {
                    if let Some(literal) = literal {
                        if let Some(expected) = writable.get(literal) {
                            if receiver.is_exception() && literal == "args" {
                                if actual.iterable_element().is_none()
                                    && !matches!(actual,Type::Tuple(items) if items.is_empty())
                                {
                                    self.error(
                                        value,
                                        "exception args assignment requires an iterable",
                                    );
                                }
                            } else {
                                self.require(value, expected, actual);
                            }
                            if matches!(call.args.first(), Some(ast::Expr::Name(receiver)) if scope.receiver_name.as_deref() == Some(receiver.id.as_str()))
                            {
                                scope.initialized_fields.insert(literal.to_owned());
                            }
                        } else {
                            self.error(
                                expression,
                                format!(
                                    "setattr cannot create or replace undeclared field '{literal}'"
                                ),
                            );
                        }
                    } else if !(receiver.is_exception() && actual.iterable_element().is_some())
                        && !writable
                            .values()
                            .any(|expected| self.accepts(expected, actual))
                    {
                        self.error(
                            value,
                            format!("no declared field accepts value type {actual}"),
                        );
                    }
                }
                Some(Type::None)
            }
            _ => unreachable!(),
        }
    }

    fn reflection_schema(
        &self,
        receiver: &Type,
    ) -> Option<(BTreeMap<String, Type>, BTreeMap<String, Type>)> {
        let mut readable = BTreeMap::new();
        let mut writable = BTreeMap::new();
        match receiver {
            Type::Class(name) | Type::ClassObject(name) => {
                self.classes.get(name)?;
                for class in self
                    .classes
                    .values()
                    .filter(|class| class.mro.contains(name))
                {
                    let fields = if matches!(receiver, Type::ClassObject(_)) {
                        &class.class_variables
                    } else {
                        &class.fields
                    };
                    for (name, ty) in fields {
                        merge_schema(&mut writable, name, ty.clone());
                        merge_schema(&mut readable, name, ty.clone());
                    }
                    for (name, method) in &class.methods {
                        let skip = match method.kind {
                            super::MethodKind::Instance => {
                                usize::from(matches!(receiver, Type::Class(_)))
                            }
                            super::MethodKind::Static => 0,
                            super::MethodKind::Class => 1,
                        };
                        merge_schema(
                            &mut readable,
                            name,
                            Type::Function(
                                method
                                    .signature
                                    .parameters
                                    .iter()
                                    .skip(skip)
                                    .map(|(_, ty)| ty.clone())
                                    .collect(),
                                Box::new(method_result(method)),
                            ),
                        );
                    }
                    if matches!(receiver, Type::Class(_)) {
                        for (name, property) in &class.properties {
                            merge_schema(
                                &mut readable,
                                name,
                                property.getter.signature.return_type.clone(),
                            );
                            if let Some(setter) = &property.setter {
                                if let Some((_, ty)) = setter.signature.parameters.get(1) {
                                    merge_schema(&mut writable, name, ty.clone());
                                }
                            }
                        }
                    }
                }
                if matches!(receiver, Type::ClassObject(_)) {
                    readable.insert("__name__".into(), Type::Str);
                }
            }
            Type::Error | Type::ExceptionClass(_) => {
                let arguments = Type::TupleVar(Box::new(Type::union(
                    self.exception_argument_types
                        .iter()
                        .cloned()
                        .chain(
                            self.generator_functions
                                .values()
                                .map(|(_, _, result)| result.clone()),
                        )
                        .chain([Type::Str]),
                )));
                let payload = Type::union(
                    self.exception_payload_types
                        .iter()
                        .cloned()
                        .chain(
                            self.generator_functions
                                .values()
                                .map(|(_, _, result)| result.clone()),
                        )
                        .chain([Type::None]),
                );
                for (name, ty) in [
                    ("args", arguments),
                    ("value", payload),
                    ("__cause__", Type::union([Type::None, Type::Error])),
                    ("__context__", Type::union([Type::None, Type::Error])),
                    ("__traceback__", Type::union([Type::None, Type::Traceback])),
                    ("__suppress_context__", Type::Bool),
                ] {
                    readable.insert(name.into(), ty.clone());
                    writable.insert(name.into(), ty);
                }
                readable.insert("message".into(), Type::Str);
                for name in [
                    "name",
                    "obj",
                    "path",
                    "name_from",
                    "msg",
                    "errno",
                    "strerror",
                    "filename",
                    "filename2",
                    "winerror",
                    "characters_written",
                    "encoding",
                    "object",
                    "start",
                    "end",
                    "reason",
                ] {
                    let ty = Type::union(
                        self.exception_attribute_types
                            .get(name)
                            .into_iter()
                            .flatten()
                            .cloned()
                            .chain([Type::None]),
                    );
                    readable.insert(name.into(), ty.clone());
                    writable.insert(name.into(), ty);
                }
                for class in self
                    .exception_classes
                    .values()
                    .filter(|class| match receiver {
                        Type::ExceptionClass(base) => class.mro.contains(base),
                        _ => true,
                    })
                {
                    for (name, ty) in &class.fields {
                        merge_schema(&mut readable, name, ty.clone());
                        merge_schema(&mut writable, name, ty.clone());
                    }
                    for (name, property) in &class.properties {
                        merge_schema(
                            &mut readable,
                            name,
                            property.getter.signature.return_type.clone(),
                        );
                        if let Some(setter) = &property.setter {
                            if let Some((_, ty)) = setter.signature.parameters.get(1) {
                                merge_schema(&mut writable, name, ty.clone());
                            }
                        }
                    }
                    for (name, method) in &class.methods {
                        let skip = usize::from(method.kind != super::MethodKind::Static);
                        merge_schema(
                            &mut readable,
                            name,
                            Type::Function(
                                method.signature.parameters[skip..]
                                    .iter()
                                    .map(|(_, ty)| ty.clone())
                                    .collect(),
                                Box::new(method_result(method)),
                            ),
                        );
                    }
                }
            }
            Type::ErrorType => {
                readable.insert("__name__".into(), Type::Str);
            }
            _ => return None,
        }
        Some((readable, writable))
    }
}

fn merge_schema(schema: &mut BTreeMap<String, Type>, name: &str, ty: Type) {
    let combined = match schema.remove(name) {
        Some(previous) => Type::union([previous, ty]),
        None => ty,
    };
    schema.insert(name.to_owned(), combined);
}
