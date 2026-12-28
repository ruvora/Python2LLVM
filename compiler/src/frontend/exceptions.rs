use super::decorators::{PropertyRole, method_role};
use super::{
    Checker, ExceptionClassInfo, Flow, MethodInfo, MethodKind, PropertyInfo, Scope, Type, ast,
    c3_mro, collect_global_names, collect_local_names, instance_field_declarations,
    is_exception_type_name,
};
use crate::classes::{exception_field_default, exception_method_default};
use rustpython_ast::Ranged;
use std::collections::{BTreeMap, BTreeSet};

impl Checker<'_> {
    pub(super) fn collect_exception_members(&mut self) {
        let names = self.exception_classes.keys().cloned().collect::<Vec<_>>();
        for owner in &names {
            self.annotation_class = Some(owner.clone());
            let definition = self.exception_classes[owner].definition.clone();
            for statement in &definition.body {
                match statement {
                    ast::Stmt::AnnAssign(field) => {
                        if let ast::Expr::Name(name) = &*field.target {
                            let ty = self.annotation(&field.annotation);
                            self.remember(&field.target, ty.clone());
                            self.exception_classes
                                .get_mut(owner)
                                .unwrap()
                                .own_fields
                                .insert(name.id.to_string(), ty.clone());
                            if let Some(value) = &field.value {
                                self.exception_classes
                                    .get_mut(owner)
                                    .unwrap()
                                    .field_defaults
                                    .insert(name.id.to_string(), (owner.clone(), *value.clone()));
                                self.globals
                                    .insert(exception_field_default(owner, name.id.as_str()), ty);
                            }
                        } else {
                            self.error(field, "exception field declaration requires a name");
                        }
                    }
                    ast::Stmt::FunctionDef(function) => {
                        self.collect_exception_method(owner, function, false)
                    }
                    ast::Stmt::AsyncFunctionDef(function) => self.collect_exception_method(
                        owner,
                        &super::normalize_async_method(function),
                        true,
                    ),
                    ast::Stmt::Pass(_) => {}
                    ast::Stmt::Expr(value) if matches!(&*value.value,ast::Expr::Constant(value) if matches!(value.value,ast::Constant::Str(_))) =>
                        {}
                    _ => self.error(
                        statement,
                        "exception class bodies require typed fields or methods",
                    ),
                }
            }
        }
        self.annotation_class = None;
        for name in &names {
            let mut fields = BTreeMap::new();
            let mut defaults = BTreeMap::new();
            let mut methods = BTreeMap::new();
            let mut properties = BTreeMap::new();
            for ancestor in self.exception_classes[name].mro.clone().iter().rev() {
                let Some(info) = self.exception_classes.get(ancestor).cloned() else {
                    continue;
                };
                for (field, ty) in info.own_fields {
                    if fields.get(&field).is_some_and(|old| old != &ty) {
                        self.error(
                            &info.definition,
                            format!("exception field '{field}' has incompatible inherited types"),
                        );
                    }
                    fields.insert(field, ty);
                }
                for (field, value) in info.field_defaults {
                    if value.0 == *ancestor {
                        defaults.insert(field, value);
                    }
                }
                for (method_name, method) in info.own_methods {
                    if method_name != "__init__" {
                        if let Some(previous) = methods.get(&method_name) {
                            let previous: &MethodInfo = previous;
                            if method.kind != previous.kind
                                || method
                                    .signature
                                    .parameters
                                    .iter()
                                    .skip(usize::from(method.kind != MethodKind::Static))
                                    .collect::<Vec<_>>()
                                    != previous
                                        .signature
                                        .parameters
                                        .iter()
                                        .skip(usize::from(previous.kind != MethodKind::Static))
                                        .collect::<Vec<_>>()
                                || !self.accepts(
                                    &previous.signature.return_type,
                                    &method.signature.return_type,
                                )
                            {
                                self.error(&method.definition,format!("exception method override '{method_name}' has an incompatible signature"));
                            }
                        }
                    }
                    methods.insert(method_name, method);
                }
                properties.extend(info.own_properties);
            }
            let info = self.exception_classes.get_mut(name).unwrap();
            info.fields = fields;
            info.field_defaults = defaults;
            info.methods = methods;
            info.properties = properties;
        }
    }

    fn collect_exception_method(
        &mut self,
        owner: &str,
        function: &ast::StmtFunctionDef,
        is_async: bool,
    ) {
        let (kind, property) = match method_role(function) {
            Ok(value) => value,
            Err(message) => {
                self.error(function, message);
                return;
            }
        };
        let internal = if property == Some(PropertyRole::Setter) {
            format!("_pyrust_property_set_{}", function.name)
        } else {
            function.name.to_string()
        };
        let mut definition = function.clone();
        definition.name = internal.clone().into();
        definition.decorator_list.clear();
        let mut normalized = definition.clone();
        normalized.name = format!("{owner}::{internal}").into();
        if kind != MethodKind::Static {
            let Some(first) = normalized
                .args
                .posonlyargs
                .first_mut()
                .or_else(|| normalized.args.args.first_mut())
            else {
                self.error(function, "exception method requires a receiver");
                return;
            };
            if first.def.annotation.is_none() {
                let receiver = ast::Expr::Name(ast::ExprName {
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
                        slice: Box::new(receiver),
                        ctx: ast::ExprContext::Load,
                    })
                } else {
                    receiver
                }));
            }
        }
        let signature = self.function_signature(&normalized);
        self.register_generator(&normalized, &signature);
        if is_async {
            self.async_functions.insert(normalized.name.to_string());
        }
        if function.name.as_str() == "__init__"
            && (signature.return_type != Type::None || is_async || kind != MethodKind::Instance)
        {
            self.error(
                function,
                "exception __init__ must be a synchronous instance method returning None",
            );
        }
        if matches!(function.name.as_str(), "__str__" | "__repr__")
            && (is_async
                || kind != MethodKind::Instance
                || signature.parameters.len() != 1
                || signature.return_type != Type::Str)
        {
            self.error(
                function,
                "exception display methods require one receiver and synchronous str result",
            );
        }
        let defaults = function
            .args
            .posonlyargs
            .iter()
            .chain(&function.args.args)
            .chain(&function.args.kwonlyargs)
            .filter_map(|argument| {
                argument
                    .default
                    .as_ref()
                    .map(|value| (argument.def.arg.to_string(), *value.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        for parameter in defaults.keys() {
            if let Some((_, ty)) = signature
                .parameters
                .iter()
                .find(|(name, _)| name == parameter)
            {
                self.globals.insert(
                    exception_method_default(owner, &internal, parameter),
                    ty.clone(),
                );
            }
        }
        if kind == MethodKind::Instance {
            if let Some((receiver, _)) = signature.parameters.first() {
                let mut fields = Vec::new();
                instance_field_declarations(&function.body, receiver, &mut fields);
                for field in fields {
                    let ast::Expr::Attribute(attribute) = &*field.target else {
                        continue;
                    };
                    let ty = self.annotation(&field.annotation);
                    self.remember(&field.target, ty.clone());
                    let previous = self
                        .exception_classes
                        .get_mut(owner)
                        .unwrap()
                        .own_fields
                        .insert(attribute.attr.to_string(), ty.clone());
                    if previous.is_some_and(|previous| previous != ty) {
                        self.error(field, "exception field annotations must agree");
                    }
                }
            }
        }
        let info = MethodInfo {
            kind,
            name: internal,
            owner: owner.into(),
            signature,
            body: function.body.clone(),
            definition,
            defaults,
            initialized_fields: BTreeSet::new(),
            initializes_super: super::guarantees_super_initializer(&function.body),
            is_async,
        };
        if let Some(property) = property {
            let properties = &mut self
                .exception_classes
                .get_mut(owner)
                .unwrap()
                .own_properties;
            match property {
                PropertyRole::Getter => {
                    properties.insert(
                        function.name.to_string(),
                        PropertyInfo {
                            getter: info,
                            setter: None,
                        },
                    );
                }
                PropertyRole::Setter => {
                    if let Some(property) = properties.get_mut(function.name.as_str()) {
                        property.setter = Some(info);
                    } else {
                        self.error(
                            function,
                            "exception property setter requires a preceding getter",
                        );
                    }
                }
            }
        } else {
            self.exception_classes
                .get_mut(owner)
                .unwrap()
                .own_methods
                .insert(function.name.to_string(), info);
        }
    }

    pub(super) fn check_exception_class(
        &mut self,
        definition: &ast::StmtClassDef,
        module_scope: &Scope,
    ) {
        let name = definition.name.to_string();
        let info = self.exception_classes[&name].clone();
        self.annotation_class = Some(name.clone());
        let mut class_scope = module_scope.clone();
        for (field, (owner, value)) in &info.field_defaults {
            if owner == &name {
                let expected = &info.fields[field];
                let actual = self.expression(value, &mut class_scope, Some(expected));
                self.require(value, expected, &actual);
            }
        }
        let methods = info
            .own_methods
            .values()
            .chain(info.own_properties.values().flat_map(|property| {
                std::iter::once(&property.getter).chain(property.setter.iter())
            }))
            .cloned()
            .collect::<Vec<_>>();
        for method in methods {
            let function = &method.definition;
            for (parameter, value) in &method.defaults {
                let expected = &method
                    .signature
                    .parameters
                    .iter()
                    .find(|(name, _)| name == parameter)
                    .unwrap()
                    .1;
                let actual = self.expression(value, &mut class_scope, Some(expected));
                self.require(value, expected, &actual);
            }
            let key = format!("{}::{}", method.owner, method.name);
            let mut scope = Scope {
                declared: self.globals.clone(),
                current: self.globals.clone(),
                initialized: self.globals.keys().cloned().collect(),
                function_result: Some(
                    self.generator_functions
                        .get(&key)
                        .map(|(_, _, result)| result.clone())
                        .unwrap_or_else(|| method.signature.return_type.clone()),
                ),
                generator: self.generator_functions.get(&key).cloned(),
                current_class: Some(name.clone()),
                in_async: method.is_async,
                receiver_name: (method.kind != MethodKind::Static)
                    .then(|| method.signature.parameters[0].0.clone()),
                ..Scope::default()
            };
            if method.name == "__init__" {
                scope.initializing_class = Some(name.clone());
                scope.initialized_fields = info.field_defaults.keys().cloned().collect();
            }
            let mut locals = BTreeSet::new();
            collect_local_names(&method.body, &mut locals);
            let mut globals = BTreeSet::new();
            collect_global_names(&method.body, &mut globals);
            locals.retain(|name| !globals.contains(name));
            for local in locals {
                scope.declared.remove(&local);
                scope.current.remove(&local);
                scope.initialized.remove(&local);
            }
            for (parameter, ty) in &method.signature.parameters {
                scope.declared.insert(parameter.clone(), ty.clone());
                scope.current.insert(parameter.clone(), ty.clone());
                scope.initialized.insert(parameter.clone());
            }
            self.prepare_nested_scope(function, &mut scope);
            let exceptions = std::mem::take(&mut self.exception_entries);
            let cleanup = std::mem::take(&mut self.cleanup_entries);
            let flow = self.check_block(&method.body, &mut scope);
            self.exception_entries = exceptions;
            self.cleanup_entries = cleanup;
            if scope.function_result != Some(Type::None)
                && !matches!(flow, Flow::Return | Flow::Raise | Flow::Diverge)
            {
                self.error(
                    function,
                    "exception method may finish without its annotated return value",
                );
            }
            if flow == Flow::Next {
                self.require_initialized_fields(&scope, function);
            }
            if method.name == "__init__" {
                if let Some(initializer) = self
                    .exception_classes
                    .get_mut(&name)
                    .and_then(|info| info.own_methods.get_mut("__init__"))
                {
                    initializer.initialized_fields = scope.initialized_fields.clone();
                }
            }
        }
        self.annotation_class = None;
    }

    pub(super) fn exception_target_type(
        &mut self,
        attribute: &ast::ExprAttribute,
        receiver: &Type,
    ) -> Option<Type> {
        if !receiver.is_exception() {
            return None;
        }
        if let Type::ExceptionClass(name) = receiver {
            let info = &self.exception_classes[name];
            if let Some(property) = info.properties.get(attribute.attr.as_str()) {
                return property.setter.as_ref().and_then(|setter| {
                    setter.signature.parameters.get(1).map(|(_, ty)| ty.clone())
                });
            }
            if let Some(field) = info.fields.get(attribute.attr.as_str()) {
                return Some(field.clone());
            }
        }
        self.exception_attribute_type(attribute, receiver)
    }

    pub(super) fn exception_assignment_statement(
        &mut self,
        assignment: &ast::StmtAssign,
        scope: &mut Scope,
    ) -> bool {
        let special=assignment.targets.iter().any(|target|matches!(target,ast::Expr::Attribute(attribute) if matches!(attribute.attr.as_str(),"args"|"value"|"name"|"obj"|"path"|"name_from"|"msg"|"errno"|"strerror"|"filename"|"filename2"|"winerror"|"characters_written")&&self.expression(&attribute.value,scope,None).is_exception()));
        if !special {
            return false;
        }
        let context = match &*assignment.value {
            ast::Expr::List(list) if list.elts.is_empty() => Some(Type::List(Box::new(Type::None))),
            _ => None,
        };
        let actual = self.expression(&assignment.value, scope, context.as_ref());
        for target in &assignment.targets {
            self.assign(target, &actual, scope);
        }
        true
    }

    pub(super) fn assign_exception_attribute(
        &mut self,
        attribute: &ast::ExprAttribute,
        actual: &Type,
        scope: &mut Scope,
    ) -> bool {
        if !matches!(
            attribute.attr.as_str(),
            "args"
                | "value"
                | "name"
                | "obj"
                | "path"
                | "name_from"
                | "msg"
                | "errno"
                | "strerror"
                | "filename"
                | "filename2"
                | "winerror"
                | "characters_written"
        ) {
            return false;
        }
        let receiver = self.expression(&attribute.value, scope, None);
        if !receiver.is_exception() {
            return false;
        }
        if let Type::ExceptionClass(owner) = &receiver {
            let info = &self.exception_classes[owner];
            if info.fields.contains_key(attribute.attr.as_str())
                || info.properties.contains_key(attribute.attr.as_str())
            {
                return false;
            }
        }
        if attribute.attr.as_str() != "args" {
            if attribute.attr.as_str() == "value" {
                self.exception_payload_types.insert(actual.clone());
            } else {
                self.exception_attribute_types
                    .entry(attribute.attr.to_string())
                    .or_default()
                    .insert(actual.clone());
            }
            self.remember(&ast::Expr::Attribute(attribute.clone()), actual.clone());
            return true;
        }
        let items = match actual {
            Type::Tuple(items) => items.clone(),
            other => match other.iterable_element() {
                Some(item) => vec![item],
                None => {
                    self.error(attribute, "exception args assignment requires an iterable");
                    vec![]
                }
            },
        };
        self.exception_argument_types.extend(items);
        self.remember(&ast::Expr::Attribute(attribute.clone()), actual.clone());
        true
    }

    pub(super) fn exception_method_call(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        if *receiver == Type::ErrorType {
            if let ast::Expr::Attribute(attribute) = &*call.func {
                if let ast::Expr::Name(owner) = &*attribute.value {
                    if let Some(method) = self
                        .exception_classes
                        .get(owner.id.as_str())
                        .and_then(|info| info.methods.get(name))
                        .cloned()
                    {
                        let skip = usize::from(method.kind == MethodKind::Class);
                        self.check_arguments(
                            call,
                            &method.signature.parameters[skip..],
                            scope,
                            Some(&format!("{}::{}", method.owner, method.name)),
                        );
                        let result = if method.is_async {
                            Type::Coroutine(Box::new(method.signature.return_type.clone()))
                        } else {
                            method.signature.return_type.clone()
                        };
                        self.remember(
                            &call.func,
                            Type::Function(
                                method.signature.parameters[skip..]
                                    .iter()
                                    .map(|(_, ty)| ty.clone())
                                    .collect(),
                                Box::new(result.clone()),
                            ),
                        );
                        return Some(result);
                    }
                    if name == "__init__" && is_exception_type_name(owner.id.as_str()) {
                        if let Some(receiver) = call.args.first() {
                            if !matches!(receiver, ast::Expr::Starred(_)) {
                                let actual = self.expression(receiver, scope, Some(&Type::Error));
                                self.require(receiver, &Type::Error, &actual);
                                let mut rest = call.clone();
                                rest.args.remove(0);
                                self.exception_constructor_type(
                                    owner.id.as_str(),
                                    &rest,
                                    expression,
                                    scope,
                                );
                                return Some(Type::None);
                            }
                        }
                        self.error(
                            expression,
                            "an explicit exception initializer requires an instance argument",
                        );
                        return Some(Type::None);
                    }
                }
            }
        }
        if !receiver.is_exception() {
            return None;
        }
        let method = if let Type::ExceptionClass(owner) = receiver {
            self.exception_classes[owner].methods.get(name).cloned()
        } else {
            None
        };
        if let Some(method) = method {
            let skip = usize::from(method.kind != MethodKind::Static);
            self.check_arguments(
                call,
                &method.signature.parameters[skip..],
                scope,
                Some(&format!("{}::{}", method.owner, method.name)),
            );
            if name == "__init__"
                && matches!(&*call.func,ast::Expr::Attribute(attribute) if matches!(&*attribute.value,ast::Expr::Call(proxy) if matches!(&*proxy.func,ast::Expr::Name(name) if name.id.as_str()=="super")))
            {
                if let (Some(actual), Some(lexical)) =
                    (&scope.initializing_class, &scope.current_class)
                {
                    let fields = self.exception_initializer_effects(actual, lexical);
                    scope.initialized_fields.extend(fields);
                }
            }
            let returned = if method.is_async {
                Type::Coroutine(Box::new(method.signature.return_type.clone()))
            } else {
                method.signature.return_type.clone()
            };
            self.remember(
                &call.func,
                Type::Function(
                    method.signature.parameters[skip..]
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .collect(),
                    Box::new(returned.clone()),
                ),
            );
            return Some(returned);
        }
        if name == "__init__" {
            let kind = scope
                .current_class
                .as_ref()
                .and_then(|owner| self.exception_classes.get(owner))
                .map(|info| info.base_kind.clone())
                .unwrap_or_else(|| "Exception".into());
            self.exception_constructor_type(&kind, call, expression, scope);
            return Some(Type::None);
        }
        None
    }
    fn exception_initializer_effects(&self, actual: &str, lexical: &str) -> BTreeSet<String> {
        let mut fields = BTreeSet::new();
        let Some(info) = self.exception_classes.get(actual) else {
            return fields;
        };
        let Some(after) = info.mro.iter().position(|name| name == lexical) else {
            return fields;
        };
        for owner in info.mro.iter().skip(after + 1) {
            if let Some(method) = self
                .exception_classes
                .get(owner)
                .and_then(|info| info.own_methods.get("__init__"))
            {
                fields.extend(method.initialized_fields.iter().cloned());
                if !method.initializes_super {
                    break;
                }
            }
        }
        fields
    }
    pub(super) fn exception_constructor_type(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        _expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Type {
        if let Some(initializer) = self
            .exception_classes
            .get(name)
            .and_then(|info| info.methods.get("__init__"))
            .cloned()
        {
            self.check_arguments(
                call,
                &initializer.signature.parameters[1..],
                scope,
                Some(&format!("{}::{}", initializer.owner, initializer.name)),
            );
            let stop = self.exception_classes[name]
                .mro
                .iter()
                .any(|base| base == "StopIteration");
            let mut possible_first = true;
            for argument in &call.args {
                let (types, may_empty) = if let ast::Expr::Starred(star) = argument {
                    match self
                        .expression_types_by_range
                        .get(&(star.value.start().into(), star.value.end().into()))
                    {
                        Some(Type::Tuple(items)) => (items.clone(), false),
                        Some(other) => (other.iterable_element().into_iter().collect(), true),
                        None => (vec![], true),
                    }
                } else {
                    (
                        self.expression_types_by_range
                            .get(&(argument.start().into(), argument.end().into()))
                            .cloned()
                            .into_iter()
                            .collect(),
                        false,
                    )
                };
                self.exception_argument_types.extend(types.clone());
                if stop && possible_first {
                    self.exception_payload_types.extend(types.first().cloned());
                }
                if !types.is_empty() && !may_empty {
                    possible_first = false;
                }
            }
            let result = Type::ExceptionClass(name.into());
            self.remember(
                &call.func,
                Type::Function(
                    initializer.signature.parameters[1..]
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .collect(),
                    Box::new(result.clone()),
                ),
            );
            return result;
        }
        let stop = name == "StopIteration"
            || self
                .exception_classes
                .get(name)
                .is_some_and(|class| class.mro.iter().any(|base| base == "StopIteration"));
        let mut first_possible = true;
        let effective = self
            .exception_classes
            .get(name)
            .map(|info| info.base_kind.as_str())
            .unwrap_or(name);
        let os = matches!(
            effective,
            "OSError"
                | "IOError"
                | "EnvironmentError"
                | "WindowsError"
                | "BlockingIOError"
                | "ChildProcessError"
                | "ConnectionError"
                | "BrokenPipeError"
                | "ConnectionAbortedError"
                | "ConnectionRefusedError"
                | "ConnectionResetError"
                | "FileExistsError"
                | "FileNotFoundError"
                | "InterruptedError"
                | "IsADirectoryError"
                | "NotADirectoryError"
                | "PermissionError"
                | "ProcessLookupError"
                | "TimeoutError"
        );
        let effective = effective.to_owned();
        if matches!(
            effective.as_str(),
            "UnicodeDecodeError" | "UnicodeEncodeError"
        ) {
            self.note_unicode_error(if effective == "UnicodeDecodeError" {
                Type::Bytes
            } else {
                Type::Str
            });
        }
        let mut position = Some(0usize);
        for argument in &call.args {
            let (types, may_be_empty) = if let ast::Expr::Starred(star) = argument {
                let context = match &*star.value {
                    ast::Expr::List(list) if list.elts.is_empty() => {
                        Some(Type::List(Box::new(Type::None)))
                    }
                    ast::Expr::Dict(dict) if dict.keys.is_empty() => {
                        Some(Type::Dict(Box::new(Type::None), Box::new(Type::None)))
                    }
                    _ => None,
                };
                let ty = self.expression(&star.value, scope, context.as_ref());
                self.remember(argument, ty.clone());
                match ty {
                    Type::Tuple(items) => (items, false),
                    other => match other.iterable_element() {
                        Some(item) => (vec![item], true),
                        None => {
                            self.error(
                                argument,
                                "exception positional unpacking requires an iterable",
                            );
                            (vec![], true)
                        }
                    },
                }
            } else {
                (vec![self.expression(argument, scope, None)], false)
            };
            for ty in &types {
                self.exception_argument_types.insert(ty.clone());
            }
            if effective == "ImportError" && first_possible {
                self.exception_attribute_types
                    .entry("msg".into())
                    .or_default()
                    .extend(types.first().cloned());
            }
            if effective == "BlockingIOError" {
                self.exception_attribute_types
                    .entry("characters_written".into())
                    .or_default()
                    .insert(Type::Int);
            }
            if os {
                let names = ["errno", "strerror", "filename", "winerror", "filename2"];
                for ty in &types {
                    if may_be_empty {
                        for attribute in names.iter().skip(position.unwrap_or(0)) {
                            self.exception_attribute_types
                                .entry((*attribute).into())
                                .or_default()
                                .insert(ty.clone());
                        }
                        position = None;
                    } else if let Some(index) = position {
                        if let Some(attribute) = names.get(index) {
                            self.exception_attribute_types
                                .entry((*attribute).into())
                                .or_default()
                                .insert(ty.clone());
                        }
                        position = Some(index + 1);
                    } else {
                        for attribute in names {
                            self.exception_attribute_types
                                .entry(attribute.into())
                                .or_default()
                                .insert(ty.clone());
                        }
                    }
                }
                if position.is_none_or(|position| position >= 4) {
                    self.exception_attribute_types
                        .entry("errno".into())
                        .or_default()
                        .insert(Type::Int);
                }
            }
            if stop && first_possible {
                if let Some(ty) = types.first() {
                    self.exception_payload_types.insert(ty.clone());
                }
            }
            if !types.is_empty() && !may_be_empty {
                first_possible = false;
            }
        }
        for keyword in &call.keywords {
            let context = if keyword.arg.is_none()
                && matches!(&keyword.value,ast::Expr::Dict(dict) if dict.keys.is_empty())
            {
                Some(Type::Dict(Box::new(Type::Str), Box::new(Type::None)))
            } else {
                None
            };
            let ty = self.expression(&keyword.value, scope, context.as_ref());
            let allowed = if effective == "AttributeError" {
                &["name", "obj"][..]
            } else if effective == "ImportError" {
                &["name", "path", "name_from"][..]
            } else if effective == "NameError" {
                &["name"][..]
            } else {
                &[][..]
            };
            if let Some(attribute) = &keyword.arg {
                if allowed.contains(&attribute.as_str()) {
                    self.exception_attribute_types
                        .entry(attribute.to_string())
                        .or_default()
                        .insert(ty.clone());
                }
            } else if let Type::Dict(_, value) = &ty {
                for attribute in allowed {
                    self.exception_attribute_types
                        .entry((*attribute).into())
                        .or_default()
                        .insert((**value).clone());
                }
            }
            if keyword.arg.is_none() && !matches!(ty, Type::Dict(_, _)) {
                self.error(
                    &keyword.value,
                    "exception keyword unpacking requires a dictionary",
                );
            }
        }
        let result = if self.exception_classes.contains_key(name) {
            Type::ExceptionClass(name.into())
        } else {
            Type::Error
        };
        self.remember(
            &call.func,
            Type::Function(Vec::new(), Box::new(result.clone())),
        );
        result
    }
    pub(super) fn is_exception_type(&self, name: &str) -> bool {
        is_exception_type_name(name) || self.exception_classes.contains_key(name)
    }

    pub(super) fn collect_exception_classes(&mut self, body: &[ast::Stmt]) {
        let mut declared = BTreeSet::new();
        for statement in body {
            if let ast::Stmt::ClassDef(class) = statement {
                if !declared.insert(class.name.to_string()) {
                    self.error(class, format!("class '{}' is already defined", class.name));
                }
            }
        }
        let definitions = body
            .iter()
            .filter_map(|statement| match statement {
                ast::Stmt::ClassDef(class) => Some((class.name.to_string(), class.clone())),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        let mut exceptional = BTreeSet::new();
        loop {
            let previous = exceptional.len();
            for (name, class) in &definitions {
                if class.bases.iter().any(|base|matches!(base,ast::Expr::Name(name) if is_exception_type_name(name.id.as_str())||exceptional.contains(name.id.as_str()))) {exceptional.insert(name.clone());}
            }
            if previous == exceptional.len() {
                break;
            }
        }
        let mut graph = builtin_graph();
        for name in &exceptional {
            let class = &definitions[name];
            let mut bases = Vec::new();
            for base in &class.bases {
                if let ast::Expr::Name(base_name) = base {
                    let base = base_name.id.to_string();
                    if is_exception_type_name(&base) || exceptional.contains(&base) {
                        bases.push(base);
                    } else {
                        self.error(base_name, "exception classes require exception bases");
                    }
                } else {
                    self.error(
                        base,
                        "exception bases must be statically declared exception class names",
                    );
                }
            }
            graph.insert(name.clone(), bases);
        }
        for name in exceptional {
            let definition = definitions[&name].clone();
            if !definition.decorator_list.is_empty()
                || !definition.keywords.is_empty()
                || !definition.type_params.is_empty()
            {
                self.error(&definition,"exception class decorators, metaclass options and generic exceptions are not implemented");
            }
            let mro = match c3_mro(&name, &graph) {
                Ok(mro) => mro,
                Err(message) => {
                    self.error(&definition, message);
                    vec![name.clone(), "Exception".into(), "BaseException".into()]
                }
            };
            let base_kind = mro
                .iter()
                .skip(1)
                .find(|name| is_exception_type_name(name))
                .cloned()
                .unwrap_or_else(|| "Exception".into());
            let base_kind = if matches!(
                base_kind.as_str(),
                "OSError" | "EnvironmentError" | "WindowsError"
            ) {
                "IOError".into()
            } else {
                base_kind
            };
            let flag = format!("_pyrust_exception_defined_{name}");
            self.globals.insert(flag.clone(), Type::Bool);
            self.exception_classes.insert(
                name.clone(),
                ExceptionClassInfo {
                    display_name: name.clone(),
                    bases: graph[&name].clone(),
                    mro,
                    base_kind,
                    flag,
                    name,
                    definition,
                    fields: BTreeMap::new(),
                    own_fields: BTreeMap::new(),
                    field_defaults: BTreeMap::new(),
                    methods: BTreeMap::new(),
                    own_methods: BTreeMap::new(),
                    properties: BTreeMap::new(),
                    own_properties: BTreeMap::new(),
                },
            );
        }
    }
}

fn builtin_graph() -> BTreeMap<String, Vec<String>> {
    let mut graph = BTreeMap::new();
    for (name, parent) in [
        ("BaseException", None),
        ("Exception", Some("BaseException")),
        ("ArithmeticError", Some("Exception")),
        ("LookupError", Some("Exception")),
        ("OverflowError", Some("ArithmeticError")),
        ("ZeroDivisionError", Some("ArithmeticError")),
        ("IndexError", Some("LookupError")),
        ("KeyError", Some("LookupError")),
        ("ValueError", Some("Exception")),
        ("UnicodeError", Some("ValueError")),
        ("UnicodeDecodeError", Some("UnicodeError")),
        ("UnicodeEncodeError", Some("UnicodeError")),
        ("TypeError", Some("Exception")),
        ("RuntimeError", Some("Exception")),
        ("OSError", Some("Exception")),
        ("IOError", Some("OSError")),
        ("EnvironmentError", Some("OSError")),
        ("WindowsError", Some("OSError")),
        ("BlockingIOError", Some("OSError")),
        ("ChildProcessError", Some("OSError")),
        ("ConnectionError", Some("OSError")),
        ("BrokenPipeError", Some("ConnectionError")),
        ("ConnectionAbortedError", Some("ConnectionError")),
        ("ConnectionRefusedError", Some("ConnectionError")),
        ("ConnectionResetError", Some("ConnectionError")),
        ("FileExistsError", Some("OSError")),
        ("FileNotFoundError", Some("OSError")),
        ("InterruptedError", Some("OSError")),
        ("IsADirectoryError", Some("OSError")),
        ("NotADirectoryError", Some("OSError")),
        ("PermissionError", Some("OSError")),
        ("ProcessLookupError", Some("OSError")),
        ("TimeoutError", Some("OSError")),
        ("AssertionError", Some("Exception")),
        ("StopIteration", Some("Exception")),
        ("StopAsyncIteration", Some("Exception")),
        ("AttributeError", Some("Exception")),
        ("NameError", Some("Exception")),
        ("UnboundLocalError", Some("NameError")),
        ("EOFError", Some("Exception")),
        ("ImportError", Some("Exception")),
        ("CancelledError", Some("BaseException")),
        ("GeneratorExit", Some("BaseException")),
    ] {
        graph.insert(name.into(), parent.into_iter().map(str::to_owned).collect());
    }
    graph
}
