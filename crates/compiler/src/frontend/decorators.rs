use std::collections::BTreeSet;

use super::{
    Checker, MethodInfo, MethodKind, PropertyInfo, Type, ast, guarantees_super_initializer,
    instance_field_declarations,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PropertyRole {
    Getter,
    Setter,
}

pub(super) fn method_role(
    method: &ast::StmtFunctionDef,
) -> Result<(MethodKind, Option<PropertyRole>), String> {
    match method.decorator_list.as_slice() {
        [] => Ok((MethodKind::Instance, None)),
        [ast::Expr::Name(name)] => match name.id.as_str() {
            "staticmethod" => Ok((MethodKind::Static, None)),
            "classmethod" => Ok((MethodKind::Class, None)),
            "property" => Ok((MethodKind::Instance, Some(PropertyRole::Getter))),
            _ => Err("this method decorator is not implemented".into()),
        },
        [ast::Expr::Attribute(attribute)] if attribute.attr.as_str() == "setter" && matches!(&*attribute.value, ast::Expr::Name(name) if name.id == method.name) => Ok((MethodKind::Instance, Some(PropertyRole::Setter))),
        _ => Err("method decorators require a single property, property setter, staticmethod or classmethod".into()),
    }
}

impl Checker<'_> {
    pub(super) fn collect_class_method(
        &mut self,
        owner: &str,
        method: &ast::StmtFunctionDef,
        is_async: bool,
    ) {
        let (kind, property) = match method_role(method) {
            Ok(role) => role,
            Err(message) => {
                self.error(method, message);
                return;
            }
        };
        if property.is_some() && is_async {
            self.error(method, "async property accessors are not implemented; declare an ordinary property returning an explicit Coroutine type instead");
        }
        let receiver = method
            .args
            .posonlyargs
            .first()
            .or_else(|| method.args.args.first())
            .map(|argument| argument.def.arg.to_string());
        if kind != MethodKind::Static && receiver.is_none() {
            self.error(
                method,
                "instance and class methods require a receiver parameter",
            );
            return;
        }
        let internal_name = if property == Some(PropertyRole::Setter) {
            format!("_pyrust_property_set_{}", method.name)
        } else {
            method.name.to_string()
        };
        let mut definition = method.clone();
        definition.name = internal_name.clone().into();
        definition.decorator_list.clear();
        let mut signature_definition = definition.clone();
        signature_definition.name = format!("{owner}::{internal_name}").into();
        if kind != MethodKind::Static {
            let first = signature_definition
                .args
                .posonlyargs
                .first_mut()
                .or_else(|| signature_definition.args.args.first_mut())
                .unwrap();
            if first.def.annotation.is_none() {
                let native = ast::Expr::Name(ast::ExprName {
                    range: first.def.range,
                    id: owner.into(),
                    ctx: ast::ExprContext::Load,
                });
                first.def.annotation = Some(Box::new(if kind == MethodKind::Class {
                    ast::Expr::Subscript(ast::ExprSubscript {
                        range: first.def.range,
                        value: Box::new(ast::Expr::Name(ast::ExprName {
                            range: first.def.range,
                            id: "type".into(),
                            ctx: ast::ExprContext::Load,
                        })),
                        slice: Box::new(native),
                        ctx: ast::ExprContext::Load,
                    })
                } else {
                    native
                }));
            }
        }
        let signature = self.function_signature(&signature_definition);
        self.register_generator(&signature_definition, &signature);
        let expected_receiver = if kind == MethodKind::Class {
            Type::ClassObject(owner.to_owned())
        } else {
            Type::Class(owner.to_owned())
        };
        if kind != MethodKind::Static
            && signature.parameters.first().map(|(_, ty)| ty) != Some(&expected_receiver)
        {
            self.error(
                method,
                format!("method receiver annotation requires {expected_receiver}"),
            );
        }
        if method.name.as_str() == "__init__" {
            if kind != MethodKind::Instance || property.is_some() {
                self.error(method, "__init__ must be an instance method");
            }
            if signature.return_type != Type::None {
                self.error(method, "__init__ must have return type None");
            }
            if is_async {
                self.error(method, "__init__ must be synchronous");
            }
        }
        if is_async && matches!(method.name.as_str(), "__enter__" | "__exit__") {
            self.error(method,"synchronous context manager protocols must be synchronous; use __aenter__ and __aexit__ for async context managers");
        }
        if is_async {
            self.async_functions
                .insert(signature_definition.name.to_string());
        }
        let special = match method.name.as_str() {
            "__str__" | "__repr__" => Some((1, Type::Str)),
            "__bool__" => Some((1, Type::Bool)),
            "__len__" => Some((1, Type::Int)),
            "__eq__" => Some((2, Type::Bool)),
            _ => None,
        };
        if let Some((arity, result)) = special {
            if is_async {
                self.error(
                    method,
                    "object display, comparison and truth protocols must be synchronous",
                );
            }
            if kind != MethodKind::Instance
                || property.is_some()
                || signature.parameters.len() != arity
                || signature.return_type != result
            {
                self.error(method,format!("{} requires {arity} parameter(s) including the receiver and return type {result}",method.name));
            }
        }
        let defaults = method
            .args
            .posonlyargs
            .iter()
            .chain(&method.args.args)
            .chain(&method.args.kwonlyargs)
            .filter_map(|argument| {
                argument
                    .default
                    .as_ref()
                    .map(|value| (argument.def.arg.to_string(), *value.clone()))
            })
            .collect();
        let info = MethodInfo {
            kind,
            name: internal_name,
            owner: owner.into(),
            signature,
            body: method.body.clone(),
            definition,
            defaults,
            initialized_fields: BTreeSet::new(),
            initializes_super: guarantees_super_initializer(&method.body),
            is_async,
        };
        if let Some(property) = property {
            if self.classes[owner]
                .own_fields
                .contains_key(method.name.as_str())
            {
                self.error(method, "property conflicts with a declared data field");
            }
            match property {
                PropertyRole::Getter => {
                    if info.signature.parameters.len() != 1 {
                        self.error(
                            method,
                            "property getter requires exactly its instance receiver",
                        );
                    }
                    if self
                        .classes
                        .get_mut(owner)
                        .unwrap()
                        .own_properties
                        .insert(
                            method.name.to_string(),
                            PropertyInfo {
                                getter: info,
                                setter: None,
                            },
                        )
                        .is_some()
                    {
                        self.error(method, "duplicate property getter");
                    }
                }
                PropertyRole::Setter => {
                    if info.signature.parameters.len() != 2
                        || info.signature.return_type != Type::None
                    {
                        self.error(method,"property setter requires its instance receiver, one annotated value and return type None");
                    }
                    if let Some(property) = self
                        .classes
                        .get_mut(owner)
                        .unwrap()
                        .own_properties
                        .get_mut(method.name.as_str())
                    {
                        if property.setter.replace(info).is_some() {
                            self.error(method, "duplicate property setter");
                        }
                    } else {
                        self.error(
                            method,
                            "property setter requires an earlier property getter in the same class",
                        );
                    }
                }
            }
        } else {
            if self
                .classes
                .get_mut(owner)
                .unwrap()
                .own_methods
                .insert(method.name.to_string(), info)
                .is_some()
            {
                self.error(method, format!("duplicate method '{}'", method.name));
            }
        }
        if method.name.as_str() == "__init__" {
            let mut fields = Vec::new();
            instance_field_declarations(
                &method.body,
                receiver.as_deref().unwrap_or("self"),
                &mut fields,
            );
            for field in fields {
                if let ast::Expr::Attribute(attribute) = &*field.target {
                    let ty = self.annotation(&field.annotation);
                    self.remember(&field.target, ty.clone());
                    self.declare_field(owner, attribute.attr.as_str(), ty, &field.target, true);
                }
            }
        }
    }

    pub(super) fn source_method(
        &self,
        class: &str,
        method: &ast::StmtFunctionDef,
    ) -> Option<MethodInfo> {
        let (_, property) = method_role(method).ok()?;
        let class = self.classes.get(class)?;
        match property {
            None => class.own_methods.get(method.name.as_str()).cloned(),
            Some(PropertyRole::Getter) => class
                .own_properties
                .get(method.name.as_str())
                .map(|property| property.getter.clone()),
            Some(PropertyRole::Setter) => class
                .own_properties
                .get(method.name.as_str())
                .and_then(|property| property.setter.clone()),
        }
    }
}
